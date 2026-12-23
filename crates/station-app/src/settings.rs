//! The settings, kept in localStorage so they survive a reload and follow
//! the app onto a phone's home screen.

/// What the settings screen offers.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Settings {
    /// Show pinyin on the back of a card.
    pub show_pinyin: bool,
    /// Show the definition on the back of a card.
    pub show_definition: bool,
    /// How many cards one training set holds.
    #[serde(default = "default_session_size")]
    pub session_size: i64,
    /// Offer the hint button on a card. A hint is never shown unasked: this
    /// only makes the button that reveals it available.
    #[serde(default)]
    pub show_hints: bool,
    /// Per-word hint decisions: `dismissed` or `kept`, keyed by word id.
    #[serde(default)]
    pub helper_choices: std::collections::BTreeMap<String, String>,
    /// Which Chinese script a paste is normalized to. The paste carries the
    /// choice to the server, where the slicing prompt enforces it.
    #[serde(default)]
    pub conversion: Conversion,
    /// The default granularity for the rebuild-the-sentence exercise's tiles.
    #[serde(default)]
    pub sentence_granularity: SentenceGranularity,
}

/// How finely a rebuild-the-sentence exercise splits a sentence into movable
/// tiles. Punctuation is always fixed in place regardless of this choice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SentenceGranularity {
    /// Phrase chunks: the coarse default.
    #[default]
    Coarse,
    /// Grouped word compounds and short phrases.
    Medium,
    /// One word per tile.
    Fine,
}

impl SentenceGranularity {
    pub const ALL: [SentenceGranularity; 3] = [
        SentenceGranularity::Coarse,
        SentenceGranularity::Medium,
        SentenceGranularity::Fine,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SentenceGranularity::Coarse => "Phrases",
            SentenceGranularity::Medium => "Compounds",
            SentenceGranularity::Fine => "Words",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            SentenceGranularity::Coarse => "Phrase chunks",
            SentenceGranularity::Medium => "Grouped compounds",
            SentenceGranularity::Fine => "One word per tile",
        }
    }
}

/// Which script the model should convert a paste into.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Conversion {
    /// Reply in simplified characters, converting any traditional ones.
    Simplified,
    /// Reply in traditional characters, converting any simplified ones.
    Traditional,
    /// Leave the paste in the script it arrived in.
    #[default]
    Any,
}

/// The set sizes the settings screen offers; 20 is the default.
pub const SESSION_SIZES: [i64; 8] = [5, 10, 15, 20, 25, 30, 40, 50];

fn default_session_size() -> i64 {
    20
}

const KEY: &str = "flashcard-station:settings";

impl Settings {
    /// From localStorage, or the defaults on a first visit.
    pub fn load() -> Settings {
        let Some(storage) = local_storage() else {
            return Settings::default();
        };
        let raw = storage.get_item(KEY).ok().flatten().unwrap_or_default();
        serde_json::from_str(&raw).unwrap_or_default()
    }

    /// Back into localStorage, where a reload finds them.
    pub fn save(&self) {
        if let Some(storage) = local_storage() {
            let Ok(raw) = serde_json::to_string(self) else {
                return;
            };
            let _ = storage.set_item(KEY, &raw);
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            show_pinyin: true,
            show_definition: true,
            session_size: default_session_size(),
            show_hints: false,
            helper_choices: std::collections::BTreeMap::new(),
            conversion: Conversion::Any,
            sentence_granularity: SentenceGranularity::Coarse,
        }
    }
}

fn local_storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}
