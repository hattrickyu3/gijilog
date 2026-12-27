//! T-30：番号の付け方。でたらめな発話の並びで、いつも同じ決まりが成り立つこと。

mod common;

use std::collections::HashMap;

use common::{seconds, Random};
use minutes_core::domain::speakers::{number_rows, HeardRow, ROWS_FOR_A_NUMBER};

fn random_rows(random: &mut Random) -> Vec<HeardRow> {
    let people = random.between(1, 6);
    (0..random.between(0, 60))
        .map(|n| HeardRow {
            range: seconds(n * 10, n * 10 + 8),
            voices: (0..random.between(0, 2))
                .map(|_| {
                    // 同じ人が続けて話しやすい並びにする
                    let who = if random.between(0, 9) < 8 {
                        n / 4 % people
                    } else {
                        random.between(0, people)
                    };
                    (who as usize, random.between(0, 9) > 0)
                })
                .collect(),
        })
        .collect()
}

/// 決まりを、文章のとおりに確かめる
#[test]
fn t30_numbers_follow_the_order_of_speaking() {
    let mut numbered_rows = 0;
    for seed in 0..500 {
        let mut random = Random::new(seed);
        let rows = random_rows(&mut random);
        let turns = number_rows(&rows);
        numbered_rows += turns.len();

        // 番号の付く行は、窓が1つ以上あり、全部同じまとまりで、全部「確か」な行だけ
        let mut sizes: HashMap<usize, usize> = HashMap::new();
        let own = |row: &HeardRow| {
            let first = row.voices.first()?.0;
            row.voices
                .iter()
                .all(|v| *v == (first, true))
                .then_some(first)
        };
        for group in rows.iter().filter_map(own) {
            *sizes.entry(group).or_default() += 1;
        }
        let mut number_of_group: HashMap<usize, u32> = HashMap::new();
        for row in &rows {
            let number = turns
                .iter()
                .find(|t| t.range == row.range)
                .map(|t| t.speaker);
            let group = own(row).filter(|g| sizes[g] >= ROWS_FOR_A_NUMBER);
            assert_eq!(number.is_some(), group.is_some(), "seed {seed}");
            if let (Some(number), Some(group)) = (number, group) {
                assert_eq!(
                    *number_of_group.entry(group).or_insert(number),
                    number,
                    "seed {seed}"
                );
            }
        }
        // 1から抜けなく、最初に話した順
        let mut highest = 0;
        for turn in &turns {
            assert!(
                turn.speaker >= 1 && turn.speaker <= highest + 1,
                "seed {seed}"
            );
            highest = highest.max(turn.speaker);
        }
        assert_eq!(highest as usize, number_of_group.len(), "違う人は違う番号");
        assert!(turns
            .windows(2)
            .all(|t| t[0].range.start() < t[1].range.start()));
    }
    assert!(
        numbered_rows > 1_000,
        "番号の付く行が少なすぎて、確かめになっていない"
    );
}

/// 行の届いた順と、まとまりの番号の付け方が違っても、答えは同じ
#[test]
fn t30_the_answer_does_not_depend_on_the_order_of_arrival() {
    for seed in 0..500 {
        let mut random = Random::new(seed);
        let rows = random_rows(&mut random);
        let expected = number_rows(&rows);
        let mut mixed = rows.clone();
        for n in (1..mixed.len()).rev() {
            mixed.swap(n, random.between(0, n as u64) as usize);
        }
        for row in &mut mixed {
            for voice in &mut row.voices {
                voice.0 = 100 - voice.0 * 7;
            }
        }
        assert_eq!(number_rows(&mixed), expected, "seed {seed}");
    }
}
