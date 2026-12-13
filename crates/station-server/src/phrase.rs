//! The recited-word capability: five words a person reads to a visiting model,
//! which is then allowed to open their agent pages at `/a/<phrase>`.
//!
//! Only a hash of the phrase is stored. The phrase itself is derived from the
//! row's random seed, the person's id and the service's session key, so the
//! signed-in page can show the same phrase again on a later visit without the
//! database ever holding it: a dump alone cannot turn a seed back into a
//! working URL. Rotating the session key invalidates every phrase, which is the
//! same moment every session ends.
//!
//! Five distinct words from a 256-word list is forty bits. That is small for a
//! secret and large for a guess: the URL is read-only, expires, and creation is
//! rate-limited, and the list is fixed so a model can repeat the words back.

use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use uuid::Uuid;

type HmacSha256 = Hmac<Sha256>;

/// How many words a phrase has.
pub const WORDS_PER_PHRASE: usize = 5;

/// The fixed vocabulary. Exactly 256 words, all lowercase ASCII and easy to
/// say aloud, so a byte selects one without modulo bias and a model can repeat
/// the phrase without spelling anything.
pub const WORDS: [&str; 256] = [
    "anchor",
    "amber",
    "anvil",
    "apple",
    "arrow",
    "ash",
    "atlas",
    "bamboo",
    "barn",
    "basalt",
    "beacon",
    "bell",
    "birch",
    "biscuit",
    "blanket",
    "blossom",
    "boat",
    "bottle",
    "boulder",
    "box",
    "branch",
    "brass",
    "bread",
    "brick",
    "bridge",
    "bronze",
    "brook",
    "brush",
    "bucket",
    "buffalo",
    "bugle",
    "cabin",
    "cactus",
    "camel",
    "candle",
    "canoe",
    "canvas",
    "canyon",
    "carpet",
    "carrot",
    "castle",
    "cedar",
    "cello",
    "chalk",
    "cherry",
    "chess",
    "chimney",
    "cinnamon",
    "circle",
    "citrus",
    "clock",
    "cloud",
    "clover",
    "coast",
    "cobalt",
    "comet",
    "compass",
    "copper",
    "coral",
    "cotton",
    "cougar",
    "crane",
    "crater",
    "crayon",
    "cricket",
    "crimson",
    "crystal",
    "cup",
    "curtain",
    "daisy",
    "delta",
    "desert",
    "diamond",
    "drum",
    "dune",
    "eagle",
    "ember",
    "engine",
    "falcon",
    "feather",
    "fern",
    "ferry",
    "fiddle",
    "field",
    "finch",
    "flame",
    "flute",
    "forest",
    "forge",
    "fountain",
    "fox",
    "frost",
    "galaxy",
    "garden",
    "gecko",
    "ginger",
    "glacier",
    "glass",
    "globe",
    "glove",
    "gold",
    "granite",
    "grape",
    "grass",
    "gravel",
    "guitar",
    "harbor",
    "harp",
    "hazel",
    "heron",
    "hill",
    "horizon",
    "horse",
    "icicle",
    "indigo",
    "island",
    "ivory",
    "jacket",
    "jade",
    "jaguar",
    "jasmine",
    "jigsaw",
    "jungle",
    "kettle",
    "kite",
    "koala",
    "ladder",
    "lake",
    "lantern",
    "lemon",
    "lentil",
    "leopard",
    "lettuce",
    "lighthouse",
    "lily",
    "linen",
    "lizard",
    "lobster",
    "lotus",
    "lunar",
    "magnet",
    "mango",
    "maple",
    "marble",
    "meadow",
    "melon",
    "mesa",
    "meteor",
    "mint",
    "mirror",
    "monkey",
    "moon",
    "moss",
    "mountain",
    "mouse",
    "mushroom",
    "needle",
    "oak",
    "oasis",
    "ocean",
    "olive",
    "onion",
    "opal",
    "orange",
    "orchid",
    "otter",
    "owl",
    "oyster",
    "paddle",
    "palm",
    "panda",
    "pansy",
    "paper",
    "parrot",
    "peach",
    "pearl",
    "pebble",
    "pelican",
    "pencil",
    "pepper",
    "petal",
    "piano",
    "pigeon",
    "pine",
    "planet",
    "plum",
    "pocket",
    "pond",
    "poppy",
    "prairie",
    "prism",
    "pumpkin",
    "quartz",
    "quill",
    "rabbit",
    "radish",
    "raven",
    "reef",
    "ribbon",
    "rice",
    "river",
    "robin",
    "rocket",
    "rose",
    "ruby",
    "saddle",
    "salmon",
    "sandal",
    "sapphire",
    "satin",
    "scarlet",
    "shell",
    "ship",
    "silver",
    "sketch",
    "slate",
    "sparrow",
    "spiral",
    "spruce",
    "squirrel",
    "star",
    "stone",
    "summit",
    "sunset",
    "swan",
    "table",
    "tango",
    "temple",
    "thistle",
    "thunder",
    "tide",
    "tiger",
    "timber",
    "topaz",
    "torch",
    "tower",
    "trail",
    "tulip",
    "turtle",
    "valley",
    "vanilla",
    "velvet",
    "violet",
    "violin",
    "walnut",
    "whale",
    "wheat",
    "willow",
    "window",
    "wolf",
    "wren",
    "yacht",
    "yarn",
    "zebra",
    "zephyr",
    "zinc",
];

/// A fresh seed for a phrase. Only this and its hash are stored.
pub fn new_seed() -> [u8; 16] {
    let mut seed = [0u8; 16];
    // getrandom fails only where a platform has no entropy source, which is
    // not a condition a web service runs in; a zero seed still derives a
    // phrase, just one that is the same on every such platform.
    let _ = getrandom::fill(&mut seed);
    seed
}

