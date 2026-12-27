//! 文を調べる部品と、議事録の部品の間の差し込み口（設計書 Phase 2 の 7.2節）。

/// この文は、数字の列にできなかった
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextUnusable;

/// 文を、意味の近さを比べるための数字の列にする係。
///
/// 約束：
///   - 返す列の長さは、いつも同じ
///   - 文を保存せず、外へ渡さない。計算が終わると残らない
///   - 1回の呼び出しは文1つぶん。だから、呼ぶ側は文の切れ目でいつでも止められる
pub trait TextEncoder: Send {
    fn encode(&mut self, sentence: &str) -> Result<Vec<f32>, TextUnusable>;
}
