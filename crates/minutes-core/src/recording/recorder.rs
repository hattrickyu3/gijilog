//! 音声係：マイクの音を受け取り、変換 → ファイル → 区切り、と進める1本のスレッド（設計書 4.3・6章）。

use std::io;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use super::intake::{Intake, IntakeError};
use super::level::{LevelMeter, SilenceWatch};
use super::mic::{MicInput, MicPiece, Microphones};
use crate::actor::SessionHandle;
use crate::domain::time::{samples_to_ms, SampleRange, SAMPLE_RATE};
use crate::domain::view::{AppError, ErrorCode, SessionSummary};
use crate::ports::{CoreEvent, EventSink, Severity};
use crate::speech::detector::SpeechDetector;
use crate::speech::resample::{to_i16, ResampleError, ToMono16k};
use crate::speech::segmenter::SegmenterConfig;
use crate::store::StoreError;

/// 無信号の知らせの印（設計書 6.2）
pub const MIC_SILENT_CODE: &str = "MIC_SILENT";
/// 無信号の時に伝える、確かめる所
#[cfg(not(target_os = "android"))]
const NO_SOUND: &str = "マイクの音がまったく届いていません。マイクの消音ボタンと、Windows の「設定」→「プライバシーとセキュリティ」→「マイク」を確かめてください";
#[cfg(target_os = "android")]
const NO_SOUND: &str = "マイクの音がまったく届いていません。通話中でないかと、画面の上から引き出すパネルの「マイクへのアクセス」が切れていないかを確かめてください";
/// マイクが消えた時・戻った時の知らせの印
pub const MIC_LOST_CODE: &str = "MIC_LOST";
pub const MIC_BACK_CODE: &str = "MIC_BACK";
/// 音声をファイルに書けない。文字の保存の失敗（`STORE_WRITE_FAILED`）とは直り方が違うので分ける
pub const AUDIO_WRITE_FAILED_CODE: &str = "AUDIO_WRITE_FAILED";
/// `Gap::reason` に残す理由
const GAP_OVERFLOW: &str = "overflow";
/// 取りこぼしを無音で埋める時に、1回に作る長さ（マイク側のサンプル数）
const SILENCE_CHUNK: u64 = 48_000;

/// 1回に受け取る音の上限（秒）
const MAX_SECONDS_PER_TICK: u64 = 5;

/// 音声係の時間の決まり。既定は設計書 6.2・6.5・7.5 の値
#[derive(Debug, Clone)]
pub struct RecorderTimings {
    /// マイクを見に行く間隔
    pub tick: Duration,
    pub level_every: Duration,
    /// 無信号とみなすまで
    pub silent_after: Duration,
    /// 消えたマイクを探す間隔
    pub reconnect_every: Duration,
    /// 探すのをあきらめるまで
    pub reconnect_for: Duration,
    /// 音がまったく届かない時に、マイクが消えたとみなすまで。
    /// Windows は機器が抜けたことを知らせずに、ただ音を止めることがある
    pub stalled_after: Duration,
    /// 見に行く間隔がこれだけ空いたら、PC が眠っていたとみなす
    pub slept_after: Duration,
}

impl Default for RecorderTimings {
    fn default() -> Self {
        Self {
            tick: Duration::from_millis(20),
            level_every: Duration::from_millis(100),
            silent_after: Duration::from_secs(3),
            reconnect_every: Duration::from_secs(2),
            reconnect_for: Duration::from_secs(30),
            stalled_after: Duration::from_secs(2),
            slept_after: Duration::from_secs(5),
        }
    }
}

/// 録音1件を始めるのに要るもの
pub struct RecorderParts {
    pub mics: Arc<dyn Microphones>,
    /// 開いてあるマイクと、その番号
    pub input: Box<dyn MicInput>,
    pub mic_id: String,
    pub session: SessionHandle,
    pub session_id: String,
    pub session_folder: PathBuf,
    pub events: Arc<dyn EventSink>,
    pub detector: Box<dyn SpeechDetector>,
    pub segmenter: SegmenterConfig,
    pub timings: RecorderTimings,
}

