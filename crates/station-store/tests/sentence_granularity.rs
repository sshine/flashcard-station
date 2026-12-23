//! Store tests for exercise sentence layouts: the migration's JSONB column,
//! the three granularities serialized through the API view, and the legacy
//! fallback when an old row has no layout. They need Postgres and skip under
//! `just ci`, like the other store tests.
#![allow(clippy::expect_used)]

use station_store::{
    SentenceLayout, SentenceWord, SlicedDump, SlicedSentence, enqueue_exercise_set,
    exercise_set_view, index_dump, list_projects, sign_in, store_exercise_sentence,
    words_of_project,
};
use uuid::Uuid;

async fn pool() -> Option<station_store::Pool> {
    let url = std::env::var("STATION_TEST_DATABASE_URL").ok()?;
    let pool = station_store::connect(&url, 4).await.ok()?;
    station_store::migrate(&pool).await.ok()?;
    Some(pool)
}

fn skipped(what: &str) {
    eprintln!("skipping {what}: set STATION_TEST_DATABASE_URL (just test-db)");
}

fn unique(prefix: &str) -> String {
    format!("{prefix}-{}", Uuid::new_v4().simple())
}

fn sample_layout() -> SentenceLayout {
    SentenceLayout {
        words: vec![
            SentenceWord {
                text: "我".into(),
                pinyin: Some("wǒ".into()),
                coarse: 0,
                medium: 0,
            },
            SentenceWord {
                text: "今天".into(),
                pinyin: Some("jīntiān".into()),
                coarse: 0,
                medium: 1,
            },
            SentenceWord {
                text: "买".into(),
                pinyin: Some("mǎi".into()),
                coarse: 0,
                medium: 1,
            },
            SentenceWord {
                text: "了".into(),
                pinyin: Some("le".into()),
                coarse: 0,
                medium: 1,
            },
            SentenceWord {
                text: "牙膏".into(),
                pinyin: Some("yágāo".into()),
                coarse: 1,
                medium: 2,
            },
        ],
        gaps: vec![
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            "。".into(),
        ],
    }
}

#[tokio::test]
async fn sentence_levels_round_trip_and_serialize_through_the_view() {
    let Some(pool) = pool().await else {
        skipped("exercise sentence granularity round-trip");
        return;
    };
    let user = sign_in(&pool, &unique("sentence-levels"), None, None)
        .await
        .expect("sign in");
    let project = list_projects(&pool, user.id)
        .await
        .expect("projects")
        .into_iter()
        .next()
        .expect("a Main project");
    let text = "我今天买了牙膏。";
    let sliced = SlicedDump {
        sentences: vec![SlicedSentence {
            text: text.to_owned(),
            words: vec![
                "我".into(),
                "今天".into(),
                "买".into(),
                "了".into(),
                "牙膏".into(),
            ],
        }],
    };
    index_dump(&pool, user.id, project.id, text, &sliced, false)
        .await
        .expect("index the sentence");
    let word_id = words_of_project(&pool, user.id, project.id)
        .await
        .expect("dictionary")
        .into_iter()
        .find(|word| word.hanzi == "牙膏")
        .expect("the target word")
        .word_id;
    let set = enqueue_exercise_set(&pool, user.id, project.id, &[word_id])
        .await
        .expect("queue a set");
    let layout = sample_layout();
    let levels = layout.levels().expect("valid levels");
    let coarse_parts: Vec<String> = levels
        .coarse
        .tiles
        .iter()
        .map(|tile| tile.text.clone())
        .collect();
    store_exercise_sentence(
        &pool,
        set.id,
        word_id,
        text,
        "I bought toothpaste today.",
        &coarse_parts,
        &layout,
    )
    .await
    .expect("store the sentence");

    let view = exercise_set_view(&pool, user.id, set.id)
        .await
        .expect("the set view")
        .expect("the set exists");
    let sentence = view.exercises[0].sentence.as_ref().expect("the sentence");
    assert_eq!(sentence.sentence, text);
    assert_eq!(
        sentence
            .levels
            .coarse
            .tiles
            .iter()
            .map(|tile| tile.text.as_str())
            .collect::<Vec<_>>(),
        vec!["我今天买了", "牙膏"]
    );
    assert_eq!(
        sentence
            .levels
            .medium
            .as_ref()
            .expect("medium")
            .tiles
            .iter()
            .map(|tile| tile.text.as_str())
            .collect::<Vec<_>>(),
        vec!["我", "今天买了", "牙膏"]
    );
    assert_eq!(
        sentence
            .levels
            .fine
            .as_ref()
            .expect("fine")
            .tiles
            .iter()
            .map(|tile| tile.text.as_str())
            .collect::<Vec<_>>(),
        vec!["我", "今天", "买", "了", "牙膏"]
    );
    assert_eq!(
        sentence.levels.fine.as_ref().expect("fine level").tiles[1]
            .pinyin
            .as_deref(),
        Some("jīntiān")
    );
    assert_eq!(
        sentence.levels.coarse.gaps.last().map(String::as_str),
        Some("。")
    );

    let json = serde_json::to_value(&view).expect("serialize the view");
    let sentence_json = &json["exercises"][0]["sentence"];
    assert_eq!(
        sentence_json["levels"]["coarse"]["tiles"][0]["text"],
        "我今天买了"
    );
    assert_eq!(
        sentence_json["levels"]["medium"]["tiles"][1]["pinyin"],
        "jīntiān mǎi le"
    );
    assert_eq!(sentence_json["levels"]["fine"]["gaps"][5], "。");
}

