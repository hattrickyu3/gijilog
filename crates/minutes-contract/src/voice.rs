//! 声を聞き分ける部品と、議事録の部品の間の差し込み口（設計書 Phase 2 の 4.2節）。

/// 1回に渡す音の長さ（16kHz・1ch で3秒ちょうど）
pub const VOICE_WINDOW_SAMPLES: usize = 48_000;

/// 聞いた窓1つの答え。声の特徴や似かたの数字は含めない（P7）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeardVoice {
    /// 何番のまとまりか。0から始まり、最初に出てきた順
    pub group: usize,
    /// まとまりのほかの窓と、よく似ているか。1つだけのまとまりは `false`
    pub is_close: bool,
}

/// この音からは、声の特徴を作れなかった
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoiceUnusable;

/// 1つの録音の声を覚えて、似た声をまとめる係。
///
/// 約束：
///   - 覚えるのは声の特徴だけ。渡された音は残さない
///   - 声の特徴を返す口は無い。覚えた分は、この係を捨てると消える（P7）
pub trait SpeakerEngine: Send {
    /// 3秒の音を1つ覚える。失敗したら、何も覚えない
    fn remember(&mut self, window: &[f32; VOICE_WINDOW_SAMPLES]) -> Result<(), VoiceUnusable>;

    /// 覚えた順の答え。返す数は、覚えた数と同じ
    fn group(&self) -> Vec<HeardVoice>;
}
