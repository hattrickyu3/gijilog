//! `SessionActor`：1つの議事録を変更できる、ただ1人の書き手。
//!
//! 全員がここへ依頼を送る。変更は届いた順に1つずつ当たるので、認識結果と人の編集が
//! 同時に来ても順番が必ず決まる。長い計算（認識）と音声の書き出しは、別のスレッドで行う。

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::correction::rules::{preview, Replacement};
use crate::domain::ai_writes::SpeakerIdea;
use crate::domain::highlights::{ShownHighlight, TextToRead};
use crate::domain::quotes::QuotePlaces;
use crate::domain::section_hint::SectionMethod;
use crate::domain::segment::{CutReason, EditEffect, EngineStamp, MachineText, RecognitionOutcome};
use crate::domain::session::{
    AudioLocation, DictionaryEntry, ExportState, SessionDoc, SessionState,
};
use crate::domain::speakers::{ShownSpeaker, SpeakerSource, SpeakerStage, SpeakerTurn};
use crate::domain::summary::{AutoSummary, SummaryScope};
use crate::domain::time::{LocalMinute, SampleRange};
use crate::domain::view::{
    segment_view, session_summary, session_view, AppError, ErrorCode, ExportStatus, SegmentView,
    SessionSummary, SessionView, SpeakerProgress, TextProgress,
};
use crate::domain::{CourseId, DomainError, MemoId, RuleId, SectionId, SegmentId, UnknownFields};
use crate::engine::texts::{TextAnswer, TextJob, TextNeeds};
use crate::engine::vocabulary::WordList;
use crate::engine::worker::RecognitionReport;
use crate::engine::VocabularyUse;
use crate::markdown::render_markdown;
use crate::ports::{Clock, CoreEvent, EventSink, IdSource, Severity};
use crate::store::audio::{export_wav, playable_audio, AudioReader, WORKING_AUDIO_NAME};
use crate::store::export::{
    create_session_folder, folder_base_name, inspect_markdown, plan_markdown_write, write_markdown,
    MarkdownOnDisk, AUDIO_NAME,
};
use crate::store::session_repo::SessionRepo;
use crate::store::{IoContext, StoreError};
use crate::summary::passage::version_of;

/// 認識・区切りの変更をまとめて保存するまでの間（設計書 9.3）
const SAVE_WITHIN: Duration = Duration::from_secs(1);
/// 保存に失敗した時、やり直すまでの間（設計書 6.6）
const SAVE_RETRY: Duration = Duration::from_secs(5);
/// 編集が止まってから議事録.md を書き直すまでの間（設計書 9.3）
const MARKDOWN_QUIET: Duration = Duration::from_secs(3);
/// 認識待ちがこれを超えたら遅れを知らせる（設計書 6.4）
const BACKLOG_NOTICE_MS: u64 = 30_000;

/// 辞書の言葉を聞き取りに使えず、ふつうに聞き取っている時の知らせの印
pub const VOCABULARY_UNAVAILABLE_CODE: &str = "VOCABULARY_UNAVAILABLE";
/// 聞き直しに失敗して、前の文字のままにした時の知らせの印
pub const RELISTEN_FAILED_CODE: &str = "RELISTEN_FAILED";
/// 話者を分けられなくなった時の知らせの印。録音と文字起こしは続いている
pub const SPEAKERS_UNAVAILABLE_CODE: &str = "SPEAKERS_UNAVAILABLE";
/// 重要な発言を選べなくなった時の知らせの印
pub const HIGHLIGHTS_UNAVAILABLE_CODE: &str = "HIGHLIGHTS_UNAVAILABLE";
/// 保存の失敗から立ち直った時の知らせの印
pub const STORE_SAVED_CODE: &str = "STORE_SAVED";

/// 議事録1件を動かすのに要る場所と名前
pub struct ActorSettings {
    /// アプリ内のフォルダ（`sessions\<ID>\`）。先に作っておくこと
    pub session_folder: PathBuf,
    /// 利用者が選んだ保存先。決まっていない、または今は使えない時は `None`（書き出しだけ失敗する）
    pub save_root: Option<PathBuf>,
    pub course_name: Option<String>,
    pub app_version: String,
}

/// 差し替え口のまとまり
#[derive(Clone)]
pub struct ActorPorts {
    pub clock: Arc<dyn Clock>,
    pub ids: Arc<dyn IdSource>,
    pub events: Arc<dyn EventSink>,
}

/// 行の変更の返事。
///
/// 約束：人の編集（`edit`・`revert`）は、返した時点で内容がディスクにある（P4）。
/// `retry` は人の文字を変えないので、返事の後1秒以内にまとめて保存する
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub struct SegmentReply {
    pub segment: SegmentView,
    #[cfg_attr(feature = "export-types", ts(type = "number"))]
    pub rev: u64,
}

/// 区切りを足した返事。返した時点で内容がディスクにある
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub struct SectionReply {
    pub id: String,
    #[cfg_attr(feature = "export-types", ts(type = "number"))]
    pub rev: u64,
}

/// 自分のメモを足した返事。返した時点で内容がディスクにある
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub struct MemoReply {
    pub id: String,
    #[cfg_attr(feature = "export-types", ts(type = "number"))]
    pub rev: u64,
}

/// 一括修正を当てた返事。返した時点で内容がディスクにある
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub struct CorrectionReply {
    /// 取り消す時に使う
    pub rule_id: String,
    #[cfg_attr(feature = "export-types", ts(type = "number"))]
    pub rev: u64,
    /// 実際に変わった行と、置き換わった所の数
    pub changed_lines: usize,
    pub changed_places: usize,
}

/// 辞書を当て直した返事。返した時点で内容がディスクにある
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub struct ReapplyReply {
    #[cfg_attr(feature = "export-types", ts(type = "number"))]
    pub rev: u64,
    /// 表示の文字が変わった行の数
    pub changed_count: usize,
}

/// 聞き取りからやり直す返事。返した時点で「やり直す」ことがディスクにある。
/// 新しい文字は、この後1行ずつ届く
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub struct RelistenReply {
    #[cfg_attr(feature = "export-types", ts(type = "number"))]
    pub rev: u64,
    /// 聞き直す行の数。人が直した行は入らない
    pub line_count: usize,
}

/// 議事録.md がアプリの外で変えられていた時の扱い（設計書 7.3・9.4）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub enum OnConflict {
    /// 書かずに `conflict` を返し、人に選んでもらう
    Ask,
    /// 外での変更を消して、アプリの内容で書く
    Overwrite,
    /// 今の保存先に新しいフォルダを作り、2つのファイルを書く。以後の書き出し先もそこに替わる
    SaveAsNew,
}

/// 書き出した2つのファイルの場所
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedPlace {
    pub folder: Option<PathBuf>,
    /// 今、再生できる音声.wav。実物を確かめた結果
    pub audio: Option<PathBuf>,
}

impl SavedPlace {
    pub fn of(doc: &SessionDoc) -> Self {
        Self {
            folder: doc.export().folder.clone(),
            audio: playable_audio(doc),
        }
    }
}

/// 議事録の進み具合
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    pub state: SessionState,
    pub has_pending_recognition: bool,
    /// 話者の整理が残っているか
    pub has_unsettled_speakers: bool,
    /// 話者係がいるか
    pub has_voice_worker: bool,
    /// 文を読む係がいて、まだ頼まれたものを作り終えていないか
    pub is_reading_text: bool,
    /// 重要な発言か話題の変わり目を、前に作ってあるか
    pub was_read: bool,
    /// 区切りの代表文を、前に作ってあるか
    pub was_quoted: bool,
}

/// 認識をどのくらい急ぐか
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobPace {
    /// 録音中。ほかのアプリの邪魔をしない
    Live,
    /// 停止した後の残り
    CatchUp,
}

/// 音声の置き場所。範囲を読む時に開く。
///
/// 約束：書き出しが済むと古くなる。渡してよい相手は、書き出しの方が終わりを待つ認識係と、
/// 書き出しそのものだけ。ほかの係には、開いた音声を渡す（`open_audio_for_voices`）
#[derive(Debug, Clone)]
pub struct AudioPlace {
    session_folder: PathBuf,
    export_folder: Option<PathBuf>,
    location: AudioLocation,
}

impl AudioPlace {
    pub fn open(&self) -> Result<AudioReader, StoreError> {
        AudioReader::open(
            &self.session_folder,
            self.export_folder.as_deref(),
            &self.location,
        )
    }
}

/// 認識係に渡す1件。音声そのものは載せない
#[derive(Debug, Clone)]
pub struct AssignedJob {
    pub segment_id: SegmentId,
    pub range: SampleRange,
    pub audio: AudioPlace,
    pub pace: JobPace,
    /// この行に使う単語帳。`None` なら、ふつうに聞き取る
    pub vocabulary: Option<Arc<WordList>>,
}

/// 話者係に渡す1件。音声の置き場所は載せない。受け取ってから読むまでに、替わることがあるため
#[derive(Debug, Clone)]
pub enum VoiceJob {
    Line {
        range: SampleRange,
        /// 録音の間か。この間だけ、行ごとに途中の番号を出す
        is_live: bool,
    },
    /// 全部の行を渡し終えた。まとめて答えを出す
    Settle,
}

type Reply<T> = Sender<Result<T, AppError>>;

