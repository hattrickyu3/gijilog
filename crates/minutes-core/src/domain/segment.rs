//! 文字起こしの1行（セグメント）。「認識の欄」と「人の欄」を別に持つ。
//!
//! P2（人が触った行を認識・辞書・一括修正が上書きしない）は、この中の決まりで守る。
//! `human` を書き換えられるのは `apply_human_edit` と `revert_to_machine` の2つだけで、
//! 項目そのものは外から触れない（非公開）。人が決めた話者（`human_speaker`）も同じで、
//! 書き換えられるのは `set_speaker` だけ。

use serde::{Deserialize, Serialize};

use super::time::SampleRange;
use super::{DomainError, SegmentId, TrackId, UnknownFields};

pub const MAX_EDIT_CHARS: usize = 10_000;
pub const MAX_SPEAKER_CHARS: usize = 50;

/// 区切った理由
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub enum CutReason {
    /// 話の間で切った
    Pause,
    /// 長すぎるので話の途中で切った
    Forced,
    /// 停止・一時停止で切った
    Stop,
    /// 落ちた後の復旧で切り直した
    Recovery,
}

/// 認識の進み具合
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum RecogState {
    Queued,
    Running,
    Done,
    Empty,
    Failed { code: String, attempts: u32 },
}

/// どのモデルが書いたか
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineStamp {
    pub variant: String,
    pub model_sha256: String,
    pub app_version: String,
    #[serde(flatten)]
    pub unknown: UnknownFields,
}

/// どの単語帳で聞き取ったか。言葉そのものは、議事録の辞書の写しにある
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VocabularyStamp {
    /// 渡した言葉の一覧から計算した値
    pub sha256: String,
    /// 実際に使えた言葉の数
    pub word_count: usize,
    #[serde(flatten)]
    pub unknown: UnknownFields,
}

/// 認識の欄
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MachineText {
    pub text: String,
    pub engine: EngineStamp,
    pub recognized_at: String,
    /// 単語帳で文字が変わった行だけ：ふつうに聞き取った文字。無ければ書かない
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plain_text: Option<String>,
    /// 単語帳を使った行だけ
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vocabulary: Option<VocabularyStamp>,
    #[serde(flatten)]
    pub unknown: UnknownFields,
}

/// 人の欄
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HumanText {
    text: String,
    edited_at: String,
    #[serde(flatten)]
    unknown: UnknownFields,
}

impl HumanText {
    pub fn text(&self) -> &str {
        &self.text
    }
    pub fn edited_at(&self) -> &str {
        &self.edited_at
    }
}

/// その行に人が決めた話者。自動で分けた番号は、ここではなく `SessionDoc` の別の欄に置く
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HumanSpeaker {
    name: String,
    edited_at: String,
    #[serde(flatten)]
    unknown: UnknownFields,
}

impl HumanSpeaker {
    pub fn name(&self) -> &str {
        &self.name
    }
}

/// 話者の名前を整える。空なら話者なし。
///
/// 約束：返す名前は1〜50文字で、改行などの制御文字を含まない
pub(super) fn normalize_speaker(raw: &str) -> Result<Option<String>, DomainError> {
    let name = raw.trim();
    let count = name.chars().count();
    if count > MAX_SPEAKER_CHARS || name.chars().any(char::is_control) {
        return Err(DomainError::InvalidInput(format!(
            "話者の名前は{MAX_SPEAKER_CHARS}文字まで、改行なしにしてください（今は{count}文字）"
        )));
    }
    Ok((!name.is_empty()).then(|| name.to_owned()))
}

/// 認識1回の結末。人の欄に関わる値は持たない
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)] // 1件ずつ渡してすぐ使い終わるので、大きさの差は問題にならない
pub enum RecognitionOutcome {
    Text(MachineText),
    NoSpeech,
    Failed { code: String, attempts: u32 },
}

/// 編集の依頼で何が起きたか
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditEffect {
    Changed,
    /// 今の表示と同じだったので何もしていない
    Unchanged,
}

