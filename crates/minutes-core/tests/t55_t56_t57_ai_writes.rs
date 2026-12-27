//! T-55・T-56・T-57：つないだ AI が書けるのは、要約の自動の欄だけ。読んだ時と本文が違えば書かず、
//! 1か所でも形が違えば、どこにも書かない。
//! T-68：AI の題名は、まだ自動の名前の議事録にだけ付く。T-69：議事録.md の要約の見た目。
mod common;

use std::sync::atomic::{AtomicBool, Ordering};

use common::recording::{quick_timings, FakeMics, Studio};
use common::{doc_with_lines, finished, new_doc, section_id, segment_id, Random, NOW};
use minutes_core::domain::session::{SessionDoc, UNTITLED};
use minutes_core::domain::summary::{AutoSummary, SummaryScope};
use minutes_core::domain::{MemoId, UnknownFields};
use minutes_core::markdown::render_markdown;
use minutes_core::store::settings::AiPeerKind;
use minutes_core::summary::incoming::{check_summaries, Fields};
use minutes_core::summary::passage::version_of;
use serde_json::{json, Value};

const TALK: [&str; 6] = [
    "今日は二次方程式の解き方です。",
    "両辺を同じ数で割ります。",
    "平方完成を使います。",
    "宿題は三十二ページです。",
    "締め切りは来週の火曜日です。",
    "はい。",
];

fn studio(name: &str) -> Studio {
    let studio = Studio::ready(name, FakeMics::with(&["A"]), quick_timings());
    studio.link_ai();
    studio
}

/// 人の欄・メモ・本文など、`save_summary` が変えてはいけない物の全部
fn untouched(session: &Value) -> Value {
    let mut rest = session.clone();
    let fields = rest.as_object_mut().unwrap();
    fields.remove("rev");
    fields.remove("export");
    let summaries = fields.remove("summaries").unwrap_or(json!([]));
    let mut kept = Vec::new();
    for mut summary in summaries.as_array().unwrap().iter().cloned() {
        summary.as_object_mut().unwrap().remove("auto");
        // 自動の欄だけの要約は、書かれて初めてできる
        if summary.as_object().unwrap().len() > 1 {
            kept.push(summary);
        }
    }
    fields.insert("summaries".into(), json!(kept));
    rest
}

/// 本文に合う、でたらめな要約
fn some_summaries(random: &mut Random, sections: usize, lines: u64) -> Value {
    let mut summaries = Vec::new();
    for at in 0..=sections + 1 {
        if random.between(0, 1) == 0 && !(at == sections + 1 && summaries.is_empty()) {
            continue;
        }
        let place = match at {
            0 => "whole".to_owned(),
            // 最初の区切りより前には、必ず文字がある
            at => format!("S{}", at - 1),
        };
        if sections == 0 && at > 0 {
            continue;
        }
        let mark = random.between(1, 999);
        let evidence = if at == 0 {
            vec![random.between(1, lines)]
        } else {
            vec![]
        };
        summaries.push(json!({
            "place": place,
            "title": format!("案{mark}"),
            "points": [{ "text": format!("自動{mark}"), "lines": evidence }],
        }));
    }
    if summaries.is_empty() {
        summaries.push(json!({ "place": "whole", "points": [{ "text": "自動", "lines": [] }] }));
    }
    json!({ "summaries": summaries })
}

fn save(doc: &mut SessionDoc, args: &Value) -> usize {
    let fields = Fields::new(args, "", &["summaries"]).unwrap();
    let checked = check_summaries(doc, &fields).unwrap();
    let count = checked.len();
    let autos = checked.into_iter().map(|c| {
        let auto = AutoSummary {
            points: c.points,
            title_idea: c.title_idea,
            provider: "mcp".into(),
            model: "相手".into(),
            source_hash: c.source_hash,
            sent_chars: c.chars,
            created_at: NOW.into(),
            unknown: UnknownFields::new(),
        };
        (c.scope, auto)
    });
    doc.apply_summaries(autos.collect()).unwrap();
    count
}

