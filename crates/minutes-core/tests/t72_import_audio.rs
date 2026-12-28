//! T-72：音声ファイルを取り込むと、録音した物と同じ形の議事録になる。途中でやめても、壊れていても、何も残らない。

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::file_names;
use common::recording::{mic_audio, quick_timings, read_wav, FakeMics, Studio};
use minutes_core::domain::session::{SessionDoc, SessionState, TrackSource};
use minutes_core::domain::view::{ErrorCode, SessionView, SpeakerProgress, TextProgress};
use minutes_core::service::IMPORT_DAMAGED_CODE;
use minutes_core::store::audio_file::AUDIO_EXTENSIONS;
use serde_json::{json, Value};

const SECOND: usize = 16_000;
const VOICES: [i16; 3] = [4_000, 8_000, 12_000];

/// マイクの無い台。取り込みにマイクは要らない
fn studio(name: &str) -> Studio {
    Studio::ready(name, FakeMics::default(), quick_timings())
}

/// 3秒の声と2秒の無音を、大きさの数だけ続けた音
fn talk(loudness: &[i16]) -> Vec<i16> {
    let one = |v: &i16| [vec![*v; 3 * SECOND], vec![0; 2 * SECOND]].concat();
    loudness.iter().flat_map(one).collect()
}

/// WAV のファイルの中身。`format` は 1 が整数、3 が小数
fn wav(rate: u32, channels: u16, bits: u16, format: u16, data: &[u8]) -> Vec<u8> {
    let block = channels * bits / 8;
    let mut out = b"RIFF".to_vec();
    out.extend((36 + data.len() as u32).to_le_bytes());
    out.extend(b"WAVEfmt \x10\0\0\0");
    out.extend(format.to_le_bytes());
    out.extend(channels.to_le_bytes());
    out.extend(rate.to_le_bytes());
    out.extend((rate * u32::from(block)).to_le_bytes());
    out.extend(block.to_le_bytes());
    out.extend(bits.to_le_bytes());
    out.extend(b"data");
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(data);
    out
}

fn plain_wav(samples: &[i16]) -> Vec<u8> {
    let data: Vec<u8> = samples.iter().flat_map(|v| v.to_le_bytes()).collect();
    wav(16_000, 1, 16, 1, &data)
}

fn put(studio: &Studio, name: &str, bytes: &[u8]) -> PathBuf {
    let path = studio.temp.path().join(name);
    fs::write(&path, bytes).unwrap();
    path
}

fn sample(name: &str) -> PathBuf {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/import");
    folder.join(name)
}

fn import(studio: &Studio, source: &Path) -> SessionView {
    let imported = studio.service.import_audio(source, &mut |_| {});
    imported.unwrap().expect("取りやめていない")
}

fn import_and_wait(studio: &mut Studio, source: &Path) -> SessionView {
    let id = import(studio, source).summary.id;
    studio.wait_state(SessionState::Ready);
    studio.service.session_view(&id).unwrap()
}

/// 行の範囲（ミリ秒）と文字
fn lines(view: &SessionView) -> Vec<(u64, u64, Option<&str>)> {
    let line = view.segments.iter();
    line.map(|s| (s.start_ms, s.end_ms, s.text.as_deref()))
        .collect()
}

fn assert_nothing_left(studio: &Studio) {
    assert_eq!(studio.service.list_sessions().unwrap(), []);
    assert_eq!(file_names(&studio.sessions_folder()), [""; 0]);
    assert_eq!(file_names(&studio.saved_root()), [""; 0]);
}

