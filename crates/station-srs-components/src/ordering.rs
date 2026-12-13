//! The ordering: a word's priority from its own frequency, the frequency of the
//! words that contain it, and the value of the characters it is built from.

use std::collections::{BTreeSet, HashSet};

use crate::component::ComponentKind;
use crate::dictionary::Dictionary;

/// The environment variable a server reads to choose its new-material order.
///
/// `fsrs6` (or `frequency`) keeps the existing order; `components` selects this
/// crate. Nothing here reads the environment itself — a caller passes the value
/// to [`Algorithm::parse`], which keeps the crate pure.
pub const ALGORITHM_ENV: &str = "STATION_SRS_ALGORITHM";

/// How new material is ordered.
///
/// Review scheduling is not part of this switch: `station-srs` still schedules
/// reviews with FSRS-6. This enum only decides which unseen word the queue shows
/// first.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Algorithm {
    /// The existing order: standalone frequency alone.
    ///
    /// This is the baseline behind `STATION_SRS_ALGORITHM=fsrs6`. Component
    /// cards are not part of this order, because the baseline has no component
    /// graph to gate them with.
    Frequency,
    /// This crate's order: frequency plus compounding plus component value.
    Components,
}

impl Algorithm {
    /// Parses the value of [`ALGORITHM_ENV`].
    ///
    /// `fsrs6`, `fsrs` and `frequency` all select [`Algorithm::Frequency`];
    /// `components` selects [`Algorithm::Components`]. Case and surrounding
    /// whitespace are ignored. An unset variable is the caller's decision:
    /// [`Algorithm::parse`] takes a string, not an environment.
    pub fn parse(value: &str) -> Result<Self, UnknownAlgorithm> {
        match value.trim().to_ascii_lowercase().as_str() {
            "fsrs6" | "fsrs" | "frequency" | "freq" => Ok(Algorithm::Frequency),
            "components" | "component" => Ok(Algorithm::Components),
            _ => Err(UnknownAlgorithm(value.trim().to_owned())),
        }
    }
}

/// What an unrecognised [`ALGORITHM_ENV`] value is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnknownAlgorithm(pub String);

impl std::fmt::Display for UnknownAlgorithm {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "unknown algorithm {:?}; expected fsrs6 or components",
            self.0
        )
    }
}

impl std::error::Error for UnknownAlgorithm {}

/// The weights in the score.
///
/// The defaults are a starting point, not a calibrated model: the experiment is
/// to see whether the shape of the order is better, not to claim these numbers
/// are optimal. Every weight is used as given except that non-finite values are
/// treated as zero and the recursion decay is clamped to `0.0..=1.0`.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Config {
    /// α: how much one occurrence of a compound counts.
    ///
    /// The compound term is a sum of the compounds' standalone frequencies, so
    /// this scales the whole term. At the default 0.25, a word that appears in
    /// four words of its own frequency gets about one extra frequency's worth
    /// of priority.
    pub compound_weight: f64,
    /// β: how much a character's component value counts.
    ///
    /// The component term is a sum over the word's distinct characters of the
    /// value of each character's components. At the default 0.5, a semantic
    /// component of confidence 0.9 and frequency 100 adds 45.
    pub component_weight: f64,
    /// How much a nested component counts against its parent.
    ///
    /// The component value of 好 includes the value of 女 and 子 at full
    /// strength; their components, if any, count at this factor, and so on
    /// until [`Config::max_depth`].
    pub recursion_decay: f64,
    /// The weight of a [`ComponentKind::Semantic`] edge.
    pub semantic_weight: f64,
    /// The weight of a [`ComponentKind::Phonetic`] edge.
    pub phonetic_weight: f64,
    /// The weight of a [`ComponentKind::Structural`] edge.
    pub structural_weight: f64,
    /// How many decomposition edges the value recursion follows.
    ///
    /// Zero means a component's own frequency only. The cap is a guard against
    /// a deep or accidental graph, not a linguistic claim.
    pub max_depth: usize,
    /// How many derived characters must be studied before a component card is
    /// shown on its own.
    ///
    /// 犭 stays a hidden grouping signal until this many of 猫, 狗, 狼 and their
    /// relatives are in the study set. At the default 3, it appears only after
    /// the learner has met three of the characters it builds.
    pub radical_threshold: usize,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            compound_weight: 0.25,
            component_weight: 0.5,
            recursion_decay: 0.5,
            semantic_weight: 1.0,
            phonetic_weight: 0.35,
            structural_weight: 0.1,
            max_depth: 8,
            radical_threshold: 3,
        }
    }
}

