//! Helper selection: the 牙膏 fixture, the component order, the same-band
//! fallback, the cap, and the target that stands alone.

#![allow(clippy::expect_used)]

use station_srs_components::{
    Candidate, Component, Decomposition, HelperKind, MAX_HELPERS, helpers,
};

/// A word the mock material uses, with what the learner's project knows.
fn word(text: &str, frequency: f64) -> Candidate {
    Candidate::new(text, frequency)
}

#[test]
fn toothpaste_gets_the_known_toothbrush_as_a_shared_character_helper() {
    let candidates = [
        word("牙膏", 3.0).with_hsk_level(Some(3)),
        word("牙刷", 2.0).with_hsk_level(Some(2)).with_known(true),
        // The bare 牙 is rarer in this text and not yet known, so the
        // toothbrush is the stronger foothold.
        word("牙", 1.0).with_hsk_level(Some(1)),
        word("刷", 2.0).with_hsk_level(Some(2)),
        word("膏", 1.0).with_hsk_level(Some(3)),
    ];
    let selected = helpers("牙膏", &candidates, &[]);

    assert!(selected.len() <= MAX_HELPERS);
    let first = selected.first().expect("牙膏 has a foothold");
    assert_eq!(first.text(), "牙刷");
    assert_eq!(first.kind(), HelperKind::SharedCharacter);
    assert!(
        first.reason().contains("already know") && first.reason().contains('牙'),
        "the reason says why it is a foothold: {}",
        first.reason()
    );
    assert!(
        selected
            .iter()
            .all(|helper| helper.text() != "牙膏" && helper.text() != "刷"),
        "the target is not its own helper and an unrelated character is not one"
    );
}

#[test]
fn selection_is_deterministic_and_capped_at_two() {
    let candidates = [
        word("牙膏", 1.0).with_hsk_level(Some(3)),
        word("牙刷", 1.0).with_hsk_level(Some(2)),
        word("牙", 1.0).with_hsk_level(Some(1)),
        word("刷牙", 1.0).with_hsk_level(Some(2)),
        word("膏", 1.0).with_hsk_level(Some(3)),
    ];
    let first = helpers("牙膏", &candidates, &[]);
    let second = helpers("牙膏", &candidates, &[]);
    assert_eq!(first, second, "the same inputs pick the same helpers");
    assert_eq!(first.len(), MAX_HELPERS, "four candidates, two footholds");
    assert!(
        first.iter().all(|helper| helper.text() != "牙膏"),
        "the target is never one of its own helpers"
    );
}

#[test]
fn a_known_word_outranks_a_more_frequent_unknown_one() {
    let candidates = [
        word("牙膏", 100.0).with_hsk_level(Some(3)),
        // The unknown word is far more frequent in this text, but the learner
        // has not shown that they know it; 牙刷 is the better foothold.
        word("牙", 200.0).with_hsk_level(Some(1)),
        word("牙刷", 1.0).with_hsk_level(Some(2)).with_known(true),
    ];
    let selected = helpers("牙膏", &candidates, &[]);
    assert_eq!(selected[0].text(), "牙刷");
    assert_eq!(selected[0].kind(), HelperKind::SharedCharacter);
}

#[test]
fn a_shared_character_word_that_is_harder_is_not_a_helper() {
    let candidates = [word("牙膏", 100.0), word("牙刷", 10.0), word("牙", 10.0)];
    assert!(
        helpers("牙膏", &candidates, &[]).is_empty(),
        "a rarer unknown word is not a foothold"
    );
}

#[test]
fn a_semantic_component_comes_before_a_phonetic_one() {
    let candidates = [
        word("妈", 1.0).with_hsk_level(Some(1)),
        word("女", 10.0).with_hsk_level(Some(1)).with_known(true),
        word("马", 50.0).with_hsk_level(Some(1)).with_known(true),
    ];
    let decompositions = [Decomposition::new(
        "妈",
        [
            Component::semantic("女", 0.9),
            Component::phonetic("马", 0.6),
        ],
    )];
    let selected = helpers("妈", &candidates, &decompositions);

    assert_eq!(selected.len(), 2);
    assert_eq!(selected[0].text(), "女");
    assert_eq!(selected[0].kind(), HelperKind::Component);
    assert!(selected[0].reason().contains("semantic component of 妈"));
    assert_eq!(selected[1].text(), "马");
    assert!(selected[1].reason().contains("phonetic component of 妈"));
}

#[test]
fn without_decomposition_data_there_is_no_invented_component() {
    let candidates = [
        word("妈", 1.0).with_hsk_level(Some(1)),
        word("女", 10.0),
        word("马", 50.0),
    ];
    assert!(helpers("妈", &candidates, &[]).is_empty());
}

#[test]
fn a_word_at_the_same_hsk_level_is_the_fallback() {
    let candidates = [
        word("学习", 1.0).with_hsk_level(Some(1)),
        word("中文", 1.0).with_hsk_level(Some(1)),
        word("苹果", 9.0).with_hsk_level(Some(2)),
    ];
    let selected = helpers("学习", &candidates, &[]);
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].text(), "中文");
    assert_eq!(selected[0].kind(), HelperKind::Related);
    assert!(selected[0].reason().contains("HSK 1"));
}

#[test]
fn a_target_no_candidate_can_help_stands_alone() {
    let alone = [word("龙", 1.0).with_hsk_level(Some(1))];
    assert!(helpers("龙", &alone, &[]).is_empty());

    let unrelated = [
        word("龙", 1.0).with_hsk_level(Some(1)),
        word("苹果", 5.0).with_hsk_level(Some(2)),
    ];
    assert!(helpers("龙", &unrelated, &[]).is_empty());
}

#[test]
fn a_helper_is_never_the_target_itself() {
    let candidates = [
        word("牙膏", 1.0).with_hsk_level(Some(3)),
        word("学习", 1.0).with_hsk_level(Some(3)),
    ];
    let selected = helpers("牙膏", &candidates, &[]);
    assert!(
        selected.iter().all(|helper| helper.text() != "牙膏"),
        "a target at the same band as another word is not its own helper"
    );
}
