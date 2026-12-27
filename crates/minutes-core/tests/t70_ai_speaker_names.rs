//! T-70：つないだ AI が話者に名前を付けられること。人が付けた名前は変わらず、AI にも渡らない。
//! 読んだ後に番号がずれていたら、別の人に付けずに断る。
mod common;

use common::recording::{quick_timings, FakeMics, Studio};
use common::{doc_with_lines, finished, seconds, segment_id, Random, NOW};
use minutes_core::domain::ai_writes::SpeakerIdea;
use minutes_core::domain::session::SessionDoc;
use minutes_core::domain::speakers::{SpeakerStage, SpeakerTurn};
use minutes_core::domain::summary::{AutoSummary, SummaryScope};
use minutes_core::domain::UnknownFields;
use minutes_core::markdown::render_markdown;
use serde_json::{json, Value};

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

/// 行ごとの番号（0は分からない）で分け終えた、録り終えた議事録
fn doc_with(numbers: &[u32]) -> SessionDoc {
    let texts: Vec<String> = (1..=numbers.len()).map(|n| format!("文{n}")).collect();
    let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
    let mut doc = doc_with_lines(&texts);
    doc.begin_speakers("m").unwrap();
    doc.apply_speakers(turns(numbers), SpeakerStage::Settled, "m")
        .unwrap();
    finished(doc)
}

fn labels(doc: &SessionDoc) -> Vec<String> {
    let book = doc.speaker_book();
    let shown = doc.segments().iter().map(|line| book.shown(line));
    shown.map(|s| s.map_or("-".into(), |s| s.label)).collect()
}

fn by_person(doc: &mut SessionDoc, line: u64, name: &str) {
    doc.name_speaker(&segment_id(line), name, NOW.into())
        .unwrap();
}

fn by_ai(doc: &mut SessionDoc, ideas: &[(u64, &str)]) -> Vec<bool> {
    let ideas = ideas.iter().map(|(line, name)| SpeakerIdea {
        line: segment_id(*line),
        name: (*name).into(),
    });
    let ideas: Vec<SpeakerIdea> = ideas.collect();
    doc.apply_from_ai(Vec::new(), &ideas, NOW).unwrap()
}

fn summary() -> (SummaryScope, AutoSummary) {
    let auto = json!({
        "points": [{ "text": "要点", "evidence": [] }], "provider": "mcp", "model": "相手",
        "sourceHash": "", "sentChars": 0, "createdAt": NOW,
    });
    (SummaryScope::Whole, serde_json::from_value(auto).unwrap())
}

#[test]
fn a_name_from_the_ai_goes_to_the_screen_and_the_file_as_one_change() {
    let mut doc = doc_with(&[1, 2, 1, 0]);
    let rev = doc.rev();
    let ideas = [SpeakerIdea {
        line: segment_id(3),
        name: "田中先生".into(),
    }];
    doc.apply_from_ai(vec![summary()], &ideas, NOW).unwrap();
    assert_eq!(doc.rev(), rev + 1, "要約と名前で、1つの変更");
    assert_eq!(labels(&doc), ["田中先生", "話者2", "田中先生", "-"]);
    let markdown = render_markdown(&doc, None);
    assert_eq!(markdown.matches("**田中先生**：").count(), 2);
    assert!(markdown.contains("- 話者：田中先生（20秒）、話者2（10秒）\n"));
    assert!(!markdown.contains("**話者1**"));
    assert!(doc.speakers_human().is_empty(), "人の欄には書かない");
    // 同じ名前を送り直しても、何も変わらない
    let before = doc.clone();
    assert_eq!(by_ai(&mut doc, &[(1, "田中先生")]), [true]);
    assert_eq!(doc, before);
    // AI の付けた名前は、AI が直せる。2人の名前の入れ替えも、取り違えない
    by_ai(&mut doc, &[(1, "鈴木"), (2, "田中先生")]);
    assert_eq!(labels(&doc)[..2], ["鈴木", "田中先生"]);
    by_ai(&mut doc, &[(1, "田中先生"), (2, "鈴木")]);
    assert_eq!(labels(&doc)[..2], ["田中先生", "鈴木"]);
    assert_eq!(doc.speakers_ai().len(), 2);
    // 書いて読み直しても同じ
    let json = serde_json::to_string(&doc).unwrap();
    assert_eq!(serde_json::from_str::<SessionDoc>(&json).unwrap(), doc);
}

