//! The new-word order the deployment asks for.
//!
//! Review scheduling is always FSRS-6. This switch only decides which unseen
//! word comes first: the harvested order, or the component graph's order where
//! a word that unlocks other words outranks one of the same standalone
//! frequency. Frequencies are equal here because the archive has no corpus;
//! the compounding edges still make 好 outrank 铁 when 你好 and 好吃 are in the
//! same project.

use std::collections::{HashMap, HashSet};

use station_srs_components::{Algorithm, Dictionary, Ordering, Word};
use station_store::WordWithCard;

/// Reorders a queue's new words in place. `Frequency` is the existing order
/// and does nothing.
pub fn reorder(words: &mut [WordWithCard], algorithm: Algorithm) {
    if algorithm == Algorithm::Frequency || words.len() < 2 {
        return;
    }
    let dictionary = Dictionary::new(
        words.iter().map(|word| Word::new(word.hanzi.clone(), 1.0)),
        [],
    );
    let ordering = Ordering::new(dictionary);
    let queue = ordering.queue(
        words.iter().map(|word| word.hanzi.as_str()),
        &HashSet::new(),
        algorithm,
    );
    let ranks: HashMap<&str, usize> = queue
        .items
        .iter()
        .enumerate()
        .map(|(rank, item)| (item.text.as_str(), rank))
        .collect();
    words.sort_by_key(|word| {
        ranks
            .get(word.hanzi.as_str())
            .copied()
            .unwrap_or(usize::MAX)
    });
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]

    use super::*;

    fn card(hanzi: &str) -> WordWithCard {
        WordWithCard {
            word_id: uuid::Uuid::nil(),
            hanzi: hanzi.to_owned(),
            pinyin: None,
            gloss: None,
            char_class: None,
            hsk_level: None,
            card_id: None,
            stability: None,
            difficulty: None,
            hint_confidence: 0.0,
            real_reviews: 0,
        }
    }

    #[test]
    fn a_word_that_unlocks_compounds_comes_first() {
        let mut words = vec![card("铁"), card("好"), card("你好"), card("好吃")];
        reorder(&mut words, Algorithm::Components);
        assert_eq!(words[0].hanzi, "好");
        assert_eq!(
            words.iter().position(|word| word.hanzi == "铁"),
            Some(3),
            "铁 has no compound in this project: {:?}",
            words.iter().map(|word| &word.hanzi).collect::<Vec<_>>()
        );
    }

    #[test]
    fn the_frequency_algorithm_keeps_the_harvested_order() {
        let mut words = vec![card("铁"), card("好")];
        reorder(&mut words, Algorithm::Frequency);
        assert_eq!(words[0].hanzi, "铁");
        assert_eq!(words[1].hanzi, "好");
    }
}