/// One scored candidate in the new-material queue.
#[derive(Clone, Debug, PartialEq)]
pub struct RankedItem {
    /// The word or component to study.
    pub text: String,
    /// Its priority; larger comes first.
    pub score: f64,
    /// Whether it is a word card or a component card.
    pub kind: CardKind,
}

/// What kind of card an item becomes.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CardKind {
    /// A word the dictionary knows.
    Word,
    /// A component shown on its own, only after enough derived characters.
    Component,
}

/// A component that is not yet allowed to be a card.
///
/// It still groups the words that contain it; the queue simply does not show it
/// on its own until `studied.len() >= threshold`. This is the "hidden grouping
/// signal" from the experiment: 犭 is not an abstract card before 猫, 狗 and 狼.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComponentStatus {
    /// The component itself.
    pub component: String,
    /// The characters whose decompositions contain it, in text order.
    pub derived: Vec<String>,
    /// The subset of `derived` already in the study set, in text order.
    pub studied: Vec<String>,
    /// How many derived characters unlock it.
    pub threshold: usize,
}

impl ComponentStatus {
    /// Whether enough derived characters are present for a standalone card.
    pub fn unlocked(&self) -> bool {
        self.studied.len() >= self.threshold
    }

    /// How many more derived characters are needed; zero once unlocked.
    pub fn remaining(&self) -> usize {
        self.threshold.saturating_sub(self.studied.len())
    }

    /// Progress toward the threshold, from zero to one.
    pub fn progress(&self) -> f64 {
        if self.threshold == 0 {
            1.0
        } else {
            (self.studied.len() as f64 / self.threshold as f64).min(1.0)
        }
    }
}

/// The ordered new-material queue and the components it is hiding.
#[derive(Clone, Debug, PartialEq)]
pub struct Queue {
    /// Eligible cards, highest score first; ties break by text.
    pub items: Vec<RankedItem>,
    /// Components that are not yet eligible, in text order.
    pub hidden: Vec<ComponentStatus>,
}

/// The scoring and ordering over one [`Dictionary`].
///
/// The ordering is stateless between calls: the learner's study set is an
/// argument to [`Ordering::queue`], never stored here, so a server can reuse one
/// `Ordering` for every user. That also keeps the crate free of time and I/O.
#[derive(Clone, Debug)]
pub struct Ordering {
    dictionary: Dictionary,
    config: Config,
}

impl Ordering {
    /// An ordering with [`Config::default`].
    pub fn new(dictionary: Dictionary) -> Self {
        Ordering {
            dictionary,
            config: Config::default(),
        }
    }

    /// An ordering with explicit weights.
    pub fn with_config(dictionary: Dictionary, config: Config) -> Self {
        Ordering { dictionary, config }
    }

    /// The vocabulary being ordered.
    pub fn dictionary(&self) -> &Dictionary {
        &self.dictionary
    }

    /// The weights in force.
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// The priority of a word.
    ///
    /// `score(w) = freq(w) + α · Σ freq(c) for compounds c of w + β · Σ value(ch)`
    /// over the distinct characters of `w`. A character's contribution is the
    /// weighted value of its own components, so a word's score reflects what
    /// learning it unlocks rather than only how often it occurs.
    pub fn score(&self, word: &str) -> f64 {
        let standalone = self.dictionary.frequency(word);
        let compound = self.compound_frequency(word);
        let characters: BTreeSet<char> = word.chars().collect();
        let component: f64 = characters
            .into_iter()
            .map(|character| self.component_contribution(&character.to_string()))
            .sum();
        standalone
            + self.finite(self.config.compound_weight) * compound
            + self.finite(self.config.component_weight) * component
    }

