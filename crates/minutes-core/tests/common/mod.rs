//! テストで共通に使う道具。
#![allow(dead_code)]

pub mod recording;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use minutes_core::domain::segment::{CutReason, EngineStamp, MachineText, RecognitionOutcome};
use minutes_core::domain::session::{DictionaryEntry, NewSession, Scope, SessionDoc, TrackSource};
use minutes_core::domain::time::SampleRange;
use minutes_core::domain::view::ExportStatus;
use minutes_core::domain::{EntryId, SectionId, SegmentId, SessionId, TrackId, UnknownFields};
use minutes_core::ports::{Clock, IdSource};

pub const NOW: &str = "2026-12-24T10:30:00+09:00";

/// 同じ種なら同じ並びになる乱数（xorshift）
pub struct Random(u64);

impl Random {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    /// low 以上 high 以下
    pub fn between(&mut self, low: u64, high: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        low + (self.0 >> 11) % (high - low + 1)
    }
}

/// いつも同じ時刻を返す
pub struct FixedClock;
impl Clock for FixedClock {
    fn now_rfc3339(&self) -> String {
        NOW.into()
    }
}

/// 1から順に数字の ID を返す
#[derive(Default)]
pub struct CountingIds(AtomicU64);
impl CountingIds {
    /// 別に作った ID と重ならないよう、途中の番号から始める
    pub fn starting_at(first: u64) -> Self {
        Self(AtomicU64::new(first))
    }
}
impl IdSource for CountingIds {
    fn next_id(&self) -> String {
        format!("9{:025}", self.0.fetch_add(1, Ordering::Relaxed) + 1)
    }
}

pub fn segment_id(n: u64) -> SegmentId {
    SegmentId::new(format!("{n:026}")).unwrap()
}

pub fn section_id(n: u64) -> SectionId {
    SectionId::new(format!("8{n:025}")).unwrap()
}

pub fn session_id() -> SessionId {
    SessionId::new("01JFX0000000000000000000AB").unwrap()
}

pub fn new_doc(title: &str) -> SessionDoc {
    SessionDoc::new(NewSession {
        id: session_id(),
        track_id: TrackId::new("01JFX0000000000000000000AC").unwrap(),
        title: title.into(),
        course_id: None,
        created_at: NOW.into(),
        source: TrackSource::Microphone {
            device_name: "試験".into(),
        },
    })
    .unwrap()
}

pub fn seconds(start: u64, end: u64) -> SampleRange {
    SampleRange::new(start * 16_000, end * 16_000).unwrap()
}

pub fn machine(text: &str) -> MachineText {
    MachineText {
        text: text.into(),
        engine: EngineStamp {
            variant: "ternary".into(),
            model_sha256: "0".repeat(64),
            app_version: "test".into(),
            unknown: UnknownFields::new(),
        },
        recognized_at: NOW.into(),
        plain_text: None,
        vocabulary: None,
        unknown: UnknownFields::new(),
    }
}

/// 使い終わったら消える作業用フォルダ
pub struct TempFolder(PathBuf);

impl TempFolder {
    pub fn new(name: &str) -> Self {
        static COUNT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "minutes-core-{}-{}-{name}",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    /// 前からあるフォルダを受け持つ。使い終わったら消す
    pub fn adopt(path: &Path) -> Self {
        Self(path.to_owned())
    }
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn file_names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// 文字まで聞き取り終えた議事録。1行は10秒で、間は空けない
pub fn doc_with_lines(texts: &[&str]) -> SessionDoc {
    let mut doc = new_doc("試験");
    for (n, text) in texts.iter().enumerate() {
        let (id, start) = (segment_id(n as u64 + 1), n as u64 * 10);
        doc.append_segment(id.clone(), seconds(start, start + 10), CutReason::Pause)
            .unwrap();
        doc.start_next_recognition().unwrap();
        doc.apply_recognition(&id, RecognitionOutcome::Text(machine(text)))
            .unwrap();
    }
    doc
}

/// 録音と仕上げを終えた状態にする
pub fn finished(mut doc: SessionDoc) -> SessionDoc {
    doc.begin_finalizing(doc.track().total_samples()).unwrap();
    doc.finish(ExportStatus::NotYet).unwrap();
    doc
}

/// 全体に効く辞書の1語
pub fn word(n: u64, surface: &str, variants: &[&str]) -> DictionaryEntry {
    DictionaryEntry {
        id: EntryId::new(format!("7{n:025}")).unwrap(),
        surface: surface.into(),
        readings: Vec::new(),
        variants: variants.iter().map(|v| (*v).to_owned()).collect(),
        scope: Scope::Global,
        enabled: true,
        for_listening: true,
        created_at: NOW.into(),
        unknown: UnknownFields::new(),
    }
}

pub fn shown(doc: &SessionDoc) -> Vec<String> {
    let texts = doc.segments().iter().map(|s| doc.effective_text(s));
    texts.map(Option::unwrap_or_default).collect()
}