#[test]
fn a_name_given_by_a_person_always_wins() {
    let mut doc = doc_with(&[1, 2, 1, 2]);
    by_person(&mut doc, 1, "山田");
    let before = doc.clone();
    assert_eq!(by_ai(&mut doc, &[(1, "AI の名前")]), [false]);
    assert_eq!(doc, before, "番号も進まない");
    // 一部だけ人の名前がある時は、ほかの人だけに付く
    assert_eq!(by_ai(&mut doc, &[(3, "だめ"), (2, "佐藤")]), [false, true]);
    assert_eq!(labels(&doc), ["山田", "佐藤", "山田", "佐藤"]);
    // 人が AI の名前を直すか、同じ名前で認めたら、そこからは人の名前
    by_person(&mut doc, 2, "佐藤");
    assert_eq!(by_ai(&mut doc, &[(2, "別人")]), [false]);
    assert_eq!(labels(&doc)[1], "佐藤");
    // 人が空にすると番号に戻る。隠れていた AI の名前は出てこない。また AI が付けられる
    by_person(&mut doc, 2, "");
    assert_eq!(labels(&doc)[1], "話者2");
    assert_eq!(by_ai(&mut doc, &[(2, "佐藤")]), [true]);
    by_person(&mut doc, 4, "");
    assert_eq!(labels(&doc)[1], "話者2");
    // 1行だけに人が付けた名前も変わらない
    doc.set_speaker(&segment_id(4), "ゲスト", NOW.into())
        .unwrap();
    assert_eq!(by_ai(&mut doc, &[(4, "だめ"), (2, "佐藤")]), [false, true]);
    assert_eq!(labels(&doc), ["山田", "佐藤", "山田", "ゲスト"]);
}

/// 同じ名前でまとまって見える番号には、まとめて付く。1つでも人の名前があれば、どれも変えない
#[test]
fn numbers_seen_as_one_person_stay_together() {
    let mut doc = doc_with(&[1, 2, 3]);
    by_ai(&mut doc, &[(1, "田中"), (2, "田中")]);
    by_ai(&mut doc, &[(2, "鈴木")]);
    assert_eq!(labels(&doc), ["鈴木", "鈴木", "話者3"]);
    by_person(&mut doc, 1, "鈴木");
    assert_eq!(by_ai(&mut doc, &[(2, "田中")]), [false]);
    assert_eq!(labels(&doc), ["鈴木", "鈴木", "話者3"]);
}

/// 1つでもだめなら、要約も含めて何も変わらない
#[test]
fn one_wrong_name_stops_everything() {
    let mut doc = doc_with(&[1, 2, 0]);
    let before = doc.clone();
    let long = "名".repeat(51);
    for (line, name) in [
        (3, "山田"),
        (99, "山田"),
        (2, ""),
        (2, "一\n二"),
        (2, &long),
    ] {
        let ideas = [(1, "田中"), (line, name)].map(|(line, name)| SpeakerIdea {
            line: segment_id(line),
            name: name.into(),
        });
        assert!(doc.apply_from_ai(vec![summary()], &ideas, NOW).is_err());
        assert_eq!(doc, before, "{line} {name}");
    }
    let mut live = doc_with_lines(&["文"]);
    assert!(live.apply_from_ai(Vec::new(), &[], NOW).is_err());
}