// ---- T-55 ----

/// 保存・人の直し・元に戻す・メモ・本文の直しを、でたらめな順で1,000通り
#[test]
fn only_the_automatic_part_ever_changes() {
    let mut clean = finished(doc_with_lines(&TALK));
    clean
        .add_section(section_id(1), 20_000, "平方完成")
        .unwrap();
    clean.add_section(section_id(2), 40_000, "").unwrap();
    let (mut saves, mut saves_over_human) = (0, 0);
    for seed in 0..1_000 {
        let mut random = Random::new(seed + 1);
        let mut doc = clean.clone();
        if seed % 5 == 0 {
            doc.remove_section(&section_id(1)).unwrap();
            doc.remove_section(&section_id(2)).unwrap();
        }
        for step in 0..12 {
            let scopes: Vec<SummaryScope> =
                doc.summaries().iter().map(|s| s.scope.clone()).collect();
            let scope = scopes.get(random.between(0, 3) as usize);
            match (random.between(0, 6), scope) {
                (0..=2, _) => {
                    let args = some_summaries(&mut random, doc.sections().len(), 6);
                    let before = serde_json::to_value(&doc).unwrap();
                    let version = version_of(&doc);
                    let (rev, human) = (doc.rev(), human_texts(&doc));
                    save(&mut doc, &args);
                    let after = serde_json::to_value(&doc).unwrap();
                    assert_eq!(untouched(&after), untouched(&before), "種{seed}の{step}");
                    assert_eq!(human_texts(&doc), human);
                    assert_eq!(doc.rev(), rev + 1, "何か所でも、1つの変更");
                    assert_eq!(version_of(&doc), version);
                    saves += 1;
                    saves_over_human += usize::from(!human.is_empty());
                }
                (3, Some(scope)) => {
                    let text = format!("人{seed}-{step}\n2行目");
                    doc.edit_summary(scope, &text, NOW.into()).unwrap();
                }
                (4, Some(scope)) => {
                    doc.revert_summary(scope).unwrap();
                }
                (5, _) => {
                    let id = MemoId::new(format!("7{step:025}")).unwrap();
                    doc.add_memo(id, 0, "メモ", NOW.into()).unwrap();
                }
                _ => {
                    let line = segment_id(random.between(1, 6));
                    doc.apply_human_edit(&line, &format!("直し{step}"), NOW.into())
                        .unwrap();
                }
            }
        }
    }
    assert!(
        saves > 4_000 && saves_over_human > 500,
        "{saves} {saves_over_human}"
    );
}

fn human_texts(doc: &SessionDoc) -> Vec<(SummaryScope, String)> {
    let human = doc.summaries().iter();
    human
        .filter_map(|s| Some((s.scope.clone(), s.human.as_ref()?.text.clone())))
        .collect()
}

