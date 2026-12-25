//! One message for the next page: a sealed cookie that lives for a minute and is read once.

use std::time::Duration;

use axum::http::HeaderValue;
use blance_common::Ms;
use blance_ui::Flash;
use blance_vault::Purpose;
use data_encoding::BASE64URL_NOPAD;
use serde::{Deserialize, Serialize};

use super::front::Front;

const COOKIE: &str = "__Host-flash";
const LIFE: Duration = Duration::from_secs(60);
/// Longer texts belong on a page. A browser keeps 4 KB per cookie.
const LONGEST: usize = 400;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Kept {
    at: Ms,
    ok: bool,
    text: String,
    /// What was changed, so that its row can be marked.
    changed: Option<String>,
}

impl Front {
    /// Keeps a message for the page that comes next.
    pub(super) fn keep_message(&self, ok: bool, text: &str, changed: Option<&str>) {
        let store = &self.web().store;
        let text = text.chars().take(LONGEST).collect();
        let kept = Kept { at: store.now(), ok, text, changed: changed.map(str::to_owned) };
        let sealed = serde_json::to_vec(&kept).ok().and_then(|plain| {
            let sealed = store.vault().seal(Purpose::Customer, COOKIE, &plain);
            sealed.inspect_err(|error| tracing::warn!(%error, "a message could not be sealed")).ok()
        });
        // Without the message the change is still made, and the page shows it.
        let Some(sealed) = sealed else { return };
        self.set(&format!("{COOKIE}={}; {}", BASE64URL_NOPAD.encode(&sealed), attributes(LIFE)));
    }

    /// The message that waits for this page.
    pub(super) fn read_message(&self) -> Option<Kept> {
        let store = &self.web().store;
        let sealed = BASE64URL_NOPAD.decode(self.cookie(COOKIE)?.as_bytes()).ok()?;
        let plain = store.vault().open_value(Purpose::Customer, COOKIE, &sealed).ok()?;
        let kept: Kept = serde_json::from_slice(plain.expose()).ok()?;
        (store.now().since(kept.at) < LIFE).then_some(kept)
    }

    /// The message for the page that is shown now. The browser forgets it with the same answer.
    pub(super) fn take_message(&self) -> Option<Flash> {
        self.cookie(COOKIE)?;
        self.set(&format!("{COOKIE}=; {}", attributes(Duration::ZERO)));
        self.read_message().map(|kept| Flash { ok: kept.ok, text: kept.text })
    }

    /// What the last action changed, for the mark on its row: whatever was given to [`Front::changed`].
    pub fn what_changed(&self) -> Option<String> {
        self.read_message()?.changed
    }

    /// Adds a cookie to the answer.
    pub(super) fn set(&self, cookie: &str) {
        if let Ok(mut value) = HeaderValue::from_str(cookie) {
            value.set_sensitive(true);
            self.add_cookie(value);
        }
    }
}

fn attributes(life: Duration) -> String {
    format!("Max-Age={}; Path=/; Secure; HttpOnly; SameSite=Lax", life.as_secs())
}