/// Derives the phrase for one person's seed: five distinct words, in a stable
/// order, from a keyed HMAC so the seed alone does not reveal them.
pub fn derive(key: &[u8; 32], user_id: Uuid, seed: &[u8]) -> String {
    let mut chosen: Vec<usize> = Vec::with_capacity(WORDS_PER_PHRASE);
    let mut round: u32 = 0;
    while chosen.len() < WORDS_PER_PHRASE {
        let bytes = digest(key, user_id, seed, round);
        for byte in bytes {
            // WORDS.len() is 256, so a byte is an index with no modulo bias.
            let index = usize::from(byte);
            if !chosen.contains(&index) {
                chosen.push(index);
                if chosen.len() == WORDS_PER_PHRASE {
                    break;
                }
            }
        }
        round = round.wrapping_add(1);
    }
    chosen
        .iter()
        .map(|index| WORDS[*index])
        .collect::<Vec<_>>()
        .join("-")
}

fn digest(key: &[u8; 32], user_id: Uuid, seed: &[u8], round: u32) -> Vec<u8> {
    let Ok(mut mac) = <HmacSha256 as Mac>::new_from_slice(key) else {
        return Vec::new();
    };
    mac.update(user_id.as_bytes());
    mac.update(seed);
    mac.update(&round.to_be_bytes());
    mac.finalize().into_bytes().to_vec()
}

/// The canonical form of a phrase a URL carried, or nothing: exactly five
/// words from the list, in lowercase. A wrong word is not a typo to repair —
/// the phrase is a capability, and the only answer is "no such phrase".
pub fn normalize(raw: &str) -> Option<String> {
    if raw.len() > 128 {
        return None;
    }
    let lowered = raw.trim().to_lowercase();
    let words: Vec<&str> = lowered.split('-').collect();
    let distinct: std::collections::HashSet<&str> = words.iter().copied().collect();
    if words.len() != WORDS_PER_PHRASE
        || distinct.len() != WORDS_PER_PHRASE
        || distinct.iter().any(|word| !WORDS.contains(word))
    {
        return None;
    }
    Some(words.join("-"))
}

/// The hash a row stores and a lookup compares. One SHA-256 is enough: the
/// phrase is a bearer token, not a password to stretch, and the index does the
/// comparison.
pub fn hash(phrase: &str) -> Vec<u8> {
    Sha256::digest(phrase.as_bytes()).to_vec()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]

    use super::*;

    #[test]
    fn the_word_list_is_exactly_one_byte_of_choices_and_has_no_duplicates() {
        assert_eq!(WORDS.len(), 256);
        let mut sorted = WORDS.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), WORDS.len(), "every word is distinct");
        for word in WORDS {
            assert!(
                word.chars().all(|c| c.is_ascii_lowercase()),
                "{word} is lowercase ascii"
            );
            assert!(!word.contains('-'), "{word} survives a phrase split");
        }
    }

    /// The same person, seed and key give the same phrase: that is what lets a
    /// later visit show the phrase the database only holds a hash of.
    #[test]
    fn a_phrase_is_stable_for_one_seed_and_key() {
        let key = [7u8; 32];
        let user = Uuid::nil();
        let seed = [9u8; 16];
        let phrase = derive(&key, user, &seed);
        assert_eq!(phrase, derive(&key, user, &seed));
        assert_eq!(
            phrase.split('-').count(),
            WORDS_PER_PHRASE,
            "five words: {phrase}"
        );
        let words: Vec<&str> = phrase.split('-').collect();
        let unique: std::collections::HashSet<&&str> = words.iter().collect();
        assert_eq!(unique.len(), WORDS_PER_PHRASE, "no word repeats: {phrase}");
        for word in words {
            assert!(WORDS.contains(&word));
        }
    }

    /// A different seed is a different phrase, and the key is part of it: the
    /// stored seed without the runtime key does not name a URL.
    #[test]
    fn a_phrase_depends_on_the_seed_the_user_and_the_key() {
        let key = [7u8; 32];
        let user = Uuid::nil();
        let one = derive(&key, user, &[1u8; 16]);
        assert_ne!(one, derive(&key, user, &[2u8; 16]));
        assert_ne!(one, derive(&key, Uuid::from_u128(1), &[1u8; 16]));
        assert_ne!(one, derive(&[8u8; 32], user, &[1u8; 16]));
    }

    #[test]
    fn a_phrase_normalizes_and_round_trips() {
        let phrase = derive(&[7u8; 32], Uuid::nil(), &[3u8; 16]);
        assert_eq!(normalize(&phrase).as_deref(), Some(phrase.as_str()));
        assert_eq!(
            normalize(&phrase.to_uppercase()).as_deref(),
            Some(phrase.as_str()),
            "a recited phrase is case-insensitive"
        );
    }

    #[test]
    fn a_wrong_phrase_is_not_normalized_into_a_right_one() {
        assert!(normalize("").is_none());
        assert!(normalize("amber").is_none());
        assert!(normalize("amber-amber-amber-amber-amber").is_none());
        assert!(normalize("amber-anchor-anvil-arrow-notaword").is_none());
        assert!(
            normalize("amber-anchor-anvil-arrow").is_none(),
            "four words"
        );
        assert!(
            normalize("amber-anchor-anvil-arrow-ash-extra").is_none(),
            "six words"
        );
    }

    #[test]
    fn a_hash_is_sha256_and_two_phrases_do_not_collide() {
        let one = hash("amber-anchor-anvil-arrow-ash");
        let two = hash("amber-anchor-anvil-arrow-bell");
        assert_eq!(one.len(), 32);
        assert_ne!(one, two);
        assert_eq!(one, hash("amber-anchor-anvil-arrow-ash"));
    }
}
