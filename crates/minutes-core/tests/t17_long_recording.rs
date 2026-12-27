//! T-17 の早回し版：90分ぶんの音を一気に流し、音声の長さ、行の数、編集の待ち時間を確かめる。
//! 実時間の90分は 実アプリを使って別に測る。

mod common;

use std::time::{Duration, Instant};

use common::recording::{mic_audio, quick_timings, FakeMics, Studio};
use minutes_core::domain::session::SessionState;
use minutes_core::domain::view::SegmentStatus;
use minutes_core::ports::CoreEvent;

const MINUTES: usize = 90;
/// 1行ぶんの音：声7秒＋無音2秒
const LINES: usize = MINUTES * 60 / 9;
/// 人が待たされたと感じない長さ（ディスクへ書き終わるまでを含む）
const EDIT_LIMIT: Duration = Duration::from_millis(300);

#[test]
fn t17_ninety_minutes_keep_every_sample_and_stay_quick() {
    let mut studio = Studio::ready("t17", FakeMics::with(&["A"]), quick_timings());
    let id = studio.start().summary.id;
    for line in 0..LINES {
        let loudness = 2_000 + line as i16;
        studio.mics.hear(mic_audio(loudness, 7 * 16_000));
        studio.mics.hear(mic_audio(0, 2 * 16_000));
    }
    let mut done = 0;
    let started = Instant::now();
    while done < LINES {
        // 1件ごとに締め切る（全体では、共通の待ち時間より長くかかる）
        studio.wait_for(|e| {
            matches!(e, CoreEvent::SegmentUpserted { segment, .. }
                if segment.status == SegmentStatus::Done)
        });
        done += 1;
    }
    println!("90分ぶんを{:.1}秒で処理", started.elapsed().as_secs_f64());

    // 600行たまった録音中に、最初・中ほど・最後の行を直す
    let lines = studio.service.session_view(&id).unwrap().segments;
    assert_eq!(lines.len(), LINES);
    let mut waits = Vec::new();
    for round in 0..10 {
        for line in [0, LINES / 2, LINES - 1] {
            let before = Instant::now();
            let text = format!("直した{round}");
            studio
                .service
                .edit_segment(&id, &lines[line].id, &text)
                .unwrap();
            waits.push(before.elapsed());
        }
    }
    waits.sort();
    println!("編集の待ち：中央値{:?}、最大{:?}", waits[15], waits[29]);
    assert!(waits[15] < EDIT_LIMIT, "編集が重い：{:?}", waits[15]);

    studio.service.stop_recording(&id).unwrap();
    studio.wait_state(SessionState::Ready);
    let audio = studio.exported_audio(&id);
    assert_eq!(audio.len(), LINES * 9 * 16_000, "1サンプルも失わない");
    let last = (LINES - 1) * 9 * 16_000;
    assert_eq!(audio[last], 2_000 + (LINES - 1) as i16);
    studio.service.shutdown();
}
