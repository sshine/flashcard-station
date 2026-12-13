//! Experimental ordering for new study material: by what a word unlocks, not by
//! how often it occurs alone.
//!
//! 好 is common, but it is also a component of 你好, 好吃 and 爱好. Learning it
//! unlocks those, so it should come before a word of the same frequency that no
//! other word contains. The same argument recurses: 好 is 女 and 子, and 口 is a
//! semantic component of 吃 and 喝.
//!
//! This crate orders *new* material only. Review scheduling stays with
//! `station-srs` and FSRS-6; a server can choose this order with
//! `STATION_SRS_ALGORITHM=components` and keep `fsrs6` as the existing
//! frequency-only baseline. The crate is pure: no database, no HTTP, no clock,
//! no environment. The learner's study set is an argument, so the caller owns
//! persistence and the ordering stays a function of its inputs.
//!
//! # The score
//!
//! For a word `w`:
//!
//! ```text
//! score(w) = freq(w)
//!          + α · Σ freq(c) for compounds c containing w
//!          + β · Σ value(ch) for the distinct characters ch of w
//! ```
//!
//! A compound is a word that contains `w` literally, or a word built from a
//! component `w`; the dictionary derives both. `value` is recursive:
//!
//! ```text
//! value(u) = freq(u)
//!          + decay · Σ kind_weight(kind) · confidence · value(component)
//! ```
//!
//! Semantic components weigh most, phonetic ones less, structural ones least.
//! Confidence is a per-edge prior in `0.0..=1.0`: a component that usually
//! signals meaning contributes more than one that does only sometimes. The
//! recursion has a cycle guard and a depth cap, so a malformed or cyclic
//! decomposition still produces a finite score.
//!
//! # Component cards
//!
//! A component is normally a grouping signal, not a card. 犭 must not be shown
//! as an abstract card before 猫, 狗 and 狼: a component card enters the queue
//! only after enough of the characters derived from it are in the study set
//! ([`Config::radical_threshold`]). Until then it appears in [`Queue::hidden`]
//! with its progress.
//!
//! # Helper cards
//!
//! A word that is too hard can carry up to two helpers: words from the
//! learner's own project dictionary that share a character and are known or at
//! least as frequent, a semantic or phonetic component from the decomposition
//! data, or a word at the same HSK level. `helpers` is a pure function and a
//! helper is never a card, a queue item or a review. The archive has no
//! character-decomposition table yet, so a server supplies no edges and gets
//! the shared-character and related paths; radical data is a follow-up.
//!
//! # Example
//!
//! ```
//! use std::collections::HashSet;
//!
//! use station_srs_components::{
//!     Algorithm, Component, Decomposition, Dictionary, Ordering, Word,
//! };
//!
//! let dictionary = Dictionary::new(
//!     [
//!         Word::new("好", 100.0),
//!         Word::new("你好", 80.0),
//!         Word::new("铁", 100.0),
//!     ],
//!     [Decomposition::new(
//!         "好",
//!         [
//!             Component::semantic("女", 0.9),
//!             Component::semantic("子", 0.7),
//!         ],
//!     )],
//! );
//! let ordering = Ordering::new(dictionary);
//! // 好 outranks 铁 at the same standalone frequency: 你好 contains 好.
//! assert!(ordering.score("好") > ordering.score("铁"));
//!
//! let queue = ordering.queue(
//!     ["好", "铁"],
//!     &HashSet::new(),
//!     Algorithm::Components,
//! );
//! assert_eq!(queue.items[0].text, "好");
//! ```
//!
//! # Limits
//!
//! The frequencies are whatever the caller supplies; there is no corpus,
//! collocation or learner history here. The decompositions and their
//! confidences are hand-curated priors, so the order is only as good as that
//! table. The score compares words within one dictionary, not across
//! dictionaries. And the experiment deliberately does not change review
//! scheduling: a badly ordered new card is still scheduled by FSRS exactly as
//! before.

#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod component;
mod dictionary;
mod helpers;
mod ordering;

pub use component::{Component, ComponentKind, Decomposition};
pub use dictionary::{Dictionary, Word};
pub use helpers::{Candidate, Helper, HelperKind, MAX_HELPERS, helpers};
pub use ordering::{
    ALGORITHM_ENV, Algorithm, CardKind, ComponentStatus, Config, Ordering, Queue, RankedItem,
    UnknownAlgorithm,
};
