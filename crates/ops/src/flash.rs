//! One message after an action, sealed in a cookie, read once.

use blance_common::Ms;
use blance_ui::Flash;
use blance_vault::{Purpose, Vault};
use data_encoding::BASE64URL_NOPAD;
use http::HeaderMap;
use serde::{Deserialize, Serialize};

const NAME: &str = "__Host-flash";
const PLACE: &str = "flash|ops";
/// A cookie may have 4 KB; what a provider answers can be longer.
const MOST: usize = 700;

#[derive(Serialize, Deserialize)]
struct Kept {
    at: i64,
    ok: bool,
    text: String,
}

/// The value of a cookie in a request.
pub(crate) fn cookie<'h>(headers: &'h HeaderMap, name: &str) -> Option<&'h str> {
    headers
        .get_all(http::header::COOKIE)
        .iter()
        .filter_map(|line| line.to_str().ok())
        .flat_map(|line| line.split(';'))
        .find_map(|pair| pair.trim().strip_prefix(name)?.strip_prefix('='))
}

/// The `Set-Cookie` that carries the message to the next page. `None` when it cannot be sealed: then nothing is said.
pub(crate) fn set(vault: &Vault, now: Ms, flash: &Flash) -> Option<String> {
    let text = flash.text.chars().take(MOST).collect();
    let kept = serde_json::to_vec(&Kept { at: now.get(), ok: flash.ok, text }).ok()?;
    let sealed = vault.seal(Purpose::Customer, PLACE, &kept).ok()?;
    let value = BASE64URL_NOPAD.encode(&sealed);
    Some(format!("{NAME}={value}; Max-Age=60; Path=/; Secure; HttpOnly; SameSite=Strict"))
}

/// The message in a request, when it is ours and not older than a minute.
pub(crate) fn read(vault: &Vault, now: Ms, headers: &HeaderMap) -> Option<Flash> {
    let sealed = BASE64URL_NOPAD.decode(cookie(headers, NAME)?.as_bytes()).ok()?;
    let plain = vault.open_value(Purpose::Customer, PLACE, &sealed).ok()?;
    let kept: Kept = serde_json::from_slice(plain.expose()).ok()?;
    (now.since(Ms::new(kept.at)).as_secs() < 60).then_some(Flash { ok: kept.ok, text: kept.text })
}

pub(crate) fn clear() -> String {
    format!("{NAME}=; Max-Age=0; Path=/; Secure; HttpOnly; SameSite=Strict")
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use blance_vault::{DataKey, Master, Masters};

    use super::*;

    #[test]
    fn a_message_is_only_ours_and_only_for_a_minute() {
        let masters = Masters::new(Master::new(1, [1; 32]), Vec::new());
        let vault = Vault::open(&DataKey::first_set(&masters), &masters).unwrap();
        let now = Ms::new(1_798_000_000_000);
        let set = set(&vault, now, &Flash { ok: true, text: "Rp 5 added; to budi.".to_owned() }).unwrap();
        let back = |value: &str| HeaderMap::from_iter([(http::header::COOKIE, value.parse().unwrap())]);
        let sent = back(&format!("theme=dark; {}", set.split(';').next().unwrap()));
        assert_eq!(read(&vault, now, &sent).unwrap().text, "Rp 5 added; to budi.");
        assert!(read(&vault, now.plus(Duration::from_secs(60)), &sent).is_none());
        assert!(read(&vault, now, &back("__Host-flash=abcd")).is_none());
        assert_eq!(cookie(&sent, "theme"), Some("dark"));
        assert_eq!(cookie(&back("my__Host-flash=x"), NAME), None);
    }
}
