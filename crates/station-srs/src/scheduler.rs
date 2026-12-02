//! The review step: one rating and one elapsed time onto the next memory and the
//! next interval.

use crate::{
    DIFFICULTY_MAX, DIFFICULTY_MIN, MemoryState, Parameters, Rating, STABILITY_MAX, STABILITY_MIN,
};

/// How long it has been since the card was last seen.
///
/// A separate case rather than a plain number, because FSRS treats a review on
/// the same day as its own formula: the card is still "in the hand", and
/// pressing Good on day zero must not schedule it three days out.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Elapsed {
    /// Seen again the same day. No forgetting is assumed to have happened yet.
    SameDay,
    /// Whole days since the last review, at least one.
    Days(f64),
}

/// What a requested retention outside the meaningful range is.
#[derive(Copy, Clone, Debug, PartialEq, thiserror::Error)]
#[error("desired retention must be in 0.01..=0.99, got {0}")]
pub struct InvalidRetention(f64);

/// One scheduling outcome: the card's memory after a review, and how many days
/// to wait. Sub-day intervals are fractional days; the caller decides whether
/// that reads as "later today" or rounds up.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Scheduling {
    pub memory: MemoryState,
    /// Days until the probability of recall falls to the scheduler's requested
    /// retention.
    pub interval_days: f64,
}

/// FSRS-6 over one card at a time.
///
/// Stateless: the caller owns history, dates and decks, and passes in exactly
/// what a step needs. The requested retention is the one knob a learner actually
/// feels (0.9 is Anki's default), and it only shapes the interval, not the
/// memory model.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Scheduler {
    params: Parameters,
    desired_retention: f64,
}

impl Scheduler {
    /// The published FSRS-6 defaults at the requested retention.
    pub fn fsrs6(desired_retention: f64) -> Result<Self, InvalidRetention> {
        Self::new(Parameters::fsrs6(), desired_retention)
    }

    /// A scheduler over a particular parameter set.
    pub fn new(params: Parameters, desired_retention: f64) -> Result<Self, InvalidRetention> {
        if !(0.01..=0.99).contains(&desired_retention) {
            return Err(InvalidRetention(desired_retention));
        }
        Ok(Scheduler {
            params,
            desired_retention,
        })
    }

    /// The memory a brand-new card starts with, judged on its very first rating.
    pub fn first(&self, rating: Rating) -> Scheduling {
        let memory = MemoryState {
            stability: (self.params[rating.grade() as usize - 1])
                .clamp(STABILITY_MIN, STABILITY_MAX),
            difficulty: self.initial_difficulty(rating.grade()),
        };
        Scheduling {
            memory,
            interval_days: self.interval_days(memory),
        }
    }

    /// Applies one review to a card's memory.
    ///
    /// The elapsed time decides the retrievability the update sees; the rating
    /// then moves stability and difficulty. A first rating on a card with no
    /// history is [`Scheduler::first`], not this.
    pub fn review(&self, memory: MemoryState, rating: Rating, elapsed: Elapsed) -> Scheduling {
        let s = memory.stability.clamp(STABILITY_MIN, STABILITY_MAX);
        let d = memory.difficulty.clamp(DIFFICULTY_MIN, DIFFICULTY_MAX);
        // Whole days, as the reference does: an afternoon is still today.
        let days = match elapsed {
            Elapsed::SameDay => 0.0,
            Elapsed::Days(days) => days.max(0.0).round(),
        };

        let stability = if days == 0.0 {
            self.stability_short_term(s, rating)
        } else if rating == Rating::Again {
            self.stability_after_failure(s, d, self.retrievability(memory, Elapsed::Days(days)))
        } else {
            // The reference feeds the *pre-review* difficulty in here; the
            // difficulty update below is its own step.
            self.stability_after_success(
                s,
                d,
                self.retrievability(memory, Elapsed::Days(days)),
                rating,
            )
        };

        let next = MemoryState {
            stability,
            difficulty: self.next_difficulty(d, rating),
        };
        Scheduling {
            memory: next,
            interval_days: self.interval_days(next),
        }
    }

    /// The probability the card is recallable after `elapsed`, from 0 to 1.
    pub fn retrievability(&self, memory: MemoryState, elapsed: Elapsed) -> f64 {
        let s = memory.stability.clamp(STABILITY_MIN, STABILITY_MAX);
        let t = match elapsed {
            Elapsed::SameDay => 0.0,
            Elapsed::Days(days) => days.max(0.0).round(),
        };
        (t / s * self.params.factor() + 1.0).powf(self.params.decay())
    }

    /// The interval that brings recall odds to the requested retention.
    ///
    /// Equal to stability at 0.9 by construction, and shorter or longer for a
    /// stricter or laxer target.
    pub fn interval_days(&self, memory: MemoryState) -> f64 {
        let s = memory.stability.clamp(STABILITY_MIN, STABILITY_MAX);
        (s / self.params.factor() * (self.desired_retention.powf(1.0 / self.params.decay()) - 1.0))
            .clamp(0.0, STABILITY_MAX)
    }

