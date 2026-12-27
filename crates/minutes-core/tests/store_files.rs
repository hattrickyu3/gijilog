//! 音声ファイルと書き出しの約束。

mod common;

use std::fs;

use common::{file_names, machine, new_doc, seconds, section_id, segment_id, TempFolder, NOW};
use minutes_core::domain::segment::{CutReason, RecognitionOutcome};
use minutes_core::domain::session::SessionDoc;
use minutes_core::domain::time::SampleRange;
use minutes_core::markdown::render_markdown;
use minutes_core::store::audio::{
    export_wav, sha256_bytes, sha256_file, AudioReader, WavSource, WorkingAudioWriter,
};
use minutes_core::store::export::{
    inspect_markdown, plan_markdown_write, write_markdown, MarkdownOnDisk, AUDIO_NAME,
    MARKDOWN_NAME,
};

fn ramp(count: usize) -> Vec<i16> {
    (0..count)
        .map(|i| (i * 31 % 65_536) as u16 as i16)
        .collect()
}

#[test]
fn pcm_and_wav_read_the_same_range() {
    let temp = TempFolder::new("audio");
    let samples = ramp(200_001);
    let mut writer = WorkingAudioWriter::create(temp.path()).unwrap();
    for chunk in samples.chunks(777) {
        writer.append(chunk).unwrap();
    }
    writer.flush().unwrap();
    assert_eq!(writer.total_samples(), 200_001);

    let mut pcm = AudioReader::open_pcm(&temp.path().join("audio.pcm")).unwrap();
    let sha = export_wav(&mut pcm, temp.path(), AUDIO_NAME).unwrap();
    let wav_path = temp.path().join(AUDIO_NAME);
    assert_eq!(sha256_file(&wav_path).unwrap(), sha);
    assert_eq!(
        file_names(temp.path()),
        ["audio.pcm", AUDIO_NAME],
        "一時ファイルが残らない"
    );

    let mut wav = AudioReader::open_wav(&wav_path).unwrap();
    assert_eq!(wav.total_samples(), 200_001);
    for (start, end) in [
        (0u64, 1u64),
        (0, 200_001),
        (200_000, 200_001),
        (12_345, 67_890),
    ] {
        let range = SampleRange::new(start, end).unwrap();
        let want = &samples[start as usize..end as usize];
        assert_eq!(pcm.read_range(range).unwrap(), want);
        assert_eq!(wav.read_range(range).unwrap(), want);
    }
    assert!(pcm
        .read_range(SampleRange::new(0, 200_002).unwrap())
        .is_err());

    // エンジン側の読み込みでも、同じ長さの WAV として読める
    let mut source = WavSource::open(&wav_path).unwrap();
    assert_eq!((source.sample_rate(), source.channels()), (16_000, 1));
    let mut all = Vec::new();
    loop {
        let part = source.read_frames(10_000).unwrap();
        if part.is_empty() {
            break;
        }
        all.extend(part);
    }
    assert_eq!(all, samples);
}

#[test]
fn an_existing_recording_is_never_overwritten() {
    let temp = TempFolder::new("audio-exists");
    WorkingAudioWriter::create(temp.path())
        .unwrap()
        .sync()
        .unwrap();
    assert!(WorkingAudioWriter::create(temp.path()).is_err());
}

#[test]
fn files_that_are_not_pcm16_wav_are_refused() {
    let temp = TempFolder::new("audio-bad");
    let path = temp.path().join("x.wav");
    for bytes in [
        &b""[..],
        b"RIFF\0\0\0\0WAVE",
        b"not a wav file at all............",
    ] {
        fs::write(&path, bytes).unwrap();
        assert!(WavSource::open(&path).is_err());
    }
}

/// P6：外で書き換えられた議事録.md に気づく。自分が書いたものは誤らない
#[test]
fn outside_changes_to_markdown_are_noticed() {
    let temp = TempFolder::new("md");
    let mut export = new_doc("x").export().clone();
    assert_eq!(
        inspect_markdown(temp.path(), &export).unwrap(),
        MarkdownOnDisk::Absent
    );

    export = plan_markdown_write(&export, &MarkdownOnDisk::Absent, "一版");
    write_markdown(temp.path(), "一版").unwrap();
    assert_eq!(file_names(temp.path()), [MARKDOWN_NAME]);
    let ours = inspect_markdown(temp.path(), &export).unwrap();
    assert_eq!(ours, MarkdownOnDisk::Ours(sha256_bytes("一版".as_bytes())));

    // 記録を保存した後、書く前に2回続けて落ちた場合
    export = plan_markdown_write(&export, &ours, "二版");
    let still_ours = inspect_markdown(temp.path(), &export).unwrap();
    assert_eq!(still_ours, ours);
    export = plan_markdown_write(&export, &still_ours, "三版");
    assert_eq!(inspect_markdown(temp.path(), &export).unwrap(), ours);

    fs::write(temp.path().join(MARKDOWN_NAME), "人が外で直した").unwrap();
    assert_eq!(
        inspect_markdown(temp.path(), &export).unwrap(),
        MarkdownOnDisk::ChangedOutside
    );
}

