//! Exercises: manual per-project generation sets, the word complex cache and
//! the shuffle-and-rebuild sentence artifacts.
//!
//! Everything is scoped to the owner through the project. A set is a queue
//! row the server worker claims; the screen reads the row and the artifacts
//! after it lands. Auxiliary words live in `project_auxiliary_words` and are
//! never memberships of `project_words`, so no card, dictionary listing or
//! queue query ever sees them.

use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

use crate::StoreError;
use crate::model::Word;

/// One word the generation screen offers: its dictionary entry, how hard it
/// has been in this project, and the most recent ratings to draw as squares.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct ExerciseWord {
    pub word_id: Uuid,
    pub hanzi: String,
    pub pinyin: Option<String>,
    pub gloss: Option<String>,
    pub char_class: Option<String>,
    pub hsk_level: Option<i16>,
    pub stability: Option<f64>,
    pub review_count: i64,
    /// Share of this project's reviews that were Again or Hard, in 0..=1.
    pub failure_rate: f64,
    /// Newest first, at most the configured window.
    pub recent_ratings: Vec<i16>,
}

/// One manual generation run.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct ExerciseSet {
    pub id: Uuid,
    pub project_id: Uuid,
    pub status: String,
    pub phase: String,
    /// Words processed in the current phase; `word_count` is the total.
    pub phase_done: i32,
    pub note: Option<String>,
    pub error: Option<String>,
    pub created_at: DateTime<Utc>,
    /// Claimed, and each phase's end: the exercise timeline's wall times.
    pub started_at: Option<DateTime<Utc>>,
    pub complex_at: Option<DateTime<Utc>>,
    pub breakdown_at: Option<DateTime<Utc>>,
    pub sentences_at: Option<DateTime<Utc>>,
    pub updated_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    pub word_count: i64,
}

/// One auxiliary word beside a target, with why it belongs to the complex.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct ComplexWord {
    pub word_id: Uuid,
    pub hanzi: String,
    pub pinyin: Option<String>,
    pub gloss: Option<String>,
    pub char_class: Option<String>,
    pub hsk_level: Option<i16>,
    pub relation: String,
    pub reason: String,
}

/// What the model proposed for a target's complex, before storage.
#[derive(Clone, Debug, PartialEq)]
pub struct ComplexCandidate {
    pub hanzi: String,
    pub relation: String,
    pub reason: String,
}

/// One curated component edge of a character.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct CharacterComponent {
    pub component: String,
    /// semantic | phonetic | structural
    pub kind: String,
    pub confidence: f64,
}

/// One character of a target word, with its own entry and memory aid.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct ExerciseCharacter {
    pub character: String,
    pub pinyin: Option<String>,
    pub gloss: Option<String>,
    pub memory_aid: String,
    pub components: Vec<CharacterComponent>,
}

/// One generated sentence, split into the tiles the screen shuffles.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct ExerciseSentence {
    pub word_id: Uuid,
    pub sentence: String,
    pub translation: String,
    pub parts: Vec<String>,
}

/// One target word's whole exercise page: its entry, the word complex and the
/// sentence to rebuild.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct ExerciseBundle {
    pub word_id: Uuid,
    pub hanzi: String,
    pub pinyin: Option<String>,
    pub gloss: Option<String>,
    pub char_class: Option<String>,
    pub hsk_level: Option<i16>,
    pub complex: Vec<ComplexWord>,
    pub characters: Vec<ExerciseCharacter>,
    pub sentence: Option<ExerciseSentence>,
}

/// A set and its exercise pages.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct ExerciseSetView {
    #[serde(flatten)]
    pub set: ExerciseSet,
    pub exercises: Vec<ExerciseBundle>,
}