/// AI の保存・人の名付け・番号の作り直しを、でたらめな順で
#[test]
fn no_order_of_events_lets_the_ai_change_what_people_named() {
    let (mut kept, mut used) = (0, 0);
    for seed in 0..300 {
        let mut random = Random::new(seed + 1);
        let numbers: Vec<u32> = (0..12).map(|_| random.between(0, 3) as u32).collect();
        let mut doc = doc_with(&numbers);
        for step in 0..30 {
            let line = random.between(1, 12);
            let id = segment_id(line);
            let name = format!("名{}", random.between(1, 4));
            match random.between(0, 4) {
                0 => drop(doc.name_speaker(&id, &name, NOW.into())),
                1 => drop(doc.name_speaker(&id, "", NOW.into())),
                2 => drop(doc.set_speaker(&id, &name, NOW.into())),
                _ => {
                    let (human, before, rev) =
                        (doc.speakers_human().to_vec(), labels(&doc), doc.rev());
                    let book = doc.speaker_book();
                    let is_human: Vec<bool> = doc
                        .segments()
                        .iter()
                        .map(|s| {
                            let number = book.number_of(s);
                            s.speaker().is_some()
                                || number.is_some_and(|n| book.person_name_of(n).is_some())
                        })
                        .collect();
                    let idea = SpeakerIdea {
                        line: id,
                        name: format!("AI{step}"),
                    };
                    let Ok(answer) = doc.apply_from_ai(Vec::new(), &[idea], NOW) else {
                        assert_eq!(before[line as usize - 1], "-");
                        continue;
                    };
                    let after = labels(&doc);
                    for (at, is_human) in is_human.iter().enumerate() {
                        assert!(!is_human || after[at] == before[at], "種{seed}の{step}");
                    }
                    assert_eq!(doc.speakers_human(), human);
                    assert_eq!(doc.rev(), rev + u64::from(answer[0]));
                    if answer[0] {
                        assert_eq!(after[line as usize - 1], format!("AI{step}"));
                        used += 1;
                    } else {
                        kept += 1;
                    }
                }
            }
        }
        doc.check_invariants().unwrap();
    }
    assert!(used > 500 && kept > 500, "{used} {kept}");
}

// ---- 道具から ----

fn save(studio: &Studio, id: &str, speakers: Value) -> Result<Value, String> {
    let args = json!({ "id": id, "version": studio.version(id), "speakers": speakers });
    let reply = studio.ask_ai("save_summary", args)?;
    Ok(serde_json::from_str(&reply).unwrap())
}

fn linked(name: &str, numbers: &[u32]) -> (Studio, String) {
    let studio = Studio::ready(name, FakeMics::with(&["A"]), quick_timings());
    studio.link_ai();
    let doc = doc_with(numbers);
    studio.put_doc(&doc);
    (studio, doc.id().to_string())
}

fn one(speaker: &str, line: u32, name: &str) -> Value {
    json!({ "speaker": speaker, "line": line, "name": name })
}

#[test]
fn names_can_be_saved_alone_or_with_a_summary_and_are_never_read_back() {
    let (studio, id) = linked("t70-tool", &[1, 2, 3, 1]);
    let service = &studio.service;
    let line = segment_id(3).to_string();
    service.name_speaker(&id, &line, "ひみつの人").unwrap();
    let version = studio.version(&id);
    let names = json!([
        one("話者1", 4, " 田中\n先生 "),
        one("話者3", 3, "だめ"),
        one("話者2", 2, "学生"),
    ]);
    let reply = save(&studio, &id, names).unwrap();
    let wanted = json!({
        "saved": [], "speakers_named": ["話者1", "話者2"], "speakers_kept_as_human": ["話者3"]
    });
    assert_eq!(reply, wanted);
    assert_eq!(
        labels(&studio.doc(&id)),
        ["田中 先生", "学生", "ひみつの人", "田中 先生"]
    );
    let view = service.session_view(&id).unwrap();
    assert_eq!(
        view.segments[0].speaker.as_ref().unwrap().label,
        "田中 先生"
    );
    assert_eq!(studio.version(&id), version, "名前を付けても版は同じ");
    // 人の名前も AI の名前も、読む道具には出ない
    let read = studio.ask_ai("read_minutes", json!({ "id": id })).unwrap();
    assert!(read.contains("[1] 話者1：文1\n[2] 話者2：文2\n[3] 話者3：文3\n[4] 話者1：文4\n"));
    let found = studio.ask_ai("find_minutes", json!({})).unwrap();
    let ids = json!({ "ids": [id] });
    let summaries = studio.ask_ai("read_summaries", ids).unwrap();
    for text in [&read, &found, &summaries, &reply.to_string()] {
        assert!(!text.contains("ひみつ") && !text.contains("田中"), "{text}");
    }
    // 要約と一緒に
    let args = json!({
        "id": id, "version": version, "speakers": [one("話者2", 2, "佐藤")],
        "summaries": [{ "place": "whole", "points": [{ "text": "要点", "lines": [1] }] }],
    });
    let reply = studio.ask_ai_json("save_summary", args);
    assert_eq!(
        reply,
        json!({ "saved": ["whole"], "speakers_named": ["話者2"] })
    );
    assert_eq!(labels(&studio.doc(&id))[1], "佐藤");
}

