//! Helper cards: footholds for a word that is currently too hard.
//!
//! A target word is the card; a helper is something the learner already has a
//! grip on, shown beside it. For 牙膏 the useful helpers are 牙刷 and 牙: both
//! share a character, and both are easier or already known. The helpers never
//! become cards and never enter a queue; this module only picks them.
//!
//! Three sources, in this order:
//!
//! 1. **Shared character** — a word in the learner's dictionary that shares a
//!    character with the target and is not harder: known, or at least as
//!    frequent in the material.
//! 2. **Component** — a component from the character's decomposition that is
//!    itself a dictionary word, semantic before phonetic.
//! 3. **Related** — a word at the same HSK level, for the pattern rather than
//!    a shared character.
//!
//! At most [`MAX_HELPERS`] are returned. Nothing here invents a decomposition:
//! without decomposition data the component path contributes nothing, and the
//! caller gets the shared-character and related paths only.

use std::collections::HashSet;

use crate::component::{ComponentKind, Decomposition};

/// The most helpers one target may show. The target stays the card; two
/// footholds are enough to make it approachable, and more would crowd it out.
pub const MAX_HELPERS: usize = 2;

/// Where a helper came from, in the order the selector prefers them.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum HelperKind {
    /// A word that shares a character with the target: 牙刷 for 牙膏.
    SharedCharacter,
    /// A component of one of the target's characters: 牙 for 牙膏.
    Component,
    /// A word at the same HSK level, with no character in common.
    Related,
}

impl HelperKind {
    /// The stable name the API and the screens use.
    pub fn as_str(self) -> &'static str {
        match self {
            HelperKind::SharedCharacter => "shared-character",
            HelperKind::Component => "component",
            HelperKind::Related => "related",
        }
    }
}

/// One word in the learner's project dictionary, as helper selection sees it.
///
/// `frequency` is whatever the caller measures — occurrences in the project,
/// a corpus count, a per-million rate — as long as every candidate uses the
/// same unit. `known` is whether the learner has already reviewed the word in
/// this project. It is a foothold the moment it is known, even if the text
/// uses it less often than the target.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    text: String,
    frequency: f64,
    hsk_level: Option<i16>,
    known: bool,
}

impl Candidate {
    /// A dictionary word and how often the material uses it.
    pub fn new(text: impl Into<String>, frequency: f64) -> Self {
        Candidate {
            text: text.into(),
            frequency: sanitize_frequency(frequency),
            hsk_level: None,
            known: false,
        }
    }

    /// Places the word at an HSK level, for the same-band fallback.
    pub fn with_hsk_level(mut self, hsk_level: Option<i16>) -> Self {
        self.hsk_level = hsk_level;
        self
    }

    /// Marks the word as one the learner has already reviewed.
    pub fn with_known(mut self, known: bool) -> Self {
        self.known = known;
        self
    }

    /// The word itself.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// How often the material uses it, in the caller's unit.
    pub fn frequency(&self) -> f64 {
        self.frequency
    }

    /// Its HSK band, when the dictionary knows one.
    pub fn hsk_level(&self) -> Option<i16> {
        self.hsk_level
    }

    /// Whether the learner has reviewed it in this project.
    pub fn is_known(&self) -> bool {
        self.known
    }
}

/// One helper the target can show: the word, where it came from, and why.
#[derive(Clone, Debug, PartialEq)]
pub struct Helper {
    text: String,
    kind: HelperKind,
    reason: String,
}

impl Helper {
    /// The helper word's text.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Which of the three sources named it.
    pub fn kind(&self) -> HelperKind {
        self.kind
    }

    /// A short sentence for the screen, e.g. "you already know 牙刷; it shares 牙".
    pub fn reason(&self) -> &str {
        &self.reason
    }
}