/// The project's reviewed words, hardest first.
///
/// Failure rate is the share of the project's reviews that were Again or
/// Hard; ties fall back to lower FSRS stability first (the word closest to
/// forgetting), then hanzi. Only words with at least one real review are
/// offered: an exercise is for words that have failed, not an empty deck.
pub async fn exercise_words(
    pool: &PgPool,
    owner_id: Uuid,
    project_id: Uuid,
    rating_window: i64,
) -> Result<Vec<ExerciseWord>, StoreError> {
    crate::ensure_project(pool, owner_id, project_id).await?;
    let words = sqlx::query_as!(
        ExerciseWord,
        r#"WITH recent AS (
               SELECT r.word_id, r.rating, r.reviewed_at, r.id,
                      row_number() OVER (
                          PARTITION BY r.word_id
                          ORDER BY r.reviewed_at DESC, r.id DESC
                      ) AS rn
               FROM reviews r
               WHERE r.owner_id = $2 AND r.project_id = $1 AND NOT r.is_probe
           ),
           stats AS (
               SELECT word_id,
                      COUNT(*)::bigint AS review_count,
                      AVG(CASE WHEN rating <= 2 THEN 1.0 ELSE 0.0 END)::float8 AS failure_rate
               FROM recent
               GROUP BY word_id
           ),
           windowed AS (
               SELECT word_id,
                      array_agg(rating ORDER BY reviewed_at DESC, id DESC)
                          FILTER (WHERE rn <= $3) AS ratings
               FROM recent
               GROUP BY word_id
           )
           SELECT w.id AS "word_id!", w.hanzi, w.pinyin, w.gloss, w.char_class, w.hsk_level,
                  c.stability,
                  s.review_count AS "review_count!",
                  s.failure_rate AS "failure_rate!",
                  COALESCE(rw.ratings, ARRAY[]::smallint[]) AS "recent_ratings!"
           FROM project_words pw
           JOIN projects p ON p.id = pw.project_id
           JOIN words w ON w.id = pw.word_id
           JOIN stats s ON s.word_id = w.id
           LEFT JOIN windowed rw ON rw.word_id = w.id
           LEFT JOIN cards c ON c.user_id = p.owner_id AND c.word_id = w.id
           WHERE pw.project_id = $1 AND p.owner_id = $2 AND pw.retired_at IS NULL
           ORDER BY s.failure_rate DESC, c.stability ASC NULLS LAST, w.hanzi ASC"#,
        project_id,
        owner_id,
        rating_window.max(0)
    )
    .fetch_all(pool)
    .await?;
    Ok(words)
}

/// Queues a set for the chosen project words. Every word must be actively in
/// the project and belong to the owner; an unknown id is answered as missing.
pub async fn enqueue_exercise_set(
    pool: &PgPool,
    owner_id: Uuid,
    project_id: Uuid,
    word_ids: &[Uuid],
) -> Result<ExerciseSet, StoreError> {
    crate::ensure_project(pool, owner_id, project_id).await?;
    let mut tx = pool.begin().await?;
    for word_id in word_ids {
        let present = sqlx::query_scalar!(
            r#"SELECT EXISTS (
                   SELECT 1 FROM project_words pw
                   JOIN projects p ON p.id = pw.project_id
                   JOIN words w ON w.id = pw.word_id
                   WHERE pw.project_id = $1 AND p.owner_id = $2
                     AND pw.word_id = $3 AND pw.retired_at IS NULL
                     AND w.owner_id = $2
               ) AS "present!""#,
            project_id,
            owner_id,
            word_id
        )
        .fetch_one(&mut *tx)
        .await?;
        if !present {
            return Err(StoreError::NoWord(*word_id));
        }
    }
    let set = sqlx::query_as!(
        ExerciseSet,
        r#"INSERT INTO exercise_sets (owner_id, project_id)
           VALUES ($1, $2)
           RETURNING id, project_id, status, phase, phase_done, note, error, created_at,
                     started_at, complex_at, breakdown_at, sentences_at, updated_at,
                     finished_at, 0::bigint AS "word_count!""#,
        owner_id,
        project_id
    )
    .fetch_one(&mut *tx)
    .await?;
    for (position, word_id) in word_ids.iter().enumerate() {
        sqlx::query!(
            "INSERT INTO exercise_set_words (set_id, word_id, position) VALUES ($1, $2, $3)",
            set.id,
            word_id,
            position as i32
        )
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(ExerciseSet {
        word_count: word_ids.len() as i64,
        ..set
    })
}