    /// The summed frequency of every word and character that contains `unit`.
    ///
    /// The unit itself is excluded. This is the term α multiplies.
    pub fn compound_frequency(&self, unit: &str) -> f64 {
        self.dictionary
            .compounds_of(unit)
            .map(|compound| self.dictionary.frequency(compound))
            .sum()
    }

    /// The value of a component: its own frequency plus its decomposition,
    /// recursively, with a cycle guard and the configured depth cap.
    ///
    /// An unknown unit has value zero. A unit caught in a cycle contributes
    /// zero at the point the cycle closes, so a malformed graph yields a finite
    /// score instead of a stack overflow.
    pub fn component_value(&self, unit: &str) -> f64 {
        self.value(unit, 0, &mut BTreeSet::new())
    }

    /// What the components of `unit` contribute to a word spelt with it.
    ///
    /// This is the term β multiplies: each component's value, weighted by its
    /// kind and confidence. A unit with no decomposition contributes zero, as
    /// does a high-confidence component whose own frequency is zero.
    pub fn component_contribution(&self, unit: &str) -> f64 {
        let Some(components) = self.dictionary.decomposition(unit) else {
            return 0.0;
        };
        let mut visiting = BTreeSet::new();
        visiting.insert(unit.to_owned());
        components
            .iter()
            .map(|component| {
                self.kind_weight(component.kind())
                    * component.confidence()
                    * self.value(component.unit(), 1, &mut visiting)
            })
            .sum()
    }

    /// The status of one component against a study set.
    ///
    /// `studied` holds the texts the learner has already met. A component with
    /// no derived characters stays locked; it has nothing to group yet.
    pub fn component_status(&self, component: &str, studied: &HashSet<String>) -> ComponentStatus {
        let derived: Vec<String> = self
            .dictionary
            .derived_units(component)
            .map(str::to_owned)
            .collect();
        let studied = derived
            .iter()
            .filter(|unit| studied.contains(unit.as_str()))
            .cloned()
            .collect();
        ComponentStatus {
            component: component.to_owned(),
            derived,
            studied,
            threshold: self.config.radical_threshold,
        }
    }

    /// Orders the candidates that are not yet cards.
    ///
    /// * [`Algorithm::Frequency`] keeps only dictionary words, ordered by
    ///   standalone frequency.
    /// * [`Algorithm::Components`] adds word scores and, once unlocked,
    ///   component cards. Unknown texts are ignored; a text that is both a word
    ///   and a component is a word card.
    ///
    /// The queue does not filter out candidates already in `studied` — the
    /// caller owns that, and keeping the queue a pure function of its arguments
    /// makes the switch easy to test.
    pub fn queue<I, S>(
        &self,
        candidates: I,
        studied: &HashSet<String>,
        algorithm: Algorithm,
    ) -> Queue
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut items = Vec::new();
        let mut seen = BTreeSet::new();

        for candidate in candidates {
            let text = candidate.as_ref();
            if text.is_empty() || !seen.insert(text.to_owned()) {
                continue;
            }
            match algorithm {
                Algorithm::Frequency if self.dictionary.is_word(text) => {
                    items.push(RankedItem {
                        text: text.to_owned(),
                        score: self.dictionary.frequency(text),
                        kind: CardKind::Word,
                    });
                }
                Algorithm::Components if self.dictionary.is_word(text) => {
                    items.push(RankedItem {
                        text: text.to_owned(),
                        score: self.score(text),
                        kind: CardKind::Word,
                    });
                }
                Algorithm::Components if self.dictionary.is_component(text) => {
                    let status = self.component_status(text, studied);
                    if status.unlocked() {
                        items.push(RankedItem {
                            text: text.to_owned(),
                            score: self.score(text),
                            kind: CardKind::Component,
                        });
                    }
                }
                _ => {}
            }
        }

        items.sort_by(|left, right| {
            right
                .score
                .total_cmp(&left.score)
                .then_with(|| left.text.cmp(&right.text))
        });