#[test]
fn an_imported_wav_becomes_the_same_minutes_as_a_recording() {
    let mut studio = Studio::ready("t72-same", FakeMics::with(&["A"]), quick_timings());
    let recorded = studio.start().summary.id;
    for loudness in VOICES {
        studio.mics.hear(mic_audio(loudness, 3 * SECOND));
        studio.mics.hear(mic_audio(0, 2 * SECOND));
    }
    studio.mics.wait_until_heard();
    studio.service.stop_recording(&recorded).unwrap();
    studio.wait_state(SessionState::Ready);
    let recorded_view = studio.service.session_view(&recorded).unwrap();
    // 仕上げた音声をそのまま取り込む
    let source = put(
        &studio,
        "試験.wav",
        &plain_wav(&studio.exported_audio(&recorded)),
    );
    let before = fs::read(&source).unwrap();

    let imported = import_and_wait(&mut studio, &source);
    let id = &imported.summary.id;
    assert_eq!(imported.summary.title, "試験", "題名は元のファイル名");
    assert_eq!(lines(&imported).len(), 3);
    assert_eq!(lines(&imported), lines(&recorded_view));
    assert_eq!(
        imported.summary.duration_ms,
        recorded_view.summary.duration_ms
    );
    let reasons = |id: &str| -> Vec<_> {
        let doc = studio.doc(id);
        doc.segments().iter().map(|s| s.cut()).collect()
    };
    assert_eq!(reasons(id), reasons(&recorded), "切り方も同じ");
    assert_eq!(studio.exported_audio(id), studio.exported_audio(&recorded));
    assert!(imported.audio_available);
    // 授業名の行だけが違う（取り込みでは、授業を聞かない）
    let recorded_note = studio.markdown(&recorded);
    let wanted = recorded_note.replace("- 授業：試験の授業\n", "");
    assert_ne!(wanted, recorded_note);
    assert_eq!(studio.markdown(id), wanted);
    assert_eq!(
        studio.doc(id).track().source(),
        &TrackSource::File {
            file_name: "試験.wav".into()
        }
    );
    assert_eq!(fs::read(&source).unwrap(), before, "元のファイルは変えない");

    // 取り込んだ物も、録音した物と同じに直せて、開き直しても残る
    let line = imported.segments[1].id.clone();
    studio.service.edit_segment(id, &line, "人の文字").unwrap();
    let studio = studio.relaunch();
    let again = studio.service.session_view(id).unwrap();
    assert_eq!(again.segments[1].text.as_deref(), Some("人の文字"));
    assert_eq!(again.summary.title, "試験");
    studio.service.shutdown();
}

/// mp3 と m4a は、縮めた時に少し変わる。行の数・切れ目・音の大きさが、元の作り物とほぼ同じこと
#[test]
fn compressed_files_give_the_same_lines() {
    for (name, slack) in [
        ("talk-lossless.m4a", 0.0),
        ("talk.m4a", 0.1),
        ("talk.mp3", 0.1),
    ] {
        let mut studio = studio("t72-forms");
        let mut last = 0;
        let source = sample(name);
        let imported = studio.service.import_audio(&source, &mut |p| last = p);
        assert_eq!(last, 100, "{name}：進み具合は最後まで届く");
        studio.wait_state(SessionState::Ready);
        let id = imported.unwrap().unwrap().summary.id;
        let view = studio.service.session_view(&id).unwrap();
        assert_eq!(view.summary.title, name.split('.').next().unwrap());
        let length = view.summary.duration_ms;
        assert!(length.abs_diff(15_000) <= 100, "{name}：{length} ミリ秒");
        assert_eq!(view.segments.len(), 3, "{name}");
        for (index, (line, loudness)) in view.segments.iter().zip(VOICES).enumerate() {
            let speech_start = index as u64 * 5_000;
            let wanted = speech_start.saturating_sub(300);
            assert!(line.start_ms.abs_diff(wanted) <= 100, "{name}：{line:?}");
            let text = line.text.as_deref().unwrap();
            let heard: f64 = text.trim_start_matches("音量").parse().unwrap();
            let off = (heard / f64::from(loudness) - 1.0).abs();
            assert!(off <= slack + 0.001, "{name}：{text}");
        }
        assert_eq!(studio.alert_count(IMPORT_DAMAGED_CODE), 0);
        studio.service.shutdown();
    }
}

