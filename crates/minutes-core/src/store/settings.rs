//! 設定（`settings.json`、設計書 7.2・9.1）。

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Deserializer, Serialize};

use super::atomic::replace_file;
use super::{IoContext, StoreError};
use crate::domain::section_hint::SectionMethod;
use crate::domain::UnknownFields;
use crate::engine::catalog::ModelVariant;

const MAX_THREADS: usize = minutes_contract::MAX_THREADS;

/// 録音中の認識に使うスレッドの数。数は1〜64
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(try_from = "RawThreads", into = "RawThreads")]
pub enum RecordingThreads {
    #[default]
    Auto,
    Fixed(usize),
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum RawThreads {
    Count(usize),
    Word(String),
}

impl TryFrom<RawThreads> for RecordingThreads {
    type Error = String;
    fn try_from(raw: RawThreads) -> Result<Self, String> {
        match raw {
            RawThreads::Count(n) => {
                minutes_contract::ValidatedThreads::new(n).map(|n| Self::Fixed(n.value()))
            }
            RawThreads::Word(word) if word == "auto" => Ok(Self::Auto),
            RawThreads::Word(_) => Err(format!("スレッド数は1〜{MAX_THREADS}か auto です")),
        }
    }
}

impl From<RecordingThreads> for RawThreads {
    fn from(threads: RecordingThreads) -> Self {
        match threads {
            RecordingThreads::Auto => Self::Word("auto".into()),
            RecordingThreads::Fixed(n) => Self::Count(n),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub struct Settings {
    /// 保存先。検査に通ったものだけが入る
    pub save_root: Option<String>,
    pub model_variant: ModelVariant,
    /// null は Windows の既定
    pub mic_device_id: Option<String>,
    #[cfg_attr(feature = "export-types", ts(type = "number | \"auto\""))]
    pub recording_threads: RecordingThreads,
    /// 辞書の言葉を、聞き取りにも使うか（語彙ブースト）。初めは使わない（設計書 U-27）
    pub dictionary_in_recognition: bool,
    /// 声の似かたで話者を分けるか。初めからオンだが、モデルを取得するまでは動かない
    pub separate_speakers: bool,
    /// 録り終えた後に、重要な発言を自動で選ぶか。初めからオンだが、モデルを取得するまでは動かない
    pub pick_highlights: bool,
    /// 区切りの候補の選び方。初めは話の中身。モデルを取得するまでは「間と言い回し」で動く
    pub section_method: SectionMethod,
    /// つないだ AI に、議事録を読ませて要約を書かせるか。初めはオフ。
    /// 説明の窓を通すため、`SettingsPatch` では変えられない（`MinutesService::set_ai_link`）
    pub ai_link: bool,
    /// つないだ相手。画面へは `ai_link_view` で渡す
    #[cfg_attr(feature = "export-types", ts(skip))]
    pub ai_peers: Vec<AiPeer>,
    #[serde(flatten)]
    #[cfg_attr(feature = "export-types", ts(skip))]
    pub unknown: UnknownFields,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            save_root: None,
            model_variant: ModelVariant::default(),
            mic_device_id: None,
            recording_threads: RecordingThreads::default(),
            dictionary_in_recognition: false,
            separate_speakers: true,
            pick_highlights: true,
            section_method: SectionMethod::default(),
            ai_link: false,
            ai_peers: Vec::new(),
            unknown: UnknownFields::new(),
        }
    }
}

/// つなぐ相手の種類。どのボタンでつないだかで決まる。製品の名前は入れない（決定 U-45）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub enum AiPeerKind {
    Desktop,
    Command,
    Other,
}

impl AiPeerKind {
    /// 画面・議事録.md・読まれた記録に出す名前
    pub fn name(self) -> &'static str {
        match self {
            Self::Desktop => "デスクトップの AI アプリ",
            Self::Command => "コマンドで使う AI",
            Self::Other => "ほかの AI",
        }
    }
}

/// つないだ相手1つ
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiPeer {
    pub kind: AiPeerKind,
    /// 合い札の SHA-256。合い札そのものは持たない
    pub pass_sha256: String,
    pub connected_at: String,
}

/// 設定の変更。無い項目は変えない
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
#[cfg_attr(
    feature = "export-types",
    derive(ts_rs::TS),
    ts(export, optional_fields)
)]
pub struct SettingsPatch {
    /// `null` を渡すと Windows の既定に戻す
    #[serde(deserialize_with = "present")]
    #[cfg_attr(feature = "export-types", ts(type = "string | null", optional))]
    pub mic_device_id: Option<Option<String>>,
    #[cfg_attr(feature = "export-types", ts(type = "number | \"auto\"", optional))]
    pub recording_threads: Option<RecordingThreads>,
    pub dictionary_in_recognition: Option<bool>,
    pub separate_speakers: Option<bool>,
    pub pick_highlights: Option<bool>,
    pub section_method: Option<SectionMethod>,
}

/// 「項目が無い」と「項目が null」を分ける
fn present<'de, D: Deserializer<'de>>(raw: D) -> Result<Option<Option<String>>, D::Error> {
    Option::deserialize(raw).map(Some)
}