#[test]
fn wrong_names_are_refused_and_nothing_is_written() {
    let (studio, id) = linked("t70-wrong", &[1, 2, 0]);
    let before = studio.session_bytes(&id);
    let ok = || one("話者1", 1, "田中");
    let cases = [
        (
            json!([ok(), one("話者3", 2, "山田")]),
            "speakers の2番目の speaker",
        ),
        (json!([one("不明", 3, "山田")]), "speaker は"),
        (json!([ok(), ok()]), "ほかと同じ"),
        (json!([one("話者1", 2, "山田")]), "line は、その話者の行"),
        (json!([one("話者1", 99, "山田")]), "line は、その話者の行"),
        (json!([one("話者1", 0, "山田")]), "1以上の整数"),
        (
            json!([{ "speaker": "話者1", "name": "山田" }]),
            "line がありません",
        ),
        (json!([one("話者1", 1, " ")]), "name が空"),
        (json!([one("話者1", 1, &"名".repeat(51))]), "50文字まで"),
        (json!([one("話者1", 1, "話者2")]), "番号や「不明」"),
        (json!([one("話者1", 1, "話者 ３")]), "番号や「不明」"),
        (json!([one("話者1", 1, "話者不明")]), "番号や「不明」"),
        (json!([]), "speakers は1〜20個"),
        (json!("田中"), "speakers は並び"),
    ];
    for (speakers, wanted) in cases {
        let why = save(&studio, &id, speakers).unwrap_err();
        assert!(why.contains(wanted), "「{wanted}」が無い：{why}");
        assert!(why.ends_with("何も保存していません") && !why.contains("山田"));
        assert_eq!(studio.session_bytes(&id), before);
    }
    // 要約の形が違う時は、名前も書かない。どちらも無ければ断る
    let version = studio.version(&id);
    let bad = json!({ "id": id, "version": version, "speakers": [ok()], "summaries": [] });
    assert!(studio.ask_ai("save_summary", bad).is_err());
    let none = json!({ "id": id, "version": version });
    assert!(studio.ask_ai("save_summary", none).is_err());
    let old = json!({ "id": id, "version": "0".repeat(16), "speakers": [ok()] });
    assert!(studio.ask_ai("save_summary", old).is_err());
    assert_eq!(studio.session_bytes(&id), before);
    // ちょうど50文字なら通る
    save(&studio, &id, json!([one("話者1", 1, &"名".repeat(50))])).unwrap();
}

/// AI が読んだ後に、人が2人を同じ名前にまとめると、AI に見える番号がずれる。
/// 版は変わらないが、別の人に付けずに断る
#[test]
fn a_number_that_moved_after_reading_is_refused() {
    let (studio, id) = linked("t70-moved", &[1, 2, 3, 4]);
    let version = studio.version(&id);
    for line in [1, 2] {
        let line = segment_id(line).to_string();
        studio.service.name_speaker(&id, &line, "山田").unwrap();
    }
    assert_eq!(studio.version(&id), version);
    let why = save(&studio, &id, json!([one("話者3", 3, "佐藤")])).unwrap_err();
    assert!(why.contains("読み直して"), "{why}");
    assert_eq!(labels(&studio.doc(&id)), ["山田", "山田", "話者3", "話者4"]);
    save(&studio, &id, json!([one("話者2", 3, "佐藤")])).unwrap();
    assert_eq!(labels(&studio.doc(&id))[2], "佐藤");
}

/// 話者を分けていない議事録では断る。記録の形も前と同じ
#[test]
fn a_record_without_speakers_is_refused_and_keeps_its_shape() {
    let studio = Studio::ready("t70-none", FakeMics::with(&["A"]), quick_timings());
    studio.link_ai();
    let doc = finished(doc_with_lines(&["文"]));
    studio.put_doc(&doc);
    let id = doc.id().to_string();
    assert!(save(&studio, &id, json!([one("話者1", 1, "田中")])).is_err());
    let json = serde_json::to_value(&doc).unwrap();
    assert!(json.get("speakersAi").is_none());
}
