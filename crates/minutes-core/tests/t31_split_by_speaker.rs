//! T-31：ある人の発言と、ほかの人の発言が分かれること。
//! どの行も「ある話者」「分からない」のちょうど1つに入り、違う話者は議事録.md の同じ段落に入らない。

mod common;

use common::{machine, new_doc, seconds, segment_id, Random, NOW};
use minutes_core::domain::section_hint::SectionMethod;
use minutes_core::domain::segment::{CutReason, RecognitionOutcome};
use minutes_core::domain::session::SessionDoc;
use minutes_core::domain::speakers::{SpeakerStage, SpeakerTurn};
use minutes_core::domain::view::{session_view, SpeakerProgress};
use minutes_core::domain::UnknownFields;
use minutes_core::markdown::render_markdown;

/// 話の途中で切れ続ける行。1行は10秒
fn doc(lines: usize) -> SessionDoc {
    let mut doc = new_doc("試験");
    for n in 0..lines as u64 {
        let id = segment_id(n + 1);
        doc.append_segment(id.clone(), seconds(n * 10, n * 10 + 10), CutReason::Forced)
            .unwrap();
        doc.start_next_recognition().unwrap();
        let text = RecognitionOutcome::Text(machine(&format!("文{n}。")));
        doc.apply_recognition(&id, text).unwrap();
    }
    doc.begin_speakers("m").unwrap();
    doc
}

fn turns(numbers: &[u32]) -> Vec<SpeakerTurn> {
    (0_u64..)
        .zip(numbers)
        .filter(|(_, number)| **number > 0)
        .map(|(n, number)| SpeakerTurn {
            range: seconds(n * 10, n * 10 + 10),
            speaker: *number,
            unknown: UnknownFields::new(),
        })
        .collect()
}

fn settled(numbers: &[u32]) -> SessionDoc {
    let mut doc = doc(numbers.len());
    doc.apply_speakers(turns(numbers), SpeakerStage::Settled, "m")
        .unwrap();
    doc
}

fn labels(doc: &SessionDoc) -> Vec<Option<String>> {
    let view = session_view(doc, None, SectionMethod::default(), false, false);
    let speakers = view.segments.into_iter().map(|s| s.speaker);
    speakers.map(|s| s.map(|s| s.label)).collect()
}

#[test]
fn every_line_has_one_speaker_or_is_unknown() {
    let doc = settled(&[1, 1, 0, 2, 1]);
    let shown = labels(&doc);
    let shown: Vec<_> = shown.iter().map(Option::as_deref).collect();
    let (one, two) = (Some("話者1"), Some("話者2"));
    assert_eq!(shown, [one, one, None, two, one]);
}

#[test]
fn the_markdown_keeps_speakers_apart_and_lists_them() {
    let markdown = render_markdown(&settled(&[1, 1, 0, 0, 2, 2, 1]), None);
    let (head, body) = markdown.split_once("\n\n**").unwrap();
    assert!(
        head.contains("- 話者：話者1（30秒）、話者2（20秒）\n"),
        "{head}"
    );
    assert!(head.contains("自動で分けたもの"));
    assert!(head.contains("名前の無い段落は、誰の声か分からなかった所です"));
    let expected = "00:00:00**　**話者1**：文0。文1。\n\n\
                    **00:00:20**　文2。\n\n\
                    **00:00:30**　文3。\n\n\
                    **00:00:40**　**話者2**：文4。文5。\n\n\
                    **00:01:00**　**話者1**：文6。\n";
    assert_eq!(body, expected, "分からない行どうしも、つなげない");
}

#[test]
fn numbers_on_the_way_are_shown_but_not_written() {
    let mut doc = doc(4);
    doc.apply_speakers(turns(&[1, 1, 2, 0]), SpeakerStage::Provisional, "m")
        .unwrap();
    assert_eq!(labels(&doc).iter().flatten().count(), 3);
    assert!(!render_markdown(&doc, None).contains("話者"));
    // 人が名前を付けたまとまりは、途中でも出す
    doc.name_speaker(&segment_id(1), "田中先生", NOW.into())
        .unwrap();
    let markdown = render_markdown(&doc, None);
    assert!(
        markdown.contains("**田中先生**：文0。文1。\n"),
        "{markdown}"
    );
    assert!(!markdown.contains("話者2"));
    assert!(
        !markdown.contains("自動で分けた"),
        "番号を出していなければ、断り書きも無い"
    );
}

