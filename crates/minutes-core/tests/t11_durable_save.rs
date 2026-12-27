//! T-11：編集の保存が成功した直後に強制終了しても残る。書き込みのどの段で止めても読める版がある。
//!
//! 本物の強制終了を試すため、このテスト自身をもう1つのプロセスとして起動し、途中で `abort` させる。

mod common;

use std::io::Error;
use std::path::Path;
use std::process::Command;

use common::{machine, new_doc, seconds, segment_id, TempFolder, NOW};
use minutes_core::domain::segment::{CutReason, RecognitionOutcome};
use minutes_core::domain::session::SessionDoc;
use minutes_core::store::atomic::WriteStage;
use minutes_core::store::session_repo::SessionRepo;

const FOLDER_ENV: &str = "MINUTES_T11_FOLDER";
const STAGE_ENV: &str = "MINUTES_T11_STAGE";
const EDITED: &str = "強制終了の直前に直した文字";
const STAGES: [WriteStage; 4] = [
    WriteStage::HalfWritten,
    WriteStage::TempSynced,
    WriteStage::PreviousKept,
    WriteStage::Committed,
];

fn recognized_doc() -> SessionDoc {
    let mut doc = new_doc("保存の試験");
    doc.append_segment(segment_id(1), seconds(0, 10), CutReason::Pause)
        .unwrap();
    doc.start_next_recognition().unwrap();
    doc.apply_recognition(
        &segment_id(1),
        RecognitionOutcome::Text(machine("認識の文字")),
    )
    .unwrap();
    doc
}

fn shown_text(folder: &Path) -> String {
    let doc = SessionRepo::new(folder).load().expect("読める版がある").doc;
    doc.effective_text(&doc.segments()[0]).unwrap()
}

/// 子プロセスとして呼ばれた時だけ動く。編集を保存し、指定された段で異常終了する
#[test]
fn child_process_entry() {
    let Ok(folder) = std::env::var(FOLDER_ENV) else {
        return;
    };
    let stop_at = std::env::var(STAGE_ENV).unwrap();
    let repo = SessionRepo::new(Path::new(&folder));
    let mut doc = repo.load().unwrap().doc;
    doc.apply_human_edit(&segment_id(1), EDITED, NOW.into())
        .unwrap();
    repo.save_with_hook(&doc, &mut |stage| {
        if format!("{stage:?}") == stop_at {
            std::process::abort();
        }
        Ok(())
    })
    .unwrap();
    std::process::abort(); // 成功を返した直後の強制終了
}

fn run_child(folder: &Path, stop_at: &str) {
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["child_process_entry", "--exact", "--test-threads=1"])
        .env(FOLDER_ENV, folder)
        .env(STAGE_ENV, stop_at)
        .output()
        .unwrap()
        .status;
    assert!(!status.success(), "異常終了しているはず");
}

#[test]
fn t11_edit_survives_a_kill_right_after_success() {
    let temp = TempFolder::new("t11-success");
    SessionRepo::new(temp.path())
        .save(&recognized_doc())
        .unwrap();
    run_child(temp.path(), "なし");
    assert_eq!(shown_text(temp.path()), EDITED);
}

#[test]
fn t11_a_kill_at_any_stage_leaves_a_readable_version() {
    for stage in STAGES {
        let temp = TempFolder::new("t11-stage");
        let repo = SessionRepo::new(temp.path());
        repo.save(&recognized_doc()).unwrap();
        run_child(temp.path(), &format!("{stage:?}"));
        let text = shown_text(temp.path());
        let expected = match stage {
            WriteStage::HalfWritten => "認識の文字",
            // 一時ファイルまでディスクに届いていれば、番号の新しいそちらを使う（点検の低-4）
            _ => EDITED,
        };
        assert_eq!(text, expected, "{stage:?}");

        // 止まった後の状態からでも、続けて保存できる
        let mut doc = repo.load().unwrap().doc;
        doc.apply_human_edit(&segment_id(1), "その次の編集", NOW.into())
            .unwrap();
        repo.save(&doc).unwrap();
        assert_eq!(shown_text(temp.path()), "その次の編集");
    }
}

/// 落ちた後の保存でもう一度落ちる、という二重の事故でも読める版がある
#[test]
fn t11_two_failures_in_a_row_still_leave_a_readable_version() {
    for first in STAGES {
        for second in STAGES {
            let temp = TempFolder::new("t11-twice");
            let repo = SessionRepo::new(temp.path());
            repo.save(&recognized_doc()).unwrap();
            for stop in [first, second] {
                let mut doc = repo.load().unwrap().doc;
                doc.apply_human_edit(&segment_id(1), EDITED, NOW.into())
                    .unwrap();
                let result = repo.save_with_hook(&doc, &mut |stage| {
                    if stage == stop {
                        Err(Error::other("止める"))
                    } else {
                        Ok(())
                    }
                });
                assert!(result.is_err());
            }
            // 1回目で書き切れた版は、2回目がどこで落ちても失わない
            let is_kept = first != WriteStage::HalfWritten || second != WriteStage::HalfWritten;
            let expected = if is_kept { EDITED } else { "認識の文字" };
            assert_eq!(shown_text(temp.path()), expected, "{first:?} → {second:?}");
        }
    }
}

/// 停電で最後の改名だけが失われた形：古い版が本物の名前に、新しい版が `.tmp` にある
#[test]
fn the_newest_readable_version_wins_wherever_it_is() {
    let temp = TempFolder::new("t11-newest");
    let repo = SessionRepo::new(temp.path());
    let mut doc = recognized_doc();
    repo.save(&doc).unwrap();
    doc.apply_human_edit(&segment_id(1), EDITED, NOW.into())
        .unwrap();
    let place = |name: &str| temp.path().join(name);
    let newer = serde_json::to_vec(&doc).unwrap();
    std::fs::write(place("session.json.tmp"), &newer).unwrap();
    assert_eq!(shown_text(temp.path()), EDITED);
    // 途中で切れた一時ファイルは使わない
    std::fs::write(place("session.json.tmp"), &newer[..newer.len() / 2]).unwrap();
    assert_eq!(shown_text(temp.path()), "認識の文字");
    // 控えの方が古ければ、もちろん本物を使う
    std::fs::remove_file(place("session.json.tmp")).unwrap();
    repo.save(&doc).unwrap();
    assert_eq!(shown_text(temp.path()), EDITED);
}

#[test]
fn an_empty_folder_is_reported_as_no_session() {
    let temp = TempFolder::new("t11-none");
    assert!(SessionRepo::new(temp.path()).load().is_err());
}