/// 本物の道（道具 → 書き手 → ファイル）でも、`session.json` で変わるのは自動の欄だけ
#[test]
fn on_disk_only_the_automatic_part_changes() {
    let mut studio = studio("t55-disk");
    let id = studio.record_talk(&TALK);
    let service = &studio.service;
    service.add_section(&id, Some(15_000), "宿題").unwrap();
    service.add_memo(&id, Some(0), "自分のメモ").unwrap();
    // 議事録.md の書き直しの保存と重なると、入れ替えの途中で読めないことがある
    let read = || loop {
        let path = studio.sessions_folder().join(&id).join("session.json");
        if let Ok(bytes) = std::fs::read(path) {
            break serde_json::from_slice::<Value>(&bytes).unwrap();
        }
    };
    let mut random = Random::new(7);
    for turn in 0..15 {
        let mut args = some_summaries(&mut random, 1, 6);
        args["id"] = json!(id);
        args["version"] = json!(studio.version(&id));
        let before = read();
        let reply = studio.ask_ai_json("save_summary", args.clone());
        let after = read();
        assert_eq!(untouched(&after), untouched(&before));
        assert_ne!(after["summaries"], before["summaries"]);
        let places: Vec<&Value> = args["summaries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| &s["place"])
            .collect();
        assert_eq!(reply["saved"], json!(places));
        // 人の文が出たままの場所を、AI に伝える
        let edited: Vec<String> = studio
            .doc(&id)
            .summaries()
            .iter()
            .filter(|s| s.human.is_some())
            .map(|s| {
                if s.scope == SummaryScope::Whole {
                    "whole"
                } else if s.scope == SummaryScope::Head {
                    "S0"
                } else {
                    "S1"
                }
                .to_owned()
            })
            .collect();
        let told = reply["still_showing_human_text"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        for place in &places {
            let is_human = edited.iter().any(|e| json!(e) == **place);
            assert_eq!(told.contains(place), is_human);
        }
        if turn % 3 == 0 {
            let scope = studio.doc(&id).summaries()[0].scope.clone();
            service
                .edit_summary(&id, scope, &format!("人の文{turn}"))
                .unwrap();
        }
    }
    // 誰が書いたかを残す。画面には、人の文が出たまま
    let auto = studio.doc(&id).summaries()[0].auto.clone().unwrap();
    assert_eq!(
        (auto.provider.as_str(), auto.model.as_str()),
        ("mcp", AiPeerKind::Desktop.name())
    );
    assert_eq!(auto.created_at, NOW);
    let markdown = studio.markdown(&id);
    assert!(markdown.contains("人の文12") && markdown.contains("自分のメモ"));
    assert!(!markdown.contains("間違いを含む") && !markdown.contains("AI アプリが"));
    let view = &studio.service.session_view(&id).unwrap().summaries[0];
    let writer = (view.company.as_deref(), view.model.as_str());
    assert_eq!(writer, (None, AiPeerKind::Desktop.name()));
}

// ---- T-56 ----

fn whole(id: &str, version: &str, text: &str) -> Value {
    json!({ "id": id, "version": version, "summaries": [{ "place": "whole", "points": [{ "text": text, "lines": [1] }] }] })
}

#[test]
fn a_summary_of_an_older_text_is_refused() {
    let mut studio = studio("t56-version");
    let id = studio.record_talk(&TALK);
    let service = &studio.service;
    let line = service.session_view(&id).unwrap().segments[1].id.clone();
    // 題名・話者の名前・メモを変えただけなら保存できる
    let version = studio.version(&id);
    service
        .rename_session(&id, "新しい題名", Some("別の授業"))
        .unwrap();
    service.set_speaker(&id, &line, "山田花子").unwrap();
    service.add_memo(&id, Some(0), "メモ").unwrap();
    studio
        .ask_ai("save_summary", whole(&id, &version, "一回目"))
        .unwrap();
    assert_eq!(studio.version(&id), version, "要約を書いても変わらない");
    // 本文を直す・区切りを足す・動かす・消すと、断る
    let refused = |version: &str, what: &str| {
        studio.wait_saved(&id);
        let before = studio.session_bytes(&id);
        let why = studio
            .ask_ai("save_summary", whole(&id, version, "古い"))
            .unwrap_err();
        assert!(
            why.contains("変わりました") && why.contains("何も保存していません"),
            "{what}：{why}"
        );
        assert_eq!(
            studio.session_bytes(&id),
            before,
            "{what}：1バイトも変わらない"
        );
    };
    service.edit_segment(&id, &line, "直した").unwrap();
    refused(&version, "本文");
    let version = studio.version(&id);
    let section = service.add_section(&id, Some(15_000), "宿題").unwrap().id;
    refused(&version, "区切りを足す");
    let version = studio.version(&id);
    service.rename_section(&id, &section, "別の題名").unwrap();
    assert_eq!(studio.version(&id), version);
    service.move_section(&id, &section, 10_000).unwrap();
    refused(&version, "区切りを動かす");
    let version = studio.version(&id);
    service.remove_section(&id, &section).unwrap();
    refused(&version, "区切りを消す");
    for bad in ["", "x", &version.to_uppercase()] {
        refused(bad, bad);
    }
    // 直した行を元の文字に戻せば、また同じ版
    let view = service.session_view(&id).unwrap();
    assert_eq!(view.summaries[0].points[0].text, "一回目");
}

/// 確かめた後、書く前に編集が入っても、古い版では書かれない
#[test]
fn an_edit_between_the_check_and_the_writing_wins() {
    let mut studio = studio("t56-race");
    let id = studio.record_talk(&TALK);
    let line = studio.service.session_view(&id).unwrap().segments[0]
        .id
        .clone();
    let is_over = AtomicBool::new(false);
    let (mut saved, mut refused) = (0, 0);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            for n in 0.. {
                if is_over.load(Ordering::SeqCst) {
                    break;
                }
                let text = format!("{n}回目の直し");
                studio.service.edit_segment(&id, &line, &text).unwrap();
                std::thread::sleep(std::time::Duration::from_millis(n % 13));
            }
        });
        for _ in 0..120 {
            let read = studio.ask_ai("read_minutes", json!({ "id": id })).unwrap();
            let version = read.split("版：").nth(1).unwrap()[..16].to_owned();
            let first = read
                .split("[1] ")
                .nth(1)
                .unwrap()
                .lines()
                .next()
                .unwrap()
                .to_owned();
            // 要約の中身に、読んだ時の本文を写しておく
            match studio.ask_ai("save_summary", whole(&id, &version, &first)) {
                Ok(_) => saved += 1,
                Err(why) => {
                    assert!(why.contains("変わりました"), "{why}");
                    refused += 1;
                }
            }
        }
        is_over.store(true, Ordering::SeqCst);
    });
    assert!(saved > 0 && refused > 0, "保存{saved} 断り{refused}");
    // 残っている要約の指紋は、写した本文のものと同じ
    let doc = studio.doc(&id);
    let auto = doc.summaries()[0].auto.clone().unwrap();
    let said = auto.points[0].text.clone();
    studio.service.edit_segment(&id, &line, &said).unwrap();
    assert!(!studio.service.session_view(&id).unwrap().summaries[0].is_old);
}