/// Picks up to [`MAX_HELPERS`] helpers for `target` from `candidates`.
///
/// The result is deterministic: the same inputs always produce the same list,
/// ordered by source and then by how strong the foothold is. A target that no
/// candidate can help returns an empty list, and the screen shows it alone.
/// `decompositions` may be empty; then no component helper is produced.
pub fn helpers(
    target: &str,
    candidates: &[Candidate],
    decompositions: &[Decomposition],
) -> Vec<Helper> {
    let target_candidate = candidates.iter().find(|candidate| candidate.text == target);
    let target_frequency = target_candidate.map_or(0.0, Candidate::frequency);

    let mut ranked: Vec<Ranked> = Vec::new();

    // Shared characters first: the example that motivated the feature.
    for candidate in candidates {
        if candidate.text == target {
            continue;
        }
        let shared = shared_characters(target, &candidate.text);
        if shared.is_empty() {
            continue;
        }
        if !candidate.known && candidate.frequency < target_frequency {
            continue;
        }
        let shared_text: String = shared.iter().collect();
        let reason = if candidate.known {
            format!(
                "you already know {}; it shares {}",
                candidate.text, shared_text
            )
        } else {
            format!("shares {shared_text} and is at least as common in this text")
        };
        ranked.push(Ranked {
            kind: HelperKind::SharedCharacter,
            text: candidate.text.clone(),
            reason,
            known: candidate.known,
            shared: shared.len(),
            semantic: false,
            confidence: 0.0,
            frequency: candidate.frequency,
        });
    }

    // Components: only what the decomposition data actually says. Semantic
    // components travel furthest, so they outrank phonetic ones.
    for decomposition in decompositions {
        if !belongs_to_target(target, decomposition.unit()) {
            continue;
        }
        for component in decomposition.components() {
            let component_kind = component.kind();
            if component_kind == ComponentKind::Structural {
                continue;
            }
            let Some(candidate) = candidates
                .iter()
                .find(|candidate| candidate.text == component.unit())
            else {
                continue;
            };
            if candidate.text == target {
                continue;
            }
            let semantic = component_kind == ComponentKind::Semantic;
            let label = if semantic { "semantic" } else { "phonetic" };
            ranked.push(Ranked {
                kind: HelperKind::Component,
                text: candidate.text.clone(),
                reason: format!("{label} component of {}", decomposition.unit()),
                known: candidate.known,
                shared: shared_characters(target, &candidate.text).len(),
                semantic,
                confidence: component.confidence(),
                frequency: candidate.frequency,
            });
        }
    }

    // A same-band word establishes the pattern when no character is shared.
    if let Some(level) = target_candidate.and_then(Candidate::hsk_level) {
        for candidate in candidates {
            if candidate.text == target || candidate.hsk_level != Some(level) {
                continue;
            }
            if !shared_characters(target, &candidate.text).is_empty() {
                continue;
            }
            ranked.push(Ranked {
                kind: HelperKind::Related,
                text: candidate.text.clone(),
                reason: format!("another word at HSK {level}"),
                known: candidate.known,
                shared: 0,
                semantic: false,
                confidence: 0.0,
                frequency: candidate.frequency,
            });
        }
    }

    ranked.sort_by(|a, b| {
        a.kind
            .cmp(&b.kind)
            .then_with(|| b.known.cmp(&a.known))
            .then_with(|| b.shared.cmp(&a.shared))
            .then_with(|| b.semantic.cmp(&a.semantic))
            .then_with(|| b.confidence.total_cmp(&a.confidence))
            .then_with(|| b.frequency.total_cmp(&a.frequency))
            .then_with(|| a.text.cmp(&b.text))
    });

    let mut seen = HashSet::new();
    ranked
        .into_iter()
        .filter(|ranked| seen.insert(ranked.text.clone()))
        .take(MAX_HELPERS)
        .map(Ranked::into_helper)
        .collect()
}

/// A candidate with everything the ordering needs, before the cap.
struct Ranked {
    kind: HelperKind,
    text: String,
    reason: String,
    known: bool,
    shared: usize,
    semantic: bool,
    confidence: f64,
    frequency: f64,
}

impl Ranked {
    fn into_helper(self) -> Helper {
        Helper {
            text: self.text,
            kind: self.kind,
            reason: self.reason,
        }
    }
}

/// The distinct characters two texts share, in the first text's order.
fn shared_characters(a: &str, b: &str) -> Vec<char> {
    let other: HashSet<char> = b.chars().collect();
    let mut seen = HashSet::new();
    a.chars()
        .filter(|character| other.contains(character) && seen.insert(*character))
        .collect()
}

/// Whether a decomposition unit is the target itself or one of its characters.
fn belongs_to_target(target: &str, unit: &str) -> bool {
    if unit == target {
        return true;
    }
    let mut characters = unit.chars();
    match (characters.next(), characters.next()) {
        (Some(character), None) => target
            .chars()
            .any(|target_character| target_character == character),
        _ => false,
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
    use super::*;

    #[test]
    fn shared_characters_are_distinct_and_in_target_order() {
        assert_eq!(shared_characters("牙膏", "牙刷"), ['牙']);
        assert_eq!(shared_characters("天天", "今天"), ['天']);
        assert!(shared_characters("牙膏", "学习").is_empty());
    }

    #[test]
    fn a_decomposition_unit_belongs_when_it_is_the_target_or_one_of_its_characters() {
        assert!(belongs_to_target("牙膏", "牙膏"));
        assert!(belongs_to_target("牙膏", "牙"));
        assert!(belongs_to_target("牙膏", "膏"));
        assert!(!belongs_to_target("牙膏", "刷"));
        assert!(!belongs_to_target("牙膏", "牙刷"));
    }
}
