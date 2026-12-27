//! 要約を書いた相手の、画面に出す名前。

/// 要約を書いた相手が、つないだ AI だという印（`AutoSummary::provider`）
pub const LINKED_AI: &str = "mcp";

/// 前の版で要約を頼めた会社。記録にある名前と、画面に出す名前
const COMPANIES: [(&str, &str); 2] = [("anthropic", "Anthropic"), ("google", "Google")];

/// 前の版で要約を頼めたモデル。記録にある名前と、画面に出す名前
const MODELS: [(&str, &str); 6] = [
    ("claude-haiku-5-5", "Claude Haiku 5.5"),
    ("gemini-3.1-flash-lite", "Gemini 3.1 Flash-Lite"),
    ("gemini-3.5-flash-lite", "Gemini 3.5 Flash-Lite"),
    ("gemini-4-hydrogen", "Gemini 4 Hydrogen"),
    ("claude-sonnet-5-6", "Claude Sonnet 5.6"),
    ("claude-opus-5-6", "Claude Opus 5.6"),
];

/// 要約を書いた相手の、画面に出す（会社, 名前）。つないだ AI は相手の種類だけなので、会社は無い
pub fn writer_names(provider: &str, model: &str) -> (Option<String>, String) {
    if provider == LINKED_AI {
        return (None, model.to_owned());
    }
    let (company, name) = ai_names(provider, model);
    (Some(company), name)
}

/// 前の版の記録から、画面に出す（会社, モデル）の名前を引く。表に無ければ、記録のまま出す
pub fn ai_names(provider: &str, model: &str) -> (String, String) {
    let shown = |table: &[(&str, &str)], written: &str| {
        let known = table.iter().find(|(id, _)| *id == written);
        known.map_or(written, |(_, name)| name).to_owned()
    };
    (shown(&COMPANIES, provider), shown(&MODELS, model))
}