// ---- T-57 ----

#[test]
fn one_wrong_place_stops_everything() {
    let mut studio = studio("t57-all");
    let id = studio.record_talk(&TALK);
    studio
        .service
        .add_section(&id, Some(15_000), "宿題")
        .unwrap();
    let version = studio.version(&id);
    studio.wait_saved(&id);
    let before = studio.session_bytes(&id);
    let point = |text: &str, lines: Value| json!({ "text": text, "lines": lines });
    let ok = || point("要点", json!([5]));
    let long = "字".repeat(501);
    let last = |change: Value| {
        let mut wrong = json!({ "place": "S1", "points": [ok()] });
        for (key, value) in change.as_object().unwrap() {
            wrong[key] = value.clone();
        }
        json!([
            { "place": "whole", "points": [point("全体", json!([1, 6]))] },
            { "place": "S0", "points": [point("前半", json!([]))] },
            wrong,
        ])
    };
    let cases = [
        (
            last(json!({ "points": [ok(), point("無い行", json!([99]))] })),
            "summaries の3番目の points の2番目の lines の 99",
        ),
        (
            last(json!({ "points": [point("別の場所の行", json!([1]))] })),
            "lines の 1",
        ),
        (
            last(json!({ "points": [point("行", json!([0]))] })),
            "lines の 0",
        ),
        (
            last(json!({ "points": [point("行", json!(["5"]))] })),
            "整数",
        ),
        (
            last(json!({ "points": [point("行", json!([5.5]))] })),
            "整数",
        ),
        (last(json!({ "place": "S2" })), "whole・S0・S1"),
        (last(json!({ "place": "全体" })), "place"),
        (last(json!({ "place": "S0" })), "ほかと同じ"),
        (
            last(json!({ "points": [ok(), ok(), ok(), ok()] })),
            "1〜3個（今は4個）",
        ),
        (last(json!({ "points": [] })), "1〜3個（今は0個）"),
        (
            last(json!({ "points": [point(&long, json!([5]))] })),
            "500文字まで",
        ),
        (
            last(json!({ "points": [point(" \n ", json!([5]))] })),
            "text が空",
        ),
        (
            last(json!({ "points": [json!({ "text": "行の並びが無い" })] })),
            "lines",
        ),
        (last(json!({ "title": "題".repeat(41) })), "title"),
        (last(json!({ "memo": "メモを書く" })), "使えない名前"),
        (
            json!([{ "place": "whole", "points": vec![ok(); 8] }]),
            "1〜7個（今は8個）",
        ),
        (json!([]), "summaries は1〜50個"),
        (
            json!(vec![json!({ "place": "whole", "points": [ok()] }); 51]),
            "summaries は1〜50個",
        ),
        (json!("要約"), "summaries は並び"),
        (json!(["要約"]), "名前と値の組"),
    ];
    for (summaries, wanted) in cases {
        let args = json!({ "id": id, "version": version, "summaries": summaries });
        let why = studio.ask_ai("save_summary", args).unwrap_err();
        assert!(why.contains(wanted), "「{wanted}」が無い：{why}");
        assert!(why.ends_with("何も保存していません"), "{why}");
        assert!(!why.contains("二次方程式") && why.chars().count() < 200);
        assert_eq!(studio.session_bytes(&id), before);
    }
    for args in [
        json!({ "id": id, "summaries": last(json!({})) }),
        json!({ "version": version, "summaries": last(json!({})) }),
        json!({ "id": id, "version": version, "summaries": last(json!({})), "human": "x" }),
    ] {
        assert!(studio.ask_ai("save_summary", args).is_err());
    }
    assert_eq!(studio.session_bytes(&id), before);
    // ちょうど上限なら通る
    let edge = "字".repeat(500);
    let summaries = json!([
        { "place": "whole", "points": vec![point(&edge, json!([1])); 7] },
        { "place": "S0", "title": "題".repeat(40), "points": [ok_in(1), ok_in(2), ok_in(2)] },
        { "place": "S1", "title": " ", "points": [point("改行は\n空白に", json!([5, 5]))] },
    ]);
    let args = json!({ "id": id, "version": version, "summaries": summaries });
    let reply = studio.ask_ai_json("save_summary", args);
    assert_eq!(reply, json!({ "saved": ["whole", "S0", "S1"] }));
    let doc = studio.doc(&id);
    let last = doc.summaries()[2].auto.as_ref().unwrap();
    assert_eq!(
        (last.points[0].text.as_str(), last.points[0].evidence.len()),
        ("改行は 空白に", 1)
    );
    assert_eq!(last.title_idea, None);
}

