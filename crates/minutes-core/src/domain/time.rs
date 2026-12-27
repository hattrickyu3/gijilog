//! 音の位置（サンプル番号）と日時の型。

use serde::{Deserialize, Serialize};

use super::DomainError;

pub const SAMPLE_RATE: u64 = 16_000;
pub const SAMPLES_PER_MS: u64 = SAMPLE_RATE / 1000;

pub const fn samples_to_ms(samples: u64) -> u64 {
    samples / SAMPLES_PER_MS
}

pub const fn ms_to_samples(ms: u64) -> u64 {
    ms * SAMPLES_PER_MS
}

/// 音の範囲 [start, end)。単位はサンプル番号。
///
/// 約束：いつでも start < end
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawRange")]
pub struct SampleRange {
    start: u64,
    end: u64,
}

#[derive(Deserialize)]
struct RawRange {
    start: u64,
    end: u64,
}

impl TryFrom<RawRange> for SampleRange {
    type Error = DomainError;
    fn try_from(raw: RawRange) -> Result<Self, DomainError> {
        Self::new(raw.start, raw.end)
    }
}

impl SampleRange {
    pub fn new(start: u64, end: u64) -> Result<Self, DomainError> {
        if start >= end {
            return Err(DomainError::InvalidInput(format!(
                "音の範囲は 始まり < 終わり にしてください（{start}〜{end}）"
            )));
        }
        Ok(Self { start, end })
    }
    pub fn start(self) -> u64 {
        self.start
    }
    pub fn end(self) -> u64 {
        self.end
    }
    /// 長さ（サンプル数）。必ず1以上
    pub fn sample_count(self) -> u64 {
        self.end - self.start
    }
    pub fn duration_ms(self) -> u64 {
        samples_to_ms(self.sample_count())
    }
}

/// 録音した場所での日時（分まで）。フォルダ名と Markdown に使う。
///
/// 約束：いつでも月は1〜12、日は1〜31、時は0〜23、分は0〜59
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalMinute {
    year: u16,
    month: u8,
    day: u8,
    hour: u8,
    minute: u8,
}

impl LocalMinute {
    /// 時差つきの日時（RFC 3339）から作る。時差は換算せず、書かれた時刻をそのまま使う
    pub fn from_rfc3339(raw: &str) -> Result<Self, DomainError> {
        let invalid = || {
            DomainError::InvalidInput(format!(
                "日時は 2026-12-24T10:30:00+09:00 の形にしてください（受け取った値：{raw}）"
            ))
        };
        let b = raw.as_bytes();
        let has_offset = raw.ends_with('Z')
            || (b.len() >= 25
                && raw.is_ascii()
                && matches!(b[b.len() - 6], b'+' | b'-')
                && b[b.len() - 3] == b':');
        if !raw.is_ascii()
            || b.len() < 20
            || !has_offset
            || (b[4], b[7], b[10], b[13], b[16]) != (b'-', b'-', b'T', b':', b':')
        {
            return Err(invalid());
        }
        let number = |from: usize, to: usize| raw[from..to].parse::<u16>().map_err(|_| invalid());
        let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
        let (hour, minute) = (number(11, 13)?, number(14, 16)?);
        if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 {
            return Err(invalid());
        }
        Ok(Self {
            year,
            month: month as u8,
            day: day as u8,
            hour: hour as u8,
            minute: minute as u8,
        })
    }

    /// 例：2026-12-24_1030
    pub fn for_folder_name(self) -> String {
        format!(
            "{:04}-{:02}-{:02}_{:02}{:02}",
            self.year, self.month, self.day, self.hour, self.minute
        )
    }

    /// 名前を付けずに録った物の名前。例：12月24日（木）10:30の録音
    pub fn as_title(self) -> String {
        format!(
            "{}月{}日（{}）{}:{:02}の録音",
            self.month,
            self.day,
            self.weekday(),
            self.hour,
            self.minute
        )
    }

    /// 曜日。ツェラーの公式で数える（1月と2月は、前の年の13月と14月とみなす）
    fn weekday(self) -> char {
        let (year, month) = match self.month {
            1 | 2 => (u32::from(self.year) + 399, u32::from(self.month) + 12),
            month => (u32::from(self.year) + 400, u32::from(month)),
        };
        let days =
            u32::from(self.day) + 13 * (month + 1) / 5 + year + year / 4 - year / 100 + year / 400;
        ['土', '日', '月', '火', '水', '木', '金'][(days % 7) as usize]
    }

    /// 例：2026-12-24 10:30
    pub fn for_display(self) -> String {
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}",
            self.year, self.month, self.day, self.hour, self.minute
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_requires_start_before_end() {
        assert_eq!(SampleRange::new(0, 1).unwrap().sample_count(), 1);
        assert!(SampleRange::new(1, 1).is_err());
        assert!(SampleRange::new(2, 1).is_err());
        assert!(serde_json::from_str::<SampleRange>(r#"{"start":5,"end":5}"#).is_err());
    }

    #[test]
    fn a_title_from_the_time_has_the_right_day_of_the_week() {
        let title = |raw: &str| LocalMinute::from_rfc3339(raw).unwrap().as_title();
        for (raw, expected) in [
            ("2026-12-24T10:30:00+09:00", "12月24日（木）10:30の録音"),
            ("2026-12-27T09:05:00+09:00", "12月27日（日）9:05の録音"),
            ("2027-01-01T00:00:00+09:00", "1月1日（金）0:00の録音"),
            ("2028-02-29T23:59:00+09:00", "2月29日（火）23:59の録音"),
            ("2028-03-01T12:00:00+09:00", "3月1日（水）12:00の録音"),
            ("2000-01-01T12:00:00+09:00", "1月1日（土）12:00の録音"),
        ] {
            assert_eq!(title(raw), expected);
        }
    }

    #[test]
    fn local_minute_reads_rfc3339() {
        let t = LocalMinute::from_rfc3339("2026-12-24T10:30:59+09:00").unwrap();
        assert_eq!(t.for_folder_name(), "2026-12-24_1030");
        assert_eq!(t.for_display(), "2026-12-24 10:30");
        assert!(LocalMinute::from_rfc3339("2026-12-24T10:30:59.123456+09:00").is_ok());
        assert!(LocalMinute::from_rfc3339("2026-12-24T10:30:59Z").is_ok());
        for bad in [
            "",
            "2026-12-24",
            "2026-12-24T10:30:59",
            "2026-13-24T10:30:59+09:00",
            "2026-12-24T24:30:59+09:00",
            "２０２６-12-24T10:30:59+09:00",
        ] {
            assert!(LocalMinute::from_rfc3339(bad).is_err(), "{bad}");
        }
    }
}