/// The project's exercise sets, newest first.
pub async fn exercise_sets(
    pool: &PgPool,
    owner_id: Uuid,
    project_id: Uuid,
) -> Result<Vec<ExerciseSet>, StoreError> {
    crate::ensure_project(pool, owner_id, project_id).await?;
    let sets = sqlx::query_as!(
        ExerciseSet,
        r#"SELECT s.id, s.project_id, s.status, s.phase, s.phase_done, s.note, s.error,
                  s.created_at, s.started_at, s.complex_at, s.breakdown_at, s.sentences_at,
                  s.updated_at, s.finished_at,
                  (SELECT COUNT(*) FROM exercise_set_words sw WHERE sw.set_id = s.id) AS "word_count!"
           FROM exercise_sets s
           JOIN projects p ON p.id = s.project_id
           WHERE s.project_id = $1 AND p.owner_id = $2
           ORDER BY s.created_at DESC"#,
        project_id,
        owner_id
    )
    .fetch_all(pool)
    .await?;
    Ok(sets)
}

/// One set, scoped to its owner.
pub async fn exercise_set(
    pool: &PgPool,
    owner_id: Uuid,
    set_id: Uuid,
) -> Result<Option<ExerciseSet>, StoreError> {
    let set = sqlx::query_as!(
        ExerciseSet,
        r#"SELECT s.id, s.project_id, s.status, s.phase, s.phase_done, s.note, s.error,
                  s.created_at, s.started_at, s.complex_at, s.breakdown_at, s.sentences_at,
                  s.updated_at, s.finished_at,
                  (SELECT COUNT(*) FROM exercise_set_words sw WHERE sw.set_id = s.id) AS "word_count!"
           FROM exercise_sets s
           JOIN projects p ON p.id = s.project_id
           WHERE s.id = $1 AND p.owner_id = $2"#,
        set_id,
        owner_id
    )
    .fetch_optional(pool)
    .await?;
    Ok(set)
}

/// Puts interrupted exercise sets back on the queue: a restart delays an
/// exercise page, it does not lose the set. Stale timing and progress are
/// cleared so the rerun starts from a clean queued row.
pub async fn recover_exercise_sets(pool: &PgPool) -> Result<u64, StoreError> {
    let result = sqlx::query!(
        r#"UPDATE exercise_sets
           SET status = 'queued', phase = 'queued', phase_done = 0,
               started_at = NULL, complex_at = NULL, breakdown_at = NULL,
               sentences_at = NULL, finished_at = NULL, updated_at = now()
           WHERE status = 'running'"#
    )
    .execute(pool)
    .await?;
    Ok(result.rows_affected())
}

/// The oldest queued set, claimed for the worker, together with its owner.
pub async fn claim_exercise_set(pool: &PgPool) -> Result<Option<(ExerciseSet, Uuid)>, StoreError> {
    let row = sqlx::query!(
        r#"UPDATE exercise_sets s
           SET status = 'running', phase = 'complex', phase_done = 0,
               started_at = now(), complex_at = NULL, breakdown_at = NULL,
               sentences_at = NULL, finished_at = NULL, updated_at = now()
           WHERE s.id = (
               SELECT id FROM exercise_sets
               WHERE status = 'queued'
               ORDER BY created_at
               LIMIT 1 FOR UPDATE SKIP LOCKED
           )
           RETURNING s.id, s.project_id, s.status, s.phase, s.phase_done,
                     s.note, s.error, s.created_at, s.started_at, s.complex_at,
                     s.breakdown_at, s.sentences_at, s.updated_at, s.finished_at,
                     s.owner_id,
                     (SELECT COUNT(*)::bigint FROM exercise_set_words sw WHERE sw.set_id = s.id)
                         AS "word_count!""#
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|row| {
        (
            ExerciseSet {
                id: row.id,
                project_id: row.project_id,
                status: row.status,
                phase: row.phase,
                phase_done: row.phase_done,
                note: row.note,
                error: row.error,
                created_at: row.created_at,
                started_at: row.started_at,
                complex_at: row.complex_at,
                breakdown_at: row.breakdown_at,
                sentences_at: row.sentences_at,
                updated_at: row.updated_at,
                finished_at: row.finished_at,
                word_count: row.word_count,
            },
            row.owner_id,
        )
    }))
}

