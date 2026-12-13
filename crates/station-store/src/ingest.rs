//! The archive phase: a sliced dump into the database, in one commit.

use std::collections::HashMap;

use uuid::Uuid;

use crate::StoreError;
use crate::model::{IngestCounts, Word};
use sqlx::{PgConnection, PgPool, Postgres, QueryBuilder, Transaction};

/// One sentence as the slice-and-dice phase emitted it: the line, and its
/// words in reading order.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct SlicedSentence {
    pub text: String,
    pub words: Vec<String>,
}

/// A whole sliced dump: sentences as lines, each carrying its lexemes.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct SlicedDump {
    pub sentences: Vec<SlicedSentence>,
}

/// What indexing one dump produced: the row it landed in, and the counts the
/// ingest report quotes.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
pub struct IndexedDump {
    pub dump_id: Uuid,
    pub counts: IngestCounts,
}

/// Indexes one dump under a project: the dump row, every sentence as a line,
/// dictionary entries for words the archive lacks, and one occurrence row
/// per word position linking each back to its sentence, dump and project.
///
/// `dialogue` is copied onto the dump as `analysis_mode`, so the load carries
/// how it was read after its job is gone.
///
/// One transaction, so a failed dump leaves nothing behind and a finished one
/// is immediately trainable.
pub async fn index_dump(
    pool: &PgPool,
    owner_id: Uuid,
    project_id: Uuid,
    content: &str,
    sliced: &SlicedDump,
    dialogue: bool,
) -> Result<IndexedDump, StoreError> {
    crate::ensure_project(pool, owner_id, project_id).await?;
    let mut tx: Transaction<'_, Postgres> = pool.begin().await?;
    let mut counts = IngestCounts::default();
    let mut word_ids: HashMap<String, Uuid> = HashMap::new();
    // (sentence, word, position) collected while sentences insert, bound in
    // one statement afterwards.
    let mut occurrences: Vec<(Uuid, Uuid, i32)> = Vec::new();
    let mut distinct: std::collections::HashSet<&str> = std::collections::HashSet::new();

    let dump_id: Uuid = sqlx::query_scalar!(
        r#"INSERT INTO dumps (project_id, content, analysis_mode)
           VALUES ($1, $2, CASE WHEN $3::boolean THEN 'dialogue' ELSE 'text' END)
           RETURNING id"#,
        project_id,
        content,
        dialogue
    )
    .fetch_one(&mut *tx)
    .await?;

    for (position, sentence) in sliced.sentences.iter().enumerate() {
        let sentence_id: Uuid = sqlx::query_scalar!(
            "INSERT INTO sentences (dump_id, position, text) VALUES ($1, $2, $3) RETURNING id",
            dump_id,
            position as i32,
            sentence.text
        )
        .fetch_one(&mut *tx)
        .await?;
        counts.sentences += 1;

        // The slicer is a language model: the prompt asks for the sentence's
        // own words, but nothing stops it slipping in a related word. A word
        // its sentence does not contain is not a flashcard for this text, so
        // it is dropped and the drop is logged.
        let (kept, dropped) = words_in_sentence(&sentence.text, &sentence.words);
        if dropped > 0 {
            tracing::warn!(
                dropped,
                sentence = %sentence.text,
                "the slicer returned words the sentence does not contain; dropped them"
            );
        }
        for (word_position, hanzi) in kept.into_iter().enumerate() {
            distinct.insert(hanzi);
            let word_id = match word_ids.get(hanzi) {
                Some(id) => *id,
                None => {
                    let id = word_id_for(&mut tx, owner_id, hanzi, &mut counts).await?;
                    word_ids.insert(hanzi.to_owned(), id);
                    id
                }
            };
            occurrences.push((sentence_id, word_id, word_position as i32));
            counts.occurrences += 1;
        }
    }
    counts.distinct_words = distinct.len() as u64;

    bind_occurrences(&mut tx, dump_id, project_id, &occurrences).await?;
    let members: Vec<Uuid> = word_ids.values().copied().collect();
    add_project_words(&mut tx, project_id, dump_id, &members).await?;
    tx.commit().await?;
    Ok(IndexedDump { dump_id, counts })
}

/// One sentence's words that actually occur in it, in the order given, and
/// how many did not. A true lexeme of a sentence is always a substring of it;
/// anything else is the model freelancing, which this drops.
///
/// The comparison folds both sides to their simplified forms, so a model that
/// answers a traditional sentence with simplified lexemes (or the reverse)
/// still keeps the words it found. The word itself is returned exactly as the
/// model wrote it: display never changes script under the archive's feet.
fn words_in_sentence<'a>(text: &str, words: &'a [String]) -> (Vec<&'a str>, usize) {
    let sentence_key = crate::lookup_key(text);
    let mut kept = Vec::with_capacity(words.len());
    let mut dropped = 0;
    for word in words {
        if sentence_key.contains(crate::lookup_key(word).as_ref()) {
            kept.push(word.as_str());
        } else {
            dropped += 1;
        }
    }
    (kept, dropped)
}

/// One word's dictionary row, creating it if this owner's dictionary does not
/// have it. Another owner's entry for the same hanzi is a different row, and
/// this query never sees it.
async fn word_id_for(
    tx: &mut PgConnection,
    owner_id: Uuid,
    hanzi: &str,
    counts: &mut IngestCounts,
) -> Result<Uuid, StoreError> {
    if let Some(id) = sqlx::query_scalar!(
        "SELECT id FROM words WHERE owner_id = $1 AND hanzi = $2",
        owner_id,
        hanzi
    )
    .fetch_optional(&mut *tx)
    .await?
    {
        return Ok(id);
    }
    counts.new_words += 1;
    let id = sqlx::query_scalar!(
        "INSERT INTO words (owner_id, hanzi) VALUES ($1, $2) RETURNING id",
        owner_id,
        hanzi
    )
    .fetch_one(&mut *tx)
    .await?;
    Ok(id)
}