fn ok_in(line: u32) -> Value {
    json!({ "text": "要点", "lines": [line] })
}

/// 区切りの無い議事録では、全体だけに書ける。書き込めない時は、場所を言わずに断る
#[test]
fn places_that_were_not_shown_cannot_be_written() {
    let mut studio = studio("t57-place");
    let id = studio.record_talk(&TALK[..2]);
    studio.wait_saved(&id);
    let version = studio.version(&id);
    let args = json!({ "id": id, "version": version, "summaries": [{ "place": "S0", "points": [ok_in(1)] }] });
    let why = studio.ask_ai("save_summary", args).unwrap_err();
    assert!(why.contains("whole のどれか"), "{why}");
    let before = studio.session_bytes(&id);
    let blocker = studio.sessions_folder().join(&id).join("session.json.tmp");
    std::fs::create_dir(&blocker).unwrap();
    let why = studio
        .ask_ai("save_summary", whole(&id, &version, "要点"))
        .unwrap_err();
    assert!(
        why.contains("何も保存していません") && !why.contains("session"),
        "{why}"
    );
    std::fs::remove_dir(&blocker).unwrap();
    assert_eq!(studio.session_bytes(&id), before);
    assert!(studio
        .service
        .session_view(&id)
        .unwrap()
        .summaries
        .is_empty());
    studio
        .ask_ai("save_summary", whole(&id, &version, "要点"))
        .unwrap();
}

