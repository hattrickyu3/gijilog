//! 録音コールバックから音声係への受け渡し。固定長で、待たず、メモリを確保しない。
//!
//! 受け取りが遅れてあふれたら、失った長さだけを数えて渡す。後ろの音の時刻をずらさないため。

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use minutes_core::recording::mic::MicPiece;
use rtrb::{Consumer, Producer, RingBuffer};

/// あふれた所の印を、いくつまで持てるか
const MAX_GAP_MARKS: usize = 256;
/// 1回に取り出す長さの上限（サンプル数）
const MAX_PIECE: usize = 48_000;

/// 失った所。`at` は最初からの通し番号（失った分も数える）
#[derive(Debug, Clone, Copy)]
struct GapMark {
    at: u64,
    len: u64,
}

/// 約束：1チャンネルの音を `capacity` サンプルまで預かる
pub fn handoff(capacity: usize) -> (Sender, Receiver) {
    let (audio_in, audio_out) = RingBuffer::new(capacity);
    let (marks_in, marks_out) = RingBuffer::new(MAX_GAP_MARKS);
    let heard = Arc::new(AtomicU64::new(0));
    (
        Sender {
            audio: audio_in,
            marks: marks_in,
            heard: heard.clone(),
            position: 0,
            lost: 0,
        },
        Receiver {
            audio: audio_out,
            marks: marks_out,
            heard,
            position: 0,
        },
    )
}

/// 録音コールバックの側。
///
/// 約束：どの操作も待たず、メモリを確保しない
pub struct Sender {
    audio: Producer<f32>,
    marks: Producer<GapMark>,
    /// 失った分も含めて、マイクから届いた長さ
    heard: Arc<AtomicU64>,
    position: u64,
    /// まだ印を付けていない、失った長さ
    lost: u64,
}

impl Sender {
    /// 全チャンネルを平均して1本にして渡す。入りきらない分は失った長さに数える
    pub fn send<T: Copy>(&mut self, interleaved: &[T], channels: usize, to_f32: impl Fn(T) -> f32) {
        let frames = interleaved.len() / channels;
        let room = if self.mark_lost() {
            self.audio.slots()
        } else {
            0
        };
        let kept = frames.min(room);
        let mono = interleaved
            .chunks_exact(channels)
            .map(|frame| frame.iter().map(|v| to_f32(*v)).sum::<f32>() / channels as f32);
        for sample in mono.take(kept) {
            if self.audio.push(sample).is_err() {
                break; // 空きは確かめてあるので起きない
            }
        }
        self.position += kept as u64;
        self.lose((frames - kept) as u64);
        self.heard
            .store(self.position + self.lost, Ordering::Release);
    }

    /// OS の側で失われた長さを加える
    pub fn lose(&mut self, frames: u64) {
        self.lost += frames;
    }

    /// 失った所の印を、次の音より先に渡す。渡せなければ偽（その間の音も失った扱いにする）
    fn mark_lost(&mut self) -> bool {
        if self.lost == 0 {
            return true;
        }
        let mark = GapMark {
            at: self.position,
            len: self.lost,
        };
        if self.audio.is_full() || self.marks.push(mark).is_err() {
            return false;
        }
        self.position += self.lost;
        self.lost = 0;
        true
    }
}

/// 音声係の側
pub struct Receiver {
    audio: Consumer<f32>,
    marks: Consumer<GapMark>,
    heard: Arc<AtomicU64>,
    position: u64,
}

impl Receiver {
    /// 届いているものを、録れた順に1つ返す
    pub fn read(&mut self) -> Option<MicPiece> {
        // 先に音の数を見る。印は必ずその後ろの音より先に入るので、見落とさない
        let waiting = self.audio.slots();
        let mut limit = waiting.min(MAX_PIECE);
        if let Ok(mark) = self.marks.peek().copied() {
            if mark.at == self.position {
                let _ = self.marks.pop();
                self.position += mark.len;
                return Some(MicPiece::Dropped(mark.len));
            }
            limit = limit.min((mark.at - self.position) as usize);
        }
        if limit == 0 {
            return None;
        }
        let chunk = self.audio.read_chunk(limit).ok()?;
        self.position += limit as u64;
        Some(MicPiece::Audio(chunk.into_iter().collect()))
    }