#[derive(Debug, thiserror::Error)]
pub enum RecorderStartError {
    #[error(transparent)]
    Intake(#[from] IntakeError),
    #[error("録音の処理を始められませんでした：{0}")]
    Thread(#[from] io::Error),
}

type Reply<T = SessionSummary> = Sender<Result<T, AppError>>;

enum Command {
    Pause(Reply),
    Resume {
        mic_id: Option<String>,
        reply: Reply,
    },
    Stop(Reply),
    Position(Reply<u64>),
    SwitchMic {
        mic_id: String,
        reply: Reply<()>,
    },
    MicId(Reply<String>),
}

/// 動いている音声係への窓口
pub struct RunningRecorder {
    commands: Sender<Command>,
    thread: JoinHandle<()>,
}

impl RunningRecorder {
    /// 一時停止。録れた分を全部書いて区切ってから返る
    pub fn pause(&self) -> Result<SessionSummary, AppError> {
        self.ask(Command::Pause)
    }

    /// 再開。`mic_id` が無ければ、それまでと同じマイクを開く
    pub fn resume(&self, mic_id: Option<String>) -> Result<SessionSummary, AppError> {
        self.ask(|reply| Command::Resume { mic_id, reply })
    }

    /// 停止。成功したら音声係は終わる
    pub fn stop(&self) -> Result<SessionSummary, AppError> {
        self.ask(Command::Stop)
    }

    /// 今までに録れた音の長さ（サンプル数）。「今の位置」の区切りに使う
    pub fn position(&self) -> Result<u64, AppError> {
        self.ask(Command::Position)
    }

    /// 録音を続けたまま、別のマイクに替える。
    ///
    /// 約束：先に新しいマイクを開く。開けなければ、今のマイクのまま録音が続く。
    /// 止まっている間は断る（その時は `resume` で選ぶ）
    pub fn switch_mic(&self, mic_id: String) -> Result<(), AppError> {
        self.ask(|reply| Command::SwitchMic { mic_id, reply })
    }

    /// 今使っているマイクの番号
    pub fn mic_id(&self) -> Result<String, AppError> {
        self.ask(Command::MicId)
    }

    /// 音声係が終わるのを待つ。`stop` をしていなければ、書けた所までで録音を閉じる
    pub fn join(self) {
        drop(self.commands);
        let _ = self.thread.join();
    }

    fn ask<T>(&self, build: impl FnOnce(Reply<T>) -> Command) -> Result<T, AppError> {
        let gone = || AppError {
            code: ErrorCode::NotRecording,
            message: "この録音はもう止まっています".into(),
            retryable: false,
        };
        let (reply, answer) = mpsc::channel();
        self.commands.send(build(reply)).map_err(|_| gone())?;
        answer.recv().map_err(|_| gone())?
    }
}

/// 録音を始める。
///
/// 約束：
///   - 音は、認識の速さに関係なくファイルへ書く。溜める音は固定長で、録音の長さでは増えない
///   - マイクが消えたら `interrupted` にし、同じ番号のマイクだけを探す。別のマイクは、
///     人が `resume` で選んだ時だけ使う
///   - 音声を書けなくなったら `paused` にし、それまでの音と文字を残す
pub fn start_recorder(parts: RecorderParts) -> Result<RunningRecorder, RecorderStartError> {
    let intake = Intake::start(
        &parts.session_folder,
        parts.detector,
        parts.segmenter,
        parts.session.clone(),
    )?;
    let (commands, inbox) = mpsc::channel();
    let mut recorder = Recorder {
        mics: parts.mics,
        mic_id: parts.mic_id,
        session: parts.session,
        session_id: parts.session_id,
        events: parts.events,
        intake,
        timings: parts.timings,
        phase: Phase::Paused,
        last_tick: Instant::now(),
    };
    let input = parts.input;
    let thread = thread::Builder::new()
        .name("minutes-audio".into())
        .spawn(move || {
            recorder.mics.keep_awake(true);
            if let Err(error) = recorder.begin_span(input) {
                recorder.pause_by_unusable_mic(resample_failed(&error));
            }
            recorder.run(&inbox);
            recorder.mics.keep_awake(false);
        })?;
    Ok(RunningRecorder { commands, thread })
}

enum Phase {
    Recording(Box<Span>),
    /// マイクが消えたので、同じものを探している
    Searching {
        since: Instant,
        next_try: Instant,
    },
    Paused,
}

/// マイクを開いてから閉じるまでの1区間
struct Span {
    input: Box<dyn MicInput>,
    converter: ToMono16k,
    rate: u64,
    /// この区間が始まった音の位置（16kHz）
    start: u64,
    /// この区間で受け取ったサンプル数（マイク側の周波数。取りこぼしを含む）
    frames: u64,
    last_audio: Instant,
    silence: SilenceWatch,
    level: LevelMeter,
    next_level: Instant,
}

impl Span {
    /// 今までに受け取った音の終わりが、録音全体のどこに当たるか（16kHz）
    fn position(&self) -> u64 {
        self.start + (self.frames * SAMPLE_RATE + self.rate / 2) / self.rate
    }
}

/// 区間を続けられなくなった理由
enum SpanBroken {
    MicLost,
    CannotWrite(StoreError),
    CannotConvert(ResampleError),
}

struct Recorder {
    mics: Arc<dyn Microphones>,
    mic_id: String,
    session: SessionHandle,
    session_id: String,
    events: Arc<dyn EventSink>,
    intake: Intake,
    timings: RecorderTimings,
    phase: Phase,
    last_tick: Instant,
}

impl Recorder {
    fn run(&mut self, inbox: &Receiver<Command>) {
        loop {
            match inbox.recv_timeout(self.timings.tick) {
                Ok(Command::Pause(reply)) => {
                    let _ = reply.send(self.pause());
                }
                Ok(Command::Resume { mic_id, reply }) => {
                    let _ = reply.send(self.resume(mic_id));
                }
                Ok(Command::Stop(reply)) => {
                    let result = self.stop();
                    let is_stopped = result.is_ok();
                    let _ = reply.send(result);
                    if is_stopped {
                        return;
                    }
                }
                Ok(Command::Position(reply)) => {
                    let _ = reply.send(Ok(self.intake.total_samples()));
                }
                Ok(Command::SwitchMic { mic_id, reply }) => {
                    let _ = reply.send(self.switch_mic(mic_id));
                }
                Ok(Command::MicId(reply)) => {
                    let _ = reply.send(Ok(self.mic_id.clone()));
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    // アプリの終了。録れた分を閉じる。仕上げは次の起動の復旧が続ける
                    let recorded = self.end_span();
                    let _ = self.session.pause(recorded);
                    return;
                }
            }
            self.tick(Instant::now());
        }
    }

    fn tick(&mut self, now: Instant) {
        let slept = now.duration_since(self.last_tick) >= self.timings.slept_after;
        self.last_tick = now;
        match &mut self.phase {
            Phase::Recording(span) => {
                if slept {
                    self.session.mark_clock(self.intake.total_samples());
                    span.last_audio = now;
                }
                if let Err(broken) = self.take_audio(now) {
                    self.handle_broken(broken, now);
                }
            }
            Phase::Searching { since, next_try } => {
                let (since, next_try) = (*since, *next_try);
                if now >= next_try {
                    self.search_mic(since, now);
                }
            }
            Phase::Paused => {}
        }
    }

    // ---- 音を受け取る ----

    /// 届いている音を受け取る。溜まっていても1回分の量には上限を付け、依頼を待たせない
    fn take_audio(&mut self, now: Instant) -> Result<(), SpanBroken> {
        let Phase::Recording(span) = &mut self.phase else {
            return Ok(());
        };
        let enough = span.frames + MAX_SECONDS_PER_TICK * span.rate;
        while span.frames < enough {
            match span.input.read() {
                Ok(Some(piece)) => {
                    span.last_audio = now;
                    let was_silent = accept(span, &mut self.intake, &self.session, piece)?;
                    if was_silent {
                        self.events.emit(CoreEvent::Alert {
                            code: MIC_SILENT_CODE.into(),
                            message: NO_SOUND.into(),
                            severity: Severity::Warning,
                            session_id: Some(self.session_id.clone()),
                        });
                    }
                }
                Ok(None) => break,
                Err(_) => return Err(SpanBroken::MicLost),
            }
        }
        if now.duration_since(span.last_audio) >= self.timings.stalled_after {
            return Err(SpanBroken::MicLost);
        }
        if now >= span.next_level {
            span.next_level = now + self.timings.level_every;
            self.events.emit(CoreEvent::RecordingLevel {
                session_id: Some(self.session_id.clone()),
                level: span.level.take(),
                in_speech: self.intake.is_in_speech(),
                elapsed_ms: samples_to_ms(self.intake.total_samples()),
            });
        }
        Ok(())
    }

    // ---- 区間の始まりと終わり ----

    fn begin_span(&mut self, input: Box<dyn MicInput>) -> Result<(), ResampleError> {
        let now = Instant::now();
        let rate = input.sample_rate();
        let silent_samples = self.timings.silent_after.as_secs_f64() * f64::from(rate);
        self.phase = Phase::Recording(Box::new(Span {
            converter: ToMono16k::new(rate, 1)?,
            input,
            rate: u64::from(rate),
            start: self.intake.total_samples(),
            frames: 0,
            last_audio: now,
            silence: SilenceWatch::new(silent_samples as u64),
            level: LevelMeter::default(),
            next_level: now,
        }));
        self.last_tick = now;
        Ok(())
    }

    /// 区間を閉じ、録れた長さを返す。書けない音があれば知らせる。区間が無ければ長さだけ返す
    fn end_span(&mut self) -> u64 {
        match std::mem::replace(&mut self.phase, Phase::Paused) {
            Phase::Recording(mut span) => {
                span.input.stop();
                let mut failed = false;
                while let Ok(Some(piece)) = span.input.read() {
                    if accept(&mut span, &mut self.intake, &self.session, piece).is_err() {
                        failed = true;
                        break;
                    }
                }
                if !failed {
                    if let Ok(tail) = span.converter.finish() {
                        // 失敗は、すぐ後の close_span がもう一度書いてみて知らせる
                        let _ = self.intake.push(&to_i16(&tail));
                    }
                }
                self.close_intake()
            }
            _ => self.intake.total_samples(),
        }
    }

    fn close_intake(&mut self) -> u64 {
        let end = self.intake.close_span();
        if let Some(error) = end.error {
            self.events.emit(self.audio_write_failed(&error));
        }
        end.recorded
    }

    fn handle_broken(&mut self, broken: SpanBroken, now: Instant) {
        match broken {
            SpanBroken::MicLost => {
                let recorded = self.end_span();
                if let Err(error) = self.session.interrupt(recorded) {
                    return self.alert(error, Severity::Error);
                }
                self.phase = Phase::Searching {
                    since: now,
                    next_try: now + self.timings.reconnect_every,
                };
                self.events.emit(CoreEvent::Alert {
                    code: MIC_LOST_CODE.into(),
                    message: "マイクが外れました。ここまでの音と文字は残っています。同じマイクを30秒間探します。挿し直すと録音が続きます".into(),
                    severity: Severity::Warning,
                    session_id: Some(self.session_id.clone()),
                });
            }
            SpanBroken::CannotWrite(error) => {
                self.pause_by_failure(self.audio_write_failed(&error));
            }
            SpanBroken::CannotConvert(error) => {
                self.pause_by_unusable_mic(resample_failed(&error));
            }
        }
    }

    /// 続けられない失敗。書けた所までを残して一時停止にする（設計書 6.6）
    fn pause_by_failure(&mut self, notice: CoreEvent) {
        if let Phase::Recording(mut span) = std::mem::replace(&mut self.phase, Phase::Paused) {
            span.input.stop();
        }
        let end = self.intake.close_span();
        self.mics.keep_awake(false);
        if let Err(state_error) = self.session.pause(end.recorded) {
            self.alert(state_error, Severity::Error);
        }
        self.events.emit(notice);
    }

    // ---- 消えたマイクを探す ----

    fn search_mic(&mut self, since: Instant, now: Instant) {
        match self.open_and_resume(&self.mic_id.clone()) {
            Ok(_) => self.events.emit(CoreEvent::Alert {
                code: MIC_BACK_CODE.into(),
                message: "マイクが戻ったので、録音を続けています".into(),
                severity: Severity::Info,
                session_id: Some(self.session_id.clone()),
            }),
            Err(_) if now.duration_since(since) < self.timings.reconnect_for => {
                self.phase = Phase::Searching {
                    since,
                    next_try: now + self.timings.reconnect_every,
                };
            }
            Err(_) => {
                self.phase = Phase::Paused;
                self.mics.keep_awake(false);
                if let Err(error) = self.session.pause(self.intake.total_samples()) {
                    return self.alert(error, Severity::Error);
                }
                self.alert(
                    AppError {
                        code: ErrorCode::MicNotFound,
                        message: "マイクが見つからないので、録音を一時停止しました。マイクをつないで「録音を再開」を押すか、別のマイクを選んでください".into(),
                        retryable: true,
                    },
                    Severity::Warning,
                );
            }
        }
    }

    /// 指定のマイクを開いて録音に戻る。開けなければ、今の状態のまま失敗を返す
    fn open_and_resume(&mut self, mic_id: &str) -> Result<SessionSummary, AppError> {
        let mut input = self.mics.open(mic_id).map_err(|e| e.to_app_error())?;
        let summary = match self.session.resume() {
            Ok(summary) => summary,
            Err(error) => {
                input.stop();
                return Err(error);
            }
        };
        self.mic_id = mic_id.to_owned();
        self.mics.keep_awake(true);
        if let Err(error) = self.begin_span(input) {
            let error = resample_failed(&error);
            self.pause_by_unusable_mic(error.clone());
            return Err(error);
        }
        Ok(summary)
    }

    // ---- 依頼 ----

    fn pause(&mut self) -> Result<SessionSummary, AppError> {
        if !matches!(self.phase, Phase::Recording(_)) {
            return Err(AppError {
                code: ErrorCode::NotRecording,
                message: "録音中ではないので、一時停止できません".into(),
                retryable: false,
            });
        }
        let recorded = self.end_span();
        self.mics.keep_awake(false);
        self.session.pause(recorded)
    }

    fn resume(&mut self, mic_id: Option<String>) -> Result<SessionSummary, AppError> {
        if matches!(self.phase, Phase::Recording(_)) {
            return Err(AppError {
                code: ErrorCode::AlreadyRecording,
                message: "もう録音しています".into(),
                retryable: false,
            });
        }
        let mic_id = mic_id.unwrap_or_else(|| self.mic_id.clone());
        self.open_and_resume(&mic_id)
    }

    fn switch_mic(&mut self, mic_id: String) -> Result<(), AppError> {
        if !matches!(self.phase, Phase::Recording(_)) {
            return Err(AppError {
                code: ErrorCode::NotRecording,
                message: "録音が止まっています。マイクは「録音を再開」の所で選んでください".into(),
                retryable: false,
            });
        }
        if mic_id == self.mic_id {
            return Ok(());
        }
        let mut input = self.mics.open(&mic_id).map_err(|e| e.to_app_error())?;
        let position = self.end_span();
        // 前のマイクと重なって届いた音は捨てる。同じ所が2回入らないようにする
        while let Ok(Some(_)) = input.read() {}
        self.mic_id = mic_id;
        self.session.mark_clock(position);
        self.begin_span(input).map_err(|error| {
            let error = resample_failed(&error);
            self.pause_by_unusable_mic(error.clone());
            error
        })
    }

    fn stop(&mut self) -> Result<SessionSummary, AppError> {
        let recorded = self.end_span();
        self.mics.keep_awake(false);
        self.session.stop(recorded)
    }

    fn pause_by_unusable_mic(&mut self, error: AppError) {
        let session_id = Some(self.session_id.clone());
        self.pause_by_failure(CoreEvent::alert(error, Severity::Error, session_id));
    }

    fn audio_write_failed(&self, error: &StoreError) -> CoreEvent {
        CoreEvent::Alert {
            code: AUDIO_WRITE_FAILED_CODE.into(),
            message: format!(
                "音声を書き込めないため、録音を止めています。ここまでの音と文字は残っています。ディスクの空きを確かめて「録音を再開」を押してください。{error}"
            ),
            severity: Severity::Error,
            session_id: Some(self.session_id.clone()),
        }
    }

    fn alert(&self, error: AppError, severity: Severity) {
        self.events.emit(CoreEvent::alert(
            error,
            severity,
            Some(self.session_id.clone()),
        ));
    }
}

/// 届いたものを1つ受け入れる。無信号が続いて知らせる時だけ真を返す
fn accept(
    span: &mut Span,
    intake: &mut Intake,
    session: &SessionHandle,
    piece: MicPiece,
) -> Result<bool, SpanBroken> {
    match piece {
        MicPiece::Audio(samples) => {
            let is_silent = span.silence.push(&samples);
            span.level.push(&samples);
            feed(span, intake, &samples)?;
            Ok(is_silent)
        }
        MicPiece::Dropped(frames) => {
            // 後ろの時刻がずれないよう、失った長さだけ無音で埋める
            let start = span.position();
            let mut left = frames;
            while left > 0 {
                let step = left.min(SILENCE_CHUNK);
                feed(span, intake, &vec![0.0; step as usize])?;
                left -= step;
            }
            if let Ok(range) = SampleRange::new(start, span.position()) {
                session.add_gap(range, GAP_OVERFLOW);
            }
            Ok(false)
        }
    }
}

fn feed(span: &mut Span, intake: &mut Intake, samples: &[f32]) -> Result<(), SpanBroken> {
    span.frames += samples.len() as u64;
    let converted = span
        .converter
        .push(samples)
        .map_err(SpanBroken::CannotConvert)?;
    intake
        .push(&to_i16(&converted))
        .map_err(SpanBroken::CannotWrite)
}

fn resample_failed(error: &ResampleError) -> AppError {
    AppError {
        code: ErrorCode::MicFailed,
        message: format!("このマイクの音の形式を扱えません。別のマイクを選んでください。{error}"),
        retryable: false,
    }
}