enum Request {
    AppendSegment {
        range: SampleRange,
        cut: CutReason,
    },
    Edit {
        id: SegmentId,
        text: String,
        reply: Reply<SegmentReply>,
    },
    Revert {
        id: SegmentId,
        reply: Reply<SegmentReply>,
    },
    Retry {
        id: SegmentId,
        reply: Reply<SegmentReply>,
    },
    SetSpeaker {
        id: SegmentId,
        name: String,
        reply: Reply<SegmentReply>,
    },
    NameSpeaker {
        id: SegmentId,
        name: String,
        reply: Reply<u64>,
    },
    AddSection {
        at_ms: u64,
        title: String,
        reply: Reply<SectionReply>,
    },
    AddSectionNow {
        at_sample: u64,
        title: String,
        reply: Reply<SectionReply>,
    },
    AcceptSectionHint {
        at_ms: u64,
        reply: Reply<SectionReply>,
    },
    DeclineSectionHint {
        at_ms: u64,
        reply: Reply<u64>,
    },
    MoveSection {
        id: SectionId,
        at_ms: u64,
        reply: Reply<u64>,
    },
    AddRule {
        replacement: Replacement,
        excluded: Vec<SegmentId>,
        reply: Reply<CorrectionReply>,
    },
    RemoveRule {
        id: RuleId,
        reply: Reply<u64>,
    },
    UseDictionary {
        entries: Vec<DictionaryEntry>,
        reply: Reply<ReapplyReply>,
    },
    FollowDictionary {
        entries: Vec<DictionaryEntry>,
    },
    ListenForDictionary {
        on: bool,
    },
    Relisten {
        entries: Vec<DictionaryEntry>,
        reply: Reply<RelistenReply>,
    },
    RenameSection {
        id: SectionId,
        title: String,
        reply: Reply<u64>,
    },
    RemoveSection {
        id: SectionId,
        reply: Reply<u64>,
    },
    AddMemo {
        at_sample: u64,
        text: String,
        reply: Reply<MemoReply>,
    },
    RemoveMemo {
        id: MemoId,
        reply: Reply<u64>,
    },
    Rename {
        title: String,
        course: Option<(CourseId, String)>,
        reply: Reply<SessionSummary>,
    },
    Export {
        on_conflict: OnConflict,
        save_root: Option<PathBuf>,
        reply: Reply<ExportStatus>,
    },
    Place {
        reply: Sender<SavedPlace>,
    },
    Progress {
        reply: Sender<Progress>,
    },
    Summary {
        reply: Sender<SessionSummary>,
    },
    Pause {
        recorded: u64,
        reply: Reply<SessionSummary>,
    },
    Resume {
        reply: Reply<SessionSummary>,
    },
    Interrupt {
        recorded: u64,
        reply: Reply<SessionSummary>,
    },
    AddGap {
        range: SampleRange,
        reason: &'static str,
    },
    MarkClock {
        sample: u64,
    },
    Stop {
        recorded: u64,
        reply: Reply<SessionSummary>,
    },
    View {
        reply: Sender<SessionView>,
    },
    Copy {
        reply: Sender<SessionDoc>,
    },
    NextJob {
        reply: Sender<AssignedJob>,
    },
    Recognized(RecognitionReport),
    BeginVoices {
        model_sha256: String,
        reply: Reply<u64>,
    },
    NextVoice {
        done: usize,
        reply: Sender<VoiceJob>,
    },
    OpenAudioForVoices {
        reply: Sender<Result<AudioReader, StoreError>>,
    },
    VoicesHeard {
        turns: Vec<SpeakerTurn>,
        stage: SpeakerStage,
    },
    /// 話者係が終わった。`Some` は、画面に出す理由
    VoicesStopped(Option<String>),
    UseSectionMethod(SectionMethod),
    /// 文を読む係を付ける。返すのは、付けてよいか
    BeginText {
        wanted: TextNeeds,
        reply: Sender<bool>,
    },
    NextText {
        reply: Sender<TextJob>,
    },
    TextRead(TextAnswer),
    StopPicking,
    /// 文を読む係が終わった。`Some` は、画面に出す理由
    TextStopped(Option<String>),
    ChooseHighlight {
        id: SegmentId,
        keep: Option<bool>,
        reply: Reply<u64>,
    },
    SaveFromAi {
        version: String,
        autos: Vec<(SummaryScope, AutoSummary)>,
        names: Vec<SpeakerIdea>,
        reply: Reply<Option<Vec<bool>>>,
    },
    EditSummary {
        scope: SummaryScope,
        text: String,
        reply: Reply<u64>,
    },
    RevertSummary {
        scope: SummaryScope,
        reply: Reply<u64>,
    },
    AudioExported(Result<String, StoreError>),
    Shutdown,
}

/// `SessionActor` への窓口。複製して、どのスレッドからでも使える
#[derive(Clone)]
pub struct SessionHandle {
    requests: Sender<Request>,
}

impl SessionHandle {
    /// 区切った範囲を足す。返事を待たないので、音声係は止まらない。
    ///
    /// 約束：呼ぶ前に、その範囲の音がファイルから読めること
    pub fn append_segment(&self, range: SampleRange, cut: CutReason) {
        let _ = self.requests.send(Request::AppendSegment { range, cut });
    }

    /// 人の編集。**ディスクに書けてから**成功を返す。失敗したら変更前のまま
    pub fn edit(&self, id: &SegmentId, text: &str) -> Result<SegmentReply, AppError> {
        self.ask(|reply| Request::Edit {
            id: id.clone(),
            text: text.to_owned(),
            reply,
        })
    }

    /// 認識結果に戻す
    pub fn revert(&self, id: &SegmentId) -> Result<SegmentReply, AppError> {
        self.ask(|reply| Request::Revert {
            id: id.clone(),
            reply,
        })
    }

    /// 聞き取りに失敗した行を、もう一度認識待ちにする
    pub fn retry(&self, id: &SegmentId) -> Result<SegmentReply, AppError> {
        self.ask(|reply| Request::Retry {
            id: id.clone(),
            reply,
        })
    }

    /// 行の話者を決める。空なら話者なし。人の編集と同じく、ディスクに書けてから返す
    pub fn set_speaker(&self, id: &SegmentId, name: &str) -> Result<SegmentReply, AppError> {
        self.ask(|reply| Request::SetSpeaker {
            id: id.clone(),
            name: name.to_owned(),
            reply,
        })
    }

    /// その行と同じ番号の行ぜんぶに名前を付ける。空なら番号に戻す。ディスクに書けてから返す
    pub fn name_speaker(&self, id: &SegmentId, name: &str) -> Result<u64, AppError> {
        self.ask(|reply| Request::NameSpeaker {
            id: id.clone(),
            name: name.to_owned(),
            reply,
        })
    }

    /// 話者分別を始めると記録する。話者係を付けるすぐ前に呼ぶ。
    ///
    /// 約束：整理が済んだ議事録と、もう話者係がいる議事録は断る
    pub fn begin_voices(&self, model_sha256: &str) -> Result<u64, AppError> {
        self.ask(|reply| Request::BeginVoices {
            model_sha256: model_sha256.to_owned(),
            reply,
        })
    }

    /// 話者係を帰す。途中の番号は残る。返事を待たない
    pub fn stop_voices(&self) {
        let _ = self.requests.send(Request::VoicesStopped(None));
    }

    /// 区切りの候補の選び方を伝える。次に見る時から効く。返事を待たない
    pub fn use_section_method(&self, method: SectionMethod) {
        let _ = self.requests.send(Request::UseSectionMethod(method));
    }

    /// 文を読む係を付けると伝える。もういれば `false`（頼みごとは、今の係に足される）。
    /// 話題の変わり目は、頼まれていても、選び方が「話の中身」の間だけ見つける
    pub fn begin_text(&self, wanted: TextNeeds) -> Result<bool, AppError> {
        self.look(|reply| Request::BeginText { wanted, reply })
    }

    /// 重要な発言は、もう選ばなくてよいと伝える。ほかに頼んだものは続ける。返事を待たない
    pub fn stop_picking(&self) {
        let _ = self.requests.send(Request::StopPicking);
    }

    /// 文を読む係を帰す。もう作ってあるものは残る。返事を待たない
    pub fn stop_text(&self) {
        let _ = self.requests.send(Request::TextStopped(None));
    }

    /// 行を重要な発言に「残す」「外す」と決める。`None` なら自動に任せる。ディスクに書けてから返す
    pub fn choose_highlight(&self, id: &SegmentId, keep: Option<bool>) -> Result<u64, AppError> {
        self.ask(|reply| Request::ChooseHighlight {
            id: id.clone(),
            keep,
            reply,
        })
    }

    /// つないだ AI が作った要約と話者の名前を、まとめて1つの変更としてしまう。ディスクに書けてから返す。
    /// 返すのは、`names` のそれぞれを使ったか（人の名前がある話者には使わない）。
    ///
    /// 約束：本文か区切りが `version` の時から変わっていたら、何も書かずに `None`。
    /// 確かめるのも書くのもこの書き手なので、間に編集は入らない
    pub fn save_from_ai(
        &self,
        version: &str,
        autos: Vec<(SummaryScope, AutoSummary)>,
        names: Vec<SpeakerIdea>,
    ) -> Result<Option<Vec<bool>>, AppError> {
        self.ask(|reply| Request::SaveFromAi {
            version: version.to_owned(),
            autos,
            names,
            reply,
        })
    }

    pub fn edit_summary(&self, scope: SummaryScope, text: &str) -> Result<u64, AppError> {
        self.ask(|reply| Request::EditSummary {
            scope,
            text: text.to_owned(),
            reply,
        })
    }

    /// 人が直した要約を、自動の要約に戻す
    pub fn revert_summary(&self, scope: SummaryScope) -> Result<u64, AppError> {
        self.ask(|reply| Request::RevertSummary { scope, reply })
    }

    /// 区切りを足す。区切りの変更は3つとも、ディスクに書けてから返す
    pub fn add_section(&self, at_ms: u64, title: &str) -> Result<SectionReply, AppError> {
        self.ask(|reply| Request::AddSection {
            at_ms,
            title: title.to_owned(),
            reply,
        })
    }

    /// 録音中の「今の位置」に区切りを足す。`at_sample` は録れている音の長さ
    pub fn add_section_now(&self, at_sample: u64, title: &str) -> Result<SectionReply, AppError> {
        self.ask(|reply| Request::AddSectionNow {
            at_sample,
            title: title.to_owned(),
            reply,
        })
    }

    /// 区切りの候補を認めて、区切りにする
    pub fn accept_section_hint(&self, at_ms: u64) -> Result<SectionReply, AppError> {
        self.ask(|reply| Request::AcceptSectionHint { at_ms, reply })
    }

    /// 区切りの候補を断る。同じ所には、もう出さない
    pub fn decline_section_hint(&self, at_ms: u64) -> Result<u64, AppError> {
        self.ask(|reply| Request::DeclineSectionHint { at_ms, reply })
    }