    /// 録音を止めた後、最後まで失われたままだった長さを返す。`read` が `None` になった後に呼ぶ
    pub fn trailing_loss(&mut self) -> Option<MicPiece> {
        let heard = self.heard.load(Ordering::Acquire);
        let lost = heard.saturating_sub(self.position);
        self.position = self.position.max(heard);
        (lost > 0).then_some(MicPiece::Dropped(lost))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numbers(from: usize, count: usize) -> Vec<f32> {
        (from..from + count).map(|n| n as f32).collect()
    }

    /// 全部取り出し、失った所を -1 で埋めて並べる
    fn drain(receiver: &mut Receiver) -> Vec<f32> {
        let mut out = Vec::new();
        while let Some(piece) = receiver.read() {
            append(&mut out, piece);
        }
        out
    }
    fn append(out: &mut Vec<f32>, piece: MicPiece) {
        match piece {
            MicPiece::Audio(samples) => out.extend(samples),
            MicPiece::Dropped(len) => out.extend(vec![-1.0; len as usize]),
        }
    }

    #[test]
    fn channels_are_averaged_and_order_is_kept() {
        let (mut sender, mut receiver) = handoff(10);
        sender.send(&[100i16, 300, -100, 100], 2, f32::from);
        sender.send(&[7i16], 1, f32::from);
        assert_eq!(drain(&mut receiver), [200.0, 0.0, 7.0]);
        assert_eq!(receiver.read(), None);
        assert_eq!(receiver.trailing_loss(), None);
    }

    #[test]
    fn overflow_keeps_the_time_of_later_sound() {
        let (mut sender, mut receiver) = handoff(10);
        sender.send(&numbers(0, 8), 1, |v| v);
        sender.send(&numbers(8, 8), 1, |v| v); // 2つだけ入り、6つ失う
        sender.send(&numbers(16, 4), 1, |v| v); // 満杯のまま。4つとも失う
        let mut out = drain(&mut receiver);
        sender.send(&numbers(20, 5), 1, |v| v);
        out.extend(drain(&mut receiver));
        let mut expected = numbers(0, 10);
        expected.extend([-1.0; 10]);
        expected.extend(numbers(20, 5));
        assert_eq!(out, expected);
    }

    #[test]
    fn a_loss_at_the_very_end_is_still_counted() {
        let (mut sender, mut receiver) = handoff(4);
        sender.send(&numbers(0, 9), 1, |v| v);
        assert_eq!(drain(&mut receiver), numbers(0, 4));
        assert_eq!(receiver.trailing_loss(), Some(MicPiece::Dropped(5)));
        assert_eq!(receiver.trailing_loss(), None);
    }

    /// 送る側と受ける側を別のスレッドで走らせ、どんな遅れ方でも位置がずれないこと
    #[test]
    fn positions_never_shift_between_threads() {
        const TOTAL: usize = 2_000_000;
        let (mut sender, mut receiver) = handoff(4_096);
        let feeder = std::thread::spawn(move || {
            let mut at = 0;
            let mut step = 1;
            while at < TOTAL {
                step = step * 31 % 997 + 1;
                let count = step.min(TOTAL - at);
                sender.send(&numbers(at, count), 1, |v| v);
                at += count;
            }
        });
        let mut position = 0usize;
        let mut lost = 0usize;
        let mut turn = 0u32;
        loop {
            let is_finished = feeder.is_finished();
            while let Some(piece) = receiver.read() {
                match piece {
                    MicPiece::Audio(samples) => {
                        for (offset, sample) in samples.iter().enumerate() {
                            assert_eq!(*sample, (position + offset) as f32);
                        }
                        position += samples.len();
                    }
                    MicPiece::Dropped(len) => {
                        position += len as usize;
                        lost += len as usize;
                    }
                }
                turn += 1;
                if turn.is_multiple_of(50) {
                    std::thread::sleep(std::time::Duration::from_micros(300));
                }
            }
            if is_finished {
                break;
            }
        }
        if let Some(MicPiece::Dropped(len)) = receiver.trailing_loss() {
            position += len as usize;
        }
        assert_eq!(position, TOTAL);
        assert!(lost > 0, "あふれる場面を通っていない");
    }
}
