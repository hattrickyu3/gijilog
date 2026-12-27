//! 議事録 → Markdown の文字列（設計書 9.4）。値を返すだけで、ファイルには触らない。

use crate::domain::segment::{CutReason, RecogState};
use crate::domain::session::{AudioLocation, MarkStatus, SectionMark, SessionDoc};
use crate::domain::speakers::{ShownSpeaker, SpeakerSource};
use crate::domain::summary::{lines_of, spoken_lines, text_fingerprint, Summary, SummaryScope};
use crate::domain::time::{LocalMinute, SAMPLE_RATE};
use crate::store::export::AUDIO_NAME;

const NOT_HEARD: &str = "（聞き取れませんでした）";

/// 議事録.md の中身を作る。
///
/// 約束：
///   - 改行は LF。BOM は付けない
///   - 文字の無い行（話し声なし、人が空にした行、認識がまだの行）は出さない
///   - 話の途中で切れた行は、次に出す行と同じ段落につなげる。間に区切りがあるか、話者が違えば分ける
///   - 話者の付いた段落は、時刻の後に名前を出す。付いていない段落の形は変わらない
///   - 声で話者を分けた議事録では、話者の分からない行を、ほかの行とつなげない。頭に話者の一覧を出す。
///     自動の番号は、停止後の整理が済んでから出す（途中の番号は出さない）
///   - 要約と重要な発言は、題名の情報のすぐ後に出し、本文の前に `## 本文` を置く。
///     区切りごとの要約は、見出しのすぐ下に引用の形で出す。どちらも無い議事録の形は、前と変わらない
///   - 全体の要約は、1項目を1行にして「・」で始める。要約を書いた相手と日時は出さない（記録には残る）
///   - 区切りの代表文は、見出しのすぐ下（要約より前）に、かぎかっこに入れて原文のまま出す。
///     選んでいない区切りの形は、前と変わらない
///   - 自分のメモは、本文の前に `## 自分のメモ` として出す。無ければ形は変わらない
///   - 区切りは `##` の見出しにする。人が認めたもの（`confirmed`）だけを、始まる行の前に出す
pub fn render_markdown(doc: &SessionDoc, course_name: Option<&str>) -> String {
    let created_at = LocalMinute::from_rfc3339(doc.created_at())
        .map_or_else(|_| doc.created_at().to_owned(), LocalMinute::for_display);
    let mut out = format!("# {}\n\n- 日時：{created_at}\n", escape(doc.title()));
    if let Some(name) = course_name {
        out.push_str(&format!("- 授業：{}\n", escape(name)));
    }
    out.push_str(&format!(
        "- 長さ：{}\n- 音声：{}\n",
        spoken_length(doc.track().total_samples()),
        match doc.track().location() {
            AudioLocation::Missing => "（見つかりません）".to_owned(),
            _ => format!("[{AUDIO_NAME}]({AUDIO_NAME})"),
        }
    ));
    let paragraphs = paragraphs(doc);
    out.push_str(&speaker_summary(doc));
    let notes = summary_and_highlights(doc) + &memos(doc);
    let has_notes = !notes.is_empty();
    out.push_str(&notes);
    if has_notes {
        out.push_str("\n## 本文\n");
    }
    out.push_str(&quoted_summary(doc, &SummaryScope::Head));
    let quotes = doc.shown_section_quotes();
    let mut sections = confirmed_sections(doc).peekable();
    for paragraph in paragraphs {
        while let Some(section) = sections.next_if(|s| s.at_sample <= paragraph.start_sample) {
            out.push_str(&heading(doc, section, &quotes));
        }
        let speaker = paragraph
            .speaker
            .map(|speaker| format!("**{}**：", escape(&speaker.label)))
            .unwrap_or_default();
        out.push_str(&format!(
            "\n**{}**　{speaker}{}\n",
            clock_position(paragraph.start_sample),
            paragraph.text
        ));
    }
    sections.for_each(|section| out.push_str(&heading(doc, section, &quotes)));
    out
}

fn confirmed_sections(doc: &SessionDoc) -> impl Iterator<Item = &SectionMark> {
    doc.sections()
        .iter()
        .filter(|section| section.status == MarkStatus::Confirmed)
}

/// `## 要約` と `## 重要な発言`。どちらも無ければ空
fn summary_and_highlights(doc: &SessionDoc) -> String {
    let mut out = String::new();
    let whole = doc.summary_of(&SummaryScope::Whole);
    if let Some(summary) = whole.filter(|s| !s.shown_lines().is_empty()) {
        out.push_str("\n## 要約\n\n");
        let points: Vec<String> = summary
            .shown_lines()
            .into_iter()
            .map(|line| format!("・{}", escape(without_mark(line))))
            .collect();
        // 「・」は Markdown の箇条書きではないので、行の終わりの空白2つで改行を保つ
        out.push_str(&format!("{}\n", points.join("  \n")));
    }
    if doc.summaries().iter().any(|s| s.auto.is_some()) {
        if out.is_empty() {
            out.push_str(
                "\n## 要約\n\n（全体の要約はありません。区切りごとの要約は、本文の中にあります）\n",
            );
        }
        if has_old_summary(doc) {
            out.push_str("\nこの要約を作った後で、本文が変わった所があります。\n");
        }
    }
    let highlights = doc.shown_highlights();
    if !highlights.is_empty() {
        out.push_str("\n## 重要な発言（自動で抜き出したもの）\n\n");
        for shown in highlights {
            let text = escape(&shown.text.replace('\n', " "));
            out.push_str(&format!("- {}　{text}\n", clock_position(shown.at_sample)));
        }
    }
    out
}

