//! T-16：録音中にマイクを抜くと interrupted になり、挿し直すと続く。別のマイクには替わらない。
//!
//! 身代わりのマイクで、待ち時間だけを縮めて確かめる。本物の抜き差しは、手作業で別に確かめる。

mod common;

use std::time::Duration;

use common::recording::{mic_audio, quick_timings, request, FakeMics, Studio};
use common::TempFolder;
use minutes_core::domain::session::SessionState;
use minutes_core::domain::view::{ErrorCode, ExportStatus};
use minutes_core::ports::CoreEvent;

const SECOND: usize = 16_000;

#[test]
fn t16_unplugging_interrupts_and_replugging_the_same_mic_continues() {
    // B はずっとつながっている。A を抜くと、B が Windows の既定になる
    let mics = FakeMics::with(&["A", "B"]);
    let mut studio = Studio::ready("t16-replug", mics.clone(), quick_timings());
    let id = studio.start().summary.id;
    mics.hear(mic_audio(5_000, 3 * SECOND));
    mics.wait_until_heard();

    mics.unplug("A");
    let summary = studio.wait_state(SessionState::Interrupted);
    assert_eq!(summary.duration_ms, 3_000, "抜く前の音は全部残る");
    studio.wait_alert("MIC_LOST");
    // 何度か探す時間を置いても、別のマイクは開かない
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(mics.opened(), ["A"]);
    assert_eq!(
        studio.service.session_view(&id).unwrap().summary.state,
        SessionState::Interrupted
    );

    mics.plug("A");
    studio.wait_state(SessionState::Recording);
    studio.wait_alert("MIC_BACK");
    mics.hear(mic_audio(6_000, 2 * SECOND));
    mics.wait_until_heard();
    studio.service.stop_recording(&id).unwrap();
    let ready = studio.wait_state(SessionState::Ready);
    assert!(matches!(ready.export_status, ExportStatus::Saved { .. }));

    assert_eq!(mics.opened(), ["A", "A"], "同じマイクだけを開く");
    let view = studio.service.session_view(&id).unwrap();
    let lines: Vec<_> = view
        .segments
        .iter()
        .map(|s| (s.start_ms, s.end_ms, s.text.as_deref().unwrap()))
        .collect();
    assert_eq!(lines, [(0, 3_000, "音量5000"), (3_000, 5_000, "音量6000")]);
    let mut expected = vec![5_000i16; 3 * SECOND];
    expected.extend(vec![6_000i16; 2 * SECOND]);
    assert_eq!(
        studio.exported_audio(&id),
        expected,
        "抜き差しの前後の音が全部ある"
    );
    let doc = studio.doc(&id);
    let marks: Vec<u64> = doc.track().clock_marks().iter().map(|m| m.sample).collect();
    assert_eq!(marks, [0, 48_000], "戻った所に実時刻の印が付く");
    assert!(!mics.is_awake(), "止めたらスリープを許す");
    studio.service.shutdown();
}

/// Windows は、抜けたことを知らせずに音だけ止めることがある
#[test]
fn t16_a_mic_that_just_goes_quiet_is_treated_as_lost() {
    let mics = FakeMics::with(&["A", "B"]);
    let timings = minutes_core::recording::recorder::RecorderTimings {
        stalled_after: Duration::from_millis(150),
        ..quick_timings()
    };
    let mut studio = Studio::ready("t16-stall", mics.clone(), timings);
    studio.start();
    mics.hear(mic_audio(5_000, SECOND));
    studio.wait_state(SessionState::Interrupted);
    studio.wait_state(SessionState::Recording);
    assert!(mics.opened().iter().all(|id| id == "A"));
    studio.service.shutdown();
}

#[test]
fn t16_giving_up_pauses_and_only_a_person_can_choose_another_mic() {
    let mics = FakeMics::with(&["A", "B"]);
    let mut studio = Studio::ready("t16-give-up", mics.clone(), quick_timings());
    let id = studio.start().summary.id;
    mics.hear(mic_audio(5_000, 2 * SECOND));
    mics.wait_until_heard();
    mics.unplug("A");
    studio.wait_state(SessionState::Interrupted);
    // 探している間に「再開」を押しても、無いマイクの代わりは開かない
    let error = studio.service.resume_recording(&id, None).unwrap_err();
    assert_eq!(error.code, ErrorCode::MicNotFound);

    studio.wait_state(SessionState::Paused);
    studio.wait_alert("MIC_NOT_FOUND");
    assert_eq!(mics.opened(), ["A"]);
    assert!(!mics.is_awake());
    // あきらめた後に挿し直しても、勝手には録り始めない
    mics.plug("A");
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(mics.opened(), ["A"]);

    studio
        .service
        .resume_recording(&id, Some("B".into()))
        .unwrap();
    assert_eq!(mics.opened(), ["A", "B"]);
    mics.hear(mic_audio(7_000, 2 * SECOND));
    mics.wait_until_heard();
    studio.service.stop_recording(&id).unwrap();
    studio.wait_state(SessionState::Ready);
    assert_eq!(studio.exported_audio(&id).len(), 4 * SECOND);
    studio.service.shutdown();
}

#[test]
fn t16_stopping_while_the_mic_is_gone_still_finishes() {
    let mics = FakeMics::with(&["A"]);
    let mut studio = Studio::ready("t16-stop", mics.clone(), quick_timings());
    let id = studio.start().summary.id;
    mics.hear(mic_audio(5_000, 2 * SECOND));
    mics.wait_until_heard();
    mics.unplug("A");
    studio.wait_state(SessionState::Interrupted);
    studio.service.stop_recording(&id).unwrap();
    studio.wait_state(SessionState::Ready);
    assert_eq!(studio.exported_audio(&id).len(), 2 * SECOND);
    let revs: Vec<u64> = studio
        .seen
        .iter()
        .filter_map(|e| match e {
            CoreEvent::SegmentUpserted { rev, .. } | CoreEvent::SessionUpdated { rev, .. } => {
                Some(*rev)
            }
            _ => None,
        })
        .collect();
    assert_eq!(revs, (1..=revs.len() as u64).collect::<Vec<_>>());
    studio.service.shutdown();
}

#[test]
fn t16_choosing_the_default_pins_that_very_device() {
    let mics = FakeMics::with(&["A", "B"]);
    let studio = Studio::ready("t16-default", mics.clone(), quick_timings());
    studio
        .service
        .start_recording(&request("既定で始める", None))
        .unwrap();
    // 既定が B に替わっても、開いているのは A のまま
    mics.unplug("A");
    mics.plug("A");
    std::thread::sleep(Duration::from_millis(150));
    assert!(mics.opened().iter().all(|id| id == "A"));
    studio.service.shutdown();
    let _: &TempFolder = &studio.temp;
}
