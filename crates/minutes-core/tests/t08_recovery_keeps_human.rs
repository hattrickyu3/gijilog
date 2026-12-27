//! T-08（復旧の分）と、設計書 9.5 の復旧の手順。

mod common;

use std::fs;
use std::path::Path;

use common::{
    file_names, machine, new_doc, seconds, section_id, segment_id, session_id, CountingIds,
    FixedClock, TempFolder, NOW,
};
use minutes_core::domain::segment::{CutReason, RecogState, RecognitionOutcome};
use minutes_core::domain::session::{AudioLocation, SessionDoc, SessionState};
use minutes_core::speech::detector::SpeechDetector;
use minutes_core::speech::segmenter::SegmenterConfig;
use minutes_core::store::audio::WorkingAudioWriter;
use minutes_core::store::recovery::{
    find_unfinished, recover_session, RecoveryTools, RECOVERED_TITLE,
};
use minutes_core::store::session_repo::SessionRepo;
use minutes_core::store::StoreError;

/// 音が大きければ話し声とみなす、試験用の検出器
struct Loudness;
impl SpeechDetector for Loudness {
    fn score(&mut self, frame: &[i16]) -> f32 {
        if frame.iter().any(|v| v.abs() > 1_000) {
            0.9
        } else {
            0.0
        }
    }
    fn reset(&mut self) {}
}

fn recover(folder: &Path) -> Result<Option<SessionDoc>, StoreError> {
    recover_session(
        folder,
        &mut RecoveryTools {
            detector: &mut Loudness,
            segmenter: SegmenterConfig::default(),
            ids: &CountingIds::default(),
            clock: &FixedClock,
        },
    )
}

fn write_audio(folder: &Path, parts: &[(u64, i16)]) {
    let mut writer = WorkingAudioWriter::create(folder).unwrap();
    for (secs, loudness) in parts {
        writer
            .append(&vec![*loudness; (*secs * 16_000) as usize])
            .unwrap();
    }
    writer.sync().unwrap();
}

/// 4行：認識済み／人が直した／認識中のまま／人が書いたが音声が残っていない
fn interrupted_doc() -> SessionDoc {
    let mut doc = new_doc("途中で落ちた");
    for (n, (start, end)) in [(0, 10), (10, 20), (20, 30), (40, 50)]
        .into_iter()
        .enumerate()
    {
        doc.append_segment(
            segment_id(n as u64 + 1),
            seconds(start, end),
            CutReason::Pause,
        )
        .unwrap();
    }
    for n in 1..=2 {
        doc.start_next_recognition().unwrap();
        doc.apply_recognition(&segment_id(n), RecognitionOutcome::Text(machine("原文")))
            .unwrap();
    }
    doc.start_next_recognition().unwrap();
    doc.apply_human_edit(&segment_id(2), "人の文字", NOW.into())
        .unwrap();
    doc.apply_human_edit(&segment_id(4), "音声の無い行の文字", NOW.into())
        .unwrap();
    doc.set_speaker(&segment_id(3), "先生", NOW.into()).unwrap();
    doc.add_section(section_id(1), 10_000, "人の区切り")
        .unwrap();
    doc
}

#[test]
fn t08_recovery_does_not_touch_locked_lines() {
    let temp = TempFolder::new("t08");
    let before = interrupted_doc();
    SessionRepo::new(temp.path()).save(&before).unwrap();
    write_audio(temp.path(), &[(25, 5_000)]);

    let after = recover(temp.path()).unwrap().unwrap();

    for segment in before.segments().iter().filter(|s| s.is_locked()) {
        let kept = after.segment(segment.id()).expect("人の行は消えない");
        assert_eq!(kept.human(), segment.human());
        assert_eq!(after.effective_text(kept), before.effective_text(segment));
    }
    let speaker = |doc: &SessionDoc| {
        doc.segment(&segment_id(3))
            .unwrap()
            .speaker()
            .map(str::to_owned)
    };
    assert_eq!(speaker(&after).as_deref(), Some("先生"));
    assert_eq!(after.sections(), before.sections());
    assert_eq!(after.state(), SessionState::Finalizing);
    assert_eq!(
        after
            .segments()
            .iter()
            .filter(|s| *s.recog() == RecogState::Running)
            .count(),
        0
    );
    let shrunk = after.segment(&segment_id(3)).unwrap();
    assert_eq!(shrunk.range(), seconds(20, 25), "音声の終わりまで縮める");
    assert_eq!(
        SessionRepo::new(temp.path()).load().unwrap().doc,
        after,
        "保存されている"
    );
}

