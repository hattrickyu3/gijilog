//! T-09：認識をわざと実時間の半分の速さにして10分流しても、音声とセグメントが欠けず、
//! メモリが増え続けない。
//!
//! 普段は時計を60倍に早めて流す（音も認識も同じ倍率）。本物の速さで確かめる時は、
//! 環境変数 `MINUTES_T09_SPEED=1` を付ける（約20分かかる）。

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::recording::{fake_engine, loudness_text, read_wav, FakeMics, Loudness};
use common::{new_doc, CountingIds, FixedClock, TempFolder};
use minutes_core::actor::{ActorPorts, ActorSettings, SessionActor};
use minutes_core::domain::segment::RecogState;
use minutes_core::domain::session::SessionState;
use minutes_core::domain::view::ExportStatus;
use minutes_core::engine::worker::{spawn_recognition_worker, RecognitionThreads};
use minutes_core::engine::{
    Capabilities, EngineInfo, Recognition, RecognitionHints, RecognizeError, Recognizer,
};
use minutes_core::ports::{CoreEvent, EventSink};
use minutes_core::recording::mic::{MicError, MicInput, MicPiece};
use minutes_core::recording::recorder::{start_recorder, RecorderParts, RecorderTimings};
use minutes_core::speech::segmenter::SegmenterConfig;
use minutes_core::store::session_repo::SessionRepo;

const SECOND: u64 = 16_000;
const TOTAL: u64 = 600 * SECOND;
/// 増えてよい量。待っている音（終わりには約300秒 = 9.6MB）を抱えていれば必ず超える
const ALLOWED_GROWTH: usize = 2 * 1024 * 1024;

// ---- 使っているメモリを数える ----

struct Counting;
static LIVE: AtomicUsize = AtomicUsize::new(0);

