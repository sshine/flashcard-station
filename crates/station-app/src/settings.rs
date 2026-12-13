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
    /// Show the helper panel beside a card that has footholds.
    #[serde(default = "default_true")]
    pub show_helpers: bool,
    /// Per-word helper decisions: `dismissed` or `kept`, keyed by word id.
    #[serde(default)]
    pub helper_choices: std::collections::BTreeMap<String, String>,
}

fn default_true() -> bool {
    true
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
            show_helpers: true,
            helper_choices: std::collections::BTreeMap::new(),
        }
    }
}

fn local_storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}
