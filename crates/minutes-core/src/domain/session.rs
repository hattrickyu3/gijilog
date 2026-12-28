//! 議事録1件。変更はすべてここの関数を通り、成功した変更1回につき `rev` が1つ増える。

use serde::{Deserialize, Serialize};

use super::highlights::Highlights;
use super::quotes::SectionQuotes;
use super::section_hint::{section_hints, SectionMethod, TopicTurns};
use super::segment::{
    normalize_speaker, CutReason, EditEffect, RecogState, RecognitionOutcome, Segment,
};
use super::speakers::{
    AutoSpeakers, SpeakerBook, SpeakerName, SpeakerStage, SpeakerTurn, SPEAKER_METHOD_VERSION,
};
use super::summary::{SentRecord, Summary};
use super::time::{ms_to_samples, samples_to_ms, LocalMinute, SampleRange};
use super::view::ExportStatus;
use super::{
    CourseId, DomainError, EntryId, MemoId, RuleId, SectionId, SegmentId, SessionId, TrackId,
    UnknownFields,
};
use crate::correction::book::snapshot_for;
use crate::correction::rules::{preview, Replacement};
use crate::correction::Corrector;

pub const SCHEMA_VERSION: u32 = 1;
pub const UNTITLED: &str = "無題の録音";
pub const MAX_TITLE_CHARS: usize = 100;
pub const MAX_SECTION_TITLE_CHARS: usize = 100;
pub const MAX_MEMO_CHARS: usize = 2_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub enum SessionState {
    Recording,
    Paused,
    Interrupted,
    Finalizing,
    Ready,
}

impl SessionState {
    /// 停止するまでの間か（一時停止とマイク切れを含む）
    pub fn is_open_for_recording(self) -> bool {
        matches!(self, Self::Recording | Self::Paused | Self::Interrupted)
    }
}

/// 音がどこから来たか。ファイルに書く形は `TrackRecord` が決める
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrackSource {
    Microphone {
        device_name: String,
    },
    /// 取り込んだ音声ファイル。場所は残さず、名前だけを持つ
    File {
        file_name: String,
    },
}

/// 音の位置と実際の時刻の対応。録音の開始と再開のたびに1つ
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClockMark {
    pub sample: u64,
    pub wall_clock: String,
    #[serde(flatten)]
    pub unknown: UnknownFields,
}

/// 取りこぼして無音で埋めた所
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Gap {
    pub start: u64,
    pub len: u64,
    pub reason: String,
    #[serde(flatten)]
    pub unknown: UnknownFields,
}

/// 音声が今どこにあるか
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum AudioLocation {
    /// アプリ内の作業用 PCM
    Working,
    /// 保存先の WAV
    Exported { file_name: String, sha256: String },
    /// 見つからない
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "TrackRecord", into = "TrackRecord")]
pub struct AudioTrack {
    id: TrackId,
    source: TrackSource,
    total_samples: u64,
    segmented_until: u64,
    clock_marks: Vec<ClockMark>,
    gaps: Vec<Gap>,
    location: AudioLocation,
    unknown: UnknownFields,
}

/// 取り込んだ音声の「マイクの名前」の欄に書く言葉。v0.9.0 のためだけに書き、この版は読まない
const IMPORTED_DEVICE_NAME: &str = "音声ファイル";

/// `AudioTrack` を `session.json` に書く形。
///
/// 約束：
///   - 取り込んだ音声も、v0.9.0 が読める形で書く。v0.9.0 が知っている `source` はマイクだけで、
///     知らない種類があると、記録ごと「壊れている」とみなして作り直してしまう。
///     そこで `source` はマイクの形にし、取り込んだ印（元のファイルの名前）は別の項目に書く。
///     知らない項目なら、v0.9.0 は捨てずに書き戻す
///   - マイクで録った音声の形は、v0.9.0 と1文字も変わらない
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TrackRecord {
    id: TrackId,
    source: SourceRecord,
    /// 取り込んだ元のファイルの名前。録音した物には書かない
    #[serde(default, skip_serializing_if = "Option::is_none")]
    imported_file_name: Option<String>,
    total_samples: u64,
    segmented_until: u64,
    clock_marks: Vec<ClockMark>,
    gaps: Vec<Gap>,
    location: AudioLocation,
    #[serde(flatten)]
    unknown: UnknownFields,
}

#[derive(Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum SourceRecord {
    Microphone {
        device_name: String,
    },
    /// 公開前の開発ビルドだけが書いた形。読むだけで、もう書かない
    #[serde(skip_serializing)]
    File {
        file_name: String,
    },
}

impl From<TrackRecord> for AudioTrack {
    fn from(record: TrackRecord) -> Self {
        let source = match (record.imported_file_name, record.source) {
            (Some(file_name), _) | (None, SourceRecord::File { file_name }) => {
                TrackSource::File { file_name }
            }
            (None, SourceRecord::Microphone { device_name }) => {
                TrackSource::Microphone { device_name }
            }
        };
        Self {
            id: record.id,
            source,
            total_samples: record.total_samples,
            segmented_until: record.segmented_until,
            clock_marks: record.clock_marks,
            gaps: record.gaps,
            location: record.location,
            unknown: record.unknown,
        }
    }
}

impl From<AudioTrack> for TrackRecord {
    fn from(track: AudioTrack) -> Self {
        let (device_name, imported_file_name) = match track.source {
            TrackSource::Microphone { device_name } => (device_name, None),
            TrackSource::File { file_name } => (IMPORTED_DEVICE_NAME.to_owned(), Some(file_name)),
        };
        Self {
            id: track.id,
            source: SourceRecord::Microphone { device_name },
            imported_file_name,
            total_samples: track.total_samples,
            segmented_until: track.segmented_until,
            clock_marks: track.clock_marks,
            gaps: track.gaps,
            location: track.location,
            unknown: track.unknown,
        }
    }
}

impl AudioTrack {
    pub fn id(&self) -> &TrackId {
        &self.id
    }
    pub fn source(&self) -> &TrackSource {
        &self.source
    }
    pub fn total_samples(&self) -> u64 {
        self.total_samples
    }
    /// ここまで区切り終えた。復旧の起点
    pub fn segmented_until(&self) -> u64 {
        self.segmented_until
    }
    pub fn clock_marks(&self) -> &[ClockMark] {
        &self.clock_marks
    }
    pub fn gaps(&self) -> &[Gap] {
        &self.gaps
    }
    pub fn location(&self) -> &AudioLocation {
        &self.location
    }
}

/// 書き出しの記録。ハッシュの使い方は設計書 9.4節
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportState {
    pub status: ExportStatus,
    /// 決めたら、書く前に保存する
    #[serde(default)]
    pub folder: Option<std::path::PathBuf>,
    /// 最後に書いた、または今から書く議事録.md の値
    #[serde(default)]
    pub expected_md_sha256: Option<String>,
    /// その1つ前の値
    #[serde(default)]
    pub previous_md_sha256: Option<String>,
    #[serde(flatten)]
    pub unknown: UnknownFields,
}

impl ExportState {
    fn not_yet() -> Self {
        Self {
            status: ExportStatus::NotYet,
            folder: None,
            expected_md_sha256: None,
            previous_md_sha256: None,
            unknown: UnknownFields::new(),
        }
    }
}

