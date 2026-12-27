//! T-50：区切りの1つ1つに、その区間の本文から抜き出した代表文が付く。どちらの区切り方式でも同じ。
//! 文は作らず、本文・題名・人の決めたことは変えない。
mod common;

use std::time::{Duration, Instant};

use common::recording::{mic_audio, quick_timings, FakeMics, Studio, WAIT};
use common::{doc_with_lines, finished, new_doc, section_id, segment_id, NOW};
use minutes_core::domain::highlights::Pick;
use minutes_core::domain::quotes::{SectionQuote, SectionQuotes};
use minutes_core::domain::section_hint::{SectionHintReason, SectionMethod};
use minutes_core::domain::session::{SessionDoc, SessionState};
use minutes_core::domain::topics::QUOTE_METHOD_VERSION;
use minutes_core::domain::view::{SessionView, TextProgress};
use minutes_core::domain::UnknownFields;
use minutes_core::markdown::render_markdown;
use minutes_core::store::settings::SettingsPatch;
use minutes_core::summary::passage::split_body;

const SECOND: usize = 16_000;
const LINES: usize = 25;
const TALK: [&str; 12] = [
    "今日は二次方程式の解き方を勉強します。準備はいいですか。",
    "まず両辺を同じ数で割って、形をそろえます。",
    "次に平方完成という方法を使って、左辺をまとめます。",
    "平方根を取ると、答えが二つ出てきます。",
    "解の公式は、この計算を文字のまま進めたものです。",
    "判別式を見れば、答えの数が先に分かります。",
    "ここからは来週の予定について話します。",
    "宿題は教科書の三十二ページの問題です。",
    "締め切りは来週の火曜日なので、忘れないでください。",
    "提出は、いつもの箱に入れてもらえば大丈夫です。",
    "休む人は、前の日までに連絡をください。",
    "はい。",
];

fn studio(name: &str) -> Studio {
    Studio::ready(name, FakeMics::with(&["A"]), quick_timings())
}

fn set(studio: &Studio, method: SectionMethod, pick_highlights: bool) {
    let patch = SettingsPatch {
        section_method: Some(method),
        pick_highlights: Some(pick_highlights),
        ..SettingsPatch::default()
    };
    studio.service.update_settings(patch).unwrap();
}

/// 声の大きさを途中で変えて録り、止める。変わる所の5行前に、長い間を1つ置く
fn record_two_topics(studio: &mut Studio) -> String {
    let id = studio.start().summary.id;
    for line in 0..2 * LINES {
        if line == LINES - 5 {
            studio.mics.hear(mic_audio(0, 6 * SECOND));
        }
        let loudness = if line < LINES { 5_000 } else { 12_000 };
        studio.mics.hear(mic_audio(loudness, 6 * SECOND));
        studio.mics.hear(mic_audio(0, 2 * SECOND));
    }
    studio.mics.wait_until_heard();
    studio.service.stop_recording(&id).unwrap();
    studio.wait_state(SessionState::Ready);
    id
}

