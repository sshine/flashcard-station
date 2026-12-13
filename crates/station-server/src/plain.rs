//! The plain answer a public route gives when it cannot serve: a small HTML
//! page with a status, no script, no links, and nothing that could be mistaken
//! for a login.
//!
//! The device flow and the recited agent URLs answer here rather than
//! redirecting, so a stranger — or a language model that cannot follow a
//! redirect chain — learns what happened: the code expired, the phrase is
//! gone, or this is not a page that exists.

use axum::{
    http::StatusCode,
    response::{Html, IntoResponse, Response},
};
use maud::{PreEscaped, html};

/// One error page, with the status that says the same thing as the words.
pub fn page(status: StatusCode, title: &str, message: &str) -> Response {
    let body = html! {
        (PreEscaped("<!DOCTYPE html>"))
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                meta name="robots" content="noindex";
                title { (title) }
                style {
                    (PreEscaped(
                        ":root{color-scheme:light dark}\
                         body{margin:0;min-height:100vh;display:grid;place-items:center;\
                         font-family:system-ui,sans-serif}\
                         main{max-width:34rem;padding:2rem}\
                         h1{font-size:1.4rem;margin:0 0 1rem}\
                         p{line-height:1.6}"
                    ))
                }
            }
            body {
                main {
                    h1 { (title) }
                    p { (message) }
                }
            }
        }
    };
    (status, Html(body.into_string())).into_response()
}