    /// `D0(G) = w4 − e^(w5·(G−1)) + 1`, clamped to the model's range.
    ///
    /// w4 is the difficulty a first Again buys, and the curve falls away from
    /// there; at the published defaults a first Easy clamps to the floor.
    fn initial_difficulty(&self, grade: u8) -> f64 {
        (self.params[4] - (self.params[5] * f64::from(u16::from(grade) - 1)).exp() + 1.0)
            .clamp(DIFFICULTY_MIN, DIFFICULTY_MAX)
    }

    /// `S' = S · SInc`, damped for larger S and boosted by a timely review.
    fn stability_after_success(&self, s: f64, d: f64, r: f64, rating: Rating) -> f64 {
        let hard_penalty = if rating == Rating::Hard {
            self.params[15]
        } else {
            1.0
        };
        let easy_bonus = if rating == Rating::Easy {
            self.params[16]
        } else {
            1.0
        };
        (s * (self.params[8].exp()
            * (11.0 - d)
            * s.powf(-self.params[9])
            * ((1.0 - r) * self.params[10]).exp_m1()
            * hard_penalty
            * easy_bonus
            + 1.0))
            .clamp(STABILITY_MIN, STABILITY_MAX)
    }

    /// Post-lapse stability, capped below the pre-lapse value so forgetting can
    /// never pay.
    fn stability_after_failure(&self, s: f64, d: f64, r: f64) -> f64 {
        let cap = s / (self.params[17] * self.params[18]).exp();
        let post_lapse = self.params[11]
            * d.powf(-self.params[12])
            * ((s + 1.0).powf(self.params[13]) - 1.0)
            * ((1.0 - r) * self.params[14]).exp();
        post_lapse.min(cap).clamp(STABILITY_MIN, STABILITY_MAX)
    }

    /// Same-day reviews: a pass can never shrink stability here, whatever the
    /// grade.
    fn stability_short_term(&self, s: f64, rating: Rating) -> f64 {
        let grade = f64::from(rating.grade());
        let sinc =
            (self.params[17] * (grade - 3.0 + self.params[18])).exp() * s.powf(-self.params[19]);
        let gain = if rating == Rating::Again {
            sinc
        } else {
            sinc.max(1.0)
        };
        (s * gain).clamp(STABILITY_MIN, STABILITY_MAX)
    }

    /// Difficulty after a review: a grade step, damped near the ceiling, then
    /// reverted a little toward the first-Easy ideal so nothing slides into
    /// ease hell.
    fn next_difficulty(&self, d: f64, rating: Rating) -> f64 {
        let delta_d = -self.params[6] * (f64::from(rating.grade()) - 3.0);
        let damped = d + (10.0 - d) / 9.0 * delta_d;
        let reversion_target = self.params[4] - (self.params[5] * 3.0).exp() + 1.0;
        (self.params[7] * reversion_target + (1.0 - self.params[7]) * damped)
            .clamp(DIFFICULTY_MIN, DIFFICULTY_MAX)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]

    use super::*;

    /// `Scheduler::fsrs6(0.9)`, the configuration the app ships with.
    fn srs() -> Scheduler {
        Scheduler::fsrs6(0.9).expect("0.9 is a valid retention")
    }

