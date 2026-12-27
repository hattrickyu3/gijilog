//! 文字の並びの指紋。作った時の本文と、今の本文が同じかを確かめるのに使う。

use crate::store::audio::sha256_bytes;

/// 約束：並びが1文字でも、切れ目が1か所でも違えば、違う値になる
pub fn fingerprint<'a>(parts: impl IntoIterator<Item = &'a str>) -> String {
    let mut whole = String::new();
    for part in parts {
        whole.push_str(&format!("{}:", part.len()));
        whole.push_str(part);
    }
    sha256_bytes(whole.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::fingerprint;

    #[test]
    fn any_difference_changes_the_value() {
        let base = fingerprint(["ab", "c"]);
        assert_eq!(base, fingerprint(["ab", "c"]));
        for other in [
            vec!["a", "bc"],
            vec!["abc"],
            vec!["ab", "c", ""],
            vec!["ab", "d"],
        ] {
            assert_ne!(base, fingerprint(other));
        }
    }
}