/// 要約の1項目から、頭に付いてきた箇条書きの印を除く
fn without_mark(line: &str) -> &str {
    let line = line.trim();
    let text = line.strip_prefix("- ").or_else(|| line.strip_prefix('・'));
    text.unwrap_or(line).trim_start()
}

/// `## 自分のメモ`。無ければ空
fn memos(doc: &SessionDoc) -> String {
    if doc.memos().is_empty() {
        return String::new();
    }
    let lines: String = doc
        .memos()
        .iter()
        .map(|memo| {
            let text = escape_lines(&memo.text).replace('\n', "\n  ");
            format!("- {}　{text}\n", clock_position(memo.at_sample))
        })
        .collect();
    format!("\n## 自分のメモ\n\n{lines}")
}

fn has_old_summary(doc: &SessionDoc) -> bool {
    let lines = spoken_lines(doc);
    doc.summaries().iter().any(|summary: &Summary| {
        let auto = summary.auto.as_ref();
        auto.is_some_and(|auto| {
            auto.source_hash != text_fingerprint(lines_of(doc, &lines, &summary.scope))
        })
    })
}

/// 区切りの要約。引用の形。無ければ空
fn quoted_summary(doc: &SessionDoc, scope: &SummaryScope) -> String {
    let lines = doc.summary_of(scope).map(Summary::shown_lines);
    let lines: Vec<String> = lines
        .unwrap_or_default()
        .iter()
        .map(|line| match line.trim().strip_prefix("- ") {
            Some(text) => format!("> ・{}\n", escape(text.trim_start())),
            None => format!("> {}\n", escape_line_start(&escape(line.trim()))),
        })
        .collect();
    if lines.is_empty() {
        String::new()
    } else {
        format!("\n{}", lines.join(">\n"))
    }
}

fn heading(doc: &SessionDoc, section: &SectionMark, quotes: &[(u64, Vec<String>)]) -> String {
    let title = match section.title.as_str() {
        "" => clock_position(section.at_sample),
        title => escape(title),
    };
    let scope = SummaryScope::Section {
        id: section.id.clone(),
    };
    let quotes = quotes.iter().filter(|(at, _)| *at == section.at_sample);
    let quotes: String = quotes
        .flat_map(|(_, texts)| texts)
        .map(|text| format!("「{}」", escape(&text.replace('\n', " "))))
        .collect();
    let quotes = if quotes.is_empty() {
        quotes
    } else {
        format!("\n代表文（自動で抜き出したもの）：{quotes}\n")
    };
    format!("\n## {title}\n{quotes}{}", quoted_summary(doc, &scope))
}

/// 声で分けた話者の一覧。行の長さの合計が長い順。声で分けた行が無ければ空（形は前と同じ）
fn speaker_summary(doc: &SessionDoc) -> String {
    let speakers = doc.speaker_book();
    let corrector = doc.corrector();
    let mut totals: Vec<(String, u64)> = Vec::new();
    let (mut has_auto, mut is_separated) = (false, false);
    for segment in doc.segments() {
        let has_text = corrector.shown_text(segment).is_some_and(|t| !t.is_empty());
        let Some(speaker) = speakers.written(segment).filter(|_| has_text) else {
            continue;
        };
        has_auto |= speaker.source == SpeakerSource::Auto;
        is_separated |= speaker.source != SpeakerSource::Line;
        let len = segment.range().sample_count();
        match totals.iter_mut().find(|(label, _)| *label == speaker.label) {
            Some((_, total)) => *total += len,
            None => totals.push((speaker.label, len)),
        }
    }
    if !is_separated {
        return String::new();
    }
    totals.sort_by_key(|(_, total)| std::cmp::Reverse(*total));
    let listed: Vec<String> = totals
        .iter()
        .map(|(label, total)| format!("{}（{}）", escape(label), spoken_length(*total)))
        .collect();
    let note = if has_auto {
        "- 話者の番号は、声の似かたで自動で分けたものです。違う人が混ざることも、1人が2つに分かれることもあります\n"
    } else {
        ""
    };
    format!(
        "- 話者：{}\n{note}- 名前の無い段落は、誰の声か分からなかった所です\n",
        listed.join("、")
    )
}

struct Paragraph {
    start_sample: u64,
    speaker: Option<ShownSpeaker>,
    text: String,
}

