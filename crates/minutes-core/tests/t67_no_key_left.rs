//! T-67：自分の鍵で外の AI へ送る仕組みが、どこにも残っていない。
//! その仕組みで作った前の議事録は、前と同じに見えて、保存し直しても変わらない。
mod common;

use std::path::{Path, PathBuf};

use common::recording::{quick_timings, FakeMics, Studio};
use common::{doc_with_lines, finished, NOW};
use minutes_core::domain::summary::SummaryScope;
use serde_json::{json, Value};

/// 残っていてはいけない言葉。この試験の中には、つなげた形では書かない
const REMOVED: [&str; 5] = [
    concat!("minutes-llm", "-remote"),
    concat!("Outside", "Ai"),
    concat!("llm", "_key"),
    concat!("api.anthropic", ".com"),
    concat!("generativelanguage", ".googleapis.com"),
];

fn files_under(path: &Path, found: &mut Vec<PathBuf>) {
    if path.is_file() {
        found.push(path.to_owned());
        return;
    }
    for entry in std::fs::read_dir(path).unwrap() {
        files_under(&entry.unwrap().path(), found);
    }
}

#[test]
fn nothing_that_sends_with_a_key_is_left() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for place in [
        "crates",
        "scripts",
        "app/src",
        "app/src-tauri/src",
        "Cargo.lock",
        "app/src-tauri/Cargo.lock",
    ] {
        let mut files = Vec::new();
        files_under(&root.join(place), &mut files);
        assert!(!files.is_empty(), "{place} を読めていない");
        for file in files {
            let bytes = std::fs::read(&file).unwrap();
            let text = String::from_utf8_lossy(&bytes);
            for word in REMOVED {
                assert!(!text.contains(word), "{} に {word} がある", file.display());
            }
        }
    }
}

#[test]
fn records_made_with_a_key_look_the_same_and_stay_the_same() {
    let studio = Studio::ready("t67-old", FakeMics::with(&["A"]), quick_timings());
    let doc = finished(doc_with_lines(&["一つ目の話です", "二つ目の話です"]));
    let id = doc.id().as_str().to_owned();
    let line = doc.segments()[0].id().as_str().to_owned();
    // 前の版が書いた形。知らない項目と、表に無いモデルも混ぜる
    let made = |provider: &str, model: &str, text: &str| {
        json!({
            "points": [{ "text": text, "evidence": [line] }],
            "titleIdea": "題名の案",
            "provider": provider,
            "model": model,
            "sourceHash": "0".repeat(64),
            "sentChars": 1217,
            "createdAt": NOW,
            "later": 1,
        })
    };
    let summaries = json!([
        { "scope": { "type": "head" }, "auto": made("google", "gemini-4-hydrogen", "最初の部分") },
        {
            "scope": { "type": "whole" },
            "auto": made("anthropic", "claude-haiku-5-5", "全体"),
            "human": { "text": "人の文", "editedAt": NOW },
        },
    ]);
    let sent = json!([
        { "at": NOW, "provider": "anthropic", "model": "claude-haiku-5-5", "chars": 11057, "requests": 6 },
        { "at": NOW, "provider": "google", "model": "gemini-0-unknown", "chars": 1217, "requests": 1, "later": 2 },
    ]);
    studio.put_doc(&doc);
    let mut record: Value = serde_json::from_slice(&studio.session_bytes(&id)).unwrap();
    record["summaries"] = summaries.clone();
    record["sentTexts"] = sent.clone();
    let path = studio.sessions_folder().join(&id).join("session.json");
    std::fs::write(path, record.to_string()).unwrap();

    let look = || {
        let view = studio.service.session_view(&id).unwrap();
        let summaries: Vec<_> = view
            .summaries
            .iter()
            .map(|s| (s.company.clone(), s.model.clone(), s.points[0].text.clone()))
            .collect();
        let sent: Vec<_> = view
            .sent_texts
            .iter()
            .map(|s| (s.company.clone(), s.model.clone(), s.chars, s.requests))
            .collect();
        (summaries, sent)
    };
    let (google, anthropic) = (Some("Google".to_owned()), Some("Anthropic".to_owned()));
    let wanted = (
        vec![
            (google, "Gemini 4 Hydrogen".to_owned(), "最初の部分".into()),
            (anthropic, "Claude Haiku 5.5".to_owned(), "人の文".into()),
        ],
        vec![
            ("Anthropic".into(), "Claude Haiku 5.5".into(), 11_057, 6),
            ("Google".into(), "gemini-0-unknown".into(), 1_217, 1),
        ],
    );
    assert_eq!(look(), wanted);

    // 題名を変えて、記録を保存し直させる
    let service = &studio.service;
    service.rename_session(&id, "新しい題名", None).unwrap();
    let saved: Value = serde_json::from_slice(&studio.session_bytes(&id)).unwrap();
    assert_eq!(saved["title"], "新しい題名");
    assert_eq!(saved["summaries"], summaries);
    assert_eq!(saved["sentTexts"], sent);
    assert_eq!(look(), wanted);

    // 前の要約も、今までどおり人の文から元に戻せる
    service.revert_summary(&id, SummaryScope::Whole).unwrap();
    assert_eq!(look().0[1].2, "全体");
}