// 安全：数を足し引きするだけで、確保と解放は標準のものにそのまま任せる
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        LIVE.fetch_add(layout.size(), Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

// ---- 10分の「授業」：場所ごとに音の大きさが決まっている ----

/// （話し始め, 話し終わり, 大きさ）。40秒しゃべり続ける所も1つ入れる
fn speeches() -> Vec<(u64, u64, i16)> {
    let mut found = Vec::new();
    let mut at = SECOND / 2;
    for n in 0.. {
        let seconds = if n == 20 { 40 } else { 6 + n % 7 };
        let end = at + seconds * SECOND + n * 37;
        if end + SECOND > TOTAL {
            break;
        }
        found.push((at, end, 2_000 + n as i16 * 100));
        at = end + SECOND;
    }
    found
}

fn sound_at(speeches: &[(u64, u64, i16)], position: u64) -> i16 {
    let index = speeches.partition_point(|(_, end, _)| *end <= position);
    match speeches.get(index) {
        Some((start, _, loudness)) if *start <= position => *loudness,
        _ => 0,
    }
}

/// 時計どおりに音を出すマイク。溜めずに、その場で作る
struct LectureMic {
    speeches: Vec<(u64, u64, i16)>,
    started: Instant,
    speed: f64,
    given: Arc<AtomicU64>,
    stopped: bool,
}

impl MicInput for LectureMic {
    fn sample_rate(&self) -> u32 {
        SECOND as u32
    }
    fn read(&mut self) -> Result<Option<MicPiece>, MicError> {
        let given = self.given.load(Ordering::Relaxed);
        let due = (self.started.elapsed().as_secs_f64() * self.speed * SECOND as f64) as u64;
        // 本物と同じく、小さなかたまりで届く
        let end = due.min(TOTAL).min(given + SECOND / 10);
        if self.stopped || end <= given {
            return Ok(None);
        }
        let samples = (given..end)
            .map(|p| f32::from(sound_at(&self.speeches, p)) / 32_768.0)
            .collect();
        self.given.store(end, Ordering::Relaxed);
        Ok(Some(MicPiece::Audio(samples)))
    }
    fn stop(&mut self) {
        self.stopped = true;
    }
}

/// 音の長さの2倍の時間がかかる認識
struct HalfSpeed {
    speed: f64,
}
impl Recognizer for HalfSpeed {
    fn info(&self) -> EngineInfo {
        fake_engine()
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }
    fn recognize(&self, pcm: &[f32], _: &RecognitionHints) -> Result<Recognition, RecognizeError> {
        let seconds = pcm.len() as f64 / SECOND as f64 * 2.0 / self.speed;
        std::thread::sleep(Duration::from_secs_f64(seconds));
        Ok(Recognition::new(&loudness_text(pcm), seconds * 1_000.0))
    }
}

/// 知らせを溜めずに、要るものだけ数える
#[derive(Default)]
struct Tally {
    worst_backlog_ms: AtomicU64,
    ready: AtomicBool,
    alerts: Mutex<Vec<String>>,
}
impl EventSink for Tally {
    fn emit(&self, event: CoreEvent) {
        match event {
            CoreEvent::RecognitionBacklog { pending_ms, .. } => {
                self.worst_backlog_ms
                    .fetch_max(pending_ms, Ordering::Relaxed);
            }
            CoreEvent::SessionUpdated { summary, .. } if summary.state == SessionState::Ready => {
                self.ready.store(true, Ordering::Relaxed);
            }
            CoreEvent::Alert { code, .. } => self.alerts.lock().unwrap().push(code),
            _ => {}
        }
    }
}

#[test]
fn t09_ten_minutes_with_half_speed_recognition_loses_nothing() {
    let speed: f64 = std::env::var("MINUTES_T09_SPEED")
        .ok()
        .and_then(|raw| raw.parse().ok())
        .unwrap_or(60.0);
    let temp = TempFolder::new("t09");
    let session_folder = temp.path().join("session");
    std::fs::create_dir(&session_folder).unwrap();
    let tally = Arc::new(Tally::default());
    let session = SessionActor::start(
        new_doc("10分の授業"),
        ActorSettings {
            session_folder: session_folder.clone(),
            save_root: Some(temp.path().to_owned()),
            course_name: None,
            app_version: "test".into(),
        },
        ActorPorts {
            clock: Arc::new(FixedClock),
            ids: Arc::new(CountingIds::default()),
            events: tally.clone(),
        },
    )
    .unwrap();
    let threads = RecognitionThreads {
        live: 1,
        catch_up: 1,
    };
    let recognizer = Box::new(HalfSpeed { speed });
    spawn_recognition_worker(session.handle().clone(), recognizer, threads).unwrap();

    let speeches = speeches();
    let given = Arc::new(AtomicU64::new(0));
    let recorder = start_recorder(RecorderParts {
        mics: Arc::new(FakeMics::default()),
        input: Box::new(LectureMic {
            speeches: speeches.clone(),
            started: Instant::now(),
            speed,
            given: given.clone(),
            stopped: false,
        }),
        mic_id: "lecture".into(),
        session: session.handle().clone(),
        session_id: "t09".into(),
        session_folder: session_folder.clone(),
        events: tally.clone(),
        detector: Box::new(Loudness),
        segmenter: SegmenterConfig::default(),
        timings: RecorderTimings::default(),
    })
    .unwrap();

    // 1分ごと（音の時刻）に、その間で一番多く使ったメモリを記録する
    let mut most_used = [0usize; 10];
    loop {
        let at = given.load(Ordering::Relaxed);
        if at >= TOTAL {
            break;
        }
        let minute = (at / (60 * SECOND)) as usize;
        most_used[minute] = most_used[minute].max(LIVE.load(Ordering::Relaxed));
        std::thread::sleep(Duration::from_millis(1));
    }
    recorder.stop().unwrap();
    recorder.join();
    let backlog_at_stop = tally.worst_backlog_ms.load(Ordering::Relaxed);
    while !tally.ready.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(5));
    }
    session.shutdown();

    println!("分ごとの最大メモリ（バイト）：{most_used:?}、最大の遅れ：{backlog_at_stop}ミリ秒");
    assert!(
        tally.alerts.lock().unwrap().is_empty(),
        "録音は一度も止まらない"
    );
    // 遅れは、溜まったと言えるだけ大きい（試験になっている）
    assert!(
        backlog_at_stop > 240_000,
        "遅れが小さすぎる：{backlog_at_stop}"
    );
    let settled = most_used[1..3].iter().max().unwrap();
    let at_the_end = most_used[7..].iter().max().unwrap();
    assert!(
        *at_the_end < settled + ALLOWED_GROWTH,
        "メモリが増え続けている：{most_used:?}"
    );

    // 音声：最初から最後まで、1サンプルも欠けない
    let doc = SessionRepo::new(&session_folder).load().unwrap().doc;
    assert!(matches!(doc.export().status, ExportStatus::Saved { .. }));
    assert_eq!(doc.track().total_samples(), TOTAL);
    assert!(doc.track().gaps().is_empty());
    let audio = read_wav(&doc.export().folder.clone().unwrap().join("音声.wav"));
    assert_eq!(audio.len() as u64, TOTAL);
    let wrong = (0..TOTAL).find(|p| audio[*p as usize] != sound_at(&speeches, *p));
    assert_eq!(wrong, None, "違う音になった位置");

    // セグメント：全部に文字があり、その文字はその場所の音から作られている
    for segment in doc.segments() {
        assert_eq!(*segment.recog(), RecogState::Done);
        let middle = (segment.range().start() + segment.range().end()) / 2;
        let expected = format!("音量{}", sound_at(&speeches, middle));
        assert_eq!(segment.machine().unwrap().text, expected, "{middle}");
    }
    // 話した所は、どこも必ずどれかの行に入っている
    for (start, end, loudness) in &speeches {
        let mut covered_to = *start;
        for segment in doc.segments() {
            let range = segment.range();
            if range.start() <= covered_to {
                covered_to = covered_to.max(range.end());
            }
        }
        // 抜けがあれば、そこで止まって話し終わりまで届かない
        assert!(covered_to >= *end, "音量{loudness}の話が行に入っていない");
    }
    assert!(
        doc.segments().len() > speeches.len(),
        "40秒の話は複数の行になる"
    );
}
