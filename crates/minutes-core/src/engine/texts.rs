//! 文を読む係。止めた議事録の文を1つずつ読み、話題の変わり目を見つけ、重要文と区切りの代表文を選んで `SessionActor` に送る
//! （設計書 Phase 2 の 7.3・7.4節）。
//!
//! 約束：
//!   - 計算は優先度の低い1スレッド。話者係と札を分け合い、同時に1つだけ
//!   - 録音中は進まない。計算している間に録音が始まったら、今の文が終わった所で待つ（T-45）
//!   - モデルは、読む文がある間だけメモリに置く。文も数字の列も、保存しない・外へ渡さない

use std::collections::{HashMap, HashSet};
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};

use minutes_contract::TextEncoder;

use super::turns::{lower_priority, WorkTurns};
use crate::actor::SessionHandle;
use crate::domain::highlights::{AutoHighlights, TextToRead};
use crate::domain::quotes::{QuotePlaces, SectionQuotes};
use crate::domain::section_hint::TopicTurns;
use crate::domain::topics::SentenceVectors;

/// 文を数字の列にする部品を用意する。失敗したら、その理由（画面に出せる日本語）
pub type PrepareText = dyn Fn() -> Result<Box<dyn TextEncoder>, String> + Send;

/// 文を読んで作るもの。いくつ要る時も、文を読むのは1回
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TextNeeds {
    pub highlights: bool,
    pub topic_turns: bool,
    pub section_quotes: bool,
}

impl TextNeeds {
    /// 人が区切りを置いた時に頼むもの。候補の場所も、重要文も変えない
    pub const ONLY_QUOTES: Self = Self {
        highlights: false,
        topic_turns: false,
        section_quotes: true,
    };

    pub fn any(self) -> bool {
        self.highlights || self.topic_turns || self.section_quotes
    }

    /// 頼みごとを足す
    #[must_use]
    pub fn with(self, more: Self) -> Self {
        Self {
            highlights: self.highlights || more.highlights,
            topic_turns: self.topic_turns || more.topic_turns,
            section_quotes: self.section_quotes || more.section_quotes,
        }
    }
}

/// 頼まれたものだけが入った答え
#[derive(Debug, Clone)]
pub struct TextAnswer {
    pub highlights: Option<AutoHighlights>,
    pub topic_turns: Option<TopicTurns>,
    pub section_quotes: Option<SectionQuotes>,
}

/// 文を読む係に渡す1件
#[derive(Debug, Clone)]
pub struct TextJob {
    pub text: TextToRead,
    pub quote_places: QuotePlaces,
    pub needs: TextNeeds,
    /// 本文が変わったなどで、答えがもう要らなくなった印
    pub is_stale: Arc<AtomicBool>,
}

/// 文を読む係を始める。`SessionActor` が終わるか、帰されると終わる。
///
/// 一度読んだ文は覚えておくので、1行直した後の選び直しは、その行を読むだけで済む
pub fn spawn_text_worker(
    session: SessionHandle,
    session_id: String,
    model_sha256: &'static str,
    prepare: Box<PrepareText>,
    turns: Arc<WorkTurns>,
) -> io::Result<JoinHandle<()>> {
    thread::Builder::new()
        .name("minutes-texts".into())
        .spawn(move || {
            lower_priority();
            let mut reader = TextReader::default();
            while let Some(job) = session.next_text_job() {
                let answer = reader.read(&job, &session_id, model_sha256, &prepare, &turns);
                turns.leave(&session_id);
                match answer {
                    Ok(Some(answer)) => session.report_text(answer),
                    Ok(None) => {} // 要らなくなった。新しい本文があれば、次に受け取る
                    Err(why) => return session.text_stopped(why),
                }
            }
        })
}

#[derive(Default)]
struct TextReader {
    known: HashMap<String, Vec<f32>>,
}

impl TextReader {
    /// 途中で要らなくなったか、アプリが終わる時は `None`
    fn read(
        &mut self,
        job: &TextJob,
        session_id: &str,
        model_sha256: &str,
        prepare: &PrepareText,
        turns: &WorkTurns,
    ) -> Result<Option<TextAnswer>, String> {
        let sentences = job.text.sentences();
        let used: HashSet<&str> = sentences.iter().map(|s| s.text.as_str()).collect();
        self.known.retain(|text, _| used.contains(text.as_str()));
        let mut encoder: Option<Box<dyn TextEncoder>> = None;
        for sentence in &sentences {
            if self.known.contains_key(&sentence.text) {
                continue;
            }
            // 文1つごとに札を取り直す。録音が始まっていれば、モデルを手放して、ここで待つ
            if turns.is_recording() {
                encoder = None;
            }
            let Some(_turn) = turns.wait(session_id) else {
                return Ok(None);
            };
            if job.is_stale.load(Ordering::Relaxed) {
                return Ok(None);
            }
            let ready = match &mut encoder {
                Some(ready) => ready,
                None => encoder.insert(prepare()?),
            };
            let row = ready
                .encode(&sentence.text)
                .map_err(|_| "文を読む計算ができませんでした。".to_owned())?;
            self.known.insert(sentence.text.clone(), row);
        }
        drop(encoder);
        let row = |text: &String| self.known.get(text).cloned().unwrap_or_default();
        let raw: Vec<Vec<f32>> = sentences.iter().map(|s| row(&s.text)).collect();
        let vectors = SentenceVectors::new(&sentences, &raw);
        let (text, needs) = (&job.text, job.needs);
        let pick = || text.pick(&sentences, &vectors, model_sha256);
        let find_turns = || text.find_turns(&sentences, &vectors, model_sha256);
        let quote = || {
            job.quote_places
                .pick(text, &sentences, &vectors, model_sha256)
        };
        Ok(Some(TextAnswer {
            highlights: needs.highlights.then(pick),
            topic_turns: needs.topic_turns.then(find_turns),
            section_quotes: needs.section_quotes.then(quote),
        }))
    }
}
