//! 画面に渡す形（設計書 7.1・7.2）。`export-types` を付けると TypeScript の型も作れる。

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::section_hint::{section_hints, SectionHintReason, SectionMethod};
use super::segment::{CutReason, RecogState, Segment};
use super::session::{SessionDoc, SessionState};
use super::speakers::{SpeakerBook, SpeakerSource};
use super::summary::{lines_of, spoken_lines, text_fingerprint, SummaryScope};
use super::time::samples_to_ms;
use crate::correction::Corrector;
use crate::summary::models::{ai_names, writer_names};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub enum ErrorCode {
    ModelMissing,
    ModelInvalid,
    DownloadFailed,
    MicNotFound,
    MicDenied,
    MicFailed,
    /// 録音は続いているが、ほかのアプリがマイクを使っていて、音が入らない（Android）
    MicSilenced,
    AlreadyRecording,
    NotRecording,
    InvalidState,
    SaveRootUnset,
    SaveRootUnwritable,
    SaveRootSynced,
    DiskLow,
    NotFound,
    InvalidInput,
    ReadOnly,
    StoreWriteFailed,
    DataNotMoved,
    ExportConflict,
    ExportFailed,
    Internal,
}

impl ErrorCode {
    /// 画面に渡す時の文字（例：MIC_NOT_FOUND）
    pub fn as_str(self) -> String {
        serde_json::to_value(self)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default()
    }
}