/// 同じ音を、よくある WAV の形で書いた物。チャンネルは平均し、周波数は 16kHz に揃える
#[test]
fn common_wav_shapes_are_read() {
    let level = f32::from(VOICES[0]) / 32_768.0;
    let shapes: [(&str, u16, u16, Vec<u8>); 4] = [
        ("8bit", 8, 1, vec![(level * 128.0) as u8 + 128]),
        (
            "24bit",
            24,
            1,
            (i32::from(VOICES[0]) << 8).to_le_bytes()[..3].to_vec(),
        ),
        (
            "32bit",
            32,
            1,
            (i32::from(VOICES[0]) << 16).to_le_bytes().to_vec(),
        ),
        ("float", 32, 3, level.to_le_bytes().to_vec()),
    ];
    let mut studio = studio("t72-wav");
    for rate in [8_000, 44_100, 48_000] {
        for (name, bits, format, one) in &shapes {
            let silent = if *bits == 8 {
                vec![128]
            } else {
                vec![0; one.len()]
            };
            let count = rate as usize * 2;
            // 左右に同じ音
            let data = [one.repeat(count * 3), silent.repeat(count * 2)].concat();
            let source = put(
                &studio,
                &format!("{name}-{rate}.wav"),
                &wav(rate, 2, *bits, *format, &data),
            );
            let view = import_and_wait(&mut studio, &source);
            assert_eq!(view.summary.duration_ms, 5_000, "{name}-{rate}");
            assert_eq!(view.segments.len(), 1, "{name}-{rate}");
            let audio = studio.exported_audio(&view.summary.id);
            let middle = audio[SECOND + SECOND / 2];
            assert!(middle.abs_diff(VOICES[0]) <= 256, "{name}-{rate}：{middle}");
        }
    }
    studio.service.shutdown();
}

#[test]
fn the_name_of_the_file_becomes_a_usable_title() {
    let mut studio = studio("t72-title");
    let long = "長".repeat(130);
    for (file, title) in [
        (
            "会議 2026.12.28.wav".to_owned(),
            "会議 2026.12.28".to_owned(),
        ),
        (format!("{long}.wav"), "長".repeat(100)),
        ("大文字.WAV".to_owned(), "大文字".to_owned()),
    ] {
        let source = put(&studio, &file, &plain_wav(&talk(&[5_000])));
        assert_eq!(import_and_wait(&mut studio, &source).summary.title, title);
    }
    studio.service.shutdown();
}

/// 自動の題名と同じ文字のファイル名でも、人が付けた題名と同じに守る。使える文字が無い名前だけは、日時になる
#[test]
fn a_file_named_like_an_automatic_title_keeps_its_name() {
    let mut studio = studio("t72-untitled");
    studio.link_ai();
    let ask = |studio: &Studio, id: &str| {
        let points = json!([{ "text": "AI の要約。", "lines": [] }]);
        let summary = json!([{ "place": "whole", "points": points, "title": "AI の題名" }]);
        let args = json!({ "id": id, "version": studio.version(id), "summaries": summary });
        studio.ask_ai_json("save_summary", args)["title_used"].clone()
    };
    let sound = plain_wav(&talk(&[5_000]));
    let source = put(&studio, "無題の録音.wav", &sound);
    let id = import_and_wait(&mut studio, &source).summary.id;
    assert_eq!(ask(&studio, &id), false);
    // 授業だけを変える時も、開き直した後も、名前は変わらない
    let course = Some("試験の授業");
    let renamed = studio.service.rename_session(&id, "無題の録音", course);
    assert_eq!(renamed.unwrap().title, "無題の録音");
    let studio_again = studio.relaunch();
    assert_eq!(ask(&studio_again, &id), false);
    assert_eq!(studio_again.doc(&id).title(), "無題の録音");
    assert!(studio_again.markdown(&id).starts_with("# 無題の録音\n"));

    // 人が題名を空にしたら、録音した物と同じに、日時の題名へ戻って AI の題名を受け入れる
    let cleared = studio_again.service.rename_session(&id, "", None).unwrap();
    assert!(cleared.title.ends_with("の録音") && cleared.title != "無題の録音");
    assert_eq!(ask(&studio_again, &id), true);

    studio_again.service.shutdown();

    let mut studio = Studio::ready("t72-blank", FakeMics::default(), quick_timings());
    studio.link_ai();
    let source = put(&studio, "\u{3000}.wav", &sound);
    let blank = import_and_wait(&mut studio, &source).summary;
    assert!(blank.title.ends_with("の録音") && blank.title != "無題の録音");
    assert_eq!(ask(&studio, &blank.id), true);
    studio.service.shutdown();
}