    pub fn move_section(&self, id: &SectionId, at_ms: u64) -> Result<u64, AppError> {
        self.ask(|reply| Request::MoveSection {
            id: id.clone(),
            at_ms,
            reply,
        })
    }

    /// 一括修正を当てる。人が直した行と `excluded` の行は変わらない
    pub fn add_rule(
        &self,
        replacement: Replacement,
        excluded: Vec<SegmentId>,
    ) -> Result<CorrectionReply, AppError> {
        self.ask(|reply| Request::AddRule {
            replacement,
            excluded,
            reply,
        })
    }

    /// 一括修正を取り消す
    pub fn remove_rule(&self, id: &RuleId) -> Result<u64, AppError> {
        self.ask(|reply| Request::RemoveRule {
            id: id.clone(),
            reply,
        })
    }

    /// 人に頼まれて、辞書を当て直す
    pub fn use_dictionary(&self, entries: Vec<DictionaryEntry>) -> Result<ReapplyReply, AppError> {
        self.ask(|reply| Request::UseDictionary { entries, reply })
    }

    /// 辞書が変わったことを伝える。返事を待たない。
    ///
    /// 約束：反映するのは録音の途中だけ。録り終えた議事録は変えない（設計書 5.6）
    pub fn follow_dictionary(&self, entries: Vec<DictionaryEntry>) {
        let _ = self.requests.send(Request::FollowDictionary { entries });
    }

    /// 辞書の言葉を、聞き取りにも使うか。次に聞き取る行から効く。始めた時は使わない。返事を待たない
    pub fn listen_for_dictionary(&self, on: bool) {
        let _ = self.requests.send(Request::ListenForDictionary { on });
    }

    /// 人に頼まれて、今の辞書で聞き取りからやり直す。
    ///
    /// 約束：完了した議事録だけ。人が直した行は変えない。音声が読めなければ、何も変えずに断る
    pub fn relisten(&self, entries: Vec<DictionaryEntry>) -> Result<RelistenReply, AppError> {
        self.ask(|reply| Request::Relisten { entries, reply })
    }

    /// 議事録の写し。長い計算を、書き手を待たせずに行うために使う
    pub fn copy(&self) -> Result<SessionDoc, AppError> {
        self.look(|reply| Request::Copy { reply })
    }

    pub fn rename_section(&self, id: &SectionId, title: &str) -> Result<u64, AppError> {
        self.ask(|reply| Request::RenameSection {
            id: id.clone(),
            title: title.to_owned(),
            reply,
        })
    }

    pub fn remove_section(&self, id: &SectionId) -> Result<u64, AppError> {
        self.ask(|reply| Request::RemoveSection {
            id: id.clone(),
            reply,
        })
    }

    /// 自分のメモを足す。メモの変更は、どれもディスクに書けてから返す
    pub fn add_memo(&self, at_sample: u64, text: &str) -> Result<MemoReply, AppError> {
        self.ask(|reply| Request::AddMemo {
            at_sample,
            text: text.to_owned(),
            reply,
        })
    }

    pub fn remove_memo(&self, id: &MemoId) -> Result<u64, AppError> {
        self.ask(|reply| Request::RemoveMemo {
            id: id.clone(),
            reply,
        })
    }

    /// 題名と授業を変える。書き出したフォルダの名前は変えない（設計書 9.4）
    pub fn rename(
        &self,
        title: &str,
        course: Option<(CourseId, String)>,
    ) -> Result<SessionSummary, AppError> {
        self.ask(|reply| Request::Rename {
            title: title.to_owned(),
            course,
            reply,
        })
    }

    /// 完了した議事録を書き出し直す。`save_root` は、新しいフォルダが要る時だけ使う。
    ///
    /// 約束：外で変えられた議事録.md に上書きするのは `Overwrite` の時だけ
    pub fn export(
        &self,
        on_conflict: OnConflict,
        save_root: Option<PathBuf>,
    ) -> Result<ExportStatus, AppError> {
        self.ask(|reply| Request::Export {
            on_conflict,
            save_root,
            reply,
        })
    }

    pub fn saved_place(&self) -> Result<SavedPlace, AppError> {
        self.look(|reply| Request::Place { reply })
    }

    pub fn summary(&self) -> Result<SessionSummary, AppError> {
        self.look(|reply| Request::Summary { reply })
    }

    pub fn progress(&self) -> Result<Progress, AppError> {
        self.look(|reply| Request::Progress { reply })
    }

    /// 一時停止。残りの区切りを `append_segment` で送ってから呼ぶ
    pub fn pause(&self, recorded_samples: u64) -> Result<SessionSummary, AppError> {
        self.ask(|reply| Request::Pause {
            recorded: recorded_samples,
            reply,
        })
    }

    pub fn resume(&self) -> Result<SessionSummary, AppError> {
        self.ask(|reply| Request::Resume { reply })
    }

    /// マイクが消えた。残りの区切りを `append_segment` で送ってから呼ぶ
    pub fn interrupt(&self, recorded_samples: u64) -> Result<SessionSummary, AppError> {
        self.ask(|reply| Request::Interrupt {
            recorded: recorded_samples,
            reply,
        })
    }

    /// 取りこぼして無音で埋めた所を記録する。返事を待たない
    pub fn add_gap(&self, range: SampleRange, reason: &'static str) {
        let _ = self.requests.send(Request::AddGap { range, reason });
    }

    /// 録音を続けたまま、音の位置と今の実時刻の対応を記録する。返事を待たない
    pub fn mark_clock(&self, sample: u64) {
        let _ = self.requests.send(Request::MarkClock { sample });
    }

    /// 停止。`finalizing` になった時点で返る。残りの区切りを送ってから呼ぶ
    pub fn stop(&self, recorded_samples: u64) -> Result<SessionSummary, AppError> {
        self.ask(|reply| Request::Stop {
            recorded: recorded_samples,
            reply,
        })
    }

    pub fn view(&self) -> Result<SessionView, AppError> {
        self.look(|reply| Request::View { reply })
    }

    /// 次の認識待ちを受け取る。無ければ来るまで待つ。`SessionActor` が終わったら `None`
    pub(crate) fn next_job(&self) -> Option<AssignedJob> {
        let (reply, answer) = mpsc::channel();
        self.requests.send(Request::NextJob { reply }).ok()?;
        answer.recv().ok()
    }

    pub(crate) fn report_recognition(&self, report: RecognitionReport) {
        let _ = self.requests.send(Request::Recognized(report));
    }

    /// 話者係が次の行を受け取る。`done` は聞き終えた行の数。渡せる行が無ければ来るまで待つ。
    /// 書き手が終わったか、話者係を帰す時は `None`
    pub(crate) fn next_voice_job(&self, done: usize) -> Option<VoiceJob> {
        let (reply, answer) = mpsc::channel();
        self.requests
            .send(Request::NextVoice { done, reply })
            .ok()?;
        answer.recv().ok()
    }

    /// 話者係が行を読む直前に、開いた音声を受け取る。
    /// 書き手が終わったか、話者係を帰した後は `None`。
    ///
    /// 約束：受け取った音声は、この後で書き出しが済んで元のファイルが消えても、最後まで読める
    pub(crate) fn open_audio_for_voices(&self) -> Option<Result<AudioReader, StoreError>> {
        let (reply, answer) = mpsc::channel();
        self.requests
            .send(Request::OpenAudioForVoices { reply })
            .ok()?;
        answer.recv().ok()
    }

    pub(crate) fn report_voices(&self, turns: Vec<SpeakerTurn>, stage: SpeakerStage) {
        let _ = self.requests.send(Request::VoicesHeard { turns, stage });
    }

    pub(crate) fn voices_stopped(&self, why: String) {
        let _ = self.requests.send(Request::VoicesStopped(Some(why)));
    }

    /// 文を読む係が、次に読む本文を受け取る。無ければ来るまで待つ。
    /// 書き手が終わったか、係を帰す時は `None`
    pub(crate) fn next_text_job(&self) -> Option<TextJob> {
        let (reply, answer) = mpsc::channel();
        self.requests.send(Request::NextText { reply }).ok()?;
        answer.recv().ok()
    }

    pub(crate) fn report_text(&self, answer: TextAnswer) {
        let _ = self.requests.send(Request::TextRead(answer));
    }

    pub(crate) fn text_stopped(&self, why: String) {
        let _ = self.requests.send(Request::TextStopped(Some(why)));
    }

    fn look<T>(&self, build: impl FnOnce(Sender<T>) -> Request) -> Result<T, AppError> {
        let (reply, answer) = mpsc::channel();
        self.requests.send(build(reply)).map_err(|_| actor_gone())?;
        answer.recv().map_err(|_| actor_gone())
    }

    fn ask<T>(&self, build: impl FnOnce(Reply<T>) -> Request) -> Result<T, AppError> {
        let (reply, answer) = mpsc::channel();
        self.requests.send(build(reply)).map_err(|_| actor_gone())?;
        answer.recv().map_err(|_| actor_gone())?
    }
}

fn actor_gone() -> AppError {
    AppError {
        code: ErrorCode::Internal,
        message: "議事録の処理が止まっています。アプリを開き直してください".into(),
        retryable: false,
    }
}

/// 動いている `SessionActor`。`shutdown` で、残りを保存して終える
pub struct RunningSession {
    handle: SessionHandle,
    thread: JoinHandle<()>,
}

impl RunningSession {
    pub fn handle(&self) -> &SessionHandle {
        &self.handle
    }

    /// 溜まっている保存と議事録.md の書き直しを済ませて終える
    pub fn shutdown(self) {
        let _ = self.handle.requests.send(Request::Shutdown);
        let _ = self.thread.join();
    }
}