/// Binds every occurrence of a dump in one INSERT, which is what a movie's
/// subtitles need: tens of thousands of rows, not tens of thousands of
/// round-trips.
async fn bind_occurrences(
    tx: &mut PgConnection,
    dump_id: Uuid,
    project_id: Uuid,
    occurrences: &[(Uuid, Uuid, i32)],
) -> Result<(), StoreError> {
    if occurrences.is_empty() {
        return Ok(());
    }
    let mut builder = QueryBuilder::new(
        "INSERT INTO word_occurrences (sentence_id, dump_id, project_id, word_id, position) ",
    );
    builder.push_values(occurrences, |mut row, (sentence_id, word_id, position)| {
        row.push_bind(*sentence_id)
            .push_bind(dump_id)
            .push_bind(project_id)
            .push_bind(*word_id)
            .push_bind(*position);
    });
    builder.build().execute(&mut *tx).await?;
    Ok(())
}

/// Puts every word this dump brought into the project's membership, in one
/// statement. A word the project already knows keeps the load that first
/// brought it; a word a previous unload retired becomes active again, because
/// this dump is a loaded occurrence of it.
async fn add_project_words(
    tx: &mut PgConnection,
    project_id: Uuid,
    dump_id: Uuid,
    word_ids: &[Uuid],
) -> Result<(), StoreError> {
    if word_ids.is_empty() {
        return Ok(());
    }
    let mut builder =
        QueryBuilder::new("INSERT INTO project_words (project_id, word_id, first_dump_id) ");
    builder.push_values(word_ids, |mut row, word_id| {
        row.push_bind(project_id)
            .push_bind(*word_id)
            .push_bind(dump_id);
    });
    builder.push(" ON CONFLICT (project_id, word_id) DO UPDATE SET retired_at = NULL");
    builder.build().execute(&mut *tx).await?;
    Ok(())
}

/// Dictionary entries the owner holds but has never looked up: harvested by
/// some dump, still waiting for their pinyin and gloss.
///
/// The enrichment phase asks for these and nothing else, which is what keeps
/// the dictionary from paying twice for the same word. Another owner's
/// backlog is invisible here.
pub async fn words_without_dictionary(
    pool: &PgPool,
    owner_id: Uuid,
    limit: i64,
) -> Result<Vec<Word>, StoreError> {
    let words = sqlx::query_as!(
        Word,
        r#"SELECT id, hanzi, pinyin, gloss, char_class, hsk_level
           FROM words WHERE owner_id = $1 AND pinyin IS NULL
           ORDER BY created_at ASC LIMIT $2"#,
        owner_id,
        limit
    )
    .fetch_all(pool)
    .await?;
    Ok(words)
}

/// Fills in one of the owner's words' dictionary entries.
pub async fn update_word_dictionary(
    pool: &PgPool,
    owner_id: Uuid,
    id: Uuid,
    pinyin: &str,
    gloss: &str,
    char_class: &str,
    hsk_level: Option<i16>,
) -> Result<(), StoreError> {
    let updated = sqlx::query!(
        "UPDATE words SET pinyin = $3, gloss = $4, char_class = $5, hsk_level = $6
         WHERE id = $1 AND owner_id = $2",
        id,
        owner_id,
        pinyin,
        gloss,
        char_class,
        hsk_level
    )
    .execute(pool)
    .await?
    .rows_affected();
    if updated == 0 {
        return Err(StoreError::NoWord(id));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::words_in_sentence;

    /// The incident this pins: a batch of flashcards marked HSK 6 appeared
    /// for a story none of those words belong to. The words were real, the
    /// relation to the text was not, and nothing in the archive had ever
    /// asked whether a word its sentence claims to contain actually occurs.
    #[test]
    fn drops_words_the_sentence_does_not_contain() {
        let text = "熊奶奶看到青蛙大叔用鲜花架起的花的彩虹。";
        let words = ["熊奶奶", "青蛙", "盛宴", "其间"]
            .map(str::to_owned)
            .to_vec();
        let (kept, dropped) = words_in_sentence(text, &words);
        assert_eq!(kept, vec!["熊奶奶", "青蛙"]);
        assert_eq!(dropped, 2);
    }

    #[test]
    fn keeps_every_occurrence_of_a_repeated_word() {
        let text = "彩虹，彩虹，彩虹。";
        let words = ["彩虹", "彩虹", "彩虹"].map(str::to_owned).to_vec();
        let (kept, dropped) = words_in_sentence(text, &words);
        assert_eq!(kept.len(), 3);
        assert_eq!(dropped, 0);
    }

    /// A model that answers a traditional sentence with simplified lexemes is
    /// still describing the same words. Before the fold this dropped every
    /// word and the paste produced sentences with no cards.
    #[test]
    fn keeps_words_a_model_answers_in_the_other_script() {
        let text = "這個學生說他學習中國的語言和詞彙。";
        let words = [
            "这个", "学生", "说", "他", "学习", "中国", "的", "语言", "和", "词汇",
        ]
        .map(str::to_owned)
        .to_vec();
        let (kept, dropped) = words_in_sentence(text, &words);
        assert_eq!(kept, words);
        assert_eq!(dropped, 0);
    }

    #[test]
    fn the_original_script_is_what_survives_the_fold() {
        let text = "這個學生說他學習中國的語言和詞彙。";
        let words = [
            "這個", "學生", "說", "他", "學習", "中國", "的", "語言", "和", "詞彙",
        ]
        .map(str::to_owned)
        .to_vec();
        let (kept, _) = words_in_sentence(text, &words);
        assert_eq!(kept, words);
    }
}