/// 前の版（v0.9.0）は、知らない種類の音声があると記録を作り直してしまう。
/// 取り込んだ物も v0.9.0 が知っている形で書き、足した項目は v0.9.0 が書き戻しても読めること
#[test]
fn an_import_is_written_in_the_shape_the_first_release_can_read() {
    let mut studio = studio("t72-shape");
    let source = put(&studio, "無題の録音.wav", &plain_wav(&talk(&[5_000])));
    let id = import(&studio, &source).summary.id;
    let first: Value = serde_json::from_slice(&studio.session_bytes(&id)).unwrap();
    studio.wait_state(SessionState::Ready);
    studio.wait_saved(&id);
    let last: Value = serde_json::from_slice(&studio.session_bytes(&id)).unwrap();
    for record in [&first, &last] {
        assert_eq!(record["schemaVersion"], 1);
        assert_eq!(record["titleIsFromFile"], true);
        let track = &record["tracks"][0];
        assert_eq!(
            track["source"],
            json!({ "type": "microphone", "deviceName": "音声ファイル" })
        );
        assert_eq!(track["importedFileName"], "無題の録音.wav");
    }
    let doc = studio.doc(&id);
    let from_file = TrackSource::File {
        file_name: "無題の録音.wav".into(),
    };
    assert_eq!(doc.track().source(), &from_file);
    assert_eq!(serde_json::to_value(&doc).unwrap(), last);

    // 公開前の開発ビルドが書いた形も読め、次に書く時に今の形になる
    let mut old = last.clone();
    let track = old["tracks"][0].as_object_mut().unwrap();
    track.remove("importedFileName");
    track["source"] = json!({ "type": "file", "fileName": "無題の録音.wav" });
    let old: SessionDoc = serde_json::from_value(old).unwrap();
    assert_eq!(old, doc);
    assert_eq!(serde_json::to_value(&old).unwrap(), last);
    studio.service.shutdown();
}

#[test]
fn unreadable_files_leave_nothing() {
    let studio = studio("t72-bad");
    let whole = fs::read(sample("talk.m4a")).unwrap();
    for (name, bytes, code) in [
        ("空.wav", Vec::new(), ErrorCode::InvalidInput),
        (
            "文字.mp3",
            "音声ではありません。".repeat(500).into_bytes(),
            ErrorCode::InvalidInput,
        ),
        ("頭だけ.wav", plain_wav(&[]), ErrorCode::InvalidInput),
        (
            "目次なし.m4a",
            whole[..whole.len() / 2].to_vec(),
            ErrorCode::InvalidInput,
        ),
    ] {
        let source = put(&studio, name, &bytes);
        let error = studio
            .service
            .import_audio(&source, &mut |_| {})
            .unwrap_err();
        assert_eq!(error.code, code, "{name}：{}", error.message);
        assert_eq!(fs::read(&source).unwrap(), bytes);
        assert_nothing_left(&studio);
    }
    let missing = studio.temp.path().join("無い.wav");
    let error = studio
        .service
        .import_audio(&missing, &mut |_| {})
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::NotFound);
    assert_nothing_left(&studio);
    assert!(!studio.service.is_busy(), "失敗の後は、次を選べる");
    studio.service.shutdown();
}

/// 壊れたファイルは、読めた所を取り込み、読めない所があったことを1回知らせる
#[test]
fn a_damaged_file_keeps_what_could_be_read() {
    let cut = |bytes: &[u8], keep: usize| bytes[..bytes.len() * keep / 3].to_vec();
    let mp3 = fs::read(sample("talk.mp3")).unwrap();
    let mut holed = mp3.clone();
    let middle = holed.len() * 2 / 5..holed.len() * 3 / 5;
    holed[middle].fill(0);
    for (name, bytes, lines, is_told) in [
        ("途中まで.wav", cut(&plain_wav(&talk(&VOICES)), 2), 2, true),
        ("途中まで.mp3", cut(&mp3, 2), 2, true),
        ("穴.mp3", holed, 2, true),
        ("壊れていない.mp3", mp3, 3, false),
    ] {
        let mut studio = studio("t72-damaged");
        let source = put(&studio, name, &bytes);
        let view = import_and_wait(&mut studio, &source);
        assert_eq!(view.segments.len(), lines, "{name}：読めた分は残る");
        studio.wait_saved(&view.summary.id);
        while let Ok(event) = studio.events.try_recv() {
            studio.seen.push(event);
        }
        let told = studio.alert_count(IMPORT_DAMAGED_CODE);
        assert_eq!(told, usize::from(is_told), "{name}");
        studio.service.shutdown();
    }
}