/// 文字起こしの1行。
///
/// 約束（いつでも成り立つこと）：
///   - `Done` なら認識の欄がある。`Empty` なら認識の欄は無い
///   - `is_locked()` は人の欄があるかどうかと一致する（別に保存しない）
///   - 範囲は作った後に変わらない（復旧で音声の長さを超えた末尾を縮める時だけ例外）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Segment {
    id: SegmentId,
    track_id: TrackId,
    range: SampleRange,
    cut: CutReason,
    recog: RecogState,
    #[serde(default)]
    machine: Option<MachineText>,
    #[serde(default)]
    human: Option<HumanText>,
    /// 話者を決めた行だけにある。無い行の記録は、この項目が無かった頃と同じ形になる
    #[serde(default, skip_serializing_if = "Option::is_none")]
    human_speaker: Option<HumanSpeaker>,
    #[serde(flatten)]
    unknown: UnknownFields,
}

impl Segment {
    pub(super) fn new_queued(
        id: SegmentId,
        track_id: TrackId,
        range: SampleRange,
        cut: CutReason,
    ) -> Self {
        Self {
            id,
            track_id,
            range,
            cut,
            recog: RecogState::Queued,
            machine: None,
            human: None,
            human_speaker: None,
            unknown: UnknownFields::new(),
        }
    }

    pub fn id(&self) -> &SegmentId {
        &self.id
    }
    pub fn track_id(&self) -> &TrackId {
        &self.track_id
    }
    pub fn range(&self) -> SampleRange {
        self.range
    }
    pub fn cut(&self) -> CutReason {
        self.cut
    }
    pub fn recog(&self) -> &RecogState {
        &self.recog
    }
    pub fn machine(&self) -> Option<&MachineText> {
        self.machine.as_ref()
    }
    pub fn human(&self) -> Option<&HumanText> {
        self.human.as_ref()
    }
    pub fn speaker(&self) -> Option<&str> {
        self.human_speaker.as_ref().map(HumanSpeaker::name)
    }
    /// 文字が人のものか。話者を決めただけではロックしない（文字は認識の続きを受け取る）
    pub fn is_locked(&self) -> bool {
        self.human.is_some()
    }
    /// 文字か話者を、人が一度でも決めたか。復旧で消してよいかの判断に使う
    pub fn has_human_input(&self) -> bool {
        self.human.is_some() || self.human_speaker.is_some()
    }
    /// 認識がまだ終わっていない（待ち・処理中）
    pub fn is_pending(&self) -> bool {
        matches!(self.recog, RecogState::Queued | RecogState::Running)
    }

    /// 読み込んだ値が、いつも成り立つはずのことを守っているか
    pub(super) fn is_consistent(&self) -> bool {
        match self.recog {
            RecogState::Done => self.machine.is_some(),
            RecogState::Empty => self.machine.is_none(),
            _ => true,
        }
    }

    pub(super) fn start_recognition(&mut self) -> Result<(), DomainError> {
        if self.recog != RecogState::Queued {
            return Err(self.wrong_state("認識待ちの行だけ認識を始められます"));
        }
        self.recog = RecogState::Running;
        Ok(())
    }

    /// 認識の結果を認識の欄に書く。人の欄には触れない。
    ///
    /// 約束：聞き直しで新しい文字が得られなければ（失敗・話し声なし）、前の文字のまま `Done` に戻す
    pub(super) fn apply_recognition(
        &mut self,
        outcome: RecognitionOutcome,
    ) -> Result<(), DomainError> {
        if self.recog != RecogState::Running {
            return Err(self.wrong_state("認識中の行だけ結果を受け取れます"));
        }
        match outcome {
            RecognitionOutcome::NoSpeech | RecognitionOutcome::Failed { .. }
                if self.machine.is_some() =>
            {
                self.recog = RecogState::Done;
            }
            RecognitionOutcome::Text(machine) => {
                self.machine = Some(machine);
                self.recog = RecogState::Done;
            }
            RecognitionOutcome::NoSpeech => {
                self.machine = None;
                self.recog = RecogState::Empty;
            }
            RecognitionOutcome::Failed { code, attempts } => {
                self.recog = RecogState::Failed { code, attempts };
            }
        }
        Ok(())
    }

    pub(super) fn retry_recognition(&mut self) -> Result<(), DomainError> {
        if !matches!(self.recog, RecogState::Failed { .. }) {
            return Err(self.wrong_state("聞き取りに失敗した行だけやり直せます"));
        }
        self.recog = RecogState::Queued;
        Ok(())
    }

