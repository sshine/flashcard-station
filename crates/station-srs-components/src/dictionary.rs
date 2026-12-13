//! The vocabulary and the two edges over it: what contains what, and what a
//! character is built from.
//!
//! A [`Dictionary`] is built once from three inputs — words with a standalone
//! frequency, character decompositions, and (optionally) explicit containment
//! edges — and is then read-only. The compound index is derived from the words
//! themselves, so a caller cannot forget to keep it in step.

use std::collections::{BTreeMap, BTreeSet};

use crate::component::{Component, Decomposition};

/// One vocabulary entry: a word and how often it occurs on its own.
///
/// The frequency has no unit. It only has to be comparable with the other
/// frequencies in the same dictionary; a corpus count, a per-million rate and a
/// hand-assigned score all work. Negative and non-finite values are zeroed by
/// [`Word::new`].
#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    text: String,
    frequency: f64,
}

impl Word {
    /// A word and its standalone frequency.
    pub fn new(text: impl Into<String>, frequency: f64) -> Self {
        Word {
            text: text.into(),
            frequency: sanitize_frequency(frequency),
        }
    }

    /// The word itself.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// How often it occurs on its own.
    pub fn frequency(&self) -> f64 {
        self.frequency
    }
}

/// The words, their decompositions, and every containment edge the ordering
/// needs.
///
/// Build it in one expression:
///
/// ```
/// use station_srs_components::{Dictionary, Word};
///
/// let dictionary = Dictionary::new([Word::new("好", 100.0)], []);
/// assert_eq!(dictionary.frequency("好"), 100.0);
/// ```
///
/// The compound index is not only literal substrings. A word also contains each
/// component of each of its characters, so 吃 contains 口 and 猫 contains 犭
/// even though neither component is spelled in the word. That is what lets a
/// radical's score reflect the characters it unlocks. [`Dictionary::with_compound`]
/// adds an edge that neither rule finds, for a decomposition a caller keeps
/// outside this crate.
#[derive(Clone, Debug, Default)]
pub struct Dictionary {
    words: BTreeMap<String, f64>,
    decompositions: BTreeMap<String, Vec<Component>>,
    compounds: BTreeMap<String, Vec<String>>,
    component_uses: BTreeMap<String, BTreeSet<String>>,
    explicit_compounds: Vec<(String, String)>,
}

impl Dictionary {
    /// Builds a dictionary from words and decompositions.
    ///
    /// Duplicate words keep the last frequency; duplicate decompositions keep
    /// the last list. Nothing is required: an empty dictionary is valid and
    /// every lookup over it returns zero or nothing.
    pub fn new(
        words: impl IntoIterator<Item = Word>,
        decompositions: impl IntoIterator<Item = Decomposition>,
    ) -> Self {
        let mut dictionary = Dictionary::default();
        for word in words {
            dictionary.words.insert(word.text, word.frequency);
        }
        for decomposition in decompositions {
            let (unit, components) = decomposition.into_parts();
            dictionary.decompositions.insert(unit, components);
        }
        dictionary.rebuild();
        dictionary
    }

    /// Adds one containment edge the derived index would not find.
    ///
    /// `word` counts as a compound of `component` for scoring. The edge is kept
    /// even when `word` has no standalone frequency; it then contributes zero,
    /// which is harmless and keeps a partially built dictionary usable.
    pub fn with_compound(mut self, component: impl Into<String>, word: impl Into<String>) -> Self {
        self.explicit_compounds
            .push((component.into(), word.into()));
        self.rebuild();
        self
    }

    /// The standalone frequency, or zero when the word is unknown.
    pub fn frequency(&self, word: &str) -> f64 {
        self.words.get(word).copied().unwrap_or(0.0)
    }

    /// Whether the dictionary holds a standalone entry for this text.
    pub fn is_word(&self, text: &str) -> bool {
        self.words.contains_key(text)
    }

    /// Every word and its frequency, in text order.
    pub fn words(&self) -> impl Iterator<Item = (&str, f64)> {
        self.words
            .iter()
            .map(|(text, frequency)| (text.as_str(), *frequency))
    }

    /// The decomposition of a unit, when the dictionary has one.
    pub fn decomposition(&self, unit: &str) -> Option<&[Component]> {
        self.decompositions.get(unit).map(Vec::as_slice)
    }

    /// Every unit that decomposes into something, in text order.
    pub fn decomposition_units(&self) -> impl Iterator<Item = &str> {
        self.decompositions.keys().map(String::as_str)
    }

    /// Whether the unit appears as a component of some decomposition.
    pub fn is_component(&self, unit: &str) -> bool {
        self.component_uses.contains_key(unit)
    }