#[test]
fn cancelling_leaves_nothing_and_the_next_one_works() {
    let mut studio = studio("t72-cancel");
    let source = put(&studio, "長い.wav", &plain_wav(&talk(&[5_000; 40])));
    let mut shown = Vec::new();
    let result = studio.service.import_audio(&source, &mut |percent| {
        shown.push(percent);
        assert!(
            studio.service.is_busy(),
            "取り込みの間は、閉じる前に確かめる"
        );
        assert_eq!(
            studio.service.list_sessions().unwrap(),
            [],
            "済むまで一覧に出ない"
        );
        let second = studio.service.import_audio(&source, &mut |_| {});
        assert_eq!(second.unwrap_err().code, ErrorCode::InvalidState);
        if percent >= 30 {
            studio.service.cancel_import();
        }
    });
    assert_eq!(result.unwrap(), None);
    assert!(*shown.last().unwrap() < 50, "すぐに止まる：{shown:?}");
    assert_nothing_left(&studio);
    assert!(!studio.service.is_busy());
    studio.service.cancel_import(); // 取り込んでいない時は、何も起きない
    assert_eq!(import_and_wait(&mut studio, &source).segments.len(), 40);
    studio.service.shutdown();
}

#[test]
fn the_progress_only_goes_up_and_reaches_the_end() {
    let studio = studio("t72-progress");
    let source = put(&studio, "長い.wav", &plain_wav(&talk(&[5_000; 60])));
    let mut shown = Vec::new();
    let imported = studio.service.import_audio(&source, &mut |p| shown.push(p));
    assert!(imported.unwrap().is_some());
    assert!(shown.windows(2).all(|two| two[0] < two[1]), "{shown:?}");
    assert!(shown.len() > 20 && shown.last() == Some(&100), "{shown:?}");
    studio.service.shutdown();
}

#[test]
fn it_refuses_while_recording_and_without_a_model_or_a_folder() {
    let mut studio = Studio::ready("t72-recording", FakeMics::with(&["A"]), quick_timings());
    let source = put(&studio, "会議.wav", &plain_wav(&talk(&[5_000])));
    let id = studio.start().summary.id;
    let refused = studio.service.import_audio(&source, &mut |_| {});
    assert_eq!(refused.unwrap_err().code, ErrorCode::AlreadyRecording);
    studio.service.stop_recording(&id).unwrap();
    studio.wait_state(SessionState::Ready);
    studio.service.shutdown();

    let studio = Studio::empty("t72-empty", FakeMics::default(), quick_timings());
    let source = put(&studio, "会議.wav", &plain_wav(&talk(&[5_000])));
    let refused = studio.service.import_audio(&source, &mut |_| {});
    assert_eq!(refused.unwrap_err().code, ErrorCode::ModelMissing);
    studio.import_model();
    assert!(studio.service.import_audio(&source, &mut |_| {}).is_err());
    assert_eq!(studio.service.list_sessions().unwrap(), []);
    studio.service.shutdown();
}

/// 取り込みの途中で録音を始めても、どちらも最後まで録れて、混ざらない
#[test]
fn a_recording_can_start_while_a_file_is_coming_in() {
    let mut studio = Studio::ready("t72-both", FakeMics::with(&["A"]), quick_timings());
    let source = put(&studio, "長い.wav", &plain_wav(&talk(&[5_000; 40])));
    let mut recorded = None;
    let imported = studio.service.import_audio(&source, &mut |percent| {
        if percent >= 30 && recorded.is_none() {
            recorded = Some(studio.start().summary.id);
            studio.mics.hear(mic_audio(7_000, 3 * SECOND));
            studio.mics.hear(mic_audio(0, 2 * SECOND));
        }
    });
    let imported = imported.unwrap().unwrap().summary.id;
    let recorded = recorded.unwrap();
    studio.mics.wait_until_heard();
    studio.service.stop_recording(&recorded).unwrap();
    studio.wait_state(SessionState::Ready);
    studio.wait_state(SessionState::Ready);
    let texts = |id: &str| -> Vec<Option<String>> {
        let view = studio.service.session_view(id).unwrap();
        view.segments.into_iter().map(|s| s.text).collect()
    };
    assert_eq!(texts(&recorded), [Some("音量7000".to_owned())]);
    assert_eq!(texts(&imported), vec![Some("音量5000".to_owned()); 40]);
    studio.service.shutdown();
}

