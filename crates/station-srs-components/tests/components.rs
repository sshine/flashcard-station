//! The issue's fixture: 好/你好/好吃, 女/子, 口/吃/喝, 犭/猫/狗/狼, plus enough
//! neighbouring words to make compounding visible.

#![allow(clippy::expect_used)]

use std::collections::HashSet;

use station_srs_components::{
    Algorithm, CardKind, Component, Decomposition, Dictionary, Ordering, Word,
};

/// The fixture's dictionary and ordering.
///
/// Frequencies are corpus-like counts, not per-million rates. They only need to
/// be comparable within this table. 好 and 铁 share a frequency so the compound
/// term is the only difference between them; 钢 is more frequent than 好 so the
/// two algorithms can disagree; 口 and 门 share a frequency so only their
/// compounding separates them.
fn fixture() -> Ordering {
    let words = [
        Word::new("好", 100.0),
        Word::new("你好", 80.0),
        Word::new("好吃", 60.0),
        Word::new("爱好", 45.0),
        Word::new("好人", 35.0),
        Word::new("好奇", 30.0),
        Word::new("女", 55.0),
        Word::new("子", 50.0),
        Word::new("口", 52.0),
        Word::new("吃", 90.0),
        Word::new("喝", 70.0),
        Word::new("猫", 45.0),
        Word::new("狗", 40.0),
        Word::new("狼", 30.0),
        Word::new("门", 52.0),
        Word::new("门口", 20.0),
        Word::new("人口", 25.0),
        Word::new("出口", 22.0),
        Word::new("口腔", 18.0),
        Word::new("铁", 100.0),
        Word::new("钢", 110.0),
    ];
    let decompositions = [
        Decomposition::new(
            "好",
            [
                Component::semantic("女", 0.9),
                Component::semantic("子", 0.7),
            ],
        ),
        Decomposition::new(
            "吃",
            [
                Component::semantic("口", 0.95),
                Component::phonetic("乞", 0.6),
            ],
        ),
        Decomposition::new(
            "喝",
            [
                Component::semantic("口", 0.9),
                Component::phonetic("曷", 0.5),
            ],
        ),
        Decomposition::new(
            "猫",
            [
                Component::semantic("犭", 0.95),
                Component::phonetic("苗", 0.8),
            ],
        ),
        Decomposition::new(
            "狗",
            [
                Component::semantic("犭", 0.9),
                Component::phonetic("句", 0.85),
            ],
        ),
        Decomposition::new(
            "狼",
            [
                Component::semantic("犭", 0.9),
                Component::phonetic("良", 0.7),
            ],
        ),
    ];
    Ordering::new(Dictionary::new(words, decompositions))
}

fn study(texts: &[&str]) -> HashSet<String> {
    texts.iter().map(|text| (*text).to_owned()).collect()
}

fn close(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 1e-9,
        "{actual} is not within 1e-9 of {expected}"
    );
}

#[test]
fn hao_outranks_an_equally_frequent_word_in_no_compounds() {
    let ordering = fixture();
    close(ordering.dictionary().frequency("好"), 100.0);
    close(ordering.dictionary().frequency("铁"), 100.0);
    // 好 is in 你好, 好吃, 爱好, 好人 and 好奇, and decomposes into 女 and 子.
    close(ordering.score("好"), 204.75);
    close(ordering.score("铁"), 100.0);

    let queue = ordering.queue(["铁", "好"], &study(&[]), Algorithm::Components);
    assert_eq!(queue.items[0].text, "好");
    assert_eq!(queue.items[1].text, "铁");
}

#[test]
fn mouth_outranks_door_from_its_wider_compounding() {
    let ordering = fixture();
    close(ordering.dictionary().frequency("口"), 52.0);
    close(ordering.dictionary().frequency("门"), 52.0);
    // 口 is literal in 人口, 门口, 出口 and 口腔, a component of 吃 and 喝,
    // and therefore contained in 好吃 through 吃.
    close(ordering.compound_frequency("口"), 305.0);
    close(ordering.compound_frequency("门"), 20.0);
    assert!(ordering.score("口") > ordering.score("门"));

    let queue = ordering.queue(["门", "口"], &study(&[]), Algorithm::Components);
    assert_eq!(queue.items[0].text, "口");
    assert_eq!(queue.items[1].text, "门");
}

