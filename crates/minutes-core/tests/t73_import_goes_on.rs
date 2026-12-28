//! T-73：取り込んだ音声を文字にしている途中でアプリを終えても、次の起動で続きが済む。

mod common;

use std::fs;

use common::recording::{quick_timings, FakeMics, Studio};
use minutes_core::domain::session::SessionState;

#[test]
fn the_rest_is_recognized_after_a_restart() {
    // この試験だけの別プロセスなので、ほかの試験は遅くならない
    std::env::set_var("MINUTES_TEST_SLOW_MS", "50");
    let studio = Studio::ready("t73", FakeMics::default(), quick_timings());
    let one: Vec<i16> = [vec![5_000; 48_000], vec![0; 32_000]].concat();
    let data: Vec<u8> = one
        .repeat(30)
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    let mut wav = b"RIFF".to_vec();
    wav.extend((36 + data.len() as u32).to_le_bytes());
    wav.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\x3e\0\0\0\x7d\0\0\x02\0\x10\0data");
    wav.extend((data.len() as u32).to_le_bytes());
    wav.extend(data);
    let source = studio.temp.path().join("続き.wav");
    fs::write(&source, wav).unwrap();
    let imported = studio.service.import_audio(&source, &mut |_| {});
    let id = imported.unwrap().unwrap().summary.id;
    studio.service.shutdown();
    fs::remove_file(&source).unwrap(); // 取り込んだ後は、元のファイルが無くてもよい
    let waiting = |studio: &Studio| {
        let doc = studio.doc(&id);
        let blank = doc
            .segments()
            .iter()
            .filter(|s| doc.effective_text(s).is_none());
        blank.count()
    };
    assert!(waiting(&studio) > 0, "途中で終えられていない");

    let mut studio = studio.relaunch();
    studio.service.bootstrap();
    studio.wait_state(SessionState::Ready);
    assert_eq!(waiting(&studio), 0);
    assert_eq!(studio.doc(&id).segments().len(), 30);
    assert_eq!(studio.exported_audio(&id).len(), one.len() * 30);
    studio.service.shutdown();
}
