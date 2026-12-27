//! 途中で終わった録音の修復（設計書 9.5）。

use std::path::{Path, PathBuf};

use super::audio::{AudioReader, WORKING_AUDIO_NAME};
use super::session_list::session_folders;
use super::session_repo::SessionRepo;
use super::StoreError;
use crate::domain::segment::CutReason;
use crate::domain::session::{AudioLocation, NewSession, SessionDoc, SessionState, TrackSource};
use crate::domain::time::SampleRange;
use crate::domain::{DomainError, SegmentId, SessionId, TrackId};
use crate::ports::{Clock, IdSource};
use crate::speech::detector::{SpeechDetector, FRAME_SAMPLES};
use crate::speech::segmenter::{Segmenter, SegmenterConfig};

pub const RECOVERED_TITLE: &str = "復旧した録音";

/// 復旧に使う道具
pub struct RecoveryTools<'a> {
    pub detector: &'a mut dyn SpeechDetector,
    pub segmenter: SegmenterConfig,
    pub ids: &'a dyn IdSource,
    pub clock: &'a dyn Clock,
}

/// `ready` でない議事録のフォルダを探す。読めないものも、直す対象として含める。
/// 新しい版のアプリの記録は含めない
pub fn find_unfinished(sessions_folder: &Path) -> Result<Vec<PathBuf>, StoreError> {
    let mut found = session_folders(sessions_folder)?;
    found.retain(|folder| match SessionRepo::new(folder).load() {
        Ok(loaded) => !loaded.read_only && loaded.doc.state() != SessionState::Ready,
        Err(StoreError::NewerSchema { .. }) => false,
        Err(_) => true,
    });
    Ok(found)
}

/// 途中で終わった議事録を直し、`finalizing` にして保存する。`ready` なら何もせず `None`。
///
/// 約束：
///   - 人の欄は変えない。人の欄がある行は消さない
///   - `audio.pcm` を変えない
///   - 終わった後に「認識中」の行は無い。残りの認識と書き出しは `SessionActor` が続ける
///   - 新しい版のアプリの記録には触れない
pub fn recover_session(
    session_folder: &Path,
    tools: &mut RecoveryTools<'_>,
) -> Result<Option<SessionDoc>, StoreError> {
    let repo = SessionRepo::new(session_folder);
    let mut doc = match repo.load() {
        Ok(loaded) if loaded.read_only => {
            return Err(StoreError::NewerSchema {
                found: u64::from(loaded.doc.schema_version()),
            })
        }
        Ok(loaded) if loaded.doc.state() == SessionState::Ready => return Ok(None),
        Ok(loaded) => loaded.doc,
        Err(StoreError::Invalid { .. } | StoreError::NoSession(_)) => {
            if !session_folder.join(WORKING_AUDIO_NAME).exists() {
                return Err(StoreError::NoSession(session_folder.to_owned()));
            }
            let doc = blank_doc(session_folder, tools).map_err(|e| internal(session_folder, e))?;
            repo.set_aside_broken_files()?;
            doc
        }
        Err(other) => return Err(other),
    };

    if *doc.track().location() == AudioLocation::Working {
        restore_from_working_audio(session_folder, &mut doc, tools)?;
    } else {
        doc.requeue_running();
    }
    if doc.state() != SessionState::Finalizing {
        let recorded = doc.track().total_samples();
        doc.begin_finalizing(recorded)
            .map_err(|e| internal(session_folder, e))?;
    }
    repo.save(&doc)?;
    Ok(Some(doc))
}

fn blank_doc(folder: &Path, tools: &RecoveryTools<'_>) -> Result<SessionDoc, DomainError> {
    let folder_name = folder.file_name().unwrap_or_default().to_string_lossy();
    SessionDoc::new(NewSession {
        id: SessionId::new(folder_name)?,
        track_id: TrackId::new(tools.ids.next_id())?,
        title: RECOVERED_TITLE.into(),
        course_id: None,
        created_at: tools.clock.now_rfc3339(),
        source: TrackSource::Microphone {
            device_name: "不明".into(),
        },
    })
}

fn restore_from_working_audio(
    folder: &Path,
    doc: &mut SessionDoc,
    tools: &mut RecoveryTools<'_>,
) -> Result<(), StoreError> {
    let path = folder.join(WORKING_AUDIO_NAME);
    if !path.exists() {
        // 音声が無いのを「長さ0」と扱うと、文字まで消えてしまう
        doc.set_audio_location(AudioLocation::Missing);
        doc.requeue_running();
        return Ok(());
    }
    let mut audio = AudioReader::open_pcm(&path)?;
    doc.align_to_audio_for_recovery(audio.total_samples());
    for range in segment_rest(doc, &mut audio, tools)? {
        let id = SegmentId::new(tools.ids.next_id()).map_err(|e| internal(folder, e))?;
        doc.append_segment(id, range, CutReason::Recovery)
            .map_err(|e| internal(folder, e))?;
    }
    Ok(())
}

/// 区切り終えていない所から最後までを、録音中と同じ規則で区切る
fn segment_rest(
    doc: &SessionDoc,
    audio: &mut AudioReader,
    tools: &mut RecoveryTools<'_>,
) -> Result<Vec<SampleRange>, StoreError> {
    let last_end = doc.segments().last().map_or(0, |s| s.range().end());
    let start = doc.track().segmented_until().max(last_end);
    let mut segmenter =
        Segmenter::new(tools.segmenter.clone(), start).map_err(|e| StoreError::Invalid {
            path: PathBuf::new(),
            why: e.to_string(),
        })?;
    tools.detector.reset();
    let mut ranges = Vec::new();
    let mut position = start;
    while position < audio.total_samples() {
        let end = (position + FRAME_SAMPLES as u64).min(audio.total_samples());
        let Ok(range) = SampleRange::new(position, end) else {
            break;
        };
        let frame = audio.read_range(range)?;
        let mut padded = frame.clone();
        padded.resize(FRAME_SAMPLES, 0);
        let score = tools.detector.score(&padded);
        ranges.extend(segmenter.push(&frame, score).map(|cut| cut.range));
        position = end;
    }
    ranges.extend(segmenter.finish().map(|cut| cut.range));
    Ok(ranges)
}

fn internal(folder: &Path, error: DomainError) -> StoreError {
    StoreError::Invalid {
        path: folder.to_owned(),
        why: error.to_string(),
    }
}