fn paragraphs(doc: &SessionDoc) -> Vec<Paragraph> {
    let mut done: Vec<Paragraph> = Vec::new();
    let mut continues = false;
    let corrector = doc.corrector();
    let speakers = doc.speaker_book();
    // 声で分けた議事録の「分からない」どうしは、同じ人とは限らない
    let is_by_voice = |s: &ShownSpeaker| s.source != SpeakerSource::Line;
    let mut lines = doc.segments().iter();
    let joins_unknown = !lines.any(|line| speakers.written(line).is_some_and(|s| is_by_voice(&s)));
    for segment in doc.segments() {
        let start_sample = segment.range().start();
        let starts_section = |after: u64| {
            confirmed_sections(doc).any(|s| s.at_sample > after && s.at_sample <= start_sample)
        };
        let text = match (corrector.shown_text(segment), segment.recog()) {
            (Some(text), _) => escape_lines(&text),
            (None, RecogState::Failed { .. }) => NOT_HEARD.to_owned(),
            (None, _) => String::new(),
        };
        let is_shown = !text.is_empty();
        if is_shown {
            let speaker = speakers.written(segment);
            let label = speaker.as_ref().map(|s| s.label.as_str());
            let joined = done.last_mut().filter(|paragraph| {
                continues
                    && paragraph.speaker.as_ref().map(|s| s.label.as_str()) == label
                    && (label.is_some() || joins_unknown)
                    && !starts_section(paragraph.start_sample)
            });
            match joined {
                Some(paragraph) => paragraph.text.push_str(&text),
                None => done.push(Paragraph {
                    start_sample,
                    speaker,
                    text,
                }),
            }
        }
        // 文字の無い行は段落を始めない。途中で切れた話の間にあれば、つながりを保つ
        continues = segment.cut() == CutReason::Forced && (is_shown || continues);
    }
    done
}

/// Markdown の記号として働かないように `\` を前に付ける
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if r"\*_[]<>`".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// 人が行の中で改行した時に、2行目からの頭が見出し・箇条書き・区切り線にならないようにする。
/// 1行目は時刻の後ろに続くので、そのままでよい
fn escape_lines(text: &str) -> String {
    let mut lines = text.split('\n');
    let mut out = escape(lines.next().unwrap_or_default());
    for line in lines {
        out.push('\n');
        out.push_str(&escape_line_start(&escape(line)));
    }
    out
}

fn escape_line_start(line: &str) -> String {
    let body = line.trim_start_matches([' ', '\t']);
    let digits = body.len() - body.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let mark_at = if body.starts_with(['#', '-', '+', '=', '~']) {
        0
    } else if digits > 0 && is_list_number_end(&body[digits..]) {
        digits
    } else {
        return body.to_owned();
    };
    format!("{}\\{}", &body[..mark_at], &body[mark_at..])
}

/// 「1. 」「1) 」の、数字より後ろの部分か。「3.5倍」は番号ではない
fn is_list_number_end(rest: &str) -> bool {
    let after = rest.strip_prefix(['.', ')']);
    after.is_some_and(|after| after.is_empty() || after.starts_with([' ', '\t']))
}

/// 例：00:41:32
fn clock_position(sample: u64) -> String {
    let seconds = sample / SAMPLE_RATE;
    format!(
        "{:02}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    )
}

/// 例：1時間28分。1時間より短ければ「28分」、1分より短ければ「45秒」
fn spoken_length(samples: u64) -> String {
    let seconds = samples / SAMPLE_RATE;
    match (seconds / 3600, seconds / 60 % 60) {
        (0, 0) => format!("{seconds}秒"),
        (0, minutes) => format!("{minutes}分"),
        (hours, minutes) => format!("{hours}時間{minutes}分"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn length_and_position_boundaries() {
        let s = SAMPLE_RATE;
        assert_eq!(spoken_length(0), "0秒");
        assert_eq!(spoken_length(59 * s), "59秒");
        assert_eq!(spoken_length(60 * s), "1分");
        assert_eq!(spoken_length(3_599 * s), "59分");
        assert_eq!(spoken_length(3_600 * s), "1時間0分");
        assert_eq!(spoken_length(88 * 60 * s), "1時間28分");
        assert_eq!(clock_position(2_492 * s + 1), "00:41:32");
        assert_eq!(clock_position(360_000 * s), "100:00:00");
    }

    #[test]
    fn symbols_lose_their_meaning() {
        assert_eq!(escape(r"a*b_c[d]<e>`f\"), r"a\*b\_c\[d\]\<e\>\`f\\");
        assert_eq!(escape("ふつうの文。"), "ふつうの文。");
    }

    #[test]
    fn a_new_line_inside_the_text_never_becomes_markup() {
        assert_eq!(
            escape_lines("# 1行目\n# 見出し\n- 項目\n+ 項目\n---\n===\n~~~\n1. 番号\n12) 番号"),
            "# 1行目\n\\# 見出し\n\\- 項目\n\\+ 項目\n\\---\n\\===\n\\~~~\n1\\. 番号\n12\\) 番号"
        );
        assert_eq!(
            escape_lines("a\n    字下げ\n\n2026年\n3.5倍\n* 星"),
            "a\n字下げ\n\n2026年\n3.5倍\n\\* 星"
        );
    }
}