// ---- T-68 ----

const DATED: &str = "12月24日（木）10:30の録音";

fn titled(id: &str, version: &str, place: &str, title: Value) -> Value {
    json!({ "id": id, "version": version, "summaries": [
        { "place": place, "title": title, "points": [{ "text": "要点", "lines": [] }] }
    ] })
}

fn auto_titled(idea: &str) -> AutoSummary {
    serde_json::from_value(json!({
        "points": [{ "text": "要点", "evidence": [] }], "titleIdea": idea, "provider": "mcp",
        "model": "相手", "sourceHash": "", "sentChars": 0, "createdAt": NOW,
    }))
    .unwrap()
}

/// 記録と一覧と議事録.md の題名が、1つの変更で全部変わる。授業とフォルダの名前は変わらない
#[test]
fn a_title_from_the_ai_names_an_unnamed_record() {
    let mut studio = studio("t68-named");
    let id = studio.record_talk(&TALK);
    let service = &studio.service;
    let course = Some("試験の授業");
    let unnamed = service.rename_session(&id, "", course).unwrap();
    assert_eq!(unnamed.title, DATED);
    assert!(studio.markdown(&id).starts_with(&format!("# {DATED}\n")));
    let folder = service.saved_folder(&id).unwrap();
    let version = studio.version(&id);

    // 題名の無い要約、空の題名、区切りだけの題名では変わらない
    let reply = studio.ask_ai_json("save_summary", whole(&id, &version, "要点"));
    assert_eq!(reply, json!({ "saved": ["whole"] }));
    studio.ask_ai_json("save_summary", titled(&id, &version, "whole", json!(" ")));
    service.add_section(&id, Some(15_000), "").unwrap();
    let version = studio.version(&id);
    studio.ask_ai_json("save_summary", titled(&id, &version, "S1", json!("宿題")));
    assert_eq!(studio.doc(&id).title(), DATED);

    let args = titled(&id, &version, "whole", json!("二次方程式の\n解き方"));
    let reply = studio.ask_ai_json("save_summary", args);
    assert_eq!(reply, json!({ "saved": ["whole"], "title_used": true }));
    let title = "二次方程式の 解き方";
    assert_eq!(studio.doc(&id).title(), title);
    let shown = service.session_view(&id).unwrap().summary;
    assert_eq!(
        (shown.title.as_str(), shown.course_name.as_deref()),
        (title, course)
    );
    assert_eq!(service.list_sessions().unwrap()[0].title, title);
    assert!(studio.markdown(&id).starts_with(&format!("# {title}\n")));
    assert_eq!(service.saved_folder(&id).unwrap(), folder);
    assert_eq!(studio.version(&id), version);

    // 一度付いた後は、もう自動の名前ではない。空に戻せば、また付けられる
    let again = || titled(&id, &version, "whole", json!("別の題名"));
    let reply = studio.ask_ai_json("save_summary", again());
    assert_eq!(reply["title_used"], false);
    assert_eq!(studio.doc(&id).title(), title);
    service.rename_session(&id, "", course).unwrap();
    studio.ask_ai_json("save_summary", again());
    assert_eq!(studio.doc(&id).title(), "別の題名");
}

