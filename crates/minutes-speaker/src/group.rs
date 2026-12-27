//! 似た声をまとめる。

use crate::feature::VoiceFeature;

/// 同じ人とみなす、平均の類似度。調整用の録音で決めた（設計書 Phase 2 の 5.3節）
pub const SAME_VOICE: f32 = 0.45;
/// まとまりの中で「よく似ている」とみなす、ほかの窓との平均の類似度（同じ節）
pub const CLOSE_VOICE: f32 = 0.50;

/// 似た声どうしを、まとまりに分ける。返すのは、特徴ごとのまとまりの番号だけ。
///
/// 1つずつのまとまりから始め、平均の類似度が最も高い2つを合わせることを、
/// `same_voice` に届く組が無くなるまで繰り返す（平均連結）。
///
/// 約束：
///   - 返す数は、渡した特徴の数と同じ。番号は 0 から始まり、最初に出てきた順に付く
///   - 渡す順を変えても、分かれ方は変わらない（類似度がちょうど同じ組がある時を除く）
pub fn group_voices(features: &[VoiceFeature], same_voice: f32) -> Vec<usize> {
    let count = features.len();
    // 2つのまとまりの間の、類似度の合計
    let mut sums = vec![0.0_f64; count * count];
    for a in 0..count {
        for b in a + 1..count {
            let similarity = f64::from(features[a].similarity(&features[b]));
            sums[a * count + b] = similarity;
            sums[b * count + a] = similarity;
        }
    }
    let mut members: Vec<Vec<usize>> = (0..count).map(|n| vec![n]).collect();
    let mut alive: Vec<usize> = (0..count).collect();
    let mean = |sums: &[f64], members: &[Vec<usize>], a: usize, b: usize| {
        sums[a * count + b] / (members[a].len() * members[b].len()) as f64
    };
    // まとまりごとの、最も似た相手。合わせるたびに全部の組を見直さないために持つ
    let nearest = |sums: &[f64], members: &[Vec<usize>], alive: &[usize], a: usize| {
        alive
            .iter()
            .filter(|b| **b != a)
            .map(|b| (mean(sums, members, a, *b), *b))
            .max_by(|x, y| x.0.total_cmp(&y.0))
    };
    let mut best: Vec<Option<(f64, usize)>> = (0..count)
        .map(|a| nearest(&sums, &members, &alive, a))
        .collect();

    while let Some((similarity, a, b)) = alive
        .iter()
        .filter_map(|a| best[*a].map(|(similarity, b)| (similarity, *a, b)))
        .max_by(|x, y| x.0.total_cmp(&y.0))
    {
        if similarity < f64::from(same_voice) {
            break;
        }
        let (kept, gone) = (a.min(b), a.max(b));
        let moved = std::mem::take(&mut members[gone]);
        members[kept].extend(moved);
        alive.retain(|n| *n != gone);
        for other in alive.iter().copied().filter(|n| *n != kept) {
            let sum = sums[kept * count + other] + sums[gone * count + other];
            sums[kept * count + other] = sum;
            sums[other * count + kept] = sum;
        }
        for n in alive.iter().copied() {
            let is_stale = n == kept || best[n].is_some_and(|(_, b)| b == kept || b == gone);
            if is_stale {
                best[n] = nearest(&sums, &members, &alive, n);
            } else {
                let changed = mean(&sums, &members, n, kept);
                if best[n].is_none_or(|(similarity, _)| changed > similarity) {
                    best[n] = Some((changed, kept));
                }
            }
        }
    }

    // `kept` は小さい方の番号なので、並び順がそのまま最初に出てきた順になる
    let mut labels = vec![0; count];
    for (label, group) in alive.iter().enumerate() {
        for member in &members[*group] {
            labels[*member] = label;
        }
    }
    labels
}

