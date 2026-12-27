//! T-34：重要な発言と要約は、本文と、人の決めたことを変えない。
mod common;

use common::recording::{quick_timings, FakeMics, Studio};
use common::{doc_with_lines, finished, segment_id, NOW};
use minutes_core::domain::highlights::{AutoHighlights, Pick};
use minutes_core::domain::session::SessionDoc;
use minutes_core::domain::summary::SummaryScope;
use minutes_core::domain::view::{SessionView, SummaryView, TextProgress};
use minutes_core::domain::UnknownFields;
use minutes_core::markdown::render_markdown;
use serde_json::json;

const TALK: [&str; 6] = [
    "今日は二次方程式の解き方を勉強します。準備はいいですか。",
    "まず両辺を同じ数で割って、形をそろえます。",
    "次に平方完成という方法を使って、左辺をまとめます。",
    "宿題は教科書の三十二ページの問題です。",
    "締め切りは来週の火曜日なので、忘れないでください。",
    "はい。",
];

fn studio(name: &str) -> Studio {
    Studio::ready(name, FakeMics::with(&["A"]), quick_timings())
}

/// つないだ AI に、最初の部分・区切り・全体の要約を書いてもらう
fn summarize(studio: &Studio, id: &str, turn: usize) {
    let summaries = ["S0", "S1", "whole"].map(|place| {
        let lines = if place == "whole" { vec![1] } else { vec![] };
        let points = json!([
            { "text": format!("{place}の{turn}回目"), "lines": lines },
            { "text": "根拠の無い項目", "lines": [] },
        ]);
        json!({ "place": place, "points": points })
    });
    let args = json!({ "id": id, "version": studio.version(id), "summaries": summaries });
    studio.ask_ai("save_summary", args).unwrap();
}

/// 本文にあたるもの：行の文字・話者・時刻と、区切り
fn text_of(view: &SessionView) -> impl PartialEq + std::fmt::Debug {
    (view.segments.clone(), view.sections.clone())
}

fn whole(view: &SessionView) -> &SummaryView {
    let mut summaries = view.summaries.iter();
    summaries
        .find(|s| s.scope == SummaryScope::Whole)
        .expect("全体の要約がある")
}

fn texts(summary: &SummaryView) -> Vec<&str> {
    summary.points.iter().map(|p| p.text.as_str()).collect()
}

// ---- 重要な発言 ----

#[test]
fn every_highlight_is_a_piece_of_the_text() {
    let mut studio = studio("t34-picks");
    let id = studio.record_talk(&TALK);
    let before = studio.service.session_view(&id).unwrap();
    assert_eq!(before.text_progress, TextProgress::NotStarted);
    assert!(studio.service.pick_highlights(&id).is_err(), "モデルが無い");
    assert_eq!(studio.service.session_view(&id).unwrap(), before);
    studio.fetch_text_model();
    assert!(
        studio.texts.read.lock().unwrap().is_empty(),
        "古い議事録は頼まれるまで選ばない"
    );
    studio.service.pick_highlights(&id).unwrap();
    let view = studio.wait_text(&id, TextProgress::Done);
    assert_eq!(text_of(&view), text_of(&before));
    assert!((1..=3).contains(&view.highlights.len()));
    for shown in &view.highlights {
        let line = view.segments.iter().find(|s| s.id == shown.segment_id);
        assert!(line.unwrap().text.as_ref().unwrap().contains(&shown.text));
        assert!(!shown.is_kept);
    }
    let markdown = studio.markdown(&id);
    assert!(markdown.contains("## 重要な発言（自動で抜き出したもの）"));
    assert!(markdown.contains(&view.highlights[0].text));
    let (notes, body) = markdown.split_once("\n## 本文\n").unwrap();
    assert!(!notes.contains(TALK[5]) && TALK.iter().all(|t| body.contains(t)));
}

#[test]
fn what_people_chose_survives_picking_again() {
    let mut studio = studio("t34-choices");
    studio.fetch_text_model();
    let id = studio.record_talk(&TALK);
    let view = studio.wait_text(&id, TextProgress::Done);
    let dropped = view.highlights[0].segment_id.clone();
    let kept = view.segments[5].id.clone();
    let choose = |line: &str, keep| studio.service.choose_highlight(&id, line, keep).unwrap();
    choose(&dropped, Some(false));
    choose(&kept, Some(true));
    let edited = view.segments[1].id.clone();
    let reads = studio.texts.read.lock().unwrap().len();
    studio
        .service
        .edit_segment(&id, &edited, "両辺を割って、計算しやすい形にします。")
        .unwrap();
    let view = studio.wait_text(&id, TextProgress::Done);
    let ids: Vec<&str> = view
        .highlights
        .iter()
        .map(|h| h.segment_id.as_str())
        .collect();
    assert!(!ids.contains(&dropped.as_str()) && ids.contains(&kept.as_str()));
    assert_eq!(view.dropped_highlight_ids, std::slice::from_ref(&dropped));
    assert_eq!(
        view.segments[1].text.as_deref(),
        Some("両辺を割って、計算しやすい形にします。")
    );
    assert_eq!(
        studio.texts.read.lock().unwrap().len(),
        reads + 1,
        "直した行の文だけを読む"
    );
    // 自動に任せ直すと、人の印は消える
    studio
        .service
        .choose_highlight(&id, &dropped, None)
        .unwrap();
    studio.service.choose_highlight(&id, &kept, None).unwrap();
    let view = studio.service.session_view(&id).unwrap();
    assert!(view.dropped_highlight_ids.is_empty() && view.highlights.iter().all(|h| !h.is_kept));
}

