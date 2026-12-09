//! The two scripts this service must accept, as fixtures.
//!
//! The traditional and simplified files say the same thing. The archive keeps
//! whichever script the text used, because that is what a card shows; the
//! lookup key folds both to simplified, because that is what a model's answer
//! may use regardless of the script it was asked in.

const TRADITIONAL: &str = include_str!("fixtures/traditional.txt");
const SIMPLIFIED: &str = include_str!("fixtures/simplified.txt");

#[test]
fn both_fixtures_fold_to_the_same_lookup_key() {
    assert_eq!(
        station_store::lookup_key(TRADITIONAL.trim()),
        station_store::lookup_key(SIMPLIFIED.trim())
    );
}

#[test]
fn the_fixtures_use_the_characters_the_issue_names() {
    // 這/說/學/國/個/為/麼/車/聞/詞/彙/關/係.
    for character in "這說學國個為麼車聞詞彙關係".chars() {
        assert!(
            TRADITIONAL.contains(character),
            "the traditional fixture lost {character}"
        );
    }
    for character in "这说学国个为么车闻词汇关系".chars() {
        assert!(
            SIMPLIFIED.contains(character),
            "the simplified fixture lost {character}"
        );
    }
}

#[test]
fn neither_fixture_changes_when_it_is_already_simplified() {
    let once = station_store::lookup_key(SIMPLIFIED.trim()).into_owned();
    let twice = station_store::lookup_key(&once).into_owned();
    assert_eq!(once, twice, "folding is idempotent");
}
