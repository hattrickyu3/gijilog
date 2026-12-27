//! 使えるモデルの一覧（設計書 2.1・8.2）。中身は third-party-notices/model.txt と同じ値。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "export-types", derive(ts_rs::TS), ts(export))]
pub enum ModelVariant {
    /// 標準（約168MB）
    #[default]
    Ternary,
    /// 高精度（約323MB）
    Q4,
}

impl ModelVariant {
    /// 記録に残す短い名前
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ternary => "ternary",
            Self::Q4 => "q4",
        }
    }
}

/// 取得して使うファイル1つ。聞き取りのモデルと、声を聞き分けるモデルに共通
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KnownFile {
    pub file_name: &'static str,
    pub bytes: u64,
    pub sha256: &'static str,
}

/// 公開されている聞き取りのモデル1つ
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KnownModel {
    pub variant: ModelVariant,
    pub file_name: &'static str,
    pub bytes: u64,
    pub sha256: &'static str,
}

impl KnownModel {
    pub const fn file(&self) -> KnownFile {
        KnownFile {
            file_name: self.file_name,
            bytes: self.bytes,
            sha256: self.sha256,
        }
    }
}

/// 声を聞き分けるモデル（ReDimNet2-B6、約51MB）。聞き取りのモデルとは別で、無くても録音はできる
pub const SPEAKER_MODEL: KnownFile = KnownFile {
    file_name: "speaker.onnx",
    bytes: 51_206_672,
    sha256: "f7d34d354a5e6d00b55be8d5eba4fc1cc923a518ab068669d45264cdec10e74a",
};

/// 文を読むモデル（NexteraBERT v2 日英版の一番小さいもの、合わせて約132MB）。重みと、語の表。
/// 重要な発言を選ぶのに使う。無くても録音はできる
pub const TEXT_MODEL: [KnownFile; 2] = [
    KnownFile {
        file_name: "nexterabert-v2-jaen-extratiny.safetensors",
        bytes: 125_892_904,
        sha256: "d69da37ca812f8abd60cb889adaa8d4a87d6b0805524ddb08f323e057b990aac",
    },
    KnownFile {
        file_name: "nexterabert-v2-jaen-extratiny.tokenizer.json",
        bytes: 6_276_955,
        sha256: "bf110a740c20a40bf766e1caca1f755880834c3a980ea71760a8ceb109b3f9b7",
    },
];

pub const KNOWN_MODELS: &[KnownModel] = &[
    KnownModel {
        variant: ModelVariant::Ternary,
        file_name: "haas-ja-ternary.safetensors",
        bytes: 176_211_094,
        sha256: "7336e3c5430803d504587f0365b16488f444116f6c6b8f087c57ceb62f0ab1c7",
    },
    KnownModel {
        variant: ModelVariant::Q4,
        file_name: "haas-ja-q4.safetensors",
        bytes: 338_528_822,
        sha256: "559901173f1b651fea2d6c776d3eef2b1b69a857b7a31cb7043a38c05c62443f",
    },
];