#[test]
fn unsegmented_tail_is_cut_again_as_recovery() {
    let temp = TempFolder::new("tail");
    let mut doc = new_doc("続きがある");
    doc.append_segment(segment_id(1), seconds(0, 10), CutReason::Pause)
        .unwrap();
    SessionRepo::new(temp.path()).save(&doc).unwrap();
    write_audio(temp.path(), &[(10, 5_000), (2, 0), (6, 5_000), (2, 0)]);

    let after = recover(temp.path()).unwrap().unwrap();
    assert_eq!(after.track().total_samples(), 20 * 16_000);
    assert_eq!(after.track().segmented_until(), 20 * 16_000);
    assert_eq!(after.segments().len(), 2);
    let added = &after.segments()[1];
    assert_eq!(added.cut(), CutReason::Recovery);
    assert_eq!(*added.recog(), RecogState::Queued);
    assert!(added.range().start() <= 12 * 16_000 && added.range().end() >= 18 * 16_000);
}

#[test]
fn unreadable_record_is_rebuilt_from_audio_and_kept_aside() {
    let temp = TempFolder::new("broken");
    let folder = temp.path().join(session_id().as_str());
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("session.json"), b"{ broken").unwrap();
    write_audio(&folder, &[(6, 5_000)]);
    assert_eq!(
        find_unfinished(temp.path()).unwrap(),
        std::slice::from_ref(&folder)
    );

    let doc = recover(&folder).unwrap().unwrap();
    assert_eq!(doc.title(), RECOVERED_TITLE);
    assert_eq!(doc.id(), &session_id());
    assert_eq!(doc.segments().len(), 1);
    assert_eq!(
        fs::read(folder.join("session.json.broken")).unwrap(),
        b"{ broken"
    );
}

#[test]
fn lost_audio_does_not_erase_the_text() {
    let temp = TempFolder::new("no-audio");
    let before = interrupted_doc();
    SessionRepo::new(temp.path()).save(&before).unwrap();
    let after = recover(temp.path()).unwrap().unwrap();
    assert_eq!(*after.track().location(), AudioLocation::Missing);
    assert_eq!(after.segments().len(), before.segments().len());
    assert_eq!(
        after.segments()[0].machine(),
        before.segments()[0].machine()
    );
}

#[test]
fn finished_and_newer_records_are_left_alone() {
    let temp = TempFolder::new("leave");
    let folder = temp.path().join(session_id().as_str());
    fs::create_dir(&folder).unwrap();
    let mut json = serde_json::to_value(new_doc("新しい版")).unwrap();
    json["schemaVersion"] = 2.into();
    json["state"] = "somethingNew".into();
    let bytes = serde_json::to_vec(&json).unwrap();
    fs::write(folder.join("session.json"), &bytes).unwrap();
    write_audio(&folder, &[(6, 5_000)]);

    assert!(find_unfinished(temp.path()).unwrap().is_empty());
    assert!(matches!(
        recover(&folder),
        Err(StoreError::NewerSchema { found: 2 })
    ));
    assert_eq!(fs::read(folder.join("session.json")).unwrap(), bytes);
    assert_eq!(file_names(&folder), ["audio.pcm", "session.json"]);
}