#[test]
fn learning_hao_unlocks_its_female_and_child_components() {
    let ordering = fixture();
    // 女 and 子 are standalone words with their own frequencies ...
    close(ordering.dictionary().frequency("女"), 55.0);
    close(ordering.dictionary().frequency("子"), 50.0);
    // ... and 好's component contribution is their weighted value.
    close(ordering.component_value("女"), 55.0);
    close(ordering.component_value("子"), 50.0);
    close(ordering.component_contribution("好"), 84.5);
    // 吃's 口 edge alone contributes 0.95 · 52.
    close(ordering.component_contribution("吃"), 49.4);
    assert!(ordering.component_contribution("吃") > 0.0);
    // A multi-character word sums its characters' component contributions:
    // 你好 = 80 + 0.5 · 84.5 and 好吃 = 60 + 0.5 · (84.5 + 49.4).
    close(ordering.score("你好"), 122.25);
    close(ordering.score("好吃"), 126.95);
}

#[test]
fn the_radical_card_waits_for_enough_derived_characters() {
    let ordering = fixture();
    let two_of_three = study(&["猫", "狗"]);
    let queue = ordering.queue(["犭"], &two_of_three, Algorithm::Components);

    // 犭 is not a word and only two of 猫, 狗 and 狼 are known.
    assert!(queue.items.is_empty());
    let radical = queue
        .hidden
        .iter()
        .find(|status| status.component == "犭")
        .expect("犭 is a hidden grouping signal");
    assert_eq!(radical.derived, ["狗", "狼", "猫"]);
    assert_eq!(radical.studied, ["狗", "猫"]);
    assert_eq!(radical.threshold, 3);
    assert_eq!(radical.remaining(), 1);
    assert!(!radical.unlocked());

    let all_three = study(&["猫", "狗", "狼"]);
    let queue = ordering.queue(["犭"], &all_three, Algorithm::Components);
    assert_eq!(queue.items.len(), 1);
    assert_eq!(queue.items[0].text, "犭");
    assert_eq!(queue.items[0].kind, CardKind::Component);
    assert!(
        queue.hidden.iter().all(|status| status.component != "犭"),
        "an unlocked component is no longer hidden"
    );
}

#[test]
fn a_radical_is_hidden_before_any_derived_character() {
    let ordering = fixture();
    let queue = ordering.queue(["犭"], &study(&[]), Algorithm::Components);
    let radical = queue
        .hidden
        .iter()
        .find(|status| status.component == "犭")
        .expect("犭 is hidden before any derived character");
    assert_eq!(radical.studied.len(), 0);
    assert_eq!(radical.progress(), 0.0);
}

#[test]
fn the_two_algorithms_can_disagree() {
    let ordering = fixture();
    let studied = study(&[]);

    let frequency = ordering.queue(["钢", "好"], &studied, Algorithm::Frequency);
    assert_eq!(frequency.items[0].text, "钢");
    close(frequency.items[0].score, 110.0);
    assert!(frequency.hidden.is_empty());

    let components = ordering.queue(["钢", "好"], &studied, Algorithm::Components);
    assert_eq!(components.items[0].text, "好");
    close(components.items[0].score, 204.75);
}

#[test]
fn a_word_that_is_also_a_component_is_a_word_card() {
    let ordering = fixture();
    let queue = ordering.queue(["女", "子"], &study(&[]), Algorithm::Components);
    assert_eq!(queue.items.len(), 2);
    assert!(queue.items.iter().all(|item| item.kind == CardKind::Word));
}

#[test]
fn the_queue_deduplicates_and_ignores_unknown_text() {
    let ordering = fixture();
    let queue = ordering.queue(["好", "好", "未知"], &study(&[]), Algorithm::Components);
    assert_eq!(queue.items.len(), 1);
    assert_eq!(queue.items[0].text, "好");
}

#[test]
fn frequency_algorithm_does_not_invent_component_cards() {
    let ordering = fixture();
    let queue = ordering.queue(["犭", "好"], &study(&[]), Algorithm::Frequency);
    assert_eq!(queue.items.len(), 1);
    assert_eq!(queue.items[0].text, "好");
    assert!(queue.hidden.is_empty());
}

#[test]
fn mouth_is_the_semantic_value_behind_eat_and_drink() {
    let ordering = fixture();
    // 口 is a component of 吃 and 喝 as well as a literal part of 人口 and
    // friends, which is why its compound term is so much larger than 门's.
    close(ordering.component_contribution("吃"), 49.4);
    close(ordering.component_contribution("喝"), 46.8);
    assert_eq!(
        ordering.dictionary().compounds_of("口").collect::<Vec<_>>(),
        ["人口", "出口", "口腔", "吃", "喝", "好吃", "门口"]
    );
}
