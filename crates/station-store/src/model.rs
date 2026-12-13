//! The rows, as Rust sees them. Field-for-field with the migration, because
//! the query! macros map by name and anything drifting shows up at compile
//! time.

use chrono::{DateTime, Utc};
use uuid::Uuid;

/// A body of material being learned under one name: vocabulary training at
/// home, one movie, one novel.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct Project {
    pub id: Uuid,
    pub owner_id: Uuid,
    pub name: String,
    pub created_at: DateTime<Utc>,
}

/// One pasted chunk: the "entity" a word points back to, alongside the
/// sentence it occurred in.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Dump {
    pub id: Uuid,
    pub project_id: Uuid,
    pub created_at: DateTime<Utc>,
    /// When the load was taken out of its project. Its words and sentences
    /// stay; its memberships are what retire.
    pub unloaded_at: Option<DateTime<Utc>>,
    // The pasted content itself is not serialized to API responses by default:
    // a movie's subtitles are megabytes, and no screen wants them whole.
    #[serde(skip)]
    pub content: String,
}

/// A sentence, stored as a line and not a paragraph.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Sentence {
    pub id: Uuid,
    pub dump_id: Uuid,
    pub position: i32,
    pub text: String,
}

/// One dictionary entry. Shared across every project; `pinyin` is NULL until
/// the enrichment phase has looked the word up.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Word {
    pub id: Uuid,
    pub hanzi: String,
    pub pinyin: Option<String>,
    pub gloss: Option<String>,
    pub char_class: Option<String>,
    pub hsk_level: Option<i16>,
}

/// A word's card in a person's memory, with the FSRS memory state attached.
/// `project_id` is only the origin: the project that first made the card.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Card {
    pub id: Uuid,
    pub user_id: Uuid,
    pub project_id: Option<Uuid>,
    pub word_id: Uuid,
    pub stability: f64,
    pub difficulty: f64,
    pub due: DateTime<Utc>,
    pub last_review: Option<DateTime<Utc>>,
}

/// The card the training screen shows: the dictionary entry joined on.
#[derive(Clone, Debug, serde::Serialize)]
pub struct WordWithCard {
    pub word_id: Uuid,
    pub hanzi: String,
    pub pinyin: Option<String>,
    pub gloss: Option<String>,
    pub char_class: Option<String>,
    pub hsk_level: Option<i16>,
    pub card_id: Option<Uuid>,
    /// NULL for a word that has never been reviewed: it is new, and the
    /// scheduler starts its memory from the first rating.
    pub stability: Option<f64>,
    pub difficulty: Option<f64>,
    /// The strongest dialogue hint for this word, 0 when there is none. A
    /// prior for new-word ordering only; never a review.
    #[serde(default)]
    pub hint_confidence: f64,
    /// How many real reviews this word has in the project. A hint's weight
    /// decays to zero as these arrive.
    #[serde(default)]
    pub real_reviews: i64,
}

/// One self-assessment, in the order it happened.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Review {
    pub id: i64,
    pub card_id: Uuid,
    pub rating: i16,
    pub reviewed_at: DateTime<Utc>,
}

/// What indexing one dump did, as the ingest report tells it.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize)]
pub struct IngestCounts {
    pub sentences: u64,
    pub occurrences: u64,
    pub distinct_words: u64,
    /// Words the dictionary did not have before this dump.
    pub new_words: u64,
}
