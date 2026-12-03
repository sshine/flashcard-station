//! One browser sleep, shared by the screens that pace themselves: the paste
//! screen's wait ticker and the training screen's flip animation.

/// Sleeps for `ms` on the page's own timer. Nothing here spins: the future
/// resolves from a `setTimeout` the browser owns.
pub async fn sleep_ms(ms: i32) {
    let elapsed = js_sys::Promise::new(&mut |resolve, _| {
        if let Some(window) = web_sys::window() {
            let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms);
        }
    });
    let _ = wasm_bindgen_futures::JsFuture::from(elapsed).await;
}