fn wait_view(
    studio: &Studio,
    id: &str,
    what: &str,
    is_ready: impl Fn(&SessionView) -> bool,
) -> SessionView {
    let limit = Instant::now() + WAIT;
    loop {
        let view = studio.service.session_view(id).unwrap();
        if is_ready(&view) {
            return view;
        }
        assert!(Instant::now() < limit, "{what}：{:?}", view.sections);
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// どの区切りにも、1〜2文が付いている
fn all_quoted(view: &SessionView) -> bool {
    let mut sections = view.sections.iter();
    !view.sections.is_empty() && sections.all(|s| (1..=2).contains(&s.quotes.len()))
}

/// 代表文が、その区切りから次の区切りまでの行の、どれかの一部か
fn assert_from_own_part(view: &SessionView) {
    for (at, section) in view.sections.iter().enumerate() {
        let end = view
            .sections
            .get(at + 1)
            .map_or(u64::MAX, |next| next.at_ms);
        let lines = view.segments.iter();
        let part: Vec<&str> = lines
            .filter(|line| (section.at_ms..end).contains(&line.start_ms))
            .filter_map(|line| line.text.as_deref())
            .collect();
        for quote in &section.quotes {
            assert!(
                part.iter().any(|text| text.contains(quote.as_str())),
                "{quote} は、この区切りの本文に無い"
            );
        }
    }
}

fn accept_the_only_hint(studio: &Studio, id: &str, why: SectionHintReason) {
    let view = wait_view(studio, id, "候補に代表文が付かない", |view| {
        let hints = &view.section_hints;
        hints.len() == 1 && hints[0].reason == why && !hints[0].quotes.is_empty()
    });
    let hint = &view.section_hints[0];
    studio.service.accept_section_hint(id, hint.at_ms).unwrap();
    // 候補の代表文は、認めたその時から見出しに付いている
    let now = studio.service.session_view(id).unwrap();
    assert_eq!(now.sections[0].quotes, hint.quotes);
    let view = wait_view(studio, id, "区切りに代表文が付かない", all_quoted);
    assert_from_own_part(&view);
    assert_eq!(view.sections[0].title, "", "題名は作らない");
    studio.wait_saved(id);
    let markdown = studio.markdown(id);
    for quote in &view.sections[0].quotes {
        assert!(markdown.contains(&format!("「{quote}」")), "{markdown}");
    }
}

#[test]
fn both_ways_of_cutting_get_quotes() {
    for (name, method, picks, why) in [
        (
            "t50-topic",
            SectionMethod::Topic,
            true,
            SectionHintReason::Topic,
        ),
        (
            "t50-pauses",
            SectionMethod::Pauses,
            false,
            SectionHintReason::Quiet,
        ),
    ] {
        let mut studio = studio(name);
        studio.fetch_text_model();
        set(&studio, method, picks);
        let id = record_two_topics(&mut studio);
        accept_the_only_hint(&studio, &id, why);
        // 開き直しても残る
        let before = studio.service.session_view(&id).unwrap().sections;
        let studio = studio.relaunch();
        assert_eq!(studio.service.session_view(&id).unwrap().sections, before);
        studio.service.shutdown();
    }
}

#[test]
fn quotes_follow_the_text_and_the_sections() {
    let mut studio = studio("t50-follow");
    studio.fetch_text_model();
    let id = studio.record_talk(&TALK);
    studio.wait_text(&id, TextProgress::Done);
    let start = |line: usize| studio.service.session_view(&id).unwrap().segments[line].start_ms;
    let (first, second) = (start(0), start(6));
    studio
        .service
        .add_section(&id, Some(first), "方程式")
        .unwrap();
    studio.service.add_section(&id, Some(second), "").unwrap();
    let view = wait_view(&studio, &id, "代表文が付かない", all_quoted);
    assert_eq!(view.sections.len(), 2);
    assert_from_own_part(&view);
    let titles: Vec<&str> = view.sections.iter().map(|s| s.title.as_str()).collect();
    assert_eq!(titles, ["方程式", ""], "題名には触れない");

    // 代表文のある行を書き換えると、前の文は残らず、今の本文から選び直す
    let old = view.sections[1].quotes[0].clone();
    let has_old = |line: &&_| {
        let line: &minutes_core::domain::view::SegmentView = line;
        line.text.as_ref().is_some_and(|text| text.contains(&old))
    };
    let line = view.segments.iter().find(has_old).unwrap().id.clone();
    let text = "この行は、まったく別の内容に書き換えました。";
    studio.service.edit_segment(&id, &line, text).unwrap();
    let now = studio.service.session_view(&id).unwrap();
    assert!(!now.sections[1].quotes.contains(&old));
    wait_view(&studio, &id, "選び直さない", |view| {
        all_quoted(view) && view.text_progress == TextProgress::Done
    });
    // 区切りを動かしても、つなげても、いつも自分の区間の文だけ
    let section = now.sections[1].id.clone();
    studio
        .service
        .move_section(&id, &section, start(3))
        .unwrap();
    let view = wait_view(&studio, &id, "動かした後に付かない", all_quoted);
    assert_from_own_part(&view);
    studio.service.remove_section(&id, &section).unwrap();
    let view = wait_view(&studio, &id, "つなげた後に付かない", |view| {
        all_quoted(view) && view.text_progress == TextProgress::Done
    });
    assert_eq!(view.sections.len(), 1);
    assert_from_own_part(&view);
    studio.service.shutdown();
}

/// 読んだことの無い古い議事録に人が区切りを置いたら、代表文だけを付ける。モデルが無ければ前と同じ
#[test]
fn an_old_record_gets_only_quotes_when_a_section_is_placed() {
    let mut studio = studio("t50-old");
    let id = studio.record_talk(&TALK);
    studio.wait_saved(&id);
    let at = studio.service.session_view(&id).unwrap().segments[6].start_ms;
    studio.service.add_section(&id, Some(at), "予定").unwrap();
    studio.wait_saved(&id);
    let view = studio.service.session_view(&id).unwrap();
    assert!(view.sections[0].quotes.is_empty(), "モデルが無い");
    assert!(!studio.markdown(&id).contains("代表文"));

    studio.fetch_text_model();
    let first = view.segments[0].start_ms;
    studio.service.add_section(&id, Some(first), "").unwrap();
    let view = wait_view(&studio, &id, "代表文が付かない", all_quoted);
    assert_eq!(view.sections.len(), 2);
    assert!(view.highlights.is_empty(), "頼んでいないものは作らない");
    assert_eq!(view.text_progress, TextProgress::NotStarted);
    assert!(studio.doc(&id).topic_turns().is_none());
    studio.service.shutdown();
}

fn quotes(doc: &SessionDoc, picks: &[(u64, u64, &str)]) -> SectionQuotes {
    let quote = |(at, line, text): &(u64, u64, &str)| SectionQuote {
        at_sample: at * SECOND as u64,
        picks: vec![Pick {
            segment_id: segment_id(*line),
            text: (*text).to_owned(),
            unknown: UnknownFields::new(),
        }],
        unknown: UnknownFields::new(),
    };
    SectionQuotes {
        quotes: picks.iter().map(quote).collect(),
        model_sha256: "0".repeat(64),
        method_version: QUOTE_METHOD_VERSION,
        source_hash: doc.quote_places(SectionMethod::Topic).source_hash,
        unknown: UnknownFields::new(),
    }
}

/// 行の（番号, 始まりの秒）。`doc_with_lines` は、1行を10秒にする
fn places() -> Vec<(u64, u64)> {
    (0..TALK.len() as u64).map(|at| (at + 1, at * 10)).collect()
}

#[test]
fn only_sentences_of_that_part_are_taken() {
    let topic = SectionMethod::Topic;
    let mut doc = finished(doc_with_lines(&TALK));
    let lines = places();
    let (head, tail) = (lines[0], lines[6]);
    doc.add_section(section_id(1), head.1 * 1_000, "*方程式*")
        .unwrap();
    doc.add_section(section_id(2), tail.1 * 1_000, "").unwrap();
    let before = doc.clone();
    let plain = render_markdown(&before, None);
    for (why, bad) in [
        ("本文に無い文", (head.1, lines[1].0, "二次方程式の授業")),
        ("次の区切りの文", (head.1, lines[7].0, TALK[7])),
        ("空の文", (head.1, lines[1].0, "")),
        ("区切りの無い所", (lines[2].1, lines[3].0, TALK[3])),
    ] {
        let mixed = quotes(&before, &[(tail.1, lines[7].0, TALK[7]), bad]);
        assert!(doc.apply_section_quotes(mixed, topic).is_err(), "{why}");
        assert_eq!(doc, before, "{why}");
    }
    let good = [(head.1, lines[1].0, TALK[1]), (tail.1, lines[7].0, TALK[7])];
    let mut old = quotes(&before, &good);
    old.source_hash = "別の本文".into();
    assert!(doc.apply_section_quotes(old, topic).is_err());
    assert_eq!(doc, before);

    assert!(!doc.has_fresh_section_quotes(topic));
    doc.apply_section_quotes(quotes(&before, &good), topic)
        .unwrap();
    assert!(doc.has_fresh_section_quotes(topic));
    assert_eq!(
        (doc.segments(), doc.sections()),
        (before.segments(), before.sections())
    );
    let rev = doc.rev();
    doc.apply_section_quotes(quotes(&before, &good), topic)
        .unwrap();
    assert_eq!(doc.rev(), rev, "同じ答えなら何も変えない");

    // 議事録.md は、見出しの下に1行足すだけ
    let written = render_markdown(&doc, None);
    let line = |text: &str| format!("\n代表文（自動で抜き出したもの）：「{text}」\n");
    let first = format!("\n## \\*方程式\\*\n{}", line(TALK[1]));
    assert!(written.contains(&first), "{written}");
    let without = written
        .replace(&line(TALK[1]), "")
        .replace(&line(TALK[7]), "");
    assert_eq!(without, plain);

    // 本文が変わって合わなくなった文は、どちらにも出さない
    doc.apply_human_edit(&segment_id(lines[1].0), "直した文です。", NOW.into())
        .unwrap();
    assert!(!doc.has_fresh_section_quotes(topic));
    let shown = doc.shown_section_quotes();
    assert_eq!(shown, [(tail.1 * SECOND as u64, vec![TALK[7].to_owned()])]);
    assert!(!render_markdown(&doc, None).contains(&line(TALK[1])));
    // 区切りが増えて区間の外に出た文も、出さない
    doc.add_section(section_id(3), lines[7].1 * 1_000, "")
        .unwrap();
    assert!(doc.shown_section_quotes().is_empty());
}

#[test]
fn records_without_quotes_keep_their_shape() {
    let json = serde_json::to_value(new_doc("前の版")).unwrap();
    assert!(json.get("sectionQuotes").is_none());
    let mut doc = finished(doc_with_lines(&TALK));
    let topic = SectionMethod::Topic;
    assert!(
        doc.has_fresh_section_quotes(topic),
        "区切りが無ければ、作るものは無い"
    );
    let lines = places();
    doc.add_section(section_id(1), lines[0].1 * 1_000, "")
        .unwrap();
    let made = quotes(&doc, &[(lines[0].1, lines[0].0, "準備はいいですか。")]);
    doc.apply_section_quotes(made, topic).unwrap();
    let json = serde_json::to_value(&doc).unwrap();
    assert_eq!(
        json["sectionQuotes"]["quotes"][0]["picks"][0]["text"],
        "準備はいいですか。"
    );
    let again: SessionDoc = serde_json::from_value(json).unwrap();
    assert_eq!(again, doc);
}

/// つないだ AI が読む本文
fn what_leaves(doc: &SessionDoc) -> Vec<String> {
    split_body(doc, 9_000)
}

#[test]
fn quotes_do_not_leave_this_pc() {
    let mut doc = finished(doc_with_lines(&TALK));
    let lines = places();
    doc.add_section(section_id(1), lines[0].1 * 1_000, "方程式")
        .unwrap();
    let before = what_leaves(&doc);
    assert!(before[0].contains(TALK[1]));
    let made = quotes(&doc, &[(lines[0].1, lines[1].0, TALK[1])]);
    doc.apply_section_quotes(made, SectionMethod::Topic)
        .unwrap();
    assert_eq!(doc.shown_section_quotes().len(), 1);
    assert_eq!(what_leaves(&doc), before, "渡す物は、代表文が付いても同じ");
}
