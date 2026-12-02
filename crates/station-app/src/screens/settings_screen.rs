//! The settings screen: two checkboxes, saved where a reload finds them.

use leptos::prelude::*;

use crate::app::Screen;
use crate::screens::Header;
use crate::settings::Settings;

/// The settings.
#[component]
pub fn SettingsScreen(
    set_screen: WriteSignal<Screen>,
    settings: ReadSignal<Settings>,
    set_settings: WriteSignal<Settings>,
) -> impl IntoView {
    // One closure per checkbox: the update runs synchronously, so the value
    // read back afterwards is the saved state.
    let toggle_pinyin = move |_| {
        set_settings.update(|value| value.show_pinyin = !value.show_pinyin);
        settings.get_untracked().save();
    };
    let toggle_definition = move |_| {
        set_settings.update(|value| value.show_definition = !value.show_definition);
        settings.get_untracked().save();
    };

    view! {
        <div class="screen">
            <Header title="Settings" set_screen />
            <div class="settings">
                <label>
                    <input
                        type="checkbox"
                        prop:checked=move || settings.get().show_pinyin
                        on:change=toggle_pinyin
                    />
                    " Show pinyin"
                </label>
                <label>
                    <input
                        type="checkbox"
                        prop:checked=move || settings.get().show_definition
                        on:change=toggle_definition
                    />
                    " Show definition"
                </label>
                <p class="hint">
                    "A checkbox off hides that side of the card: for the side you want to \
                     guess from memory, not read."
                </p>
            </div>
        </div>
    }
}
