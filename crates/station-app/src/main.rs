//! The mount point: what runs when the wasm module boots.

mod api;
mod app;
mod progress;
mod screens;
mod settings;
mod theme;
mod timer;

fn main() {
    console_error_panic_hook::set_once();
    theme::init();
    leptos::mount::mount_to_body(app::App);
}