/// 議事録1件の書き手
pub struct SessionActor {
    doc: SessionDoc,
    repo: SessionRepo,
    settings: ActorSettings,
    ports: ActorPorts,
    own_requests: Sender<Request>,
    waiting_worker: Option<Sender<AssignedJob>>,
    has_voice_worker: bool,
    /// 行を待っている話者係と、聞き終えた行の数
    waiting_voices: Option<(usize, Sender<VoiceJob>)>,
    has_text_worker: bool,
    waiting_text: Option<Sender<TextJob>>,
    /// 文を読む係に渡してある材料の印と、「もう要らない」の印
    text_job: Option<(String, Arc<AtomicBool>)>,
    /// 最後に指紋を比べた時の番号と、その時に古いか無かったもの
    text_checked: Option<(u64, TextNeeds)>,
    /// 今の係に頼んでいるもの
    text_wanted: TextNeeds,
    section_method: SectionMethod,
    save_due: Option<Instant>,
    save_is_failing: bool,
    markdown_due: Option<Instant>,
    audio_export: Option<AudioExport>,
    /// 書き出し済みと記録できたら、作業用の音声を消す
    working_audio_is_spare: bool,
    last_backlog: (usize, bool),
    /// 辞書の言葉を、聞き取りにも使うか
    listens_for_dictionary: bool,
    /// 単語帳を使えないことを、もう知らせたか
    told_vocabulary_problem: bool,
    /// 聞き直しの失敗を、もう知らせたか。やり直すたびに、また知らせる
    told_relisten_failure: bool,
}

/// 文を読む係が途中で終わった時に、何ができなかったかの文
fn undone_reading(needs: TextNeeds) -> &'static str {
    if needs == TextNeeds::ONLY_QUOTES {
        return "区切りの代表文を選べませんでした。";
    }
    match (needs.highlights, needs.topic_turns) {
        (_, false) => "重要な発言を選べませんでした。",
        (false, true) => {
            "話の中身で区切りの候補を出せませんでした。間と言い回しの候補を出しています。"
        }
        (true, true) => {
            "重要な発言を選べず、話の中身で区切りの候補も出せませんでした（間と言い回しの候補を出しています）。"
        }
    }
}

/// 行に出す話者の文字と、その出どころ
type ShownLabel = Option<(String, SpeakerSource)>;

enum Changed {
    Segment(SegmentId),
    Session,
    /// 区切りや音声の場所など、画面が全体を取り直す必要があるもの
    Whole,
}

/// 別のスレッドで進めている音声の書き出し
struct AudioExport {
    folder: PathBuf,
    then: AfterAudio,
}

enum AfterAudio {
    /// 停止した後の仕上げの続き
    Finish,
    /// 完了した議事録の書き出し直し
    WriteAgain {
        overwrite: bool,
        reply: Option<Reply<ExportStatus>>,
    },
}

impl SessionActor {
    /// 書き手を始める。新しい議事録も、復旧した `finalizing` の議事録も、完了した議事録も渡せる。
    ///
    /// 約束：
    ///   - 始める前に一度保存する。保存できなければ始めない
    ///   - 完了していて書き出しが「待ち」のままなら（書き直す前に落ちた）、すぐに書き直す
    pub fn start(
        mut doc: SessionDoc,
        settings: ActorSettings,
        ports: ActorPorts,
    ) -> Result<RunningSession, StoreError> {
        doc.requeue_running();
        let repo = SessionRepo::new(&settings.session_folder);
        repo.save(&doc)?;
        let (requests, inbox) = mpsc::channel();
        let mut actor = Self {
            repo,
            ports,
            own_requests: requests.clone(),
            waiting_worker: None,
            has_voice_worker: false,
            waiting_voices: None,
            has_text_worker: false,
            waiting_text: None,
            text_job: None,
            text_checked: None,
            text_wanted: TextNeeds::default(),
            section_method: SectionMethod::default(),
            save_due: None,
            save_is_failing: false,
            markdown_due: None,
            audio_export: None,
            // 「書き出し済み」と記録した直後に落ちると、作業用の音声が残る。
            // 書き出した方が確かに使える時だけ、次の保存で消す
            working_audio_is_spare: playable_audio(&doc).is_some(),
            last_backlog: (0, false),
            listens_for_dictionary: false,
            told_vocabulary_problem: false,
            told_relisten_failure: false,
            settings,
            doc,
        };
        let session_folder = actor.settings.session_folder.clone();
        let thread = thread::Builder::new()
            .name("minutes-session".into())
            .spawn(move || actor.run(&inbox))
            .map_err(|source| StoreError::Io {
                action: "議事録の処理の開始",
                path: session_folder,
                source,
            })?;
        Ok(RunningSession {
            handle: SessionHandle { requests },
            thread,
        })
    }