/// それぞれの特徴が、同じまとまりのほかの特徴とよく似ているか。
///
/// 約束：自分だけのまとまりは `false`。`groups` は `group_voices` の答えで、数が同じこと
pub(crate) fn are_close(features: &[VoiceFeature], groups: &[usize], close: f32) -> Vec<bool> {
    features
        .iter()
        .enumerate()
        .map(|(n, feature)| {
            let others = features.iter().zip(groups).enumerate();
            let (sum, count) = others
                .filter(|(m, (_, group))| *m != n && **group == groups[n])
                .fold((0.0_f64, 0_u32), |(sum, count), (_, (other, _))| {
                    (sum + f64::from(feature.similarity(other)), count + 1)
                });
            count > 0 && sum / f64::from(count) >= f64::from(close)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FEATURE_SIZE;

    /// 同じ平面の上の、角度で決まる特徴。類似度は角度の差の余弦になる
    fn at(degrees: f32) -> VoiceFeature {
        let mut values = [0.0; FEATURE_SIZE];
        (values[0], values[1]) = (degrees.to_radians().cos(), degrees.to_radians().sin());
        VoiceFeature::from_values(&values).ok().unwrap()
    }

    fn grouped(degrees: &[f32]) -> Vec<usize> {
        let features: Vec<_> = degrees.iter().map(|d| at(*d)).collect();
        group_voices(&features, SAME_VOICE)
    }

    #[test]
    fn nothing_and_one() {
        assert_eq!(grouped(&[]), Vec::<usize>::new());
        assert_eq!(grouped(&[30.0]), vec![0]);
    }

    #[test]
    fn close_voices_join_and_far_voices_stay_apart() {
        assert_eq!(grouped(&[0.0, 90.0, 5.0, 95.0, 180.0]), vec![0, 1, 0, 1, 2]);
    }

    #[test]
    fn the_threshold_itself_counts_as_the_same_voice() {
        let pair = [at(0.0), at(60.0)];
        let similarity = pair[0].similarity(&pair[1]);
        assert_eq!(group_voices(&pair, similarity), vec![0, 0]);
        assert_eq!(group_voices(&pair, similarity + 0.001), vec![0, 1]);
    }

    #[test]
    fn closeness_is_the_mean_to_the_others_in_the_group() {
        let voices = [at(0.0), at(60.0), at(180.0)];
        let pair = voices[0].similarity(&voices[1]);
        let close = |at: f32| are_close(&voices, &[0, 0, 1], at);
        assert_eq!(
            close(pair),
            [true, true, false],
            "ちょうどなら「よく似ている」"
        );
        assert_eq!(close(pair + 0.001), [false, false, false]);
        assert_eq!(
            close(-1.0),
            [true, true, false],
            "1つだけなら、いつも「いいえ」"
        );
        assert!(are_close(&[], &[], 0.5).is_empty());
    }

    /// 決まりどおりに、全部の組を毎回見直す素朴な作り
    fn plain(features: &[VoiceFeature], same_voice: f32) -> Vec<Vec<usize>> {
        let mut groups: Vec<Vec<usize>> = (0..features.len()).map(|n| vec![n]).collect();
        loop {
            let mut best = (f64::from(same_voice), None);
            for a in 0..groups.len() {
                for b in a + 1..groups.len() {
                    let sum: f64 = groups[a]
                        .iter()
                        .flat_map(|x| groups[b].iter().map(move |y| (x, y)))
                        .map(|(x, y)| f64::from(features[*x].similarity(&features[*y])))
                        .sum();
                    let mean = sum / (groups[a].len() * groups[b].len()) as f64;
                    if mean >= best.0 {
                        best = (mean, Some((a, b)));
                    }
                }
            }
            let Some((a, b)) = best.1 else { break };
            let moved = groups.remove(b);
            groups[a].extend(moved);
        }
        groups.iter_mut().for_each(|g| g.sort_unstable());
        groups.sort();
        groups
    }

    fn as_groups(labels: &[usize]) -> Vec<Vec<usize>> {
        let mut groups = vec![Vec::new(); labels.iter().max().map_or(0, |m| m + 1)];
        for (n, label) in labels.iter().enumerate() {
            groups[*label].push(n);
        }
        groups
    }

    #[test]
    fn random_voices_give_the_same_answer_as_the_plain_method_in_any_order() {
        let mut seed = 20_261_225_u64;
        let mut random = || {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 40) as f32 / (1_u64 << 24) as f32
        };
        for _ in 0..200 {
            let count = 2 + (random() * 14.0) as usize;
            let make = |random: &mut dyn FnMut() -> f32| {
                let mut values = [0.0; FEATURE_SIZE];
                values[..4].iter_mut().for_each(|v| *v = random() - 0.4);
                VoiceFeature::from_values(&values).ok().unwrap()
            };
            let features: Vec<_> = (0..count).map(|_| make(&mut random)).collect();
            let forward = as_groups(&group_voices(&features, SAME_VOICE));
            assert_eq!(forward, plain(&features, SAME_VOICE));

            let reversed: Vec<_> = features.into_iter().rev().collect();
            let mut backward = as_groups(&group_voices(&reversed, SAME_VOICE));
            for group in &mut backward {
                group.iter_mut().for_each(|n| *n = count - 1 - *n);
                group.sort_unstable();
            }
            backward.sort();
            assert_eq!(forward, backward);
        }
    }
}