#[test]
fn a_title_given_by_a_person_is_never_replaced() {
    let mut studio = studio("t68-human");
    let id = studio.record_talk(&TALK);
    let version = studio.version(&id);
    for human in ["経営学 第12回", "無題の録音 その2", "12月24日の録音"] {
        studio.service.rename_session(&id, human, None).unwrap();
        let args = titled(&id, &version, "whole", json!("AI の題名"));
        let reply = studio.ask_ai_json("save_summary", args);
        assert_eq!(reply, json!({ "saved": ["whole"], "title_used": false }));
        assert_eq!(studio.doc(&id).title(), human);
        assert_eq!(
            studio.service.session_view(&id).unwrap().summary.title,
            human
        );
        assert!(studio.markdown(&id).starts_with(&format!("# {human}\n")));
    }
}

/// 前の版で録った「無題の録音」にも付く。決まりに合わない題名なら、要約ごと断って何も変えない
#[test]
fn an_old_untitled_record_is_named_and_a_bad_title_changes_nothing() {
    let mut record = serde_json::to_value(finished(new_doc("仮"))).unwrap();
    record["title"] = json!(UNTITLED);
    let old: SessionDoc = serde_json::from_value(record).unwrap();
    assert!(old.has_automatic_title());
    let apply = |idea: &str| {
        let mut doc = old.clone();
        let result = doc.apply_summaries(vec![(SummaryScope::Whole, auto_titled(idea))]);
        (doc, result.is_ok())
    };
    let (named, is_ok) = apply("会計の基礎");
    assert!(is_ok && !named.has_automatic_title());
    assert_eq!((named.title(), named.rev()), ("会計の基礎", old.rev() + 1));
    for bad in ["一行目\n二行目", &"題".repeat(101)] {
        assert_eq!(apply(bad), (old.clone(), false));
    }
    for empty in ["", UNTITLED] {
        assert_eq!(apply(empty).0.title(), UNTITLED);
    }
}

// ---- T-69 ----

/// 要約の部分だけが「・」になる。重要な発言・メモ・頭の情報は「- 」のまま。書いた相手の注記は出ない
#[test]
fn only_the_summary_uses_the_middle_dot() {
    let mut doc = finished(doc_with_lines(&TALK));
    doc.add_section(section_id(1), 20_000, "平方完成").unwrap();
    let memo = MemoId::new(format!("7{:025}", 1)).unwrap();
    doc.add_memo(memo, 0, "自分のメモ", NOW.into()).unwrap();
    let auto = |provider: &str, texts: &[&str]| {
        let mut auto = auto_titled("案");
        let point = auto.points[0].clone();
        auto.provider = provider.into();
        auto.points = Vec::new();
        for text in texts {
            let mut point = point.clone();
            point.text = (*text).into();
            auto.points.push(point);
        }
        auto
    };
    let section = SummaryScope::Section { id: section_id(1) };
    let points = ["一つ目", "- 二つ目", "・三つ目", "a - b *強調*"];
    doc.apply_summaries(vec![
        (SummaryScope::Whole, auto("mcp", &points)),
        (
            section.clone(),
            auto("anthropic", &["- 区切りの一", "区切りの二"]),
        ),
    ])
    .unwrap();
    let markdown = render_markdown(&doc, None);
    let wanted = "\n## 要約\n\n・一つ目  \n・二つ目  \n・三つ目  \n・a - b \\*強調\\*\n";
    assert!(markdown.contains(wanted), "{markdown}");
    assert!(markdown.contains("\n## 平方完成\n\n> ・区切りの一\n>\n> 区切りの二\n"));
    assert!(markdown.contains("\n- 日時：") && markdown.contains("\n- 音声："));
    assert!(markdown.contains("\n## 自分のメモ\n\n- 00:00:00　自分のメモ\n"));
    for note in [
        "間違いを含む",
        "書いた要約",
        "自動で作った要約",
        "Anthropic",
        "相手",
    ] {
        assert!(!markdown.contains(note), "{note}：{markdown}");
    }
    // 出どころの記録は残る
    let kept = doc.summary_of(&section).unwrap().auto.as_ref().unwrap();
    assert_eq!(
        (kept.provider.as_str(), kept.model.as_str()),
        ("anthropic", "相手")
    );
}