    fn run(&mut self, inbox: &Receiver<Request>) {
        self.resume_export();
        loop {
            self.advance_finalizing();
            self.hand_out_job();
            self.hand_out_voice();
            self.hand_out_text();
            self.notify_backlog();
            let request = match self.next_deadline() {
                Some(due) => inbox.recv_timeout(due.saturating_duration_since(Instant::now())),
                None => inbox.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match request {
                Ok(Request::Shutdown) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(request) => self.handle(request),
                Err(RecvTimeoutError::Timeout) => {}
            }
            self.run_due_work();
        }
        self.drop_text_job();
        if self.markdown_due.take().is_some() {
            self.refresh_markdown();
        }
        if self.save_due.is_some() {
            self.save_now();
        }
    }

    fn handle(&mut self, request: Request) {
        match request {
            Request::AppendSegment { range, cut } => self.append_segment(range, cut),
            Request::Edit { id, text, reply } => {
                let now = self.ports.clock.now_rfc3339();
                let result = self.change_human(&id, |doc| doc.apply_human_edit(&id, &text, now));
                let _ = reply.send(result);
            }
            Request::Revert { id, reply } => {
                let _ = reply.send(self.change_human(&id, |doc| doc.revert_to_machine(&id)));
            }
            Request::Retry { id, reply } => {
                let result = self.doc.retry_recognition(&id).map_err(app_error);
                let result = result.and_then(|()| {
                    self.after_change(Changed::Segment(id.clone()));
                    self.segment_reply(&id)
                });
                let _ = reply.send(result);
            }
            Request::SetSpeaker { id, name, reply } => {
                let now = self.ports.clock.now_rfc3339();
                let result = self.change_human(&id, |doc| doc.set_speaker(&id, &name, now));
                let _ = reply.send(result);
            }
            Request::NameSpeaker { id, name, reply } => {
                let now = self.ports.clock.now_rfc3339();
                let result = self.change_whole(|doc| doc.name_speaker(&id, &name, now));
                let _ = reply.send(result);
            }
            Request::AddSection {
                at_ms,
                title,
                reply,
            } => {
                let add = |doc: &mut SessionDoc, id| doc.add_section(id, at_ms, &title);
                let _ = reply.send(self.add_section(add));
            }
            Request::AddSectionNow {
                at_sample,
                title,
                reply,
            } => {
                let add = |doc: &mut SessionDoc, id| doc.add_section_now(id, at_sample, &title);
                let _ = reply.send(self.add_section(add));
            }
            Request::AcceptSectionHint { at_ms, reply } => {
                let method = self.section_method;
                let add = |doc: &mut SessionDoc, id| doc.accept_section_hint(id, at_ms, method);
                let _ = reply.send(self.add_section(add));
            }
            Request::DeclineSectionHint { at_ms, reply } => {
                let method = self.section_method;
                let result = self.change_whole(|doc| {
                    doc.decline_section_hint(at_ms, method)
                        .map(|()| EditEffect::Changed)
                });
                let _ = reply.send(result);
            }
            Request::MoveSection { id, at_ms, reply } => {
                let _ = reply.send(self.change_whole(|doc| doc.move_section(&id, at_ms)));
            }
            Request::AddRule {
                replacement,
                excluded,
                reply,
            } => {
                let _ = reply.send(self.add_rule(&replacement, excluded));
            }
            Request::RemoveRule { id, reply } => {
                let result =
                    self.change_whole(|doc| doc.remove_rule(&id).map(|()| EditEffect::Changed));
                let _ = reply.send(result);
            }
            Request::UseDictionary { entries, reply } => {
                let _ = reply.send(self.use_dictionary(&entries));
            }
            Request::FollowDictionary { entries } => {
                if self.doc.state().is_open_for_recording() {
                    if let Err(error) = self.use_dictionary(&entries) {
                        self.alert(error, Severity::Warning);
                    }
                }
            }
            Request::ListenForDictionary { on } => self.listens_for_dictionary = on,
            Request::Relisten { entries, reply } => {
                let _ = reply.send(self.relisten(&entries));
            }
            Request::RenameSection { id, title, reply } => {
                let _ = reply.send(self.change_whole(|doc| doc.rename_section(&id, &title)));
            }
            Request::RemoveSection { id, reply } => {
                let result =
                    self.change_whole(|doc| doc.remove_section(&id).map(|()| EditEffect::Changed));
                let _ = reply.send(result);
            }
            Request::AddMemo {
                at_sample,
                text,
                reply,
            } => {
                let _ = reply.send(self.add_memo(at_sample, &text));
            }
            Request::RemoveMemo { id, reply } => {
                let result =
                    self.change_whole(|doc| doc.remove_memo(&id).map(|()| EditEffect::Changed));
                let _ = reply.send(result);
            }
            Request::Rename {
                title,
                course,
                reply,
            } => {
                let _ = reply.send(self.rename(&title, course));
            }
            Request::Export {
                on_conflict,
                save_root,
                reply,
            } => self.export_again(on_conflict, save_root, reply),
            Request::Place { reply } => {
                let _ = reply.send(SavedPlace::of(&self.doc));
            }
            Request::Summary { reply } => {
                let _ = reply.send(self.summary());
            }
            Request::Progress { reply } => {
                let _ = reply.send(Progress {
                    state: self.doc.state(),
                    has_pending_recognition: self.doc.has_pending_recognition(),
                    has_unsettled_speakers: self.doc.has_unsettled_speakers(),
                    has_voice_worker: self.has_voice_worker,
                    is_reading_text: self.text_needs().any(),
                    was_read: self.doc.auto_highlights().is_some()
                        || self.doc.topic_turns().is_some(),
                    was_quoted: self.doc.section_quotes().is_some(),
                });
            }
            Request::Pause { recorded, reply } => {
                let _ = reply.send(self.change_state(|doc| doc.pause(recorded)));
            }
            Request::Resume { reply } => {
                let now = self.ports.clock.now_rfc3339();
                let _ = reply.send(self.change_state(|doc| doc.resume(now)));
            }
            Request::Interrupt { recorded, reply } => {
                let _ = reply.send(self.change_state(|doc| doc.interrupt(recorded)));
            }
            Request::AddGap { range, reason } => {
                self.doc.add_gap(range, reason);
                self.after_change(Changed::Session);
            }
            Request::MarkClock { sample } => {
                let now = self.ports.clock.now_rfc3339();
                match self.doc.add_clock_mark(sample, now) {
                    Ok(()) => self.after_change(Changed::Session),
                    Err(error) => self.alert(app_error(error), Severity::Error),
                }
            }
            Request::Stop { recorded, reply } => {
                let _ = reply.send(self.change_state(|doc| doc.begin_finalizing(recorded)));
            }
            Request::View { reply } => {
                let can_play = playable_audio(&self.doc).is_some();
                let course = self.course_name();
                let mut view =
                    session_view(&self.doc, course, self.section_method, can_play, false);
                if self.has_voice_worker && self.doc.has_unsettled_speakers() {
                    view.speaker_progress = SpeakerProgress::Working;
                }
                let needs = self.text_needs();
                let has_highlights = self.doc.auto_highlights().is_some();
                if needs.highlights || (needs.section_quotes && has_highlights) {
                    view.text_progress = TextProgress::Working;
                }
                let _ = reply.send(view);
            }
            Request::Copy { reply } => {
                let _ = reply.send(self.doc.clone());
            }
            Request::NextJob { reply } => self.waiting_worker = Some(reply),
            Request::Recognized(report) => self.apply_report(report),
            Request::BeginVoices {
                model_sha256,
                reply,
            } => {
                let _ = reply.send(self.begin_voices(&model_sha256));
            }
            Request::NextVoice { done, reply } => {
                // 帰したはずの話者係には何も渡さない。返事の口を捨てると、係は終わる
                self.waiting_voices = self.has_voice_worker.then_some((done, reply));
            }
            Request::OpenAudioForVoices { reply } => {
                // 置き場所を替えるのも、作業用の音声を消すのも、この書き手だけ。
                // ここで開けば、開くまでの間に消えることがない
                if self.has_voice_worker {
                    let _ = reply.send(self.audio_place().open());
                }
            }
            Request::VoicesHeard { turns, stage } => self.apply_voices(turns, stage),
            Request::VoicesStopped(why) => self.voices_stopped(why),
            Request::UseSectionMethod(method) => {
                self.section_method = method;
                self.text_checked = None; // 出す候補が変わり、代表文を付ける所も変わる
            }
            Request::BeginText { wanted, reply } => {
                self.text_wanted = self.text_wanted.with(wanted);
                let is_new = !std::mem::replace(&mut self.has_text_worker, true);
                let _ = reply.send(is_new);
            }
            Request::NextText { reply } => {
                // 帰したはずの係には何も渡さない。返事の口を捨てると、係は終わる
                self.waiting_text = self.has_text_worker.then_some(reply);
            }
            Request::TextRead(answer) => self.apply_text(answer),
            Request::StopPicking => self.text_wanted.highlights = false,
            Request::TextStopped(why) => self.text_stopped(why),
            Request::ChooseHighlight { id, keep, reply } => {
                let now = self.ports.clock.now_rfc3339();
                let _ = reply.send(self.change_whole(|doc| doc.choose_highlight(&id, keep, now)));
            }
            Request::SaveFromAi {
                version,
                autos,
                names,
                reply,
            } => {
                let now = self.ports.clock.now_rfc3339();
                let mut used = None;
                let result = self.change_whole(|doc| {
                    if version_of(doc) != version {
                        return Ok(EditEffect::Unchanged);
                    }
                    let before = doc.rev();
                    used = Some(doc.apply_from_ai(autos, &names, &now)?);
                    Ok(if doc.rev() == before {
                        EditEffect::Unchanged
                    } else {
                        EditEffect::Changed
                    })
                });
                let _ = reply.send(result.map(|_| used));
            }
            Request::EditSummary { scope, text, reply } => {
                let now = self.ports.clock.now_rfc3339();
                let _ = reply.send(self.change_whole(|doc| doc.edit_summary(&scope, &text, now)));
            }
            Request::RevertSummary { scope, reply } => {
                let _ = reply.send(self.change_whole(|doc| doc.revert_summary(&scope)));
            }
            Request::AudioExported(result) => self.audio_exported(result),
            Request::Shutdown => {}
        }
    }

    // ---- 変更 ----

    fn append_segment(&mut self, range: SampleRange, cut: CutReason) {
        let result = SegmentId::new(self.ports.ids.next_id())
            .and_then(|id| self.doc.append_segment(id.clone(), range, cut).map(|()| id));
        match result {
            Ok(id) => self.after_change(Changed::Segment(id)),
            // 音は録れているので録音は止めない。気づけるように知らせる
            Err(error) => self.alert(app_error(error), Severity::Error),
        }
    }

    fn apply_report(&mut self, report: RecognitionReport) {
        let had_text = self
            .doc
            .segment(&report.segment_id)
            .is_some_and(|s| s.machine().is_some());
        let outcome = match report.result {
            Ok(recognition) => {
                let (vocabulary, plain_text) = match recognition.vocabulary {
                    VocabularyUse::Used { stamp, plain_text } => (Some(stamp), plain_text),
                    VocabularyUse::NotUsed => (None, None),
                    VocabularyUse::Unavailable(why) => {
                        self.tell_vocabulary_problem(&why);
                        (None, None)
                    }
                };
                if recognition.text.is_empty() {
                    RecognitionOutcome::NoSpeech
                } else {
                    RecognitionOutcome::Text(MachineText {
                        text: recognition.text,
                        engine: EngineStamp {
                            variant: report.engine.variant,
                            model_sha256: report.engine.model_sha256,
                            app_version: self.settings.app_version.clone(),
                            unknown: UnknownFields::new(),
                        },
                        recognized_at: self.ports.clock.now_rfc3339(),
                        plain_text,
                        vocabulary,
                        unknown: UnknownFields::new(),
                    })
                }
            }
            Err(code) => {
                if had_text {
                    self.tell_relisten_failure();
                }
                RecognitionOutcome::Failed {
                    code,
                    attempts: report.attempts,
                }
            }
        };
        match self.doc.apply_recognition(&report.segment_id, outcome) {
            Ok(()) => {
                self.after_change(Changed::Segment(report.segment_id));
                self.schedule_markdown();
            }
            Err(error) => self.alert(app_error(error), Severity::Error),
        }
    }

    fn tell_vocabulary_problem(&mut self, why: &str) {
        if !std::mem::replace(&mut self.told_vocabulary_problem, true) {
            self.warn(
                VOCABULARY_UNAVAILABLE_CODE,
                format!("辞書の言葉を聞き取りに使えないので、ふつうに聞き取っています。録音と文字起こしは続いています（{why}）"),
            );
        }
    }

    fn tell_relisten_failure(&mut self) {
        if !std::mem::replace(&mut self.told_relisten_failure, true) {
            self.warn(
                RELISTEN_FAILED_CODE,
                "聞き直せなかった行がありました。その行は、前の文字のままにしています".into(),
            );
        }
    }

    fn relisten(&mut self, entries: &[DictionaryEntry]) -> Result<RelistenReply, AppError> {
        if self.audio_export.is_some() {
            return Err(app_error(DomainError::InvalidState(
                "書き出しの途中です。終わってからやり直してください".into(),
            )));
        }
        // 音声が読めないまま待ちに戻すと、全部の行が失敗する
        self.audio_place().open().map_err(|e| AppError {
            code: ErrorCode::NotFound,
            message: format!("音声が読めないので、聞き取りをやり直せません。{e}"),
            retryable: false,
        })?;
        let now = self.ports.clock.now_rfc3339();
        let mut line_count = 0;
        let rev = self.change_whole(|doc| {
            line_count = doc.relisten(entries, now)?;
            Ok(EditEffect::Changed)
        })?;
        self.told_relisten_failure = false;
        Ok(RelistenReply { rev, line_count })
    }

    /// 1行の人の欄（文字・話者）の変更
    fn change_human(
        &mut self,
        id: &SegmentId,
        change: impl FnOnce(&mut SessionDoc) -> Result<EditEffect, DomainError>,
    ) -> Result<SegmentReply, AppError> {
        self.change_by_hand(&Changed::Segment(id.clone()), change)?;
        self.segment_reply(id)
    }

    /// 人の手による変更。写しに当てて保存し、書けた時だけ本物を入れ替える。
    ///
    /// 約束：「議事録.md はまだ古い」という印も同じ保存に入れる。別々に保存すると、
    /// 間で落ちた時に、次の起動で書き直しに気づけない
    fn change_by_hand(
        &mut self,
        changed: &Changed,
        change: impl FnOnce(&mut SessionDoc) -> Result<EditEffect, DomainError>,
    ) -> Result<(), AppError> {
        let mut edited = self.doc.clone();
        if change(&mut edited).map_err(app_error)? == EditEffect::Unchanged {
            return Ok(());
        }
        let mut marked = edited.clone();
        if can_rewrite_markdown(&marked)
            && matches!(marked.export().status, ExportStatus::Saved { .. })
        {
            marked.set_export(ExportState {
                status: ExportStatus::Pending,
                ..marked.export().clone()
            });
        }
        self.repo.save(&marked).map_err(|e| AppError {
            code: ErrorCode::StoreWriteFailed,
            message: format!("編集を保存できませんでした。もう一度保存してください。{e}"),
            retryable: true,
        })?;
        // 番号1つにつき知らせも1つ。編集の分と、印の分を順に出す
        self.doc = edited;
        self.saved();
        self.emit_change(changed);
        if marked.rev() != self.doc.rev() {
            self.doc = marked;
            self.emit_change(&Changed::Session);
        }
        self.schedule_markdown();
        Ok(())
    }

    /// 人の手による、画面が全体を取り直す変更。返すのは変更の後の番号
    fn change_whole(
        &mut self,
        change: impl FnOnce(&mut SessionDoc) -> Result<EditEffect, DomainError>,
    ) -> Result<u64, AppError> {
        self.change_by_hand(&Changed::Whole, change)?;
        Ok(self.doc.rev())
    }

    fn add_section(
        &mut self,
        add: impl FnOnce(&mut SessionDoc, SectionId) -> Result<(), DomainError>,
    ) -> Result<SectionReply, AppError> {
        let id = SectionId::new(self.ports.ids.next_id()).map_err(app_error)?;
        let rev = self.change_whole(|doc| add(doc, id.clone()).map(|()| EditEffect::Changed))?;
        Ok(SectionReply {
            id: id.to_string(),
            rev,
        })
    }

    fn add_memo(&mut self, at_sample: u64, text: &str) -> Result<MemoReply, AppError> {
        let id = MemoId::new(self.ports.ids.next_id()).map_err(app_error)?;
        let now = self.ports.clock.now_rfc3339();
        let rev = self.change_whole(|doc| {
            doc.add_memo(id.clone(), at_sample, text, now)
                .map(|()| EditEffect::Changed)
        })?;
        Ok(MemoReply {
            id: id.to_string(),
            rev,
        })
    }

    fn add_rule(
        &mut self,
        replacement: &Replacement,
        excluded: Vec<SegmentId>,
    ) -> Result<CorrectionReply, AppError> {
        let id = RuleId::new(self.ports.ids.next_id()).map_err(app_error)?;
        let now = self.ports.clock.now_rfc3339();
        // 確認画面を出した後に行が増えていても、実際に変わる数を返す
        let mut hits = preview(&self.doc, replacement).hits;
        hits.retain(|hit| excluded.iter().all(|id| id.as_str() != hit.segment_id));
        let rev = self.change_whole(|doc| {
            doc.add_rule(id.clone(), replacement, excluded, now)
                .map(|()| EditEffect::Changed)
        })?;
        Ok(CorrectionReply {
            rule_id: id.to_string(),
            rev,
            changed_lines: hits.len(),
            changed_places: hits.iter().map(|hit| hit.places).sum(),
        })
    }

    fn use_dictionary(&mut self, entries: &[DictionaryEntry]) -> Result<ReapplyReply, AppError> {
        let shown_texts = |doc: &SessionDoc| -> Vec<Option<String>> {
            let corrector = doc.corrector();
            let lines = doc.segments().iter();
            lines.map(|line| corrector.shown_text(line)).collect()
        };
        let before = shown_texts(&self.doc);
        let now = self.ports.clock.now_rfc3339();
        let rev = self.change_whole(|doc| Ok(doc.use_dictionary(entries, now)))?;
        let after = shown_texts(&self.doc);
        let changed_count = before.iter().zip(&after).filter(|(b, a)| b != a).count();
        Ok(ReapplyReply { rev, changed_count })
    }

    fn rename(
        &mut self,
        title: &str,
        course: Option<(CourseId, String)>,
    ) -> Result<SessionSummary, AppError> {
        let (course_id, course_name) = course.unzip();
        let previous = std::mem::replace(&mut self.settings.course_name, course_name);
        let result = self.change_by_hand(&Changed::Session, |doc| doc.rename(title, course_id));
        if result.is_err() {
            self.settings.course_name = previous;
        }
        result.map(|()| self.summary())
    }

    fn change_state(
        &mut self,
        change: impl FnOnce(&mut SessionDoc) -> Result<(), DomainError>,
    ) -> Result<SessionSummary, AppError> {
        change(&mut self.doc).map_err(app_error)?;
        self.save_then_tell();
        Ok(self.summary())
    }

    /// 録音の状態の変更。「止めた」「完了した」と知らせる前に、ディスクに残す
    fn save_then_tell(&mut self) {
        self.save_now();
        self.emit_change(&Changed::Session);
    }

    /// 認識・区切りの変更。知らせてから、1秒以内にまとめて保存する
    fn after_change(&mut self, changed: Changed) {
        self.save_due
            .get_or_insert_with(|| Instant::now() + SAVE_WITHIN);
        self.emit_change(&changed);
    }

    // ---- 認識係とのやり取り ----

    fn hand_out_job(&mut self) {
        // 書き出しの間は音声の置き場所が替わるので、終わるまで渡さない
        if self.audio_export.is_some() {
            return;
        }
        let Some(worker) = self.waiting_worker.take() else {
            return;
        };
        let Some(job) = self.doc.start_next_recognition() else {
            self.waiting_worker = Some(worker);
            return;
        };
        self.after_change(Changed::Segment(job.segment_id.clone()));
        let assigned = AssignedJob {
            segment_id: job.segment_id,
            range: job.range,
            audio: self.audio_place(),
            pace: match self.doc.state() {
                SessionState::Finalizing | SessionState::Ready => JobPace::CatchUp,
                _ => JobPace::Live,
            },
            // 渡す時の辞書から作るので、録音中に足した言葉は次の行から効く
            vocabulary: self
                .listens_for_dictionary
                .then(|| WordList::from_dictionary(self.doc.dictionary()))
                .flatten(),
        };
        if worker.send(assigned).is_err() {
            self.doc.requeue_running();
            self.after_change(Changed::Session);
        }
    }

    // ---- 話者係とのやり取り ----

    fn begin_voices(&mut self, model_sha256: &str) -> Result<u64, AppError> {
        if self.has_voice_worker {
            return Err(app_error(DomainError::InvalidState(
                "話者を分けている途中です".into(),
            )));
        }
        let effect = self.doc.begin_speakers(model_sha256).map_err(app_error)?;
        self.has_voice_worker = true;
        if effect == EditEffect::Changed {
            self.after_change(Changed::Whole);
        }
        Ok(self.doc.rev())
    }

    /// 聞き取りの待ちが無い時だけ、古い行から順に渡す（設計書 Phase 2 の 4.3節）
    fn hand_out_voice(&mut self) {
        // 保存を先に済ませるため、書き出しの間は新しい行を渡さない
        if self.audio_export.is_some() || self.doc.has_pending_recognition() {
            return;
        }
        let Some((done, worker)) = self.waiting_voices.take() else {
            return;
        };
        let job = match self.doc.segments().get(done) {
            Some(line) => VoiceJob::Line {
                range: line.range(),
                is_live: self.doc.state().is_open_for_recording(),
            },
            None if self.doc.state() == SessionState::Ready => VoiceJob::Settle,
            None => {
                self.waiting_voices = Some((done, worker));
                return;
            }
        };
        if worker.send(job).is_err() {
            self.has_voice_worker = false;
        }
    }

    /// 約束：人の欄には触れない。議事録.md の話者が変わる時だけ書き直す
    fn apply_voices(&mut self, turns: Vec<SpeakerTurn>, stage: SpeakerStage) {
        if !self.has_voice_worker {
            return;
        }
        self.has_voice_worker = stage == SpeakerStage::Provisional;
        let (shown, written) = self.speaker_labels();
        let model_sha256 = match self.doc.speakers_auto() {
            Some(auto) => auto.model_sha256.clone(),
            None => return,
        };
        match self.doc.apply_speakers(turns, stage, &model_sha256) {
            Ok(EditEffect::Changed) => {}
            Ok(EditEffect::Unchanged) => return,
            Err(error) => return self.alert(app_error(error), Severity::Error),
        }
        let (shown_now, written_now) = self.speaker_labels();
        let lines = self.doc.segments().iter().zip(shown.iter().zip(&shown_now));
        let mut changed = lines.filter(|(_, (before, now))| before != now);
        let changed = match (changed.next(), changed.next()) {
            _ if stage == SpeakerStage::Settled => Changed::Whole,
            (None, _) => Changed::Session,
            (Some((line, _)), None) => Changed::Segment(line.id().clone()),
            (Some(_), Some(_)) => Changed::Whole,
        };
        self.after_change(changed);
        if written != written_now {
            self.schedule_markdown();
        }
    }

    /// 全部の行の、画面に出す話者と、議事録.md に出す話者
    fn speaker_labels(&self) -> (Vec<ShownLabel>, Vec<ShownLabel>) {
        let book = self.doc.speaker_book();
        let label = |shown: Option<ShownSpeaker>| shown.map(|s| (s.label, s.source));
        let lines = self.doc.segments().iter();
        lines
            .map(|line| (label(book.shown(line)), label(book.written(line))))
            .unzip()
    }

    fn voices_stopped(&mut self, why: Option<String>) {
        self.waiting_voices = None;
        if !std::mem::replace(&mut self.has_voice_worker, false) {
            return;
        }
        if let Some(why) = why {
            self.warn(
                SPEAKERS_UNAVAILABLE_CODE,
                format!("{why}録音と文字起こしは、いつもどおり使えます"),
            );
        }
    }

    // ---- 文を読む係とのやり取り ----

    /// 文を読む係が、これから作るもの。止めて、聞き取りと話者の整理が済んだ議事録だけ
    fn text_needs(&mut self) -> TextNeeds {
        let is_ready =
            self.doc.state() == SessionState::Ready && !self.doc.has_pending_recognition();
        if !self.has_text_worker || !is_ready {
            return TextNeeds::default();
        }
        let rev = self.doc.rev();
        let lacking = match self.text_checked {
            Some((checked, lacking)) if checked == rev => lacking,
            _ => TextNeeds {
                highlights: !self.doc.has_fresh_highlights(),
                topic_turns: !self.doc.has_fresh_topic_turns(),
                section_quotes: !self.doc.has_fresh_section_quotes(self.section_method),
            },
        };
        self.text_checked = Some((rev, lacking));
        let wanted = self.text_wanted;
        let topic_turns = lacking.topic_turns
            && wanted.topic_turns
            && self.section_method == SectionMethod::Topic;
        TextNeeds {
            highlights: lacking.highlights && wanted.highlights,
            topic_turns,
            // 変わり目が見つかると候補の場所が変わるので、代表文はその後
            section_quotes: lacking.section_quotes && wanted.section_quotes && !topic_turns,
        }
    }

    /// 直している途中（議事録.md の書き直しを待っている間）は渡さず、手が止まってから渡す
    fn hand_out_text(&mut self) {
        if !self.has_text_worker {
            return;
        }
        let needs = self.text_needs();
        let is_needed = needs.any();
        if let Some((given, is_stale)) = &self.text_job {
            if !is_needed || *given != self.text_material().2 {
                is_stale.store(true, Ordering::Relaxed);
                self.text_job = None;
            }
        }
        let is_busy =
            self.audio_export.is_some() || self.has_voice_worker || self.markdown_due.is_some();
        if !is_needed || is_busy || self.text_job.is_some() {
            return;
        }
        let Some(worker) = self.waiting_text.take() else {
            return;
        };
        let (text, quote_places, mark) = self.text_material();
        let is_stale = Arc::new(AtomicBool::new(false));
        self.text_job = Some((mark, is_stale.clone()));
        let job = TextJob {
            text,
            quote_places,
            needs,
            is_stale,
        };
        if worker.send(job).is_err() {
            self.text_job = None;
            self.has_text_worker = false;
        }
    }

    /// 文を読む係に渡す材料と、それを見分ける印。印が変わったら、渡した仕事はもう古い
    fn text_material(&self) -> (TextToRead, QuotePlaces, String) {
        let text = self.doc.text_to_read();
        let places = self.doc.quote_places(self.section_method);
        let mark = format!("{} {}", text.source_hash, places.source_hash);
        (text, places, mark)
    }

    fn drop_text_job(&mut self) {
        if let Some((_, is_stale)) = self.text_job.take() {
            is_stale.store(true, Ordering::Relaxed);
        }
    }

    /// 約束：人の欄と本文には触れない。計算の間に本文が変わっていたら捨てる（新しい本文を渡し直す）
    fn apply_text(&mut self, answer: TextAnswer) {
        self.text_job = None;
        let needs = self.text_needs();
        let written = self.written_picks();
        let mut results = Vec::new();
        if let Some(turns) = answer.topic_turns.filter(|_| needs.topic_turns) {
            results.push(self.doc.apply_topic_turns(turns));
        }
        if let Some(picked) = answer.highlights.filter(|_| needs.highlights) {
            results.push(self.doc.apply_highlights(picked));
        }
        if let Some(quotes) = answer.section_quotes.filter(|_| needs.section_quotes) {
            let method = self.section_method;
            results.push(self.doc.apply_section_quotes(quotes, method));
        }
        if results.contains(&Ok(EditEffect::Changed)) {
            self.after_change(Changed::Whole);
        }
        // 区切りの候補は議事録.md に出ないので、書き直すのは、抜き出した文が変わった時だけ
        if self.written_picks() != written {
            self.schedule_markdown();
        }
        for result in results {
            match result {
                Ok(_) | Err(DomainError::InvalidState(_)) => {}
                Err(error) => return self.text_stopped(Some(format!("{error}。"))),
            }
        }
    }

    /// 議事録.md に出している、抜き出した文。重要な発言と、区切りの代表文
    fn written_picks(&self) -> (Vec<ShownHighlight>, Vec<(u64, Vec<String>)>) {
        let is_section = |at: u64| self.doc.sections().iter().any(|s| s.at_sample == at);
        let mut quotes = self.doc.shown_section_quotes();
        quotes.retain(|(at, _)| is_section(*at));
        (self.doc.shown_highlights(), quotes)
    }

    fn text_stopped(&mut self, why: Option<String>) {
        let needs = self.text_needs();
        self.waiting_text = None;
        self.text_wanted = TextNeeds::default();
        self.drop_text_job();
        if !std::mem::replace(&mut self.has_text_worker, false) {
            return;
        }
        if let Some(why) = why {
            self.warn(
                HIGHLIGHTS_UNAVAILABLE_CODE,
                format!(
                    "{}{why}議事録は、いつもどおり使えます",
                    undone_reading(needs)
                ),
            );
        }
    }

    fn notify_backlog(&mut self) {
        let (pending_count, pending_ms) = self.doc.recognition_backlog();
        let is_late = pending_ms > BACKLOG_NOTICE_MS;
        let (last_count, was_late) = self.last_backlog;
        if pending_count != last_count && (is_late || was_late) {
            self.ports.events.emit(CoreEvent::RecognitionBacklog {
                session_id: self.doc.id().to_string(),
                pending_count,
                pending_ms,
            });
        }
        self.last_backlog = (pending_count, is_late);
    }

    // ---- 仕上げ：残りの認識 → 音声.wav → 議事録.md ----

    fn advance_finalizing(&mut self) {
        if self.doc.state() != SessionState::Finalizing
            || self.doc.has_pending_recognition()
            || self.audio_export.is_some()
        {
            return;
        }
        let folder = match self.ensure_export_folder() {
            Ok(folder) => folder,
            Err(error) => return self.finish(export_failed(&error)),
        };
        if *self.doc.track().location() == AudioLocation::Working {
            self.start_audio_export(folder, AfterAudio::Finish);
            return;
        }
        let status = self.write_markdown_to(&folder, false);
        self.finish(status);
    }

    /// 書き出すフォルダを決める。前に決めてあれば、それを使う
    fn ensure_export_folder(&mut self) -> Result<PathBuf, StoreError> {
        if let Some(folder) = &self.doc.export().folder {
            return Ok(folder.clone());
        }
        let save_root = self.settings.save_root.clone();
        let status = self.doc.export().status.clone();
        self.claim_export_folder(save_root.as_deref(), status)
    }

    /// 書き出すフォルダを新しく決め、`status` と一緒に**記録してから**作る。
    /// 逆にすると、作った直後に落ちた時、書きかけのフォルダを忘れて2つ目を作ってしまう
    fn claim_export_folder(
        &mut self,
        save_root: Option<&Path>,
        status: ExportStatus,
    ) -> Result<PathBuf, StoreError> {
        let before = self.doc.export().clone();
        let result = self.create_export_folder(save_root, &mut |actor, folder| {
            actor.doc.set_export(ExportState {
                status: status.clone(),
                folder: Some(folder.to_owned()),
                ..actor.doc.export().clone()
            });
            actor.after_change(Changed::Session);
            actor.save_now();
        });
        if result.is_err() && self.doc.export().folder != before.folder {
            self.doc.set_export(before);
            self.after_change(Changed::Session);
            self.save_now();
        }
        result
    }

    /// この議事録のためのフォルダを、保存先に新しく作る
    fn create_export_folder(
        &mut self,
        save_root: Option<&Path>,
        before_create: &mut dyn FnMut(&mut Self, &Path),
    ) -> Result<PathBuf, StoreError> {
        let created_at =
            LocalMinute::from_rfc3339(self.doc.created_at()).map_err(|e| StoreError::Invalid {
                path: self.settings.session_folder.clone(),
                why: e.to_string(),
            })?;
        let base_name = folder_base_name(created_at, self.doc.title_for_folder());
        let save_root = save_root.ok_or(StoreError::NoSaveRoot)?;
        create_session_folder(save_root, &base_name, &mut |folder| {
            before_create(self, folder);
        })
    }

    fn audio_place(&self) -> AudioPlace {
        AudioPlace {
            session_folder: self.settings.session_folder.clone(),
            export_folder: self.doc.export().folder.clone(),
            location: self.doc.track().location().clone(),
        }
    }

    /// 音声の書き出しは長くかかるので別のスレッドで行い、終わったら依頼として受け取る
    fn start_audio_export(&mut self, folder: PathBuf, then: AfterAudio) {
        let source = self.audio_place();
        let requests = self.own_requests.clone();
        let target = folder.clone();
        self.audio_export = Some(AudioExport { folder, then });
        let started = thread::Builder::new()
            .name("minutes-audio-export".into())
            .spawn(move || {
                let result = source.open().and_then(|mut reader| {
                    // 場所を記録した直後に落ちていたら、まだ作れていない
                    if !target.exists() {
                        fs::create_dir(&target).at("保存先のフォルダ作成", &target)?;
                    }
                    export_wav(&mut reader, &target, AUDIO_NAME)
                });
                let _ = requests.send(Request::AudioExported(result));
            });
        if let Err(source) = started {
            self.audio_exported(Err(StoreError::Io {
                action: "音声の書き出しの開始",
                path: self.settings.session_folder.clone(),
                source,
            }));
        }
    }

    fn audio_exported(&mut self, result: Result<String, StoreError>) {
        let Some(AudioExport { folder, then }) = self.audio_export.take() else {
            return;
        };
        match (result, then) {
            (Ok(sha256), then) => {
                let was_working = *self.doc.track().location() == AudioLocation::Working;
                let location = AudioLocation::Exported {
                    file_name: AUDIO_NAME.into(),
                    sha256,
                };
                self.doc.record_exported_audio(folder.clone(), location);
                self.working_audio_is_spare |= was_working;
                self.after_change(Changed::Whole);
                self.save_now();
                // 仕上げの続き（議事録.md）は advance_finalizing が進める
                if let AfterAudio::WriteAgain { overwrite, reply } = then {
                    self.write_again(&folder, overwrite, reply);
                }
            }
            (Err(error), AfterAudio::Finish) => self.finish(export_failed(&error)),
            (Err(error), AfterAudio::WriteAgain { reply, .. }) => {
                self.answer_export(export_failed(&error), reply);
            }
        }
    }

    // ---- 完了した議事録の書き出し直し ----

    /// 前の起動で「待ち」のまま終わった書き出しを続ける
    fn resume_export(&mut self) {
        if self.doc.state() != SessionState::Ready
            || self.doc.export().status != ExportStatus::Pending
        {
            return;
        }
        let Some(folder) = self.doc.export().folder.clone() else {
            return self.set_export_status(export_failed(&StoreError::NoSaveRoot));
        };
        if *self.doc.track().location() == AudioLocation::Working {
            let then = AfterAudio::WriteAgain {
                overwrite: false,
                reply: None,
            };
            self.start_audio_export(folder, then);
        } else {
            self.markdown_due = Some(Instant::now());
        }
    }

    fn export_again(
        &mut self,
        on_conflict: OnConflict,
        save_root: Option<PathBuf>,
        reply: Reply<ExportStatus>,
    ) {
        if self.doc.state() != SessionState::Ready
            || self.audio_export.is_some()
            || self.doc.has_pending_recognition()
        {
            let _ = reply.send(Err(AppError {
                code: ErrorCode::InvalidState,
                message: "仕上げの途中です。終わってから書き出してください".into(),
                retryable: true,
            }));
            return;
        }
        let is_working = *self.doc.track().location() == AudioLocation::Working;
        let current = self.doc.export().folder.clone();
        let usable = current.clone().filter(|folder| folder.is_dir());
        let folder = match (on_conflict, usable, current) {
            (OnConflict::Ask | OnConflict::Overwrite, Some(folder), _) => Ok((folder, false)),
            // 音声がもうアプリの中に無いのに、黙って別の場所へ文字だけ書かない
            (OnConflict::Ask | OnConflict::Overwrite, None, Some(gone)) if !is_working => {
                Err(StoreError::ExportFolderGone(gone))
            }
            // 途中で落ちても次の起動で続けられるよう、行き先と「待ち」を先に記録する
            _ if is_working => self
                .claim_export_folder(save_root.as_deref(), ExportStatus::Pending)
                .map(|folder| (folder, true)),
            _ => self
                .create_export_folder(save_root.as_deref(), &mut |_, _| {})
                .map(|folder| (folder, true)),
        };
        let (folder, is_new) = match folder {
            Ok(folder) => folder,
            Err(error) => return self.answer_export(export_failed(&error), Some(reply)),
        };
        let then = AfterAudio::WriteAgain {
            overwrite: on_conflict == OnConflict::Overwrite,
            reply: Some(reply),
        };
        if is_working {
            if !is_new {
                self.doc.set_export(ExportState {
                    status: ExportStatus::Pending,
                    ..self.doc.export().clone()
                });
                self.save_then_tell();
            }
            self.start_audio_export(folder, then);
        } else if is_new && playable_audio(&self.doc).is_some() {
            self.start_audio_export(folder, then);
        } else {
            if is_new {
                // 音声が見つからないので、文字だけを新しいフォルダへ書く
                self.doc
                    .record_exported_audio(folder.clone(), AudioLocation::Missing);
                self.after_change(Changed::Whole);
            }
            if let AfterAudio::WriteAgain { overwrite, reply } = then {
                self.write_again(&folder, overwrite, reply);
            }
        }
    }

    fn write_again(&mut self, folder: &Path, overwrite: bool, reply: Option<Reply<ExportStatus>>) {
        self.markdown_due = None;
        let status = self.write_markdown_to(folder, overwrite);
        self.answer_export(status, reply);
    }

    fn answer_export(&mut self, status: ExportStatus, reply: Option<Reply<ExportStatus>>) {
        self.set_export_status(status.clone());
        if let Some(reply) = reply {
            let _ = reply.send(Ok(status));
        }
    }

    fn finish(&mut self, status: ExportStatus) {
        if self.doc.finish(status).is_ok() {
            // 全部の行がそろったので、画面に全体（区切りの候補を含む）を取り直させる
            self.save_now();
            self.emit_change(&Changed::Whole);
        }
    }

    /// 議事録.md を書く。外で書き換えられていたら、人が「上書き」を選んだ時だけ書く（P6）
    fn write_markdown_to(&mut self, folder: &Path, overwrite: bool) -> ExportStatus {
        let shown_folder = folder.display().to_string();
        let on_disk = match inspect_markdown(folder, self.doc.export()) {
            Ok(MarkdownOnDisk::ChangedOutside) if !overwrite => {
                return ExportStatus::Conflict {
                    folder: shown_folder,
                }
            }
            Ok(on_disk) => on_disk,
            Err(error) => return export_failed(&error),
        };
        let markdown = render_markdown(&self.doc, self.course_name());
        let plan = plan_markdown_write(self.doc.export(), &on_disk, &markdown);
        if plan != *self.doc.export() {
            self.doc.set_export(plan);
            self.after_change(Changed::Session);
        }
        // 記録を先に保存する。保存できないまま書くと、次に「外で変更された」と誤る
        if !self.save_now() {
            return ExportStatus::Failed {
                error: AppError {
                    code: ErrorCode::StoreWriteFailed,
                    message: "アプリ内の記録を保存できないため、議事録.md を書いていません。ディスクの空きを確かめてください".into(),
                    retryable: true,
                },
            };
        }
        match write_markdown(folder, &markdown) {
            Ok(()) => ExportStatus::Saved {
                folder: shown_folder,
                at: self.ports.clock.now_rfc3339(),
            },
            Err(error) => export_failed(&error),
        }
    }

    // ---- 完了した後の議事録.md の書き直し ----

    fn schedule_markdown(&mut self) {
        if !can_rewrite_markdown(&self.doc) {
            return;
        }
        self.markdown_due = Some(Instant::now() + MARKDOWN_QUIET);
        if matches!(self.doc.export().status, ExportStatus::Saved { .. }) {
            self.set_export_status(ExportStatus::Pending);
        }
    }

    fn refresh_markdown(&mut self) {
        let Some(folder) = self.doc.export().folder.clone() else {
            return;
        };
        let status = self.write_markdown_to(&folder, false);
        self.set_export_status(status);
    }

    fn set_export_status(&mut self, status: ExportStatus) {
        if self.doc.export().status == status {
            return;
        }
        self.doc.set_export(ExportState {
            status,
            ..self.doc.export().clone()
        });
        self.save_then_tell();
    }

    // ---- 保存 ----

    fn next_deadline(&self) -> Option<Instant> {
        self.save_due.into_iter().chain(self.markdown_due).min()
    }

    fn run_due_work(&mut self) {
        let now = Instant::now();
        if self.markdown_due.is_some_and(|due| due <= now) {
            self.markdown_due = None;
            self.refresh_markdown();
        }
        if self.save_due.is_some_and(|due| due <= now) {
            self.save_now();
        }
    }

    /// 保存する。失敗したらメモリに保ったまま、5秒後にやり直す
    fn save_now(&mut self) -> bool {
        match self.repo.save(&self.doc) {
            Ok(()) => {
                self.saved();
                true
            }
            Err(error) => {
                self.save_due = Some(Instant::now() + SAVE_RETRY);
                if !std::mem::replace(&mut self.save_is_failing, true) {
                    self.alert(
                        AppError {
                            code: ErrorCode::StoreWriteFailed,
                            message: format!(
                                "まだ保存できていません。5秒ごとにやり直します。{error}"
                            ),
                            retryable: true,
                        },
                        Severity::Error,
                    );
                }
                false
            }
        }
    }

    fn saved(&mut self) {
        self.save_due = None;
        if std::mem::replace(&mut self.save_is_failing, false) {
            // 仮の動き：「まだ保存できていません」を画面から消せるようにする
            self.ports.events.emit(CoreEvent::Alert {
                code: STORE_SAVED_CODE.into(),
                message: "保存できるようになり、溜まっていた分も保存しました".into(),
                severity: Severity::Info,
                session_id: Some(self.doc.id().to_string()),
            });
        }
        // 「書き出し済み」がディスクに残った後で、最後に作業用の音声を消す
        if self.working_audio_is_spare {
            let working = self.settings.session_folder.join(WORKING_AUDIO_NAME);
            match fs::remove_file(&working) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => {} // 次の保存の時にまた試す
                _ => self.working_audio_is_spare = false,
            }
        }
    }

