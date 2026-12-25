//! Account: who somebody is here and how it is protected; every page of 50-web.md 3, last lines (PAR-104, PAR-105).

mod courses;
mod data;
mod email;
mod notices;
mod password;
mod profile;
mod programs;
mod second;
mod sessions;
mod telegram;
mod tokens;

use blance_common::Country;
use blance_ui::Section;
use serde::{Deserialize, Serialize};

use crate::base::{Console, Pages, Shell, Who as _};

/// How young the confirmation has to be for everything that changes who can get in.
const MINUTES: u64 = 15;

/// Where all of them begin and end.
const HOME: &str = "/app/account";

pub(crate) fn pages() -> Pages {
    Pages::new()
        .get("/app/account", profile::page)
        .post("/app/account", profile::save)
        .post("/app/account/theme", profile::theme)
        .get("/app/account/email", email::page)
        .post("/app/account/email", email::address)
        .post("/app/account/email/code", email::code)
        .get("/app/account/password", password::page)
        .post("/app/account/password", password::change)
        .get("/app/account/2fa", second::page)
        .post("/app/account/2fa/start", second::start)
        .post_once("/app/account/2fa/finish", second::finish)
        .post_once("/app/account/2fa/codes", second::new_codes)
        .post("/app/account/2fa/stop", second::stop)
        .get("/app/account/sessions", sessions::page)
        .post("/app/account/sessions/others", sessions::end_others)
        .post("/app/account/sessions/{id}/end", sessions::end)
        .get("/app/account/devices", programs::page)
        .get("/app/account/devices/{id}/remove", programs::ask)
        .post("/app/account/devices/{id}/remove", programs::remove)
        .post("/app/account/devices/{id}/stop", programs::stop_keys)
        .post("/app/account/devices/{id}/deny", programs::deny)
        .get("/app/account/tokens", tokens::page)
        .post_once("/app/account/tokens", tokens::create)
        .get("/app/account/tokens/{id}/remove", tokens::ask)
        .post("/app/account/tokens/{id}/remove", tokens::remove)
        .post("/app/account/tokens/{id}/stop", tokens::stop_keys)
        .get("/app/account/telegram", telegram::page)
        .post_once("/app/account/telegram", telegram::offer)
        .post("/app/account/telegram/{id}/allow", telegram::allow)
        .post("/app/account/telegram/{id}/refuse", telegram::refuse)
        .get("/app/account/telegram/{id}/remove", telegram::ask)
        .post("/app/account/telegram/{id}/remove", telegram::remove)
        .get("/app/account/notices", notices::page)
        .post("/app/account/notices", notices::save)
        .get("/app/account/export", data::page)
        .get("/app/account/export.zip", data::file)
        .post("/app/account/export", data::ask)
        .get("/app/account/close", data::close_page)
        .post_once("/app/account/close", data::close)
}

/// A page of this area.
fn shell(who: &Console, title: &str) -> Shell {
    who.page(title).section(Section::Account)
}

/// A row of a menu.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct Choice {
    value: String,
    name: String,
}

/// `?another`: the first step again, although the second one waits.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Step {
    another: Option<String>,
}

fn country(country: Option<Country>) -> Option<&'static str> {
    country.map(blance_accounts::countries::name)
}
