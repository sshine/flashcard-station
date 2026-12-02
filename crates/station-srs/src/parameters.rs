//! The twenty-one FSRS-6 weights, and what it takes to be one set of them.

/// The published FSRS-6 defaults, hand-copyable into Anki's parameter box.
///
/// w0-w3 are the stability a first Again/Hard/Good/Easy buys, in days. w4-w7
/// shape difficulty. w8-w10 grow stability on a pass, w11-w14 shrink it on a
/// lapse, w15/w16 are the Hard penalty and Easy bonus, w17-w19 handle reviews
/// on the same day, and w20 is the forgetting curve's decay.
pub const FSRS6_DEFAULTS: [f64; 21] = [
    0.212, 1.2931, 2.3065, 8.2956, 6.4133, 0.8334, 3.0194, 0.001, 1.8722, 0.1666, 0.796, 1.4835,
    0.0614, 0.2629, 1.648, 0.6014, 1.8729, 0.5425, 0.0912, 0.0658, 0.1542,
];

/// One parameter set. Indexed by weight, because every formula addresses them
/// by position and a named field per weight would outlast the model version.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Parameters([f64; 21]);

/// What [`Parameters::parse`] refuses.
///
/// A wrong-length set is a version mismatch (17, 19 and 34 are other FSRS
/// generations); a non-finite weight is a corrupted row.
#[derive(Copy, Clone, Debug, PartialEq, thiserror::Error)]
pub enum InvalidParameters {
    #[error("FSRS-6 takes 21 weights, got {0}")]
    WrongLength(usize),
    #[error("weight w{0} is not finite")]
    NotFinite(usize),
    #[error("w20 (forgetting-curve decay) must be in 0.1..=0.8, got {0}")]
    DecayOutOfRange(f64),
}

impl Parameters {
    /// The published FSRS-6 defaults.
    pub const fn fsrs6() -> Self {
        Parameters(FSRS6_DEFAULTS)
    }

    /// Adopts a set of weights, refusing anything the formulas cannot use.
    pub fn parse(weights: [f64; 21]) -> Result<Self, InvalidParameters> {
        for (i, w) in weights.iter().enumerate() {
            if !w.is_finite() {
                return Err(InvalidParameters::NotFinite(i));
            }
        }
        if !(0.1..=0.8).contains(&weights[20]) {
            return Err(InvalidParameters::DecayOutOfRange(weights[20]));
        }
        Ok(Parameters(weights))
    }

    /// Adopts a set that is already known to be the right shape (a constant, or
    /// one this process built and validated itself).
    pub const fn new(weights: [f64; 21]) -> Self {
        Parameters(weights)
    }

    /// The forgetting-curve decay, negated the way both curve formulas use it.
    pub fn decay(&self) -> f64 {
        -self.0[20]
    }

    /// The factor in `R(t,S) = (1 + factor·t/S)^(decay)`, fixed so that
    /// `R(S,S) = 0.9` by construction.
    pub fn factor(&self) -> f64 {
        0.9_f64.powf(1.0 / self.decay()) - 1.0
    }
}

impl std::ops::Index<usize> for Parameters {
    type Output = f64;

    fn index(&self, i: usize) -> &f64 {
        &self.0[i]
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]

    use super::*;

    #[test]
    fn the_defaults_are_a_valid_set() {
        let params = Parameters::parse(FSRS6_DEFAULTS).expect("defaults should parse");
        // R(S,S) is 90% by construction, whatever the decay happens to be.
        let s = 7.3;
        let r = (s / params.factor() * (0.9_f64.powf(1.0 / params.decay()) - 1.0) / s
            * params.factor()
            + 1.0)
            .powf(params.decay());
        assert!((r - 0.9).abs() < 1e-12, "R(S,S) = {r}");
    }

    #[test]
    fn a_weight_that_is_not_finite_is_refused() {
        let mut weights = FSRS6_DEFAULTS;
        weights[8] = f64::NAN;
        assert_eq!(
            Parameters::parse(weights).expect_err("NAN should be refused"),
            InvalidParameters::NotFinite(8)
        );
    }

    #[test]
    fn a_decay_outside_the_trained_range_is_refused() {
        let mut weights = FSRS6_DEFAULTS;
        weights[20] = 0.95;
        assert!(matches!(
            Parameters::parse(weights),
            Err(InvalidParameters::DecayOutOfRange(_))
        ));
    }
}