    // ---- 知らせ ----

    fn emit_change(&self, changed: &Changed) {
        let session_id = self.doc.id().to_string();
        let rev = self.doc.rev();
        let segment = match changed {
            Changed::Segment(id) => self.doc.segment(id),
            Changed::Session | Changed::Whole => None,
        };
        self.ports.events.emit(match segment {
            Some(segment) => CoreEvent::SegmentUpserted {
                session_id,
                rev,
                segment: segment_view(&self.doc, segment),
            },
            None => CoreEvent::SessionUpdated {
                session_id,
                rev,
                summary: self.summary(),
                reload: matches!(changed, Changed::Whole),
            },
        });
    }

    fn alert(&self, error: AppError, severity: Severity) {
        self.ports.events.emit(CoreEvent::alert(
            error,
            severity,
            Some(self.doc.id().to_string()),
        ));
    }

    fn warn(&self, code: &str, message: String) {
        self.ports.events.emit(CoreEvent::Alert {
            code: code.into(),
            message,
            severity: Severity::Warning,
            session_id: Some(self.doc.id().to_string()),
        });
    }

    fn segment_reply(&self, id: &SegmentId) -> Result<SegmentReply, AppError> {
        let segment = self
            .doc
            .segment(id)
            .ok_or_else(|| app_error(DomainError::NotFound(format!("行 {id}"))))?;
        Ok(SegmentReply {
            segment: segment_view(&self.doc, segment),
            rev: self.doc.rev(),
        })
    }

    fn summary(&self) -> SessionSummary {
        session_summary(&self.doc, self.course_name())
    }

    fn course_name(&self) -> Option<&str> {
        self.settings.course_name.as_deref()
    }
}

/// 完了していて、書き直す場所があるか。作業用の音声が残る間は、書き出しそのものがやり直しになる
fn can_rewrite_markdown(doc: &SessionDoc) -> bool {
    doc.state() == SessionState::Ready
        && doc.export().folder.is_some()
        && *doc.track().location() != AudioLocation::Working
}

pub(crate) fn app_error(error: DomainError) -> AppError {
    AppError {
        code: match &error {
            DomainError::NotFound(_) => ErrorCode::NotFound,
            DomainError::InvalidState(_) => ErrorCode::InvalidState,
            DomainError::InvalidInput(_) => ErrorCode::InvalidInput,
        },
        message: error.to_string(),
        retryable: false,
    }
}

fn export_failed(error: &StoreError) -> ExportStatus {
    ExportStatus::Failed {
        error: AppError {
            code: ErrorCode::ExportFailed,
            message: format!(
                "保存先へ書き出せませんでした。音声と文字はアプリの中に残っています。{error}"
            ),
            retryable: true,
        },
    }
}