/// The chosen words of a set, in the screen's order.
pub async fn exercise_set_targets(pool: &PgPool, set_id: Uuid) -> Result<Vec<Word>, StoreError> {
    let words = sqlx::query_as!(
        Word,
        r#"SELECT w.id, w.hanzi, w.pinyin, w.gloss, w.char_class, w.hsk_level
           FROM exercise_set_words sw
           JOIN words w ON w.id = sw.word_id
           WHERE sw.set_id = $1
           ORDER BY sw.position ASC"#,
        set_id
    )
    .fetch_all(pool)
    .await?;
    Ok(words)
}

/// Moves the screen's phase label while the worker runs. Entering a new phase
/// stamps the previous phase's end and resets the per-word progress; entering
/// the same phase is a no-op so a redundant call never erases progress.
pub async fn exercise_set_phase(
    pool: &PgPool,
    set_id: Uuid,
    phase: &str,
) -> Result<(), StoreError> {
    sqlx::query!(
        r#"UPDATE exercise_sets
           SET complex_at = CASE WHEN phase = 'complex' AND $2 <> 'complex'
                                 THEN now() ELSE complex_at END,
               breakdown_at = CASE WHEN phase = 'breakdown' AND $2 <> 'breakdown'
                                   THEN now() ELSE breakdown_at END,
               sentences_at = CASE WHEN phase = 'sentences' AND $2 <> 'sentences'
                                   THEN now() ELSE sentences_at END,
               phase_done = CASE WHEN phase = $2 THEN phase_done ELSE 0 END,
               phase = $2,
               updated_at = now()
           WHERE id = $1"#,
        set_id,
        phase
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Counts one processed target word in the current phase.
pub async fn exercise_set_word_done(pool: &PgPool, set_id: Uuid) -> Result<(), StoreError> {
    sqlx::query!(
        r#"UPDATE exercise_sets
           SET phase_done = phase_done + 1, updated_at = now()
           WHERE id = $1"#,
        set_id
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Marks a claimed set done with the summary line the screen shows.
pub async fn finish_exercise_set(
    pool: &PgPool,
    set_id: Uuid,
    note: &str,
) -> Result<(), StoreError> {
    sqlx::query!(
        r#"UPDATE exercise_sets
           SET status = 'done', phase = 'done', note = $2, error = NULL,
               sentences_at = CASE WHEN phase = 'sentences' THEN now() ELSE sentences_at END,
               updated_at = now(), finished_at = now()
           WHERE id = $1"#,
        set_id,
        note
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Marks a claimed set failed, keeping whatever partial artifacts landed.
pub async fn fail_exercise_set(pool: &PgPool, set_id: Uuid, error: &str) -> Result<(), StoreError> {
    sqlx::query!(
        r#"UPDATE exercise_sets
           SET status = 'failed', error = $2, updated_at = now(), finished_at = now()
           WHERE id = $1"#,
        set_id,
        error
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// The cached word complex for one target in one project.
pub async fn complex_words(
    pool: &PgPool,
    project_id: Uuid,
    target_word_id: Uuid,
) -> Result<Vec<ComplexWord>, StoreError> {
    let words = sqlx::query_as!(
        ComplexWord,
        r#"SELECT w.id AS word_id, w.hanzi, w.pinyin, w.gloss, w.char_class, w.hsk_level,
                  cw.relation, cw.reason
           FROM word_complex_words cw
           JOIN words w ON w.id = cw.word_id
           WHERE cw.project_id = $1 AND cw.target_word_id = $2
           ORDER BY w.hsk_level ASC NULLS LAST, w.hanzi ASC"#,
        project_id,
        target_word_id
    )
    .fetch_all(pool)
    .await?;
    Ok(words)
}

/// Replaces one target's complex with the model's candidates: ensures each
/// candidate is in the owner's dictionary, records it as an auxiliary word
/// of the project, and stores the relation edges. Returns the candidate word
/// rows so the caller can enrich the ones missing a dictionary entry; a
/// previously used auxiliary word stays auxiliary even if it leaves this
/// complex.
pub async fn store_complex(
    pool: &PgPool,
    owner_id: Uuid,
    project_id: Uuid,
    target_word_id: Uuid,
    candidates: &[ComplexCandidate],
) -> Result<Vec<Word>, StoreError> {
    let mut tx = pool.begin().await?;
    sqlx::query!(
        "DELETE FROM word_complex_words WHERE project_id = $1 AND target_word_id = $2",
        project_id,
        target_word_id
    )
    .execute(&mut *tx)
    .await?;

    let mut words = Vec::new();
    for candidate in candidates {
        let hanzi = candidate.hanzi.trim();
        if hanzi.is_empty() {
            continue;
        }
        let id = match sqlx::query_scalar!(
            "SELECT id FROM words WHERE owner_id = $1 AND hanzi = $2",
            owner_id,
            hanzi
        )
        .fetch_optional(&mut *tx)
        .await?
        {
            Some(id) => id,
            None => {
                sqlx::query_scalar!(
                    "INSERT INTO words (owner_id, hanzi) VALUES ($1, $2) RETURNING id",
                    owner_id,
                    hanzi
                )
                .fetch_one(&mut *tx)
                .await?
            }
        };
        if id == target_word_id {
            continue;
        }
        sqlx::query!(
            "INSERT INTO project_auxiliary_words (project_id, word_id) VALUES ($1, $2)
             ON CONFLICT DO NOTHING",
            project_id,
            id
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query!(
            r#"INSERT INTO word_complex_words (project_id, target_word_id, word_id, relation, reason)
               VALUES ($1, $2, $3, $4, $5)
               ON CONFLICT (project_id, target_word_id, word_id) DO UPDATE
               SET relation = EXCLUDED.relation, reason = EXCLUDED.reason"#,
            project_id,
            target_word_id,
            id,
            candidate.relation,
            candidate.reason
        )
        .execute(&mut *tx)
        .await?;
        let word = sqlx::query_as!(
            Word,
            r#"SELECT id, hanzi, pinyin, gloss, char_class, hsk_level
               FROM words WHERE id = $1"#,
            id
        )
        .fetch_one(&mut *tx)
        .await?;
        words.push(word);
    }
    tx.commit().await?;
    Ok(words)
}

/// Stores one generated sentence for a target in a set, replacing an earlier
/// one for the same target in the same set if a retry produced it.
pub async fn store_exercise_sentence(
    pool: &PgPool,
    set_id: Uuid,
    word_id: Uuid,
    sentence: &str,
    translation: &str,
    parts: &[String],
) -> Result<(), StoreError> {
    sqlx::query!(
        r#"INSERT INTO exercise_sentences (set_id, word_id, sentence, translation, parts)
           VALUES ($1, $2, $3, $4, $5)
           ON CONFLICT (set_id, word_id) DO UPDATE
           SET sentence = EXCLUDED.sentence, translation = EXCLUDED.translation,
               parts = EXCLUDED.parts"#,
        set_id,
        word_id,
        sentence,
        translation,
        parts
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// A set and its whole exercise page, scoped to its owner.
pub async fn exercise_set_view(
    pool: &PgPool,
    owner_id: Uuid,
    set_id: Uuid,
) -> Result<Option<ExerciseSetView>, StoreError> {
    let Some(set) = exercise_set(pool, owner_id, set_id).await? else {
        return Ok(None);
    };
    let targets = exercise_set_targets(pool, set_id).await?;
    let mut exercises = Vec::with_capacity(targets.len());
    for word in targets {
        let complex = complex_words(pool, set.project_id, word.id).await?;
        let sentence = sqlx::query_as!(
            ExerciseSentence,
            r#"SELECT word_id, sentence, translation, parts
               FROM exercise_sentences WHERE set_id = $1 AND word_id = $2"#,
            set_id,
            word.id
        )
        .fetch_optional(pool)
        .await?;
        let character_rows = sqlx::query!(
            r#"SELECT position, character, pinyin, gloss, memory_aid
               FROM exercise_characters
               WHERE set_id = $1 AND word_id = $2
               ORDER BY position ASC"#,
            set_id,
            word.id
        )
        .fetch_all(pool)
        .await?;
        let mut characters = Vec::with_capacity(character_rows.len());
        for row in character_rows {
            let components = character_components_for(pool, &row.character).await?;
            characters.push(ExerciseCharacter {
                character: row.character,
                pinyin: row.pinyin,
                gloss: row.gloss,
                memory_aid: row.memory_aid,
                components,
            });
        }
        exercises.push(ExerciseBundle {
            word_id: word.id,
            hanzi: word.hanzi,
            pinyin: word.pinyin,
            gloss: word.gloss,
            char_class: word.char_class,
            hsk_level: word.hsk_level,
            complex,
            characters,
            sentence,
        });
    }
    Ok(Some(ExerciseSetView { set, exercises }))
}

/// A project's active words that the owner knows well, newest stability
/// first: the vocabulary an exercise sentence should draw from.
pub async fn known_words_for_project(
    pool: &PgPool,
    owner_id: Uuid,
    project_id: Uuid,
    limit: i64,
) -> Result<Vec<String>, StoreError> {
    let words = sqlx::query_scalar!(
        r#"SELECT w.hanzi
           FROM project_words pw
           JOIN projects p ON p.id = pw.project_id
           JOIN words w ON w.id = pw.word_id
           JOIN cards c ON c.user_id = p.owner_id AND c.word_id = w.id
           WHERE pw.project_id = $1 AND p.owner_id = $2 AND pw.retired_at IS NULL
             AND c.stability IS NOT NULL
           ORDER BY c.stability DESC, w.hanzi ASC
           LIMIT $3"#,
        project_id,
        owner_id,
        limit
    )
    .fetch_all(pool)
    .await?;
    Ok(words)
}

/// The auxiliary vocabulary a project has collected from exercises.
pub async fn auxiliary_words(
    pool: &PgPool,
    owner_id: Uuid,
    project_id: Uuid,
) -> Result<Vec<ComplexWord>, StoreError> {
    crate::ensure_project(pool, owner_id, project_id).await?;
    let words = sqlx::query_as!(
        ComplexWord,
        r#"SELECT w.id AS word_id, w.hanzi, w.pinyin, w.gloss, w.char_class, w.hsk_level,
                  'related'::text AS "relation!", ''::text AS "reason!"
           FROM project_auxiliary_words aw
           JOIN projects p ON p.id = aw.project_id
           JOIN words w ON w.id = aw.word_id
           WHERE aw.project_id = $1 AND p.owner_id = $2
           ORDER BY w.hanzi ASC"#,
        project_id,
        owner_id
    )
    .fetch_all(pool)
    .await?;
    Ok(words)
}

/// The curated component edges of one character, strongest first.
pub async fn character_components_for(
    pool: &PgPool,
    character: &str,
) -> Result<Vec<CharacterComponent>, StoreError> {
    let components = sqlx::query_as!(
        CharacterComponent,
        r#"SELECT component, kind, confidence
           FROM character_components
           WHERE character = $1
           ORDER BY confidence DESC, component ASC"#,
        character
    )
    .fetch_all(pool)
    .await?;
    Ok(components)
}

/// Finds or creates a word in the owner's dictionary and records it as an
/// auxiliary word of the project. Used for the single characters an exercise
/// splits a hard word into.
pub async fn ensure_auxiliary_word(
    pool: &PgPool,
    owner_id: Uuid,
    project_id: Uuid,
    hanzi: &str,
) -> Result<Word, StoreError> {
    let mut tx = pool.begin().await?;
    let word = sqlx::query_as!(
        Word,
        r#"INSERT INTO words (owner_id, hanzi) VALUES ($1, $2)
           ON CONFLICT (owner_id, hanzi) DO UPDATE SET hanzi = EXCLUDED.hanzi
           RETURNING id, hanzi, pinyin, gloss, char_class, hsk_level"#,
        owner_id,
        hanzi
    )
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query!(
        "INSERT INTO project_auxiliary_words (project_id, word_id) VALUES ($1, $2)
         ON CONFLICT DO NOTHING",
        project_id,
        word.id
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(word)
}

/// Re-reads one owner's word after enrichment may have filled its entry.
pub async fn word_entry(
    pool: &PgPool,
    owner_id: Uuid,
    word_id: Uuid,
) -> Result<Option<Word>, StoreError> {
    let word = sqlx::query_as!(
        Word,
        r#"SELECT id, hanzi, pinyin, gloss, char_class, hsk_level
           FROM words WHERE id = $1 AND owner_id = $2"#,
        word_id,
        owner_id
    )
    .fetch_optional(pool)
    .await?;
    Ok(word)
}

/// Stores one generated character breakdown row for a target in a set.
#[allow(clippy::too_many_arguments)]
pub async fn store_exercise_character(
    pool: &PgPool,
    set_id: Uuid,
    word_id: Uuid,
    position: i32,
    character: &str,
    pinyin: Option<&str>,
    gloss: Option<&str>,
    memory_aid: &str,
) -> Result<(), StoreError> {
    sqlx::query!(
        r#"INSERT INTO exercise_characters
               (set_id, word_id, position, character, pinyin, gloss, memory_aid)
           VALUES ($1, $2, $3, $4, $5, $6, $7)
           ON CONFLICT (set_id, word_id, position) DO UPDATE
           SET character = EXCLUDED.character, pinyin = EXCLUDED.pinyin,
               gloss = EXCLUDED.gloss, memory_aid = EXCLUDED.memory_aid"#,
        set_id,
        word_id,
        position,
        character,
        pinyin,
        gloss,
        memory_aid
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// One word already in a project (main vocabulary or auxiliary): what a
/// shared-character complex can be mined from before asking the model.
#[derive(Clone, Debug, PartialEq)]
pub struct ProjectRelatedWord {
    pub hanzi: String,
    pub hsk_level: Option<i16>,
    pub stability: Option<f64>,
}

/// The project's existing words (main and auxiliary), for the pipeline to
/// filter by shared character and order by lower HSK / higher stability.
pub async fn project_vocabulary_words(
    pool: &PgPool,
    owner_id: Uuid,
    project_id: Uuid,
) -> Result<Vec<ProjectRelatedWord>, StoreError> {
    crate::ensure_project(pool, owner_id, project_id).await?;
    let words = sqlx::query_as!(
        ProjectRelatedWord,
        r#"SELECT w.hanzi, w.hsk_level, c.stability
           FROM projects p
           JOIN (
               SELECT word_id FROM project_words
               WHERE project_id = $1 AND retired_at IS NULL
               UNION
               SELECT word_id FROM project_auxiliary_words WHERE project_id = $1
           ) members ON true
           JOIN words w ON w.id = members.word_id
           LEFT JOIN cards c ON c.user_id = p.owner_id AND c.word_id = w.id
           WHERE p.id = $1 AND p.owner_id = $2"#,
        project_id,
        owner_id
    )
    .fetch_all(pool)
    .await?;
    Ok(words)
}