// ---- 1B のデータ：一括修正、辞書の写し、区切り ----

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CorrectionRule {
    pub id: RuleId,
    pub from: String,
    pub to: String,
    pub excluded: Vec<SegmentId>,
    /// 当てる範囲。全体に当てるものには書かない
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<SampleRange>,
    pub created_at: String,
    #[serde(flatten)]
    pub unknown: UnknownFields,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Scope {
    Global,
    Course { id: CourseId },
}

fn yes() -> bool {
    true
}
#[allow(clippy::trivially_copy_pass_by_ref)] // serde がこの形を求める
fn is_yes(value: &bool) -> bool {
    *value
}
#[allow(clippy::trivially_copy_pass_by_ref)] // serde がこの形を求める
fn is_no(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DictionaryEntry {
    pub id: EntryId,
    pub surface: String,
    pub readings: Vec<String>,
    pub variants: Vec<String>,
    pub scope: Scope,
    pub enabled: bool,
    /// 置き換えだけでなく、聞き取りの単語帳にも入れるか。入れる時は書かない（Phase 1 と同じ形）
    #[serde(default = "yes", skip_serializing_if = "is_yes")]
    pub for_listening: bool,
    pub created_at: String,
    #[serde(flatten)]
    pub unknown: UnknownFields,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DictionarySnapshot {
    pub taken_at: String,
    pub entries: Vec<DictionaryEntry>,
    #[serde(flatten)]
    pub unknown: UnknownFields,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Origin {
    Human,
    Auto,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MarkStatus {
    Confirmed,
    Candidate,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SectionMark {
    pub id: SectionId,
    pub track_id: TrackId,
    pub at_sample: u64,
    pub title: String,
    pub origin: Origin,
    pub status: MarkStatus,
    #[serde(flatten)]
    pub unknown: UnknownFields,
}

/// 人が書いたメモ1つ。本文とは別の物で、聞き取りの結果には混ぜない
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Memo {
    pub id: MemoId,
    pub at_sample: u64,
    pub text: String,
    pub created_at: String,
    #[serde(flatten)]
    pub unknown: UnknownFields,
}

// ---- 議事録 ----

/// 新しい議事録に要るもの
pub struct NewSession {
    pub id: SessionId,
    pub track_id: TrackId,
    pub title: String,
    pub course_id: Option<CourseId>,
    pub created_at: String,
    pub source: TrackSource,
}

/// 認識に回す1件。音声そのものは持たない
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecognitionJob {
    pub segment_id: SegmentId,
    pub range: SampleRange,
}

/// 議事録1件（`session.json` の中身）。
///
/// 約束（いつでも成り立つこと）：
///   - 題名は1〜100文字で、改行などの制御文字を含まない
///   - 音声は1本（Phase 1）。同じ音声のセグメントは重ならず、時刻の順に並ぶ
///   - 成功した変更1回につき `rev` が1つ増える。失敗した操作と、何も変えない操作では増えない
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionDoc {
    schema_version: u32,
    id: SessionId,
    rev: u64,
    title: String,
    /// 題名の文字は自動の物と同じでも、取り込んだファイルの名前から付けた物か。
    /// 文字だけで見分けられる時は書かない
    #[serde(default, skip_serializing_if = "is_no")]
    title_is_from_file: bool,
    #[serde(default)]
    course_id: Option<CourseId>,
    created_at: String,
    state: SessionState,
    tracks: Vec<AudioTrack>,
    segments: Vec<Segment>,
    dictionary: DictionarySnapshot,
    rules: Vec<CorrectionRule>,
    sections: Vec<SectionMark>,
    /// 人が「ここは区切りではない」と決めた位置。候補として二度と出さない。無ければ書かない
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    declined_sections: Vec<u64>,
    /// 話者の自動の欄。機械だけが書く。話者分別を始めていなければ書かない
    #[serde(default, skip_serializing_if = "Option::is_none")]
    speakers_auto: Option<AutoSpeakers>,
    /// 話者の人の欄。人だけが書く。無ければ書かない
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    speakers_human: Vec<SpeakerName>,
    /// つないだ AI が付けた話者の名前。人の欄の名前がある話者には出さない。無ければ書かない
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) speakers_ai: Vec<SpeakerName>,
    /// 話題の変わり目。機械だけが書く。見つけていなければ書かない
    #[serde(default, skip_serializing_if = "Option::is_none")]
    topic_turns: Option<TopicTurns>,
    /// 重要文。無ければ書かない
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) highlights: Option<Highlights>,
    /// 区切りの代表文。機械だけが書く。無ければ書かない
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) section_quotes: Option<SectionQuotes>,
    /// 要約。無ければ書かない
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) summaries: Vec<Summary>,
    /// 前の版で、外の AI へ文字を送った記録。読むためだけに残す。無ければ書かない
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) sent_texts: Vec<SentRecord>,
    /// 自分のメモ。人だけが書く。時刻の順に並ぶ。無ければ書かない
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    memos: Vec<Memo>,
    export: ExportState,
    #[serde(flatten)]
    unknown: UnknownFields,
}

fn normalize_title(raw: &str) -> Result<String, DomainError> {
    let title = raw.trim();
    if title.is_empty() {
        return Ok(UNTITLED.to_owned());
    }
    let char_count = title.chars().count();
    if char_count > MAX_TITLE_CHARS {
        return Err(DomainError::InvalidInput(format!(
            "題名は{MAX_TITLE_CHARS}文字までです（今は{char_count}文字）"
        )));
    }
    if title.chars().any(char::is_control) {
        return Err(DomainError::InvalidInput(
            "題名に改行などの見えない文字は使えません".into(),
        ));
    }
    Ok(title.to_owned())
}

/// 取り込んだ音声ファイルの名前（拡張子なし）から、題名を作る。
///
/// 約束：返すのは、必ず題名に使える文字（100文字まで、見えない文字なし）。使える文字が無ければ空
pub fn title_from_file_name(stem: &str) -> String {
    let shown: String = stem.chars().filter(|c| !c.is_control()).collect();
    let cut: String = shown.trim().chars().take(MAX_TITLE_CHARS).collect();
    cut.trim_end().to_owned()
}

/// 区切りの題名を整える。空でもよい（設計書 5.7）
fn normalize_section_title(raw: &str) -> Result<String, DomainError> {
    let title = raw.trim();
    let count = title.chars().count();
    if count > MAX_SECTION_TITLE_CHARS || title.chars().any(char::is_control) {
        return Err(DomainError::InvalidInput(format!(
            "区切りの題名は{MAX_SECTION_TITLE_CHARS}文字まで、改行なしにしてください（今は{count}文字）"
        )));
    }
    Ok(title.to_owned())
}

/// メモの文字を整える。改行は使える
fn normalize_memo(raw: &str) -> Result<String, DomainError> {
    let text = raw.replace("\r\n", "\n").trim().to_owned();
    let count = text.chars().count();
    let is_unusable = |c: char| c.is_control() && c != '\n';
    if text.is_empty() || count > MAX_MEMO_CHARS || text.chars().any(is_unusable) {
        return Err(DomainError::InvalidInput(format!(
            "メモは1〜{MAX_MEMO_CHARS}文字にしてください（今は{count}文字）"
        )));
    }
    Ok(text)
}

impl SessionDoc {
    /// 録音中の、空の議事録を作る。
    ///
    /// 約束：取り込んだファイルの名前から付けた題名は、「無題の録音」や日時と同じ文字でも、
    /// 人が付けた題名と同じに扱う。名前に使える文字が無かった時だけ、自動の題名になる
    pub fn new(new: NewSession) -> Result<Self, DomainError> {
        LocalMinute::from_rfc3339(&new.created_at)?;
        let is_named_by_file =
            matches!(new.source, TrackSource::File { .. }) && !new.title.trim().is_empty();
        let mut doc = Self {
            schema_version: SCHEMA_VERSION,
            id: new.id,
            rev: 0,
            title: normalize_title(&new.title)?,
            title_is_from_file: false,
            course_id: new.course_id,
            state: SessionState::Recording,
            tracks: vec![AudioTrack {
                id: new.track_id,
                source: new.source,
                total_samples: 0,
                segmented_until: 0,
                clock_marks: vec![ClockMark {
                    sample: 0,
                    wall_clock: new.created_at.clone(),
                    unknown: UnknownFields::new(),
                }],
                gaps: Vec::new(),
                location: AudioLocation::Working,
                unknown: UnknownFields::new(),
            }],
            segments: Vec::new(),
            dictionary: DictionarySnapshot {
                taken_at: new.created_at.clone(),
                entries: Vec::new(),
                unknown: UnknownFields::new(),
            },
            rules: Vec::new(),
            sections: Vec::new(),
            declined_sections: Vec::new(),
            speakers_auto: None,
            speakers_human: Vec::new(),
            speakers_ai: Vec::new(),
            topic_turns: None,
            highlights: None,
            section_quotes: None,
            summaries: Vec::new(),
            sent_texts: Vec::new(),
            memos: Vec::new(),
            export: ExportState::not_yet(),
            created_at: new.created_at,
            unknown: UnknownFields::new(),
        };
        doc.title_is_from_file = is_named_by_file && doc.has_automatic_title();
        Ok(doc)
    }

    // ---- 読む ----

    pub fn schema_version(&self) -> u32 {
        self.schema_version
    }
    pub fn id(&self) -> &SessionId {
        &self.id
    }
    pub fn rev(&self) -> u64 {
        self.rev
    }
    pub fn title(&self) -> &str {
        &self.title
    }
    pub fn course_id(&self) -> Option<&CourseId> {
        self.course_id.as_ref()
    }
    pub fn memos(&self) -> &[Memo] {
        &self.memos
    }
    /// 名前を付けずに録った時の名前（日時から作る）
    fn dated_title(&self) -> String {
        LocalMinute::from_rfc3339(&self.created_at)
            .map_or_else(|_| UNTITLED.to_owned(), LocalMinute::as_title)
    }
    /// 題名が、人やファイルの名前から付いた物ではなく、自動の物（「無題の録音」か日時の名前）のままか
    pub fn has_automatic_title(&self) -> bool {
        !self.title_is_from_file && (self.title == UNTITLED || self.title == self.dated_title())
    }
    /// 書き出すフォルダの名前に使う題名。フォルダ名は日時で始まるので、日時の名前なら繰り返さない
    pub fn title_for_folder(&self) -> &str {
        if self.has_automatic_title() {
            UNTITLED
        } else {
            &self.title
        }
    }
    pub fn created_at(&self) -> &str {
        &self.created_at
    }
    pub fn state(&self) -> SessionState {
        self.state
    }
    /// Phase 1 の音声は必ず1本（`check_invariants` で確かめる）
    pub fn track(&self) -> &AudioTrack {
        &self.tracks[0]
    }
    pub fn segments(&self) -> &[Segment] {
        &self.segments
    }
    pub fn segment(&self, id: &SegmentId) -> Option<&Segment> {
        self.segments.iter().find(|s| s.id() == id)
    }
    pub fn rules(&self) -> &[CorrectionRule] {
        &self.rules
    }
    /// 区切り。音の位置の順
    pub fn sections(&self) -> &[SectionMark] {
        &self.sections
    }
    pub fn export(&self) -> &ExportState {
        &self.export
    }
    /// 人が「ここは区切りではない」と決めた位置
    pub fn declined_sections(&self) -> &[u64] {
        &self.declined_sections
    }
    pub fn dictionary(&self) -> &DictionarySnapshot {
        &self.dictionary
    }
    /// この議事録の辞書と一括修正を当てる道具。何行も続けて見る時は、これを使い回す
    pub fn corrector(&self) -> Corrector<'_> {
        Corrector::new(&self.dictionary, &self.rules)
    }
    /// 画面と議事録.md に出す文字（設計書 5.4）。人の欄があれば、辞書も一括修正も当てない
    pub fn effective_text(&self, segment: &Segment) -> Option<String> {
        self.corrector().shown_text(segment)
    }
    pub fn speakers_auto(&self) -> Option<&AutoSpeakers> {
        self.speakers_auto.as_ref()
    }
    pub fn speakers_human(&self) -> &[SpeakerName] {
        &self.speakers_human
    }
    /// つないだ AI が付けた話者の名前
    pub fn speakers_ai(&self) -> &[SpeakerName] {
        &self.speakers_ai
    }
    /// 話者の整理を始めたが、まだ終わっていないか
    pub fn has_unsettled_speakers(&self) -> bool {
        let auto = self.speakers_auto.as_ref();
        auto.is_some_and(|auto| auto.stage == SpeakerStage::Provisional)
    }
    /// 行に出す話者を引く表。何行も続けて見る時は、これを使い回す
    pub fn speaker_book(&self) -> SpeakerBook {
        SpeakerBook::new(
            &self.segments,
            self.speakers_auto.as_ref(),
            &self.speakers_human,
            &self.speakers_ai,
        )
    }
    pub fn has_pending_recognition(&self) -> bool {
        self.segments.iter().any(Segment::is_pending)
    }
    /// 認識待ち（処理中を含む）の件数と、音の長さの合計（ミリ秒）
    pub fn recognition_backlog(&self) -> (usize, u64) {
        self.segments
            .iter()
            .filter(|s| s.is_pending())
            .fold((0, 0), |(count, ms), s| {
                (count + 1, ms + s.range().duration_ms())
            })
    }

    /// 読み込んだ値が、いつも成り立つはずのことを守っているか確かめる
    pub fn check_invariants(&self) -> Result<(), DomainError> {
        let broken = |why: &str| {
            Err(DomainError::InvalidInput(format!(
                "議事録の記録が壊れています：{why}"
            )))
        };
        if self.tracks.len() != 1 {
            return broken("音声の本数が1本ではない");
        }
        if normalize_title(&self.title).as_deref() != Ok(self.title.as_str()) {
            return broken("題名が決まりに合わない");
        }
        LocalMinute::from_rfc3339(&self.created_at)?;
        if self
            .segments
            .iter()
            .any(|s| s.track_id() != self.track().id())
        {
            return broken("知らない音声の行がある");
        }
        if self
            .segments
            .windows(2)
            .any(|pair| pair[0].range().end() > pair[1].range().start())
        {
            return broken("行の範囲が重なっている、または順番が違う");
        }
        if !self.segments.iter().all(Segment::is_consistent) {
            return broken("認識の状態と文字が食い違っている");
        }
        Ok(())
    }

    // ---- 変える（成功したら rev が1つ増える） ----

    /// 区切った範囲を、認識待ちの行として末尾に足す。
    ///
    /// 約束：前の行と重ならず、後ろにあること。`segmented_until` はこの行の終わりまで進む
    pub fn append_segment(
        &mut self,
        id: SegmentId,
        range: SampleRange,
        cut: CutReason,
    ) -> Result<(), DomainError> {
        let previous_end = self.segments.last().map_or(0, |s| s.range().end());
        if range.start() < previous_end {
            return Err(DomainError::InvalidInput(format!(
                "行の範囲が前の行と重なっています（前の終わり {previous_end}、始まり {}）",
                range.start()
            )));
        }
        if self.segment(&id).is_some() {
            return Err(DomainError::InvalidInput(format!(
                "同じ ID の行があります：{id}"
            )));
        }
        let track = &mut self.tracks[0];
        track.segmented_until = range.end();
        track.total_samples = track.total_samples.max(range.end());
        self.segments.push(Segment::new_queued(
            id,
            self.tracks[0].id.clone(),
            range,
            cut,
        ));
        self.bump();
        Ok(())
    }

    /// 認識待ちのうち、時刻が最も古い行を「認識中」にして返す。無ければ `None`
    pub fn start_next_recognition(&mut self) -> Option<RecognitionJob> {
        let segment = self
            .segments
            .iter_mut()
            .find(|s| *s.recog() == RecogState::Queued)?;
        segment.start_recognition().ok()?;
        let job = RecognitionJob {
            segment_id: segment.id().clone(),
            range: segment.range(),
        };
        self.bump();
        Some(job)
    }

    /// 認識の結果を受け取る。人の欄は引数にも戻り値にも無い（P2）
    pub fn apply_recognition(
        &mut self,
        id: &SegmentId,
        outcome: RecognitionOutcome,
    ) -> Result<(), DomainError> {
        self.segment_mut(id)?.apply_recognition(outcome)?;
        self.bump();
        Ok(())
    }

    /// 聞き取りに失敗した行を、もう一度認識待ちにする
    pub fn retry_recognition(&mut self, id: &SegmentId) -> Result<(), DomainError> {
        self.segment_mut(id)?.retry_recognition()?;
        self.bump();
        Ok(())
    }

    /// 今の辞書で、聞き取りからやり直す。返すのは、待ちに戻した行の数（設計書 Phase 2 の 6.5）。
    ///
    /// 約束：
    ///   - 完了した議事録（`ready`）で、聞き取りが残っていない時だけ
    ///   - 人の文字がある行は、文字も状態も変えない。どの行の人の欄にも触れない
    ///   - 新しい結果が届くまで、前の文字が残る
    ///   - やり直す行が無ければ断る。その時は辞書の写しも替えない
    pub fn relisten(
        &mut self,
        entries: &[DictionaryEntry],
        taken_at: String,
    ) -> Result<usize, DomainError> {
        self.require_state(&[SessionState::Ready], "聞き取りのやり直し")?;
        if self.has_pending_recognition() {
            return Err(DomainError::InvalidState(
                "まだ聞き取りの途中です。終わってからやり直してください".into(),
            ));
        }
        let restarted = self.segments.iter_mut().map(Segment::relisten);
        let count = restarted.filter(|restarted| *restarted).count();
        if count == 0 {
            return Err(DomainError::InvalidState(
                "やり直せる行がありません。人が直した行は、聞き直しません".into(),
            ));
        }
        self.replace_dictionary(entries, taken_at);
        self.bump();
        Ok(count)
    }

    /// 人の編集を書く（設計書 5.5・7.3 の `segment_edit`）
    pub fn apply_human_edit(
        &mut self,
        id: &SegmentId,
        text: &str,
        edited_at: String,
    ) -> Result<EditEffect, DomainError> {
        let displayed = self
            .segment(id)
            .and_then(|segment| self.effective_text(segment));
        let effect =
            self.segment_mut(id)?
                .apply_human_edit(text, edited_at, displayed.as_deref())?;
        if effect == EditEffect::Changed {
            self.bump();
        }
        Ok(effect)
    }

    /// 人の編集を消して、認識結果に戻す
    pub fn revert_to_machine(&mut self, id: &SegmentId) -> Result<EditEffect, DomainError> {
        let effect = self.segment_mut(id)?.revert_to_machine();
        if effect == EditEffect::Changed {
            self.bump();
        }
        Ok(effect)
    }

    /// 行の話者を人が決める。空の名前なら話者なしに戻す
    pub fn set_speaker(
        &mut self,
        id: &SegmentId,
        name: &str,
        edited_at: String,
    ) -> Result<EditEffect, DomainError> {
        let effect = self.segment_mut(id)?.set_speaker(name, edited_at)?;
        if effect == EditEffect::Changed {
            self.bump();
        }
        Ok(effect)
    }

    /// 話者分別を始める。もう始めていて途中なら、何もしない。
    ///
    /// 約束：整理が済んだ議事録は断る。前の途中の番号は、新しい結果が届くまで残す
    pub fn begin_speakers(&mut self, model_sha256: &str) -> Result<EditEffect, DomainError> {
        match &self.speakers_auto {
            Some(auto) if auto.stage == SpeakerStage::Provisional => {
                return Ok(EditEffect::Unchanged)
            }
            Some(_) => {
                return Err(DomainError::InvalidState(
                    "話者は、もう分けてあります".into(),
                ))
            }
            None => {}
        }
        self.speakers_auto = Some(AutoSpeakers {
            stage: SpeakerStage::Provisional,
            model_sha256: model_sha256.to_owned(),
            method_version: SPEAKER_METHOD_VERSION,
            turns: Vec::new(),
            unknown: UnknownFields::new(),
        });
        self.bump();
        Ok(EditEffect::Changed)
    }

    /// 話者分別の結果を受け取る。人の欄は引数にも戻り値にも無い（P2）。
    ///
    /// 約束：始めていない時と、整理が済んだ後は断る。文字・行ごとの話者・人の付けた名前には触れない
    pub fn apply_speakers(
        &mut self,
        turns: Vec<SpeakerTurn>,
        stage: SpeakerStage,
        model_sha256: &str,
    ) -> Result<EditEffect, DomainError> {
        let Some(auto) = self
            .speakers_auto
            .as_mut()
            .filter(|auto| auto.stage == SpeakerStage::Provisional)
        else {
            return Err(DomainError::InvalidState(
                "話者を分けている途中ではありません".into(),
            ));
        };
        if auto.turns == turns && auto.stage == stage {
            return Ok(EditEffect::Unchanged);
        }
        auto.turns = turns;
        auto.stage = stage;
        model_sha256.clone_into(&mut auto.model_sha256);
        auto.method_version = SPEAKER_METHOD_VERSION;
        self.bump();
        Ok(EditEffect::Changed)
    }

    /// その行と同じ番号の行ぜんぶに、名前を付ける。空の名前なら外して、番号に戻す。
    ///
    /// 約束：
    ///   - 番号の付いていない行は断る
    ///   - 自動の欄・文字・行ごとに人が決めた話者には触れない
    ///   - ほかの番号に付けた名前は変わらない
    ///   - AI が付けた名前は消える。同じ名前を付けても、そこからは人の付けた名前になる
    pub fn name_speaker(
        &mut self,
        id: &SegmentId,
        name: &str,
        edited_at: String,
    ) -> Result<EditEffect, DomainError> {
        let name = normalize_speaker(name)?;
        let segment = self
            .segment(id)
            .ok_or_else(|| DomainError::NotFound(format!("行 {id}")))?;
        let book = self.speaker_book();
        let number = book.number_of(segment).ok_or_else(|| {
            DomainError::InvalidState(
                "この行には話者の番号が付いていません。行だけの名前を付けてください".into(),
            )
        })?;
        let evidence: Vec<SegmentId> = self
            .segments
            .iter()
            .filter(|s| book.number_of(s) == Some(number))
            .map(|s| s.id().clone())
            .collect();
        let is_from_ai = book.has_ai_name(number);
        if book.person_name_of(number) == name.as_deref() && !is_from_ai {
            return Ok(EditEffect::Unchanged);
        }
        // 2人が1つにまとまった時は、出ていない方の名前も、この番号のもの。残すと後で急に現れる
        let mut index = 0;
        self.speakers_human.retain(|_| {
            index += 1;
            !book.is_about(index - 1, number)
        });
        let mut index = 0;
        self.speakers_ai.retain(|_| {
            index += 1;
            !book.is_ai_about(index - 1, number)
        });
        self.speakers_human.extend(name.map(|name| SpeakerName {
            name,
            evidence,
            edited_at,
            unknown: UnknownFields::new(),
        }));
        self.bump();
        Ok(EditEffect::Changed)
    }

    /// 題名と授業を変える。題名の決まりは新しく作る時と同じ。
    ///
    /// 約束：止めた後に空へ変えたら、日時を名前にする。録音の間は、まだ決めない
    pub fn rename(
        &mut self,
        title: &str,
        course_id: Option<CourseId>,
    ) -> Result<EditEffect, DomainError> {
        let is_cleared = title.trim().is_empty();
        let mut title = normalize_title(title)?;
        // 授業だけを変える時は、今の題名がそのまま届く。ファイルの名前なら守り続ける
        let is_from_file = self.title_is_from_file && !is_cleared && title == self.title;
        if title == UNTITLED && !is_from_file && !self.state.is_open_for_recording() {
            title = self.dated_title();
        }
        if title == self.title
            && is_from_file == self.title_is_from_file
            && course_id == self.course_id
        {
            return Ok(EditEffect::Unchanged);
        }
        self.title = title;
        self.title_is_from_file = is_from_file;
        self.course_id = course_id;
        self.bump();
        Ok(EditEffect::Changed)
    }

    /// AI が考えた題名を、議事録の題名にする。`rev` は進めない（要約と合わせて1つの変更にする）。
    ///
    /// 約束：変えるのは、今の題名が自動の物の時だけ。人が付けた題名には触れない。
    /// 題名の決まりに合わなければ `Err` で、何も変えない
    pub(super) fn adopt_title_idea(&mut self, idea: &str) -> Result<(), DomainError> {
        let title = normalize_title(idea)?;
        if self.has_automatic_title() && title != UNTITLED {
            self.title = title;
        }
        Ok(())
    }

    // ---- 辞書と一括修正。どちらも表示の計算の元を替えるだけで、行の欄には触れない（P2） ----

    /// 当てている辞書の写しを取り直す。
    ///
    /// 約束：入るのは、オンの語のうち、全体のものとこの議事録の授業のものだけ。
    /// 中身が今と同じなら何もしない
    pub fn use_dictionary(&mut self, entries: &[DictionaryEntry], taken_at: String) -> EditEffect {
        let effect = self.replace_dictionary(entries, taken_at);
        if effect == EditEffect::Changed {
            self.bump();
        }
        effect
    }

    fn replace_dictionary(&mut self, entries: &[DictionaryEntry], taken_at: String) -> EditEffect {
        let snapshot = snapshot_for(entries, self.course_id.as_ref(), taken_at);
        if snapshot.entries == self.dictionary.entries {
            return EditEffect::Unchanged;
        }
        self.dictionary = DictionarySnapshot {
            unknown: std::mem::take(&mut self.dictionary.unknown),
            ..snapshot
        };
        EditEffect::Changed
    }

    /// 一括修正を足す。`excluded` の行には当てない。
    ///
    /// 約束：
    ///   - 変わるのは、すぐ前の `preview` の `hits` から `excluded` を除いた行だけ
    ///   - もう行が増えない議事録（`ready`）で、変わる行が1つも無ければ断る
    pub fn add_rule(
        &mut self,
        id: RuleId,
        replacement: &Replacement,
        excluded: Vec<SegmentId>,
        created_at: String,
    ) -> Result<(), DomainError> {
        if let Some(unknown) = excluded.iter().find(|id| self.segment(id).is_none()) {
            return Err(DomainError::NotFound(format!("行 {unknown}")));
        }
        if self.state == SessionState::Ready {
            let is_left_out = |hit: &str| excluded.iter().any(|excluded| excluded.as_str() == hit);
            let found = preview(self, replacement);
            if found.hits.iter().all(|hit| is_left_out(&hit.segment_id)) {
                return Err(DomainError::InvalidInput(format!(
                    "「{}」に当てはまる行がありません",
                    replacement.from()
                )));
            }
        }
        self.rules.push(CorrectionRule {
            id,
            from: replacement.from().to_owned(),
            to: replacement.to().to_owned(),
            excluded,
            span: replacement.span(),
            created_at,
            unknown: UnknownFields::new(),
        });
        self.bump();
        Ok(())
    }

    /// 一括修正を取り消す。認識の原文から計算し直すので、当てる前の表示に戻る
    pub fn remove_rule(&mut self, id: &RuleId) -> Result<(), DomainError> {
        let index = self
            .rules
            .iter()
            .position(|rule| rule.id == *id)
            .ok_or_else(|| DomainError::NotFound(format!("一括修正 {id}")))?;
        self.rules.remove(index);
        self.bump();
        Ok(())
    }

    // ---- 区切り ----

    /// 人の区切りを足す。
    ///
    /// 約束：
    ///   - 位置は音声の長さの中。同じ位置に2つは置けない
    ///   - 画面はミリ秒までしか知らないので、その時刻に始まる行があれば、行の始まりにぴったり合わせる
    pub fn add_section(
        &mut self,
        id: SectionId,
        at_ms: u64,
        title: &str,
    ) -> Result<(), DomainError> {
        let at_sample = self.section_place(at_ms)?;
        self.insert_section(id, at_sample, title, Origin::Human)
    }

    /// 録音中の「今の位置」に、人の区切りを足す。`at_sample` は録れている音の長さ。
    ///
    /// 約束：停止した後は断る。話の途中なら、画面と議事録.md では次の行の前に出る
    pub fn add_section_now(
        &mut self,
        id: SectionId,
        at_sample: u64,
        title: &str,
    ) -> Result<(), DomainError> {
        if !self.state.is_open_for_recording() {
            return Err(DomainError::InvalidState(
                "今の位置に区切りを入れられるのは、録音の間だけです".into(),
            ));
        }
        self.insert_section(id, at_sample, title, Origin::Human)
    }

    pub fn topic_turns(&self) -> Option<&TopicTurns> {
        self.topic_turns.as_ref()
    }

    /// 確かめ済みの変わり目に置き換える（`apply_topic_turns` だけが使う）
    pub(super) fn replace_topic_turns(&mut self, turns: TopicTurns) {
        self.topic_turns = Some(turns);
        self.bump();
    }

    /// 候補を、人が認めて区切りにする。約束：今 `method` で出している候補の位置だけを受け取る
    pub fn accept_section_hint(
        &mut self,
        id: SectionId,
        at_ms: u64,
        method: SectionMethod,
    ) -> Result<(), DomainError> {
        let at_sample = self.hint_place(at_ms, method)?;
        self.insert_section(id, at_sample, "", Origin::Auto)
    }

    /// 候補を断る。同じ所の候補は、もう出さない
    pub fn decline_section_hint(
        &mut self,
        at_ms: u64,
        method: SectionMethod,
    ) -> Result<(), DomainError> {
        let at_sample = self.hint_place(at_ms, method)?;
        self.decline_section_at(at_sample);
        self.bump();
        Ok(())
    }

    /// 区切りを、別の行の始まりへ動かす。題名はそのまま。位置の決まりは足す時と同じ
    pub fn move_section(&mut self, id: &SectionId, at_ms: u64) -> Result<EditEffect, DomainError> {
        let at_sample = self.section_place(at_ms)?;
        let index = self.section_index(id)?;
        let from = self.sections[index].at_sample;
        if from == at_sample {
            return Ok(EditEffect::Unchanged);
        }
        self.refuse_taken_place(at_sample)?;
        self.sections[index].at_sample = at_sample;
        self.sections.sort_by_key(|s| s.at_sample);
        self.decline_section_at(from);
        self.bump();
        Ok(EditEffect::Changed)
    }

    fn hint_place(&self, at_ms: u64, method: SectionMethod) -> Result<u64, DomainError> {
        section_hints(self, method)
            .into_iter()
            .map(|hint| hint.at_sample)
            .find(|at| samples_to_ms(*at) == at_ms)
            .ok_or_else(|| DomainError::NotFound("区切りの候補".into()))
    }

    /// 画面から来た時刻を、音の位置に直す
    fn section_place(&self, at_ms: u64) -> Result<u64, DomainError> {
        let line_start = self
            .segments
            .iter()
            .map(|s| s.range().start())
            .find(|start| samples_to_ms(*start) == at_ms);
        let at_sample = line_start.unwrap_or(ms_to_samples(at_ms));
        if at_sample > self.track().total_samples() {
            return Err(DomainError::InvalidInput(
                "音声の終わりより後ろには区切りを置けません".into(),
            ));
        }
        Ok(at_sample)
    }

    fn refuse_taken_place(&self, at_sample: u64) -> Result<(), DomainError> {
        if self.sections.iter().any(|s| s.at_sample == at_sample) {
            return Err(DomainError::InvalidInput(
                "ここにはもう区切りがあります。題名を直してください".into(),
            ));
        }
        Ok(())
    }

    fn insert_section(
        &mut self,
        id: SectionId,
        at_sample: u64,
        title: &str,
        origin: Origin,
    ) -> Result<(), DomainError> {
        let title = normalize_section_title(title)?;
        self.refuse_taken_place(at_sample)?;
        let index = self.sections.partition_point(|s| s.at_sample < at_sample);
        self.sections.insert(
            index,
            SectionMark {
                id,
                track_id: self.track().id().clone(),
                at_sample,
                title,
                origin,
                status: MarkStatus::Confirmed,
                unknown: UnknownFields::new(),
            },
        );
        self.bump();
        Ok(())
    }

    fn decline_section_at(&mut self, at_sample: u64) {
        if !self.declined_sections.contains(&at_sample) {
            self.declined_sections.push(at_sample);
        }
    }

    pub fn rename_section(
        &mut self,
        id: &SectionId,
        title: &str,
    ) -> Result<EditEffect, DomainError> {
        let title = normalize_section_title(title)?;
        let index = self.section_index(id)?;
        if self.sections[index].title == title {
            return Ok(EditEffect::Unchanged);
        }
        self.sections[index].title = title;
        self.bump();
        Ok(EditEffect::Changed)
    }

    /// 区切りを消して、前の区切りの続きにする。本文は変わらない。題名と、この区切りの要約も消える。
    /// 同じ所を候補として勧め直すこともしない
    pub fn remove_section(&mut self, id: &SectionId) -> Result<(), DomainError> {
        let index = self.section_index(id)?;
        let removed = self.sections.remove(index);
        self.decline_section_at(removed.at_sample);
        self.forget_summary_of(id);
        self.bump();
        Ok(())
    }

    fn section_index(&self, id: &SectionId) -> Result<usize, DomainError> {
        self.sections
            .iter()
            .position(|s| s.id == *id)
            .ok_or_else(|| DomainError::NotFound(format!("区切り {id}")))
    }

    // ---- 自分のメモ ----

    /// メモを足す。
    ///
    /// 約束：
    ///   - 時刻の順に並ぶ。同じ時刻なら、足した順
    ///   - 止めた後は、音声の終わりより後ろには置かない（終わりに合わせる）
    ///   - 本文・区切り・要約の材料には触れない
    pub fn add_memo(
        &mut self,
        id: MemoId,
        at_sample: u64,
        text: &str,
        created_at: String,
    ) -> Result<(), DomainError> {
        let text = normalize_memo(text)?;
        let at_sample = if self.state.is_open_for_recording() {
            at_sample
        } else {
            at_sample.min(self.tracks[0].total_samples)
        };
        let place = self.memos.partition_point(|m| m.at_sample <= at_sample);
        self.memos.insert(
            place,
            Memo {
                id,
                at_sample,
                text,
                created_at,
                unknown: UnknownFields::new(),
            },
        );
        self.bump();
        Ok(())
    }

    pub fn remove_memo(&mut self, id: &MemoId) -> Result<(), DomainError> {
        let index = self.memos.iter().position(|memo| memo.id == *id);
        let index = index.ok_or_else(|| DomainError::NotFound(format!("メモ {id}")))?;
        self.memos.remove(index);
        self.bump();
        Ok(())
    }

    /// 録音を一時停止にする。`recorded_samples` はここまでに録れた長さ
    pub fn pause(&mut self, recorded_samples: u64) -> Result<(), DomainError> {
        self.require_state(
            &[SessionState::Recording, SessionState::Interrupted],
            "一時停止",
        )?;
        self.close_recorded_span(recorded_samples)?;
        self.state = SessionState::Paused;
        self.bump();
        Ok(())
    }

    /// マイクが消えた。同じマイクを探す間の状態にする。`recorded_samples` はここまでに録れた長さ
    pub fn interrupt(&mut self, recorded_samples: u64) -> Result<(), DomainError> {
        self.require_state(&[SessionState::Recording], "中断")?;
        self.close_recorded_span(recorded_samples)?;
        self.state = SessionState::Interrupted;
        self.bump();
        Ok(())
    }

    /// 取りこぼして無音で埋めた所を記録する（設計書 6.2）
    pub fn add_gap(&mut self, range: SampleRange, reason: &str) {
        self.tracks[0].gaps.push(Gap {
            start: range.start(),
            len: range.sample_count(),
            reason: reason.to_owned(),
            unknown: UnknownFields::new(),
        });
        self.bump();
    }

    /// PC が眠った後など、録音を続けたまま実時刻との対応を1つ足す（設計書 6.2）
    pub fn add_clock_mark(&mut self, sample: u64, wall_clock: String) -> Result<(), DomainError> {
        self.require_state(&[SessionState::Recording], "時刻の記録")?;
        self.tracks[0].clock_marks.push(ClockMark {
            sample,
            wall_clock,
            unknown: UnknownFields::new(),
        });
        self.bump();
        Ok(())
    }

    /// 録音を再開する。音の位置と実時刻の対応を1つ足す
    pub fn resume(&mut self, wall_clock: String) -> Result<(), DomainError> {
        self.require_state(&[SessionState::Paused, SessionState::Interrupted], "再開")?;
        let track = &mut self.tracks[0];
        track.clock_marks.push(ClockMark {
            sample: track.total_samples,
            wall_clock,
            unknown: UnknownFields::new(),
        });
        self.state = SessionState::Recording;
        self.bump();
        Ok(())
    }

    /// 録音を止め、残りの認識と書き出しに進む。名前がまだ無ければ、日時を名前にする
    pub fn begin_finalizing(&mut self, recorded_samples: u64) -> Result<(), DomainError> {
        self.require_state(
            &[
                SessionState::Recording,
                SessionState::Paused,
                SessionState::Interrupted,
            ],
            "停止",
        )?;
        self.close_recorded_span(recorded_samples)?;
        if self.title == UNTITLED && !self.title_is_from_file {
            self.title = self.dated_title();
        }
        self.state = SessionState::Finalizing;
        self.bump();
        Ok(())
    }

    /// 仕上げを終える。書き出しに失敗していても終える（失敗は `status` が持つ）
    pub fn finish(&mut self, status: ExportStatus) -> Result<(), DomainError> {
        self.require_state(&[SessionState::Finalizing], "完了")?;
        if self.has_pending_recognition() {
            return Err(DomainError::InvalidState(
                "認識待ちの行が残っているので、まだ完了にできません".into(),
            ));
        }
        self.state = SessionState::Ready;
        self.export.status = status;
        self.bump();
        Ok(())
    }

    /// 書き出しの記録を替える
    pub fn set_export(&mut self, export: ExportState) {
        if self.export != export {
            self.export = export;
            self.bump();
        }
    }

    /// 音声の置き場所の記録を替える
    pub fn set_audio_location(&mut self, location: AudioLocation) {
        if self.tracks[0].location != location {
            self.tracks[0].location = location;
            self.bump();
        }
    }

    /// 音声を `folder` へ書き出した（または、もう無いと分かった）ことを、1回の変更として記録する。
    ///
    /// 約束：書き出し先が替わったら、前の場所の議事録.md の値は忘れる（別のファイルなので比べない）
    pub fn record_exported_audio(&mut self, folder: std::path::PathBuf, location: AudioLocation) {
        if self.export.folder.as_ref() != Some(&folder) {
            self.export.folder = Some(folder);
            self.export.expected_md_sha256 = None;
            self.export.previous_md_sha256 = None;
        }
        self.tracks[0].location = location;
        self.bump();
    }

    // ---- 復旧専用（store/recovery.rs だけが使う） ----

    /// 途中で終わった記録を、実際の音声の長さに合わせる（設計書 9.5 の2〜4）。
    ///
    /// 約束：
    ///   - 人の欄（文字・話者）は変えない。人の欄がある行は、音声が残っていなくても消さない
    ///   - 終わった後に「認識中」の行は無い
    pub(crate) fn align_to_audio_for_recovery(&mut self, audio_samples: u64) {
        self.tracks[0].total_samples = audio_samples;
        self.segments
            .retain(|s| s.has_human_input() || s.range().start() < audio_samples);
        for segment in &mut self.segments {
            segment.shrink_end_for_recovery(audio_samples);
        }
        let track = &mut self.tracks[0];
        track.segmented_until = track.segmented_until.min(audio_samples);
        self.requeue_running();
        self.bump();
    }

    /// 起動直後に「認識中」を残さない
    pub(crate) fn requeue_running(&mut self) {
        let mut any = false;
        for segment in &mut self.segments {
            any |= segment.requeue_if_running();
        }
        if any {
            self.bump();
        }
    }

    // ---- 内側だけで使う ----

    pub(super) fn bump(&mut self) {
        self.rev += 1;
    }

    fn segment_mut(&mut self, id: &SegmentId) -> Result<&mut Segment, DomainError> {
        self.segments
            .iter_mut()
            .find(|s| s.id() == id)
            .ok_or_else(|| DomainError::NotFound(format!("行 {id}")))
    }

    /// 止めた所までは区切り終えている（残りは停止の区切りで確定させてから呼ぶ）
    fn close_recorded_span(&mut self, recorded_samples: u64) -> Result<(), DomainError> {
        let track = &mut self.tracks[0];
        if recorded_samples < track.total_samples {
            return Err(DomainError::InvalidInput(format!(
                "録音の長さが前より短くなっています（{} → {recorded_samples}）",
                track.total_samples
            )));
        }
        track.total_samples = recorded_samples;
        track.segmented_until = recorded_samples;
        Ok(())
    }

    fn require_state(&self, allowed: &[SessionState], action: &str) -> Result<(), DomainError> {
        if allowed.contains(&self.state) {
            return Ok(());
        }
        Err(DomainError::InvalidState(format!(
            "{action}（今の状態：{:?}）",
            self.state
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: &str = "2026-12-24T10:30:00+09:00";

    fn id(n: u32) -> String {
        format!("{n:026}")
    }
    fn doc_titled(title: &str) -> Result<SessionDoc, DomainError> {
        SessionDoc::new(NewSession {
            id: SessionId::new(id(1)).unwrap(),
            track_id: TrackId::new(id(2)).unwrap(),
            title: title.into(),
            course_id: None,
            created_at: NOW.into(),
            source: TrackSource::Microphone {
                device_name: "試験".into(),
            },
        })
    }
    fn range(start: u64, end: u64) -> SampleRange {
        SampleRange::new(start, end).unwrap()
    }

    #[test]
    fn title_rules() {
        assert_eq!(doc_titled("  ").unwrap().title(), UNTITLED);
        assert!(doc_titled(&"題".repeat(100)).is_ok());
        assert!(doc_titled(&"題".repeat(101)).is_err());
        assert!(doc_titled("一行目\n二行目").is_err());
    }

    /// ファイルの名前なら、自動の題名と同じ文字でも守る。録音した物の記録には、新しい項目を書かない
    #[test]
    fn a_title_from_a_file_is_not_automatic() {
        let dated = doc_titled("").unwrap().dated_title();
        let imported = |title: &str| {
            let mut doc = SessionDoc::new(NewSession {
                id: SessionId::new(id(1)).unwrap(),
                track_id: TrackId::new(id(2)).unwrap(),
                title: title.into(),
                course_id: None,
                created_at: NOW.into(),
                source: TrackSource::File {
                    file_name: "元.wav".into(),
                },
            })
            .unwrap();
            doc.begin_finalizing(0).unwrap();
            doc
        };
        for title in [UNTITLED, dated.as_str(), "会議"] {
            let doc = imported(title);
            assert_eq!((doc.title(), doc.has_automatic_title()), (title, false));
            assert_eq!(doc.title_is_from_file, title != "会議");
        }
        let blank = imported(" ");
        assert_eq!(
            (blank.title(), blank.has_automatic_title()),
            (&*dated, true)
        );

        let recorded = doc_titled(UNTITLED).unwrap();
        assert!(recorded.has_automatic_title());
        let text = serde_json::to_string(&recorded).unwrap();
        assert!(
            text.contains(r#""source":{"type":"microphone","deviceName":"試験"},"totalSamples""#)
        );
        assert!(!text.contains("titleIsFromFile") && !text.contains("importedFileName"));
    }

    #[test]
    fn segments_must_not_overlap_and_failed_change_keeps_rev() {
        let mut doc = doc_titled("a").unwrap();
        let seg = |n| SegmentId::new(id(n)).unwrap();
        doc.append_segment(seg(10), range(0, 100), CutReason::Pause)
            .unwrap();
        doc.append_segment(seg(11), range(100, 200), CutReason::Pause)
            .unwrap();
        let before = doc.clone();
        assert!(doc
            .append_segment(seg(12), range(199, 300), CutReason::Pause)
            .is_err());
        assert!(doc
            .append_segment(seg(11), range(300, 400), CutReason::Pause)
            .is_err());
        assert_eq!(doc, before);
        assert_eq!(doc.rev(), 2);
        assert_eq!(doc.track().segmented_until(), 200);
    }

    #[test]
    fn state_moves_only_along_the_design() {
        let mut doc = doc_titled("a").unwrap();
        assert!(doc.resume(NOW.into()).is_err());
        assert!(doc.finish(ExportStatus::NotYet).is_err());
        doc.pause(1_000).unwrap();
        assert!(doc.pause(1_000).is_err());
        doc.resume("2026-12-24T10:40:00+09:00".into()).unwrap();
        assert_eq!(doc.track().clock_marks().len(), 2);
        assert_eq!(doc.track().clock_marks()[1].sample, 1_000);
        assert!(doc.begin_finalizing(999).is_err(), "録音は短くならない");
        doc.begin_finalizing(2_000).unwrap();
        assert!(doc.pause(2_000).is_err());
        doc.finish(ExportStatus::NotYet).unwrap();
        assert_eq!(doc.state(), SessionState::Ready);
    }

    #[test]
    fn a_lost_microphone_can_resume_pause_or_stop() {
        let interrupted = || {
            let mut doc = doc_titled("a").unwrap();
            doc.interrupt(1_000).unwrap();
            doc
        };
        assert_eq!(interrupted().state(), SessionState::Interrupted);
        assert!(interrupted().interrupt(1_000).is_err());
        let mut resumed = interrupted();
        resumed.resume(NOW.into()).unwrap();
        assert_eq!(resumed.track().clock_marks()[1].sample, 1_000);
        assert!(interrupted().pause(1_000).is_ok());
        assert!(interrupted().begin_finalizing(1_000).is_ok());
        let mut paused = doc_titled("a").unwrap();
        paused.pause(0).unwrap();
        assert!(paused.interrupt(0).is_err());
        assert!(paused.add_clock_mark(0, NOW.into()).is_err());
    }

    #[test]
    fn gaps_and_clock_marks_are_kept() {
        let mut doc = doc_titled("a").unwrap();
        doc.add_gap(range(100, 300), "overflow");
        doc.add_clock_mark(500, NOW.into()).unwrap();
        assert_eq!(doc.rev(), 2);
        let gap = &doc.track().gaps()[0];
        assert_eq!(
            (gap.start, gap.len, gap.reason.as_str()),
            (100, 200, "overflow")
        );
        assert_eq!(doc.track().clock_marks()[1].sample, 500);
    }

    #[test]
    fn oldest_waiting_line_is_recognized_first_and_blocks_finish() {
        let mut doc = doc_titled("a").unwrap();
        for n in 0..3u32 {
            let start = u64::from(n) * 16_000;
            doc.append_segment(
                SegmentId::new(id(10 + n)).unwrap(),
                range(start, start + 16_000),
                CutReason::Pause,
            )
            .unwrap();
        }
        assert_eq!(doc.recognition_backlog(), (3, 3_000));
        assert_eq!(doc.start_next_recognition().unwrap().range.start(), 0);
        assert_eq!(doc.start_next_recognition().unwrap().range.start(), 16_000);
        doc.begin_finalizing(48_000).unwrap();
        assert!(doc.finish(ExportStatus::NotYet).is_err());
    }

    #[test]
    fn sections_stay_in_order_and_stick_to_the_line_start() {
        let mut doc = doc_titled("a").unwrap();
        // 始まりがミリ秒の途中（16,005 サンプル = 1,000.3ミリ秒）の行
        doc.append_segment(
            SegmentId::new(id(10)).unwrap(),
            range(16_005, 32_000),
            CutReason::Pause,
        )
        .unwrap();
        let section = |n| SectionId::new(id(n)).unwrap();
        doc.add_section(section(21), 1_000, " 後ろ ").unwrap();
        doc.add_section(section(20), 0, "").unwrap();
        let marks: Vec<_> = doc
            .sections()
            .iter()
            .map(|s| (s.at_sample, s.title.as_str(), s.origin, s.status))
            .collect();
        let (human, confirmed) = (Origin::Human, MarkStatus::Confirmed);
        assert_eq!(
            marks,
            [
                (0, "", human, confirmed),
                (16_005, "後ろ", human, confirmed)
            ]
        );

        let before = doc.clone();
        assert!(doc.add_section(section(22), 1_000, "重なり").is_err());
        assert!(
            doc.add_section(section(22), 2_001, "").is_err(),
            "音声の外（2,000ミリ秒まで）"
        );
        assert!(doc
            .add_section(section(22), 5, &"題".repeat(MAX_SECTION_TITLE_CHARS + 1))
            .is_err());
        assert!(doc.rename_section(&section(29), "無い").is_err());
        assert!(doc.remove_section(&section(29)).is_err());
        assert_eq!(doc, before, "断られたら何も変えない");
        assert!(doc.add_section(section(22), 2_000, "").is_ok());

        let rev = doc.rev();
        assert_eq!(
            doc.rename_section(&section(21), "後ろ").unwrap(),
            EditEffect::Unchanged
        );
        assert_eq!(doc.rev(), rev);
        doc.rename_section(&section(21), "直した").unwrap();
        doc.remove_section(&section(20)).unwrap();
        assert_eq!(doc.rev(), rev + 2);
        assert_eq!(doc.sections()[0].title, "直した");
    }

    #[test]
    fn renaming_follows_the_title_rules() {
        let mut doc = doc_titled("前").unwrap();
        assert_eq!(doc.rename("前", None).unwrap(), EditEffect::Unchanged);
        assert_eq!(doc.rev(), 0);
        assert!(doc.rename(&"題".repeat(101), None).is_err());
        let course = CourseId::new(id(5)).unwrap();
        doc.rename(" ", Some(course.clone())).unwrap();
        assert_eq!((doc.title(), doc.rev()), (UNTITLED, 1));
        assert_eq!(doc.course_id(), Some(&course));
    }

    #[test]
    fn unknown_fields_survive_a_round_trip() {
        let mut json = serde_json::to_value(doc_titled("a").unwrap()).unwrap();
        json["summary"] = serde_json::json!({"text": "後の版の項目"});
        json["tracks"][0]["loudness"] = serde_json::json!(-23.5);
        let doc: SessionDoc = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(serde_json::to_value(&doc).unwrap(), json);
    }

    #[test]
    fn broken_records_are_detected() {
        let mut doc = doc_titled("a").unwrap();
        doc.append_segment(
            SegmentId::new(id(10)).unwrap(),
            range(0, 100),
            CutReason::Pause,
        )
        .unwrap();
        doc.append_segment(
            SegmentId::new(id(11)).unwrap(),
            range(100, 200),
            CutReason::Pause,
        )
        .unwrap();
        assert!(doc.check_invariants().is_ok());
        let good = serde_json::to_value(&doc).unwrap();
        let is_broken = |edit: fn(&mut serde_json::Value)| {
            let mut json = good.clone();
            edit(&mut json);
            let doc: SessionDoc = serde_json::from_value(json).unwrap();
            doc.check_invariants().is_err()
        };
        assert!(is_broken(|j| j["segments"][1]["range"]["start"] = 99.into()));
        assert!(is_broken(
            |j| j["segments"][0]["recog"]["type"] = "done".into()
        ));
        assert!(is_broken(|j| j["tracks"] = serde_json::json!([])));
        assert!(is_broken(|j| j["title"] = "".into()));
    }
}