        let hidden = match algorithm {
            Algorithm::Frequency => Vec::new(),
            Algorithm::Components => self
                .dictionary
                .component_units()
                .filter(|component| !self.dictionary.is_word(component))
                .filter_map(|component| {
                    let status = self.component_status(component, studied);
                    (!status.derived.is_empty() && !status.unlocked()).then_some(status)
                })
                .collect(),
        };

        Queue { items, hidden }
    }

    /// The recursive component value. `depth` counts decomposition edges already
    /// followed; the root starts at zero.
    fn value(&self, unit: &str, depth: usize, visiting: &mut BTreeSet<String>) -> f64 {
        if !visiting.insert(unit.to_owned()) {
            return 0.0;
        }

        let mut total = self.dictionary.frequency(unit);
        if depth < self.config.max_depth
            && let Some(components) = self.dictionary.decomposition(unit)
        {
            let mut derived = 0.0;
            for component in components {
                derived += self.kind_weight(component.kind())
                    * component.confidence()
                    * self.value(component.unit(), depth + 1, visiting);
            }
            total += self.recursion_factor() * derived;
        }

        visiting.remove(unit);
        total
    }

    /// A component kind's weight, with a non-finite value treated as zero.
    fn kind_weight(&self, kind: ComponentKind) -> f64 {
        let weight = match kind {
            ComponentKind::Semantic => self.config.semantic_weight,
            ComponentKind::Phonetic => self.config.phonetic_weight,
            ComponentKind::Structural => self.config.structural_weight,
        };
        self.finite(weight)
    }

    /// The recursion decay, clamped so a nested component can never outgrow its
    /// parent.
    fn recursion_factor(&self) -> f64 {
        if self.config.recursion_decay.is_finite() {
            self.config.recursion_decay.clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    /// Zeroes a non-finite weight.
    fn finite(&self, weight: f64) -> f64 {
        if weight.is_finite() { weight } else { 0.0 }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::float_cmp)]

    use super::*;
    use crate::{Component, Decomposition, Dictionary, Word};

    fn no_study_set() -> HashSet<String> {
        HashSet::new()
    }

    #[test]
    fn score_is_monotone_in_standalone_frequency() {
        let ordering = Ordering::new(Dictionary::new(
            [Word::new("甲", 10.0), Word::new("乙", 20.0)],
            [],
        ));
        assert_eq!(ordering.score("甲"), 10.0);
        assert_eq!(ordering.score("乙"), 20.0);
        assert!(ordering.score("乙") > ordering.score("甲"));
    }

    #[test]
    fn a_cycle_yields_a_finite_value() {
        let ordering = Ordering::new(Dictionary::new(
            [Word::new("a", 10.0), Word::new("b", 20.0)],
            [
                Decomposition::new("a", [Component::semantic("b", 1.0)]),
                Decomposition::new("b", [Component::semantic("a", 1.0)]),
            ],
        ));
        // a = 10 + 0.5 · value(b, 1), and value(b, 1) = 20 because the edge
        // back to a closes at zero. From b's root the same arithmetic is
        // 20 + 0.5 · 10 = 25.
        assert_eq!(ordering.component_value("a"), 20.0);
        assert_eq!(ordering.component_value("b"), 25.0);
        assert!(ordering.score("a").is_finite());
        assert!(ordering.score("b").is_finite());
    }

    #[test]
    fn the_depth_cap_stops_recursion() {
        fn chain_value(max_depth: usize) -> f64 {
            let config = Config {
                max_depth,
                ..Config::default()
            };
            let ordering = Ordering::with_config(
                Dictionary::new(
                    [
                        Word::new("a", 1.0),
                        Word::new("b", 1.0),
                        Word::new("c", 1.0),
                        Word::new("d", 1.0),
                    ],
                    [
                        Decomposition::new("a", [Component::semantic("b", 1.0)]),
                        Decomposition::new("b", [Component::semantic("c", 1.0)]),
                        Decomposition::new("c", [Component::semantic("d", 1.0)]),
                    ],
                ),
                config,
            );
            ordering.component_value("a")
        }

        // 1; 1 + 0.5; 1 + 0.5·(1 + 0.5); ...
        assert_eq!(chain_value(0), 1.0);
        assert_eq!(chain_value(1), 1.5);
        assert_eq!(chain_value(2), 1.75);
        assert_eq!(chain_value(3), 1.875);
        // d has no decomposition, so one more edge changes nothing.
        assert_eq!(chain_value(4), chain_value(3));
        assert!(chain_value(8) > chain_value(0));
    }

    #[test]
    fn a_missing_decomposition_contributes_nothing() {
        let ordering = Ordering::new(Dictionary::new([Word::new("你", 42.0)], []));
        assert_eq!(ordering.score("你"), 42.0);
        assert_eq!(ordering.component_value("你"), 42.0);
        assert_eq!(ordering.component_contribution("你"), 0.0);
        assert_eq!(ordering.score("未知"), 0.0);
    }

    #[test]
    fn an_empty_dictionary_orders_nothing() {
        let ordering = Ordering::new(Dictionary::default());
        assert_eq!(ordering.score("好"), 0.0);
        assert_eq!(ordering.component_value("女"), 0.0);
        assert_eq!(ordering.dictionary().component_units().count(), 0);

        let empty = ordering.queue(Vec::<String>::new(), &no_study_set(), Algorithm::Components);
        assert!(empty.items.is_empty());
        assert!(empty.hidden.is_empty());

        let unknown = ordering.queue(["好"], &no_study_set(), Algorithm::Components);
        assert!(unknown.items.is_empty());
    }

    #[test]
    fn a_low_confidence_component_boosts_less() {
        let ordering = Ordering::new(Dictionary::new(
            [
                Word::new("甲", 10.0),
                Word::new("乙", 10.0),
                Word::new("女", 100.0),
            ],
            [
                Decomposition::new("甲", [Component::semantic("女", 0.9)]),
                Decomposition::new("乙", [Component::semantic("女", 0.1)]),
            ],
        ));
        assert!(ordering.score("甲") > ordering.score("乙"));
        assert_eq!(ordering.component_contribution("甲"), 90.0);
        assert_eq!(ordering.component_contribution("乙"), 10.0);
    }

    #[test]
    fn semantic_components_weigh_more_than_phonetic_and_structural_ones() {
        let ordering = Ordering::new(Dictionary::new(
            [
                Word::new("甲", 10.0),
                Word::new("乙", 10.0),
                Word::new("丙", 10.0),
                Word::new("女", 100.0),
            ],
            [
                Decomposition::new("甲", [Component::semantic("女", 0.6)]),
                Decomposition::new("乙", [Component::phonetic("女", 0.6)]),
                Decomposition::new("丙", [Component::structural("女", 0.6)]),
            ],
        ));
        assert!(ordering.score("甲") > ordering.score("乙"));
        assert!(ordering.score("乙") > ordering.score("丙"));
    }

    #[test]
    fn non_finite_weights_do_not_poison_a_score() {
        let config = Config {
            compound_weight: f64::NAN,
            component_weight: f64::INFINITY,
            recursion_decay: f64::NAN,
            ..Config::default()
        };
        let ordering = Ordering::with_config(Dictionary::new([Word::new("甲", 10.0)], []), config);
        assert_eq!(ordering.score("甲"), 10.0);
    }

    #[test]
    fn the_environment_value_parses_to_a_switch() {
        assert_eq!(Algorithm::parse("fsrs6"), Ok(Algorithm::Frequency));
        assert_eq!(Algorithm::parse(" FSRS "), Ok(Algorithm::Frequency));
        assert_eq!(Algorithm::parse("frequency"), Ok(Algorithm::Frequency));
        assert_eq!(Algorithm::parse("components"), Ok(Algorithm::Components));
        let unknown = Algorithm::parse("mystery");
        assert!(unknown.is_err());
        assert_eq!(
            unknown.err().map(|error| error.to_string()),
            Some(String::from(
                "unknown algorithm \"mystery\"; expected fsrs6 or components"
            ))
        );
    }
}
