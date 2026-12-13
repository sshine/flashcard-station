//! A character's decomposition: which units it is built from, and how much each
//! one tells a learner about meaning, sound or shape.

/// What a component contributes.
///
/// A semantic component points at the character's meaning, a phonetic one at
/// its sound, and a structural one at a stroke or a position only. The ordering
/// weights them in that order: meaning travels furthest, shape hardly at all.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ComponentKind {
    /// Carries meaning: 女 in 好, 口 in 吃, 犭 in 猫.
    Semantic,
    /// Carries sound, reliably or not: 马 in 妈.
    Phonetic,
    /// Carries shape or position only.
    Structural,
}

/// One component of one character, with how consistently it plays its role.
///
/// `confidence` is a prior in `0.0..=1.0`: how often this component actually
/// signals the kind it claims. A phonetic component that is regular most of the
/// time has a high confidence; one that happens to share a stroke pattern and
/// nothing else has a low one. Values outside the range, including NaN, are
/// clamped or zeroed by [`Component::new`] so a bad row cannot poison a score.
#[derive(Clone, Debug, PartialEq)]
pub struct Component {
    unit: String,
    kind: ComponentKind,
    confidence: f64,
}

impl Component {
    /// A component and its confidence. The unit is usually one character, but
    /// the type does not require it.
    pub fn new(unit: impl Into<String>, kind: ComponentKind, confidence: f64) -> Self {
        Component {
            unit: unit.into(),
            kind,
            confidence: sanitize_confidence(confidence),
        }
    }

    /// A semantic component.
    pub fn semantic(unit: impl Into<String>, confidence: f64) -> Self {
        Self::new(unit, ComponentKind::Semantic, confidence)
    }

    /// A phonetic component.
    pub fn phonetic(unit: impl Into<String>, confidence: f64) -> Self {
        Self::new(unit, ComponentKind::Phonetic, confidence)
    }

    /// A structural component.
    pub fn structural(unit: impl Into<String>, confidence: f64) -> Self {
        Self::new(unit, ComponentKind::Structural, confidence)
    }

    /// The unit this component is spelled with.
    pub fn unit(&self) -> &str {
        &self.unit
    }

    /// What the component contributes.
    pub fn kind(&self) -> ComponentKind {
        self.kind
    }

    /// How consistently it contributes that, from zero to one.
    pub fn confidence(&self) -> f64 {
        self.confidence
    }
}

/// The components a unit decomposes into.
///
/// A decomposition is a graph edge, not a promise: a missing decomposition is
/// simply no edge, and a cyclic set of edges is tolerated by the scoring
/// recursion's cycle guard.
#[derive(Clone, Debug, PartialEq)]
pub struct Decomposition {
    unit: String,
    components: Vec<Component>,
}

impl Decomposition {
    /// The components of `unit`, in the order they are listed.
    pub fn new(unit: impl Into<String>, components: impl IntoIterator<Item = Component>) -> Self {
        Decomposition {
            unit: unit.into(),
            components: components.into_iter().collect(),
        }
    }

    /// The unit being decomposed.
    pub fn unit(&self) -> &str {
        &self.unit
    }

    /// Its components.
    pub fn components(&self) -> &[Component] {
        &self.components
    }

    /// Takes the unit and its components, for a caller building an index.
    pub(crate) fn into_parts(self) -> (String, Vec<Component>) {
        (self.unit, self.components)
    }
}

/// Keeps a confidence finite and inside the range the weights expect.
fn sanitize_confidence(confidence: f64) -> f64 {
    if confidence.is_finite() {
        confidence.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::float_cmp)]

    use super::*;

    #[test]
    fn confidence_is_clamped_and_nan_becomes_zero() {
        assert_eq!(Component::semantic("女", 1.5).confidence(), 1.0);
        assert_eq!(Component::semantic("女", -2.0).confidence(), 0.0);
        assert_eq!(Component::semantic("女", f64::NAN).confidence(), 0.0);
        assert_eq!(Component::semantic("女", f64::INFINITY).confidence(), 0.0);
    }
}