fn picked(doc: &SessionDoc, text: &str) -> AutoHighlights {
    AutoHighlights {
        picks: vec![Pick {
            segment_id: segment_id(2),
            text: text.into(),
            unknown: UnknownFields::new(),
        }],
        model_sha256: "0".repeat(64),
        method_version: 1,
        source_hash: doc.text_to_read().source_hash,
        unknown: UnknownFields::new(),
    }
}

#[test]
fn a_sentence_that_is_not_in_the_text_is_refused() {
    let mut doc = finished(doc_with_lines(&TALK));
    let before = doc.clone();
    let altered = TALK[1].replace("同じ", "おなじ");
    for bad in [altered.as_str(), "", TALK[0]] {
        assert!(doc.apply_highlights(picked(&before, bad)).is_err(), "{bad}");
        assert_eq!(doc, before);
    }
    // 計算の間に本文が変わったら、合っている文でも受け取らない
    doc.apply_human_edit(&segment_id(1), "直した", NOW.into())
        .unwrap();
    assert!(doc.apply_highlights(picked(&before, TALK[1])).is_err());
    assert!(doc.highlights().is_none());
    // 選んだ後で本文が変わったら、合わなくなった文は出さない
    doc.apply_highlights(picked(&doc, TALK[1])).unwrap();
    assert_eq!(doc.shown_highlights().len(), 1);
    doc.apply_human_edit(&segment_id(2), "直した", NOW.into())
        .unwrap();
    assert!(doc.shown_highlights().is_empty() && !doc.has_fresh_highlights());
}

// ---- 要約 ----

#[test]
fn a_summary_never_changes_the_text_or_what_people_wrote() {
    let mut studio = studio("t34-summary");
    studio.link_ai();
    let id = studio.record_talk(&TALK);
    let section = studio
        .service
        .add_section(&id, Some(15_000), "宿題")
        .unwrap();
    let before = studio.service.session_view(&id).unwrap();
    summarize(&studio, &id, 1);
    let view = studio.service.session_view(&id).unwrap();
    assert_eq!(text_of(&view), text_of(&before));
    assert_eq!(view.summaries.len(), 3, "最初の部分、区切り1つ、全体");
    let made = whole(&view);
    assert_eq!(texts(made), ["wholeの1回目", "根拠の無い項目"]);
    assert_eq!(made.points[0].evidence_ms, [before.segments[0].start_ms]);
    assert!(made.points[1].evidence_ms.is_empty());
    assert!(!made.is_old && !made.is_edited);

    // 人が直した要約は、作り直しても残る
    let edit = |scope, text| studio.service.edit_summary(&id, scope, text).unwrap();
    edit(SummaryScope::Whole, "人が書いた要約\n2行目");
    summarize(&studio, &id, 2);
    let view = studio.service.session_view(&id).unwrap();
    assert_eq!(texts(whole(&view)), ["人が書いた要約", "2行目"]);
    let markdown = studio.markdown(&id);
    assert!(markdown.contains("## 要約\n\n・人が書いた要約  \n・2行目\n\n"));
    assert!(
        markdown.contains("\n## 宿題\n\n> S1の2回目\n"),
        "{markdown}"
    );

    // 本文を直すと「古い要約」。勝手に作り直さない
    let last = view.segments[5].id.clone();
    studio.service.edit_segment(&id, &last, "直した").unwrap();
    let view = studio.service.session_view(&id).unwrap();
    let old: Vec<bool> = view.summaries.iter().map(|s| s.is_old).collect();
    assert_eq!(old, [false, true, true]);
    assert_eq!(texts(whole(&view)), ["人が書いた要約", "2行目"]);
    assert!(studio.markdown(&id).contains("本文が変わった所があります"));

    // 元に戻すと自動の要約が出る。区切りを消すと、その要約も消える
    studio
        .service
        .revert_summary(&id, SummaryScope::Whole)
        .unwrap();
    studio.service.remove_section(&id, &section.id).unwrap();
    let view = studio.service.session_view(&id).unwrap();
    assert_eq!(texts(whole(&view)), ["wholeの2回目", "根拠の無い項目"]);
    assert_eq!(view.summaries.len(), 2);
}

/// どちらも無い議事録の議事録.md は、前の段階と1文字も変わらない
#[test]
fn a_record_without_notes_looks_as_before() {
    let doc = finished(doc_with_lines(&TALK[..2]));
    let markdown = render_markdown(&doc, None);
    assert!(!markdown.contains("##"), "{markdown}");
    let json = serde_json::to_value(&doc).unwrap();
    for key in ["highlights", "summaries", "sentTexts"] {
        assert!(json.get(key).is_none(), "{key}");
    }
}
