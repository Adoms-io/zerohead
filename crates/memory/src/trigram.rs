//! UTF-8 safe, `pg_trgm`-compatible padded trigram similarity (multiset Dice coefficient).

use std::collections::HashMap;

/// Generates `pg_trgm`-style padded 3-grams (`"  " + lower + " "`) over Unicode `char` slices.
pub fn padded_trigrams(input: &str) -> Vec<[char; 3]> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let mut chars = Vec::with_capacity(trimmed.chars().count() + 3);
    chars.push(' ');
    chars.push(' ');
    for ch in trimmed.chars() {
        for lc in ch.to_lowercase() {
            chars.push(lc);
        }
    }
    chars.push(' ');
    chars.windows(3).map(|w| [w[0], w[1], w[2]]).collect()
}

/// Computes multiset Dice similarity `2 * |A ∩ B| / (|A| + |B|)` on padded Unicode trigrams.
/// Returns `0.0` if either string is empty after trimming.
pub fn trigram_similarity(a: &str, b: &str) -> f64 {
    let grams_a = padded_trigrams(a);
    let grams_b = padded_trigrams(b);
    if grams_a.is_empty() || grams_b.is_empty() {
        return 0.0;
    }
    let mut counts: HashMap<[char; 3], usize> = HashMap::with_capacity(grams_a.len());
    for g in &grams_a {
        *counts.entry(*g).or_insert(0) += 1;
    }
    let mut intersection = 0usize;
    for g in &grams_b {
        if let Some(c) = counts.get_mut(g)
            && *c > 0
        {
            *c -= 1;
            intersection += 1;
        }
    }
    (2.0 * intersection as f64) / (grams_a.len() + grams_b.len()) as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_and_case_folded_strings_score_one() {
        assert!((trigram_similarity("Sarah Chen", "sarah chen") - 1.0).abs() < f64::EPSILON);
    }

    #[test]
    fn empty_inputs_score_zero() {
        assert_eq!(trigram_similarity("", "sarah"), 0.0);
        assert_eq!(trigram_similarity("   ", "   "), 0.0);
    }

    #[test]
    fn unicode_inputs_are_safe() {
        let s = trigram_similarity("José García", "jose garcia");
        assert!((0.4..1.0).contains(&s), "unexpected similarity: {s}");
        let cjk = trigram_similarity("田中太郎", "田中太郎");
        assert!((cjk - 1.0).abs() < f64::EPSILON);
        let emoji = trigram_similarity("🎯", "🎯");
        assert!((emoji - 1.0).abs() < f64::EPSILON);
    }
}