    /// Every assertion's tolerance: f64 against published worked examples.
    fn close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 0.02,
            "{actual} is not within 0.02 of {expected}"
        );
    }

    #[test]
    fn a_first_good_buys_the_published_stability_and_difficulty() {
        let first = srs().first(Rating::Good);
        close(first.memory.stability, 2.3065);
        // w4 − e^(2·w5) + 1 at the defaults.
        close(first.memory.difficulty, 2.118);
        // At 90% retention the interval *is* the stability.
        close(first.interval_days, 2.3065);
    }

    #[test]
    fn retrievability_is_ninety_percent_at_stability() {
        let srs = srs();
        // Whole days only: elapsed time is rounded, so half-days would read as one.
        for s in [1.0_f64, 10.0, 365.0] {
            let memory = MemoryState {
                stability: s,
                difficulty: 5.0,
            };
            let r = srs.retrievability(memory, Elapsed::Days(s));
            close(r, 0.9);
        }
    }

    #[test]
    fn retrievability_falls_but_never_reaches_zero() {
        let srs = srs();
        let memory = MemoryState {
            stability: 1.0,
            difficulty: 5.0,
        };
        let early = srs.retrievability(memory, Elapsed::Days(1.0));
        let late = srs.retrievability(memory, Elapsed::Days(365.0));
        assert!(early > late && late > 0.0);
    }

    /// The published multipliers at S=10, D=5, reviewed exactly on schedule:
    /// 2.32 on Hard, 3.20 on Good, 5.13 on Easy.
    #[test]
    fn stability_multipliers_match_the_reference() {
        let srs = srs();
        let memory = MemoryState {
            stability: 10.0,
            difficulty: 5.0,
        };
        for (rating, expected) in [
            (Rating::Hard, 2.32),
            (Rating::Good, 3.20),
            (Rating::Easy, 5.13),
        ] {
            let next = srs.review(memory, rating, Elapsed::Days(10.0));
            close(next.memory.stability / 10.0, expected);
        }
    }

    /// Four Goods on schedule, starting from a first Good: 2.31 → 11.9 → 49.7
    /// → 173.8 → 526.9 days. The elapsed time rounds to whole days (the
    /// reference does the same), which knocks each step a few percent under
    /// the published unrounded figures — hence the relative tolerance.
    #[test]
    fn four_goods_reach_half_a_year() {
        let srs = srs();
        let mut card = srs.first(Rating::Good);
        close(card.memory.stability, 2.3065);
        for expected in [11.9, 49.7, 173.8, 526.9] {
            // What a caller actually schedules: whole days.
            card = srs.review(
                card.memory,
                Rating::Good,
                Elapsed::Days(card.interval_days.round()),
            );
            let actual = card.memory.stability;
            assert!(
                (actual - expected).abs() / expected < 0.1,
                "S={actual} is not within 10% of {expected}"
            );
        }
    }

    #[test]
    fn a_lapse_never_leaves_a_card_more_stable_than_it_was() {
        let srs = srs();
        for stability in [1.0, 10.0, 100.0] {
            let memory = MemoryState {
                stability,
                difficulty: 5.0,
            };
            let lapsed = srs.review(memory, Rating::Again, Elapsed::Days(stability));
            assert!(
                lapsed.memory.stability < stability,
                "S={stability} lapsed to {}",
                lapsed.memory.stability
            );
            // A year-old card keeps about 1.6% of what it had; a day-old keeps
            // about a third. The cap and the formula meet in between.
            assert!(lapsed.memory.stability > STABILITY_MIN);
        }
    }

    #[test]
    fn again_raises_difficulty_good_barely_moves_it_easy_lowers_it() {
        let srs = srs();
        let memory = MemoryState {
            stability: 10.0,
            difficulty: 5.0,
        };
        let again = srs.review(memory, Rating::Again, Elapsed::Days(10.0));
        let good = srs.review(memory, Rating::Good, Elapsed::Days(10.0));
        let easy = srs.review(memory, Rating::Easy, Elapsed::Days(10.0));
        assert!(again.memory.difficulty > good.memory.difficulty);
        assert!(good.memory.difficulty < 5.1); // mean reversion pulls slightly down
        assert!(easy.memory.difficulty < good.memory.difficulty);
    }

    #[test]
    fn difficulty_stays_inside_its_range_whatever_is_thrown_at_it() {
        let srs = srs();
        let mut memory = MemoryState {
            stability: 5.0,
            difficulty: DIFFICULTY_MAX,
        };
        for _ in 0..100 {
            memory = srs.review(memory, Rating::Again, Elapsed::Days(5.0)).memory;
            assert!(memory.difficulty <= DIFFICULTY_MAX && memory.difficulty >= DIFFICULTY_MIN);
        }
    }

    #[test]
    fn a_same_day_pass_never_shrinks_stability() {
        let srs = srs();
        for stability in [0.01, 1.0, 10.0] {
            let memory = MemoryState {
                stability,
                difficulty: 5.0,
            };
            for rating in [Rating::Hard, Rating::Good, Rating::Easy] {
                let next = srs.review(memory, rating, Elapsed::SameDay);
                assert!(
                    next.memory.stability >= stability,
                    "S={stability}, {rating:?} → {}",
                    next.memory.stability
                );
            }
            // Same-day Again is the one grade allowed to shrink it.
            let lapsed = srs.review(memory, Rating::Again, Elapsed::SameDay);
            assert!(lapsed.memory.stability < stability);
        }
    }

    #[test]
    fn a_retention_out_of_range_is_refused() {
        assert!(Scheduler::fsrs6(0.9).is_ok());
        for retention in [0.0_f64, 1.0, 7.0] {
            assert!(Scheduler::fsrs6(retention).is_err());
        }
    }

    #[test]
    fn a_stricter_target_shortens_the_interval() {
        let memory = MemoryState {
            stability: 10.0,
            difficulty: 5.0,
        };
        let strict = Scheduler::fsrs6(0.95).expect("valid").interval_days(memory);
        let lax = Scheduler::fsrs6(0.85).expect("valid").interval_days(memory);
        let standard = Scheduler::fsrs6(0.9).expect("valid").interval_days(memory);
        assert!(strict < standard && standard < lax);
        close(standard, 10.0);
    }
}