    /// Every unit that appears as a component, in text order.
    pub fn component_units(&self) -> impl Iterator<Item = &str> {
        self.component_uses.keys().map(String::as_str)
    }

    /// The units whose decompositions contain this component directly.
    ///
    /// This is the "derived characters" relation the radical threshold counts:
    /// 犭 derives 猫, 狗 and 狼, but not a word that merely contains 猫.
    pub fn derived_units(&self, component: &str) -> impl Iterator<Item = &str> {
        self.component_uses
            .get(component)
            .into_iter()
            .flatten()
            .map(String::as_str)
    }

    /// The words and characters that contain this unit, in text order.
    ///
    /// For a word, these are its literal compounds and the characters built
    /// from it. The unit itself is never its own compound.
    pub fn compounds_of(&self, unit: &str) -> impl Iterator<Item = &str> {
        self.compounds
            .get(unit)
            .into_iter()
            .flatten()
            .map(String::as_str)
    }

    /// Recomputes both indices from the words, decompositions and explicit
    /// edges. Called after construction and never by a reader.
    fn rebuild(&mut self) {
        let mut compounds: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut component_uses: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

        for word in self.words.keys() {
            let characters: Vec<char> = word.chars().collect();

            // Literal substrings, proper only: a word is not its own compound.
            for length in 1..characters.len() {
                for start in 0..=characters.len() - length {
                    let substring: String = characters[start..start + length].iter().collect();
                    if substring != *word {
                        compounds.entry(substring).or_default().insert(word.clone());
                    }
                }
            }

            // A word contains the components of each of its characters, even
            // where it does not spell them.
            for character in &characters {
                let unit = character.to_string();
                let Some(components) = self.decompositions.get(&unit) else {
                    continue;
                };
                for component in components {
                    if component.unit() != word {
                        compounds
                            .entry(component.unit().to_owned())
                            .or_default()
                            .insert(word.clone());
                    }
                    component_uses
                        .entry(component.unit().to_owned())
                        .or_default()
                        .insert(unit.clone());
                }
            }
        }

        for (component, word) in &self.explicit_compounds {
            if component != word {
                compounds
                    .entry(component.clone())
                    .or_default()
                    .insert(word.clone());
            }
        }

        self.compounds = compounds
            .into_iter()
            .map(|(unit, words)| (unit, words.into_iter().collect()))
            .collect();
        self.component_uses = component_uses;
    }
}

/// Keeps a frequency finite and non-negative.
fn sanitize_frequency(frequency: f64) -> f64 {
    if frequency.is_finite() {
        frequency.max(0.0)
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::float_cmp)]

    use super::*;
    use crate::component::Decomposition;

    #[test]
    fn literal_substrings_become_compound_edges() {
        let dictionary = Dictionary::new(
            [
                Word::new("好", 100.0),
                Word::new("你好", 80.0),
                Word::new("好吃", 60.0),
            ],
            [],
        );
        assert_eq!(
            dictionary.compounds_of("好").collect::<Vec<_>>(),
            ["你好", "好吃"]
        );
        // 你 is a substring of 你好, so 你好 is a compound of 你 even though 你
        // has no standalone entry.
        assert_eq!(dictionary.compounds_of("你").collect::<Vec<_>>(), ["你好"]);
    }

    #[test]
    fn components_are_containment_edges_and_derived_relations() {
        let dictionary = Dictionary::new(
            [Word::new("吃", 90.0), Word::new("猫", 45.0)],
            [
                Decomposition::new("吃", [Component::semantic("口", 0.9)]),
                Decomposition::new("猫", [Component::semantic("犭", 0.9)]),
            ],
        );
        assert_eq!(dictionary.compounds_of("口").collect::<Vec<_>>(), ["吃"]);
        assert_eq!(dictionary.compounds_of("犭").collect::<Vec<_>>(), ["猫"]);
        assert_eq!(dictionary.derived_units("犭").collect::<Vec<_>>(), ["猫"]);
        assert!(dictionary.is_component("口"));
        assert!(!dictionary.is_word("犭"));
    }

    #[test]
    fn explicit_edges_are_kept() {
        let dictionary = Dictionary::new([Word::new("吃", 90.0)], []).with_compound("口", "吃");
        assert_eq!(dictionary.compounds_of("口").collect::<Vec<_>>(), ["吃"]);
    }

    #[test]
    fn frequencies_are_sanitized() {
        assert_eq!(Word::new("甲", -3.0).frequency(), 0.0);
        assert_eq!(Word::new("乙", f64::NAN).frequency(), 0.0);
        assert_eq!(Word::new("丙", f64::INFINITY).frequency(), 0.0);
        assert_eq!(Word::new("丁", 2.5).frequency(), 2.5);
    }
}