/// 声で分けていない議事録と、番号が1つも付かなかった議事録は、前と同じ形
#[test]
fn a_record_without_numbers_looks_as_before() {
    let mut plain = doc(3);
    plain
        .set_speaker(&segment_id(3), "田中先生", NOW.into())
        .unwrap();
    let mut none = plain.clone();
    none.apply_speakers(Vec::new(), SpeakerStage::Settled, "m")
        .unwrap();
    let markdown = render_markdown(&none, None);
    assert_eq!(markdown, render_markdown(&plain, None));
    assert!(markdown.ends_with("**00:00:00**　文0。文1。\n\n**00:00:20**　**田中先生**：文2。\n"));
    assert!(!markdown.contains("- 話者"));
}

#[test]
fn a_line_a_person_rewrote_shows_only_names_given_by_people() {
    let mut doc = settled(&[1, 1, 1, 2]);
    doc.apply_human_edit(&segment_id(1), "直した", NOW.into())
        .unwrap();
    assert_eq!(
        labels(&doc)[0],
        None,
        "自動の番号は出さない（U-19 の仮の動き）"
    );
    doc.name_speaker(&segment_id(2), "田中先生", NOW.into())
        .unwrap();
    assert_eq!(labels(&doc)[0].as_deref(), Some("田中先生"));
    doc.set_speaker(&segment_id(1), "鈴木", NOW.into()).unwrap();
    assert_eq!(
        labels(&doc)[0].as_deref(),
        Some("鈴木"),
        "行に付けた名前が先"
    );
}

#[test]
fn progress_follows_the_record() {
    let progress = |doc: &SessionDoc| {
        session_view(doc, None, SectionMethod::default(), false, false).speaker_progress
    };
    assert_eq!(progress(&new_doc("試験")), SpeakerProgress::NotStarted);
    let mut on_the_way = doc(1);
    assert_eq!(progress(&on_the_way), SpeakerProgress::Paused);
    on_the_way
        .apply_speakers(Vec::new(), SpeakerStage::Settled, "m")
        .unwrap();
    assert_eq!(progress(&on_the_way), SpeakerProgress::Settled);
    assert!(on_the_way.begin_speakers("m").is_err());
    let again = on_the_way.apply_speakers(turns(&[1]), SpeakerStage::Settled, "m");
    assert!(again.is_err(), "整理の後に、遅れて届いた結果は受け取らない");
}

/// でたらめな番号でも、1つの段落に2人の話者が入らない。文字は1つも欠けない
#[test]
fn t31_no_paragraph_mixes_speakers() {
    for seed in 0..200 {
        let mut random = Random::new(seed);
        let count = random.between(1, 25);
        let numbers: Vec<u32> = (0..count).map(|_| random.between(0, 3) as u32).collect();
        let doc = settled(&numbers);
        let markdown = render_markdown(&doc, None);
        let mut next = 0;
        for paragraph in markdown.split("\n\n").filter(|p| p.starts_with("**0")) {
            let texts: Vec<usize> = paragraph
                .split("文")
                .skip(1)
                .map(|t| t.trim_end().trim_end_matches('。').parse().unwrap())
                .collect();
            for line in &texts {
                assert_eq!(*line, next, "seed {seed}：順番のまま、全部ある");
                next += 1;
                assert_eq!(
                    numbers[*line], numbers[texts[0]],
                    "seed {seed}：{paragraph}"
                );
            }
            let name = format!("**話者{}**：", numbers[texts[0]]);
            assert_eq!(paragraph.contains(&name), numbers[texts[0]] > 0);
            let has_number = numbers.iter().any(|n| *n > 0);
            assert!(
                numbers[texts[0]] > 0 || texts.len() == 1 || !has_number,
                "seed {seed}"
            );
        }
        assert_eq!(next, numbers.len());
    }
}