    /// 聞き取りからやり直す。人の文字がある行と、まだ聞き取っていない行は何もせず `false`。
    ///
    /// 約束：前の文字は、新しい結果が届くまで認識の欄に残る
    pub(super) fn relisten(&mut self) -> bool {
        let starts_over = !self.is_locked() && !self.is_pending();
        if starts_over {
            self.recog = RecogState::Queued;
        }
        starts_over
    }

    /// 起動直後に「認識中」を残さないため、待ちに戻す
    pub(super) fn requeue_if_running(&mut self) -> bool {
        let was_running = self.recog == RecogState::Running;
        if was_running {
            self.recog = RecogState::Queued;
        }
        was_running
    }

    /// 復旧専用：音声の長さを超えた末尾を縮める。始まりより短くはできない
    pub(super) fn shrink_end_for_recovery(&mut self, audio_end: u64) -> bool {
        if audio_end >= self.range.end() {
            return false;
        }
        match SampleRange::new(self.range.start(), audio_end) {
            Ok(shrunk) => {
                self.range = shrunk;
                true
            }
            Err(_) => false,
        }
    }

    /// 人の編集を人の欄に書く。
    ///
    /// 約束：
    ///   - 事前条件：10,000文字以下
    ///   - 改行は LF に揃える
    ///   - 未ロックで今の表示と同じなら何もしない（ロックもしない）
    ///   - 認識の欄には触れない
    pub(super) fn apply_human_edit(
        &mut self,
        text: &str,
        edited_at: String,
        displayed: Option<&str>,
    ) -> Result<EditEffect, DomainError> {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let char_count = text.chars().count();
        if char_count > MAX_EDIT_CHARS {
            return Err(DomainError::InvalidInput(format!(
                "1行は{MAX_EDIT_CHARS}文字までです（今は{char_count}文字）。行を短くしてください"
            )));
        }
        if !self.is_locked() && displayed.unwrap_or("") == text {
            return Ok(EditEffect::Unchanged);
        }
        let unknown = self.human.take().map(|h| h.unknown).unwrap_or_default();
        self.human = Some(HumanText {
            text,
            edited_at,
            unknown,
        });
        Ok(EditEffect::Changed)
    }

    /// 人の欄を消して、認識結果の表示に戻す
    pub(super) fn revert_to_machine(&mut self) -> EditEffect {
        match self.human.take() {
            Some(_) => EditEffect::Changed,
            None => EditEffect::Unchanged,
        }
    }

    /// 話者を決める。空の名前なら話者なしに戻す。
    ///
    /// 約束：文字の欄（認識・人）には触れず、ロックも変えない
    pub(super) fn set_speaker(
        &mut self,
        name: &str,
        edited_at: String,
    ) -> Result<EditEffect, DomainError> {
        let name = normalize_speaker(name)?;
        if self.speaker() == name.as_deref() {
            return Ok(EditEffect::Unchanged);
        }
        let unknown = self.human_speaker.take().map(|s| s.unknown);
        self.human_speaker = name.map(|name| HumanSpeaker {
            name,
            edited_at,
            unknown: unknown.unwrap_or_default(),
        });
        Ok(EditEffect::Changed)
    }