/// 前の起動が取り込みの途中で落ちた時の下書きは、一覧に出ず、次の起動で消える
#[test]
fn a_draft_from_a_crash_is_swept_away() {
    let studio = studio("t72-draft");
    let draft = format!("{:026}.importing", 7);
    let ours = studio.sessions_folder().join(&draft);
    let not_ours = studio.sessions_folder().join("メモ.importing");
    for folder in [&ours, &not_ours] {
        fs::create_dir_all(folder).unwrap();
        fs::write(folder.join("audio.pcm"), [0; 64]).unwrap();
    }
    assert_eq!(studio.service.list_sessions().unwrap(), []);
    let studio = studio.relaunch();
    assert_eq!(studio.service.bootstrap().recovered_ids, [""; 0]);
    assert!(!ours.exists());
    assert!(not_ours.exists(), "アプリが作っていない物には触らない");
    studio.service.shutdown();
}

#[test]
fn speakers_highlights_and_the_linked_ai_work_as_usual() {
    let studio = studio("t72-after");
    studio.fetch_speaker_model();
    studio.fetch_text_model();
    studio.link_ai();
    // 声を聞き分けるには、1人が何度か、5秒より長く話している必要がある
    let one = |v: i16| [vec![v; 6 * SECOND], vec![0; 2 * SECOND]].concat();
    let sound = [vec![0; SECOND], [one(3_000), one(5_000)].concat().repeat(5)].concat();
    let source = put(&studio, "会議.wav", &plain_wav(&sound));
    let id = import(&studio, &source).summary.id;
    let view = studio.wait_speakers(&id, SpeakerProgress::Settled);
    let label = |n: usize| view.segments[n].speaker.as_ref().unwrap().label.clone();
    assert_eq!((label(0), label(1)), (label(2), label(3)));
    assert_ne!(label(0), label(1), "話者が分かれる");
    studio.wait_no_voices();

    studio.service.pick_highlights(&id).unwrap();
    studio.wait_text(&id, TextProgress::Done);

    let found = studio.ask_ai_json("find_minutes", json!({ "query": "会議" }));
    assert_eq!(found["minutes"][0]["id"], json!(id));
    let read = studio.ask_ai("read_minutes", json!({ "id": id })).unwrap();
    assert!(read.contains("音量3000") && read.contains("音量5000"));
    let version = studio.version(&id);
    let points = json!([{ "text": "AI の要約。", "lines": [1] }]);
    let summary = json!([{ "place": "whole", "points": points, "title": "AI の題名" }]);
    let args = json!({ "id": id, "version": version, "summaries": summary });
    studio.ask_ai("save_summary", args).unwrap();
    let note = studio.markdown(&id);
    assert!(
        note.contains("AI の要約。") && note.starts_with("# 会議\n"),
        "{note}"
    );
    let path = studio.service.playable_audio(&id).unwrap().unwrap();
    assert_eq!(read_wav(&path), sound);
    studio.service.shutdown();
}

/// 声の無い音も、録音と同じに、行の無い議事録になる
#[test]
fn silence_becomes_minutes_without_lines() {
    let mut studio = studio("t72-silence");
    let source = put(&studio, "無音.wav", &plain_wav(&[0; 3 * SECOND]));
    let view = import_and_wait(&mut studio, &source);
    assert_eq!((view.segments.len(), view.summary.duration_ms), (0, 3_000));
    assert_eq!(AUDIO_EXTENSIONS, ["wav", "mp3", "m4a"]);
    studio.service.shutdown();
}
