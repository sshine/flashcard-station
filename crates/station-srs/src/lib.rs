//! The spaced-repetition scheduler, on its own and touching nothing.
//!
//! One card's memory is two numbers, Stability and Difficulty, and everything here
//! maps a self-assessed rating plus the days since the last review onto the next
//! pair, plus how long to wait. The FSRS-6 formulas are implemented from the
//! open-spaced-repetition reference (fsrs-rs `model_v6`), parameter defaults
//! included; the optimizer that personalises the weights is a later subproject and
//! this crate is where that work will land.
//!
//! Nothing in here knows about dates, databases or Chinese: a caller that knows a
//! card was last reviewed on Tuesday passes the elapsed days, and stores the
//! returned state. That is what keeps the algorithm testable with pencil and paper
//! — the worked examples in the tests are recomputed by hand.

mod parameters;
mod scheduler;

pub use parameters::{InvalidParameters, Parameters};
pub use scheduler::{Elapsed, InvalidRetention, Scheduler, Scheduling};

/// The scheduler's version, recorded with every probe.
///
/// The holdout analysis must never pool two versions: a parameter or formula
/// change starts a new segment, and this string is what names it.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// A self-assessment of one recall, Anki's four buttons.
///
/// The order is the gradient the flashcard screen shows: red, orange, green, blue.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Rating {
    /// Red. Failed.
    Again,
    /// Orange. Recalled with effort.
    Hard,
    /// Green. Recalled.
    Good,
    /// Blue. Recalled instantly.
    Easy,
}

impl Rating {
    /// FSRS's grade: Again is 1 through Easy is 4, the exponents in the formulas.
    pub fn grade(self) -> u8 {
        match self {
            Rating::Again => 1,
            Rating::Hard => 2,
            Rating::Good => 3,
            Rating::Easy => 4,
        }
    }

    /// All four, in button order.
    pub const ALL: [Rating; 4] = [Rating::Again, Rating::Hard, Rating::Good, Rating::Easy];
}

/// What one card's memory looks like: the two numbers the database keeps.
///
/// Stability is days — the time for recall odds to fall to 90%. Difficulty is a
/// score from 1 to 10 that slows the growth of stability. Both are described in
/// the FSRS papers; neither is this crate's invention, which is why they travel
/// together and serialise nowhere: a caller stores two REAL columns.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct MemoryState {
    /// Days until the probability of recall falls to 90%.
    pub stability: f64,
    /// How hard the card is for this learner, 1 (easy) to 10 (hard).
    pub difficulty: f64,
}

/// The smallest and largest values the model works with, mirroring fsrs-rs.
///
/// The floor keeps the forgetting curve finite; the ceiling keeps a run of Easy
/// presses from scheduling a card into the next century.
pub const STABILITY_MIN: f64 = 0.001;
pub const STABILITY_MAX: f64 = 36_500.0;
pub const DIFFICULTY_MIN: f64 = 1.0;
pub const DIFFICULTY_MAX: f64 = 10.0;