/// 画面にそのまま出せる失敗の知らせ
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[error("{message}")]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub struct AppError {
    pub code: ErrorCode,
    /// 原因と直し方を書いた日本語
    pub message: String,
    pub retryable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub enum ExportStatus {
    NotYet,
    Saved { folder: String, at: String },
    Pending,
    Conflict { folder: String },
    Failed { error: AppError },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub enum SegmentStatus {
    Queued,
    Running,
    Done,
    Empty,
    Failed,
}

/// 行に出す話者。声の特徴や似かたの数字は含めない（P7）
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub struct SpeakerView {
    /// 画面に出す文字。同じ文字なら同じ人として扱う
    pub label: String,
    pub source: SpeakerSource,
}

/// 話者分別の進み具合
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub enum SpeakerProgress {
    /// 始めていない
    NotStarted,
    /// 進めている。番号は付け替わることがある
    Working,
    /// 途中で止まっている
    Paused,
    /// 整理が済んだ
    Settled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub struct SegmentView {
    pub id: String,
    pub track_id: String,
    #[cfg_attr(feature = "export-types", ts(type = "number"))]
    pub start_ms: u64,
    #[cfg_attr(feature = "export-types", ts(type = "number"))]
    pub end_ms: u64,
    pub status: SegmentStatus,
    pub cut: CutReason,
    /// 表示する文字。まだ無ければ null
    pub text: Option<String>,
    pub machine_text: Option<String>,
    /// 辞書の言葉で聞き取りが変わった行だけ：もとの聞き取り。変わっていなければ null
    pub plain_text: Option<String>,
    pub locked: bool,
    /// 行に出す話者。人が付けた名前が先、無ければ自動の番号。分からなければ null
    pub speaker: Option<SpeakerView>,
    /// 声の似かたで付いた番号があり、「同じ番号の行ぜんぶ」に名前を付けられるか
    pub has_speaker_number: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub struct SessionSummary {
    pub id: String,
    pub title: String,
    pub course_name: Option<String>,
    pub created_at: String,
    #[cfg_attr(feature = "export-types", ts(type = "number"))]
    pub duration_ms: u64,
    #[cfg_attr(feature = "export-types", ts(type = "number"))]
    pub rev: u64,
    pub state: SessionState,
    pub export_status: ExportStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub struct SectionView {
    pub id: String,
    #[cfg_attr(feature = "export-types", ts(type = "number"))]
    pub at_ms: u64,
    pub title: String,
    /// 代表文。この区切りの本文から抜き出した1〜2文。まだ選んでいなければ空
    pub quotes: Vec<String>,
}

/// 区切りの候補。人が認めるまで、区切りではない
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub struct SectionHintView {
    #[cfg_attr(feature = "export-types", ts(type = "number"))]
    pub at_ms: u64,
    /// 直前の話し声からの間。話の中身で選んだ候補では0
    #[cfg_attr(feature = "export-types", ts(type = "number"))]
    pub quiet_ms: u64,
    pub reason: SectionHintReason,
    /// 代表文。この候補の後ろの話から抜き出した1〜2文。まだ選んでいなければ空
    pub quotes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub struct RuleView {
    pub id: String,
    pub from: String,
    pub to: String,
    /// 一部の範囲だけに当てたものか
    pub is_partial: bool,
}

/// 重要な発言を選ぶ計算の進み具合
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub enum TextProgress {
    /// 選んでいない
    NotStarted,
    /// 選んでいる
    Working,
    /// 選んだ後に本文か区切りが変わり、まだ選び直していない
    Old,
    /// 今の本文から選んである
    Done,
}

/// 重要な発言1つ。`text` は、その行の表示の一部と必ず同じ
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub struct HighlightView {
    pub segment_id: String,
    #[cfg_attr(feature = "export-types", ts(type = "number"))]
    pub at_ms: u64,
    pub text: String,
    /// 人が残すと決めたものか
    pub is_kept: bool,
}

/// 要約の1項目
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub struct SummaryPointView {
    pub text: String,
    /// もとになった行の始まり。今もある行だけ。無ければ空
    #[cfg_attr(feature = "export-types", ts(type = "number[]"))]
    pub evidence_ms: Vec<u64>,
}

/// 1か所ぶんの要約
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub struct SummaryView {
    pub scope: SummaryScope,
    /// 出すもの。人が直してあれば、その文字
    pub points: Vec<SummaryPointView>,
    /// 人が直したものか
    pub is_edited: bool,
    /// 作った後で、もとの本文が変わったか
    pub is_old: bool,
    /// 題名の案。全体の案は、名前がまだ無い議事録の題名になる。区切りの案は、使うかどうかを人が決める
    pub title_idea: Option<String>,
    /// 書いた相手。つないだ AI なら、会社は null で、相手の名前だけ
    pub company: Option<String>,
    pub model: String,
    pub created_at: String,
}

/// 外へ文字を送った記録
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub struct SentTextView {
    pub at: String,
    pub company: String,
    pub model: String,
    #[cfg_attr(feature = "export-types", ts(type = "number"))]
    pub chars: u64,
    pub requests: u32,
}

/// 自分のメモ1つ
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub struct MemoView {
    pub id: String,
    #[cfg_attr(feature = "export-types", ts(type = "number"))]
    pub at_ms: u64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub struct SessionView {
    #[serde(flatten)]
    pub summary: SessionSummary,
    pub segments: Vec<SegmentView>,
    pub sections: Vec<SectionView>,
    pub section_hints: Vec<SectionHintView>,
    pub rules: Vec<RuleView>,
    pub speaker_progress: SpeakerProgress,
    pub text_progress: TextProgress,
    pub highlights: Vec<HighlightView>,
    /// 人が重要な発言から外した行
    pub dropped_highlight_ids: Vec<String>,
    pub summaries: Vec<SummaryView>,
    pub sent_texts: Vec<SentTextView>,
    /// 自分のメモ。時刻の順
    pub memos: Vec<MemoView>,
    /// 今、再生できる音声.wav があるか。記録ではなく、実物を確かめた結果
    pub audio_available: bool,
    pub read_only: bool,
}

/// 1行だけを見せる時の形。何行も続ける時は、`corrector` を使い回す `segment_view_with` を使う
pub fn segment_view(doc: &SessionDoc, segment: &Segment) -> SegmentView {
    segment_view_with(&doc.corrector(), &doc.speaker_book(), segment)
}

fn segment_view_with(
    corrector: &Corrector<'_>,
    speakers: &SpeakerBook,
    segment: &Segment,
) -> SegmentView {
    SegmentView {
        id: segment.id().to_string(),
        track_id: segment.track_id().to_string(),
        start_ms: samples_to_ms(segment.range().start()),
        end_ms: samples_to_ms(segment.range().end()),
        status: match segment.recog() {
            RecogState::Queued => SegmentStatus::Queued,
            RecogState::Running => SegmentStatus::Running,
            RecogState::Done => SegmentStatus::Done,
            RecogState::Empty => SegmentStatus::Empty,
            RecogState::Failed { .. } => SegmentStatus::Failed,
        },
        cut: segment.cut(),
        text: corrector.shown_text(segment),
        machine_text: segment.machine().map(|m| m.text.clone()),
        plain_text: segment.machine().and_then(|m| m.plain_text.clone()),
        locked: segment.is_locked(),
        speaker: speakers.shown(segment).map(|shown| SpeakerView {
            label: shown.label,
            source: shown.source,
        }),
        has_speaker_number: speakers.number_of(segment).is_some(),
    }
}

pub fn session_summary(doc: &SessionDoc, course_name: Option<&str>) -> SessionSummary {
    SessionSummary {
        id: doc.id().to_string(),
        title: doc.title().to_owned(),
        course_name: course_name.map(str::to_owned),
        created_at: doc.created_at().to_owned(),
        duration_ms: samples_to_ms(doc.track().total_samples()),
        rev: doc.rev(),
        state: doc.state(),
        export_status: doc.export().status.clone(),
    }
}

/// `method` は、区切りの候補の選び方（設定の値）。`audio_available` は、呼ぶ側が実物を確かめて渡す（`store::audio::playable_audio`）。
/// 話者を分けている途中か、重要な発言を選んでいる途中かは、記録からは分からないので、書き手が `Working` に直す
pub fn session_view(
    doc: &SessionDoc,
    course_name: Option<&str>,
    method: SectionMethod,
    audio_available: bool,
    read_only: bool,
) -> SessionView {
    let corrector = doc.corrector();
    let speakers = doc.speaker_book();
    let quotes: HashMap<u64, Vec<String>> = doc.shown_section_quotes().into_iter().collect();
    let quotes_at = |at: u64| quotes.get(&at).cloned().unwrap_or_default();
    SessionView {
        summary: session_summary(doc, course_name),
        segments: doc
            .segments()
            .iter()
            .map(|s| segment_view_with(&corrector, &speakers, s))
            .collect(),
        sections: doc
            .sections()
            .iter()
            .map(|mark| SectionView {
                id: mark.id.to_string(),
                at_ms: samples_to_ms(mark.at_sample),
                title: mark.title.clone(),
                quotes: quotes_at(mark.at_sample),
            })
            .collect(),
        section_hints: section_hints(doc, method)
            .iter()
            .map(|hint| SectionHintView {
                at_ms: samples_to_ms(hint.at_sample),
                quiet_ms: hint.quiet_ms(),
                reason: hint.reason,
                quotes: quotes_at(hint.at_sample),
            })
            .collect(),
        rules: doc
            .rules()
            .iter()
            .map(|rule| RuleView {
                id: rule.id.to_string(),
                from: rule.from.clone(),
                to: rule.to.clone(),
                is_partial: rule.span.is_some(),
            })
            .collect(),
        speaker_progress: match doc.speakers_auto() {
            None => SpeakerProgress::NotStarted,
            Some(_) if doc.has_unsettled_speakers() => SpeakerProgress::Paused,
            Some(_) => SpeakerProgress::Settled,
        },
        text_progress: match doc.auto_highlights() {
            None => TextProgress::NotStarted,
            // 代表文だけが足りない時も、「選び直す」で付けられるようにする
            Some(_) if doc.has_fresh_highlights() && doc.has_fresh_section_quotes(method) => {
                TextProgress::Done
            }
            Some(_) => TextProgress::Old,
        },
        highlights: doc
            .shown_highlights()
            .into_iter()
            .map(|shown| HighlightView {
                segment_id: shown.segment_id.to_string(),
                at_ms: samples_to_ms(shown.at_sample),
                text: shown.text,
                is_kept: shown.is_kept,
            })
            .collect(),
        dropped_highlight_ids: doc
            .highlights()
            .iter()
            .flat_map(|highlights| &highlights.human)
            .filter(|choice| !choice.keep)
            .map(|choice| choice.segment_id.to_string())
            .collect(),
        summaries: summary_views(doc),
        sent_texts: doc
            .sent_texts()
            .iter()
            .map(|sent| {
                let (company, model) = ai_names(&sent.provider, &sent.model);
                SentTextView {
                    at: sent.at.clone(),
                    company,
                    model,
                    chars: sent.chars,
                    requests: sent.requests,
                }
            })
            .collect(),
        memos: doc
            .memos()
            .iter()
            .map(|memo| MemoView {
                id: memo.id.to_string(),
                at_ms: samples_to_ms(memo.at_sample),
                text: memo.text.clone(),
            })
            .collect(),
        audio_available,
        read_only,
    }
}

/// 自動の欄がある要約だけ。人が直した後も、もとの会社とモデルの名前を添える
pub fn summary_views(doc: &SessionDoc) -> Vec<SummaryView> {
    if doc.summaries().is_empty() {
        return Vec::new();
    }
    let lines = spoken_lines(doc);
    let view = |summary: &super::summary::Summary| {
        let auto = summary.auto.as_ref()?;
        let points = match &summary.human {
            Some(_) => summary
                .shown_lines()
                .into_iter()
                .map(|text| SummaryPointView {
                    text: text.to_owned(),
                    evidence_ms: Vec::new(),
                })
                .collect(),
            None => auto
                .points
                .iter()
                .map(|point| SummaryPointView {
                    text: point.text.clone(),
                    evidence_ms: point
                        .evidence
                        .iter()
                        .filter_map(|id| doc.segment(id))
                        .map(|line| samples_to_ms(line.range().start()))
                        .collect(),
                })
                .collect(),
        };
        let (company, model) = writer_names(&auto.provider, &auto.model);
        Some(SummaryView {
            scope: summary.scope.clone(),
            points,
            is_edited: summary.human.is_some(),
            is_old: auto.source_hash != text_fingerprint(lines_of(doc, &lines, &summary.scope)),
            title_idea: auto.title_idea.clone(),
            company,
            model,
            created_at: auto.created_at.clone(),
        })
    };
    doc.summaries().iter().filter_map(view).collect()
}
