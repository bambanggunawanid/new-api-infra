//! The bot's own door (60-clients.md 11). Only the bot reaches the listener, and it shows its token with every call. It names
//! the person by the number that Telegram gave; which account that is, and what works, is asked every time.
//!
//! A server without the jobs answers only `/internal/ready` and refuses everything else with 503 `busy`, before it does anything: so
//! the bot moves to the other server during a deploy and asks that one instead.

mod chat;
mod notices;
mod people;

use axum::http::Method;

use crate::door::{CHAT, PRESS};
use crate::table::{Need, Route};

/// Tells the bot which server to talk to.
pub(crate) const READY: &str = "/internal/ready";

/// Every address of the internal listener.
pub fn routes() -> Vec<Route> {
    const PERSON: &str = "/internal/telegram/users/{person}";
    let press = Some(PRESS);
    vec![
        Route::new(Method::GET, READY, Need::Bot, None, people::ready),
        Route::new(Method::POST, "/internal/telegram/bot", Need::Bot, None, people::hello),
        Route::new(Method::POST, "/internal/telegram/links/check", Need::Bot, None, people::check),
        Route::new(Method::POST, "/internal/telegram/links", Need::Bot, None, people::claim),
        Route::new(Method::GET, PERSON, Need::Bot, press, people::user),
        Route::new(Method::PATCH, PERSON, Need::Bot, press, people::change),
        Route::new(Method::DELETE, PERSON, Need::Bot, press, people::leave),
        Route::new(Method::POST, "/internal/telegram/users/{person}/back", Need::Bot, press, people::is_back),
        Route::new(Method::GET, "/internal/telegram/users/{person}/balance", Need::Bot, press, people::balance),
        Route::new(Method::GET, "/internal/telegram/users/{person}/floor", Need::Bot, press, people::floor),
        Route::new(Method::GET, "/internal/telegram/users/{person}/usage", Need::Bot, press, people::usage),
        Route::new(Method::GET, "/internal/telegram/users/{person}/models", Need::Bot, press, people::models),
        Route::new(Method::GET, "/internal/telegram/users/{person}/keys", Need::Bot, press, people::keys),
        Route::new(Method::POST, "/internal/telegram/users/{person}/keys/{id}/pause", Need::Bot, press, people::pause),
        Route::new(
            Method::POST,
            "/internal/telegram/users/{person}/keys/{id}/resume",
            Need::Bot,
            press,
            people::resume,
        ),
        Route::new(Method::GET, "/internal/telegram/users/{person}/requests/{id}", Need::Bot, press, people::receipt),
        Route::new(Method::GET, "/internal/telegram/outbox", Need::Bot, None, notices::wait),
        Route::new(Method::POST, "/internal/telegram/outbox/ack", Need::Bot, None, notices::acknowledge),
        Route::new(Method::POST, "/v1/messages", Need::Bot, Some(CHAT), chat::ask),
        Route::new(Method::GET, "/v1/models", Need::Bot, press, chat::models),
    ]
}