impl Settings {
    /// 変更を当てた新しい設定を返す
    pub fn with(&self, patch: SettingsPatch) -> Self {
        Self {
            mic_device_id: patch
                .mic_device_id
                .unwrap_or_else(|| self.mic_device_id.clone()),
            recording_threads: patch.recording_threads.unwrap_or(self.recording_threads),
            dictionary_in_recognition: patch
                .dictionary_in_recognition
                .unwrap_or(self.dictionary_in_recognition),
            separate_speakers: patch.separate_speakers.unwrap_or(self.separate_speakers),
            pick_highlights: patch.pick_highlights.unwrap_or(self.pick_highlights),
            section_method: patch.section_method.unwrap_or(self.section_method),
            ..self.clone()
        }
    }
}

#[derive(Debug, Clone)]
pub struct SettingsStore {
    path: PathBuf,
}

impl SettingsStore {
    pub fn new(data_folder: &Path) -> Self {
        Self {
            path: data_folder.join("settings.json"),
        }
    }

    /// 無ければ既定の設定。読めない時は `.broken` を付けて残し、既定の設定で始める
    pub fn load(&self) -> Result<Settings, StoreError> {
        let bytes = match fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Settings::default()),
            Err(e) => return Err(e).at("設定の読み込み", &self.path),
        };
        match serde_json::from_slice(&bytes) {
            Ok(settings) => Ok(settings),
            Err(_) => {
                let kept = self.path.with_extension("json.broken");
                fs::rename(&self.path, &kept).at("壊れた設定の取り置き", &self.path)?;
                Ok(Settings::default())
            }
        }
    }

    pub fn save(&self, settings: &Settings) -> Result<(), StoreError> {
        let bytes = serde_json::to_vec_pretty(settings).map_err(|e| StoreError::Invalid {
            path: self.path.clone(),
            why: e.to_string(),
        })?;
        replace_file(&self.path, &self.path.with_extension("json.tmp"), &bytes)
            .at("設定の保存", &self.path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_patch_changes_only_what_it_names() {
        let settings = Settings {
            mic_device_id: Some("a".into()),
            ..Settings::default()
        };
        let patch = |json| serde_json::from_str::<SettingsPatch>(json);
        assert_eq!(settings.with(patch("{}").unwrap()), settings);
        let cleared = settings.with(patch(r#"{"micDeviceId":null}"#).unwrap());
        assert_eq!(cleared.mic_device_id, None);
        let threads = settings.with(patch(r#"{"recordingThreads":64}"#).unwrap());
        assert_eq!(threads.recording_threads, RecordingThreads::Fixed(64));
        assert_eq!(threads.mic_device_id, settings.mic_device_id);
        assert!(!threads.dictionary_in_recognition, "初めは使わない");
        let on = settings.with(patch(r#"{"dictionaryInRecognition":true}"#).unwrap());
        assert!(on.dictionary_in_recognition);
        assert!(on.with(patch("{}").unwrap()).dictionary_in_recognition);
        assert!(settings.separate_speakers, "初めはオン");
        let off = settings.with(patch(r#"{"separateSpeakers":false}"#).unwrap());
        assert!(!off.with(patch("{}").unwrap()).separate_speakers);
        // この項目が無かった頃の設定も読める
        let old = serde_json::from_str::<Settings>(r#"{"micDeviceId":null}"#).unwrap();
        assert!(old.separate_speakers && old.pick_highlights);
        assert_eq!(old.section_method, SectionMethod::Topic, "初めは話の中身");
        assert!(!old.ai_link && old.ai_peers.is_empty(), "初めはオフ");
        let pauses = settings.with(patch(r#"{"sectionMethod":"pauses"}"#).unwrap());
        assert_eq!(pauses.section_method, SectionMethod::Pauses);
        assert_eq!(pauses.with(patch("{}").unwrap()), pauses);
        for bad in [
            r#"{"recordingThreads":0}"#,
            r#"{"recordingThreads":65}"#,
            r#"{"recordingThreads":"fast"}"#,
            r#"{"sectionMethod":"both"}"#,
            r#"{"saveRoot":"C:\\"}"#,
            // 説明の窓を通さずには、オンにできない
            r#"{"aiLink":true}"#,
        ] {
            assert!(patch(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn settings_survive_a_round_trip_with_unknown_fields() {
        let json = r#"{"saveRoot":"C:\\議事録","modelVariant":"q4","micDeviceId":null,"recordingThreads":"auto","dictionaryInRecognition":true,"separateSpeakers":false,"pickHighlights":false,"sectionMethod":"pauses","aiLink":true,"aiPeers":[{"kind":"desktop","passSha256":"ab","connectedAt":"2026-12-27T10:00:00+09:00"}],"theme":"dark"}"#;
        let settings: Settings = serde_json::from_str(json).unwrap();
        let again = serde_json::to_value(&settings).unwrap();
        assert_eq!(
            again,
            serde_json::from_str::<serde_json::Value>(json).unwrap()
        );
    }
}