fn doc_with_lines(lines: &[(&str, CutReason)]) -> SessionDoc {
    let mut doc = new_doc("経営学入門 *第12回*");
    for (n, (text, cut)) in lines.iter().enumerate() {
        let n = n as u64;
        let id = segment_id(n + 1);
        doc.append_segment(id.clone(), seconds(n * 10, n * 10 + 10), *cut)
            .unwrap();
        doc.start_next_recognition().unwrap();
        let outcome = match *text {
            "" => RecognitionOutcome::NoSpeech,
            "失敗" => RecognitionOutcome::Failed {
                code: "CRASHED".into(),
                attempts: 2,
            },
            text => RecognitionOutcome::Text(machine(text)),
        };
        doc.apply_recognition(&id, outcome).unwrap();
    }
    doc
}

#[test]
fn markdown_matches_the_design() {
    use CutReason::{Forced, Pause};
    let mut doc = doc_with_lines(&[
        ("最初の行。", Pause),
        ("途中で", Forced),
        ("", Forced),
        ("切れた_話。", Pause),
        ("失敗", Pause),
        ("", Forced),
        ("別の段落。", Pause),
        ("消される行", Pause),
    ]);
    doc.apply_human_edit(&segment_id(8), "", NOW.into())
        .unwrap();
    assert_eq!(
        render_markdown(&doc, Some("経営学入門")),
        "# 経営学入門 \\*第12回\\*\n\n\
         - 日時：2026-12-24 10:30\n\
         - 授業：経営学入門\n\
         - 長さ：1分\n\
         - 音声：[音声.wav](音声.wav)\n\n\
         **00:00:00**　最初の行。\n\n\
         **00:00:10**　途中で切れた\\_話。\n\n\
         **00:00:40**　（聞き取れませんでした）\n\n\
         **00:01:00**　別の段落。\n"
    );
    assert!(!render_markdown(&doc, None).contains("授業："));
}

#[test]
fn speakers_and_sections_appear_in_the_markdown() {
    use CutReason::{Forced, Pause};
    let mut doc = doc_with_lines(&[
        ("先生の話が", Forced),
        ("続く。", Forced),
        ("学生が割り込む。", Forced),
        ("区切りの", Forced),
        ("後ろ。", Pause),
    ]);
    let speak = |doc: &mut SessionDoc, n, name: &str| {
        doc.set_speaker(&segment_id(n), name, NOW.into()).unwrap();
    };
    speak(&mut doc, 1, "先生");
    speak(&mut doc, 2, "先生");
    speak(&mut doc, 3, "*学生*");
    doc.add_section(section_id(1), 0, "はじめに").unwrap();
    doc.add_section(section_id(2), 40_000, "").unwrap();
    doc.add_section(section_id(3), 50_000, "行の無い章")
        .unwrap();
    let markdown = render_markdown(&doc, None);
    let (_, body) = markdown.split_once("(音声.wav)\n").unwrap();
    assert_eq!(
        body,
        "\n## はじめに\n\n\
         **00:00:00**　**先生**：先生の話が続く。\n\n\
         **00:00:20**　**\\*学生\\***：学生が割り込む。\n\n\
         **00:00:30**　区切りの\n\n\
         ## 00:00:40\n\n\
         **00:00:40**　後ろ。\n\n\
         ## 行の無い章\n"
    );
}

/// 話者係は、開いた音声を受け取ってから読む。その間に書き出しが済んで消されても、読めること（T-48）
#[test]
fn an_opened_audio_can_be_read_after_the_file_is_deleted() {
    let temp = TempFolder::new("audio-open-delete");
    let sound = ramp(32_000);
    let mut writer = WorkingAudioWriter::create(temp.path()).unwrap();
    writer.append(&sound).unwrap();
    writer.flush().unwrap();
    drop(writer);
    let path = temp.path().join("audio.pcm");
    let mut opened = AudioReader::open_pcm(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    assert!(AudioReader::open_pcm(&path).is_err(), "もう開けない");
    assert_eq!(opened.read_range(seconds(1, 2)).unwrap(), sound[16_000..]);
    assert_eq!(opened.read_range(seconds(0, 2)).unwrap(), sound);
}