#[tokio::test]
async fn legacy_rows_without_layout_degrade_to_coarse_only() {
    let Some(pool) = pool().await else {
        skipped("exercise sentence legacy layout fallback");
        return;
    };
    let user = sign_in(&pool, &unique("sentence-legacy"), None, None)
        .await
        .expect("sign in");
    let project = list_projects(&pool, user.id)
        .await
        .expect("projects")
        .into_iter()
        .next()
        .expect("a Main project");
    let text = "我今天买了牙膏。";
    let sliced = SlicedDump {
        sentences: vec![SlicedSentence {
            text: text.to_owned(),
            words: vec![
                "我".into(),
                "今天".into(),
                "买".into(),
                "了".into(),
                "牙膏".into(),
            ],
        }],
    };
    index_dump(&pool, user.id, project.id, text, &sliced, false)
        .await
        .expect("index the sentence");
    let word_id = words_of_project(&pool, user.id, project.id)
        .await
        .expect("dictionary")
        .into_iter()
        .find(|word| word.hanzi == "牙膏")
        .expect("the target word")
        .word_id;
    let set = enqueue_exercise_set(&pool, user.id, project.id, &[word_id])
        .await
        .expect("queue a set");
    let layout = sample_layout();
    store_exercise_sentence(
        &pool,
        set.id,
        word_id,
        text,
        "I bought toothpaste today.",
        &["我今天买了".to_owned(), "牙膏".to_owned()],
        &layout,
    )
    .await
    .expect("store the sentence");

    // Simulate an old row: no `layout`, only the phrase `parts`.
    sqlx::query(
        "UPDATE exercise_sentences SET layout = NULL, parts = $1
         WHERE set_id = $2 AND word_id = $3",
    )
    .bind(vec!["我今天买了".to_owned(), "牙膏。".to_owned()])
    .bind(set.id)
    .bind(word_id)
    .execute(&pool)
    .await
    .expect("downgrade the row to legacy shape");

    let view = exercise_set_view(&pool, user.id, set.id)
        .await
        .expect("the set view")
        .expect("the set exists");
    let sentence = view.exercises[0].sentence.as_ref().expect("the sentence");
    assert!(sentence.levels.medium.is_none());
    assert!(sentence.levels.fine.is_none());
    assert_eq!(
        sentence
            .levels
            .coarse
            .tiles
            .iter()
            .map(|tile| tile.text.as_str())
            .collect::<Vec<_>>(),
        vec!["我今天买了", "牙膏"]
    );
    assert_eq!(sentence.levels.coarse.reconstruct(), text);
}