    fn wrong_state(&self, why: &str) -> DomainError {
        DomainError::InvalidState(format!("{why}（今の状態：{:?}）", self.recog))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn segment() -> Segment {
        Segment::new_queued(
            SegmentId::new("00000000000000000000000001").unwrap(),
            TrackId::new("00000000000000000000000002").unwrap(),
            SampleRange::new(0, 16_000).unwrap(),
            CutReason::Pause,
        )
    }

    fn machine(text: &str) -> MachineText {
        MachineText {
            text: text.into(),
            engine: EngineStamp {
                variant: "ternary".into(),
                model_sha256: "x".into(),
                app_version: "0".into(),
                unknown: UnknownFields::new(),
            },
            recognized_at: "2026-12-24T10:30:00+09:00".into(),
            plain_text: None,
            vocabulary: None,
            unknown: UnknownFields::new(),
        }
    }

    #[test]
    fn edit_limits_and_newlines() {
        let mut seg = segment();
        let max = "あ".repeat(MAX_EDIT_CHARS);
        assert_eq!(
            seg.apply_human_edit(&max, "t".into(), None).unwrap(),
            EditEffect::Changed
        );
        assert!(seg
            .apply_human_edit(&format!("{max}あ"), "t".into(), None)
            .is_err());
        assert_eq!(
            seg.human().unwrap().text(),
            max,
            "失敗した編集は何も変えない"
        );
        seg.apply_human_edit("一\r\n二\r三", "t".into(), None)
            .unwrap();
        assert_eq!(seg.human().unwrap().text(), "一\n二\n三");
    }

    #[test]
    fn same_text_does_not_lock() {
        let mut seg = segment();
        assert_eq!(
            seg.apply_human_edit("", "t".into(), None).unwrap(),
            EditEffect::Unchanged
        );
        assert_eq!(
            seg.apply_human_edit("同じ", "t".into(), Some("同じ"))
                .unwrap(),
            EditEffect::Unchanged
        );
        assert!(!seg.is_locked());
    }

    #[test]
    fn empty_edit_locks_the_line_as_deleted() {
        let mut seg = segment();
        seg.apply_human_edit("", "t".into(), Some("何か")).unwrap();
        assert!(seg.is_locked());
        assert_eq!(seg.human().unwrap().text(), "");
    }

    #[test]
    fn speaker_is_separate_from_the_text() {
        let mut seg = segment();
        let plain = serde_json::to_value(&seg).unwrap();
        assert!(
            plain.get("humanSpeaker").is_none(),
            "話者の無い行の形は前と同じ"
        );

        let set = |seg: &mut Segment, name: &str| seg.set_speaker(name, "t".into());
        assert_eq!(set(&mut seg, "  ").unwrap(), EditEffect::Unchanged);
        assert_eq!(set(&mut seg, " 田中先生 ").unwrap(), EditEffect::Changed);
        assert_eq!(set(&mut seg, "田中先生").unwrap(), EditEffect::Unchanged);
        assert_eq!(seg.speaker(), Some("田中先生"));
        assert!(!seg.is_locked() && seg.has_human_input());

        seg.start_recognition().unwrap();
        seg.apply_recognition(RecognitionOutcome::Text(machine("後から来た文字")))
            .unwrap();
        assert_eq!(seg.speaker(), Some("田中先生"), "認識は話者を変えない");

        assert!(set(&mut seg, &"名".repeat(MAX_SPEAKER_CHARS)).is_ok());
        let before = seg.clone();
        assert!(set(&mut seg, &"名".repeat(MAX_SPEAKER_CHARS + 1)).is_err());
        assert!(set(&mut seg, "一\n二").is_err());
        assert_eq!(seg, before, "断られたら何も変えない");
        assert_eq!(set(&mut seg, "").unwrap(), EditEffect::Changed);
        assert!(!seg.has_human_input());
    }

    #[test]
    fn recognition_only_moves_forward_from_the_right_state() {
        let mut seg = segment();
        assert!(seg.apply_recognition(RecognitionOutcome::NoSpeech).is_err());
        assert!(seg.retry_recognition().is_err());
        seg.start_recognition().unwrap();
        assert!(seg.start_recognition().is_err());
        seg.apply_recognition(RecognitionOutcome::Failed {
            code: "CRASHED".into(),
            attempts: 2,
        })
        .unwrap();
        seg.retry_recognition().unwrap();
        assert_eq!(*seg.recog(), RecogState::Queued);
    }

    /// 聞き直しで文字が得られなくても、前の文字が残る。人の文字がある行は、聞き直しを始めない
    #[test]
    fn listening_again_never_loses_the_text() {
        let failed = RecognitionOutcome::Failed {
            code: "CRASHED".into(),
            attempts: 2,
        };
        for outcome in [failed, RecognitionOutcome::NoSpeech] {
            let mut line = segment();
            assert!(!line.relisten(), "まだ聞き取っていない行は、そのまま");
            line.start_recognition().unwrap();
            line.apply_recognition(RecognitionOutcome::Text(machine("前の文字")))
                .unwrap();
            assert!(line.relisten());
            assert_eq!(line.machine().unwrap().text, "前の文字");
            line.start_recognition().unwrap();
            line.apply_recognition(outcome).unwrap();
            assert_eq!(*line.recog(), RecogState::Done);
            assert_eq!(line.machine().unwrap().text, "前の文字");
            assert!(line.is_consistent());
            line.apply_human_edit("人の文字", "t".into(), Some("前の文字"))
                .unwrap();
            let before = line.clone();
            assert!(!line.relisten());
            assert_eq!(line, before);
        }
    }
}
