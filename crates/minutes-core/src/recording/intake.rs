//! 音の受け入れ：先にファイルへ書き、区切って `SessionActor` に送る（設計書 4.3・6.1）。

use std::path::Path;

use crate::actor::SessionHandle;
use crate::domain::time::SampleRange;
use crate::speech::detector::{SpeechDetector, FRAME_SAMPLES};
use crate::speech::segmenter::{Cut, Segmenter, SegmenterConfig, SegmenterConfigError};
use crate::store::audio::WorkingAudioWriter;
use crate::store::StoreError;

/// 16kHz・1ch の音を受け取り、ファイルと区切りにする。
///
/// 約束（いつでも成り立つこと）：
///   - 受け取った音は、区切りの判定より先にファイルへ渡す。認識の終了は待たない
///   - 送る範囲は、送った時点でファイルから読める
///   - 書き込みに失敗しても、行の位置とファイルの中の位置はずれない。失敗したら必ず
///     `close_span` を呼ぶこと。書けた所までが録音になり、続きはそこから始まる
pub struct Intake {
    writer: WorkingAudioWriter,
    detector: Box<dyn SpeechDetector>,
    config: SegmenterConfig,
    segmenter: Segmenter,
    session: SessionHandle,
    partial_frame: Vec<i16>,
    /// 切ったが、音がまだファイルに届いていないので送っていない範囲
    waiting_cuts: Vec<Cut>,
}

/// 区間（開始や再開から、停止・一時停止・中断まで）の終わり
#[derive(Debug)]
pub struct SpanEnd {
    /// ファイルから読める長さ（サンプル数）
    pub recorded: u64,
    /// 最後まで書けなかった時の理由
    pub error: Option<StoreError>,
}

#[derive(Debug, thiserror::Error)]
pub enum IntakeError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Config(#[from] SegmenterConfigError),
}

impl Intake {
    pub fn start(
        session_folder: &Path,
        detector: Box<dyn SpeechDetector>,
        config: SegmenterConfig,
        session: SessionHandle,
    ) -> Result<Self, IntakeError> {
        let segmenter = Segmenter::new(config.clone(), 0)?;
        Ok(Self {
            writer: WorkingAudioWriter::create(session_folder)?,
            detector,
            config,
            segmenter,
            session,
            partial_frame: Vec::with_capacity(FRAME_SAMPLES),
            waiting_cuts: Vec::new(),
        })
    }

    /// 16kHz・1ch の音を受け取る。長さは自由。失敗したら `close_span` を呼ぶこと
    pub fn push(&mut self, samples: &[i16]) -> Result<(), StoreError> {
        // 失敗しても区切り係には同じ音を渡す。片方だけが受け取ると、以後の位置がずれる
        let saved = self.writer.append(samples);
        self.partial_frame.extend_from_slice(samples);
        let waiting = std::mem::take(&mut self.partial_frame);
        let (frames, rest) = waiting.as_chunks::<FRAME_SAMPLES>();
        for frame in frames {
            let score = self.detector.score(frame);
            self.waiting_cuts.extend(self.segmenter.push(frame, score));
        }
        self.partial_frame = rest.to_vec();
        saved?;
        if !self.waiting_cuts.is_empty() {
            self.writer.flush()?;
            self.send_cuts_within(self.writer.written_samples());
        }
        Ok(())
    }

    /// 停止・一時停止・中断。残りを切って送り、録れた長さを返す。
    ///
    /// 約束：書けなかった音があれば、行の範囲も書けた所までに縮める。続けて `push` すれば、
    /// 返した長さの位置から次の区間が始まる
    pub fn close_span(&mut self) -> SpanEnd {
        let rest = std::mem::take(&mut self.partial_frame);
        if !rest.is_empty() {
            let mut padded = rest.clone();
            padded.resize(FRAME_SAMPLES, 0);
            let score = self.detector.score(&padded);
            self.waiting_cuts.extend(self.segmenter.push(&rest, score));
        }
        self.waiting_cuts.extend(self.segmenter.finish());
        self.detector.reset();

        let error = self.writer.sync().err();
        let recorded = self.writer.discard_unwritten();
        self.send_cuts_within(recorded);
        if self.segmenter.position() != recorded {
            // 値は start で確かめたものと同じなので、作り直しは失敗しない
            if let Ok(segmenter) = Segmenter::new(self.config.clone(), recorded) {
                self.segmenter = segmenter;
            }
        }
        SpanEnd { recorded, error }
    }

    /// 受け取った音の長さ（サンプル数）
    pub fn total_samples(&self) -> u64 {
        self.writer.total_samples()
    }

    /// 今、話し声の途中か
    pub fn is_in_speech(&self) -> bool {
        self.segmenter.is_in_speech()
    }

    /// 溜まっている範囲を送る。ファイルに無い部分は縮める
    fn send_cuts_within(&mut self, readable: u64) {
        for cut in self.waiting_cuts.drain(..) {
            let end = cut.range.end().min(readable);
            if let Ok(range) = SampleRange::new(cut.range.start(), end) {
                self.session.append_segment(range, cut.reason);
            }
        }
    }
}
