use std::time::Duration;

use blance_common::Secret;

use crate::http::{Ask, Http};
use crate::settings::Contacts;
use crate::trouble::{Result, Trouble};

/// Longest message that Telegram takes, with some room.
const MOST: usize = 3900;

/// Writes to the operators' group. `Ok(false)` when no group is set.
pub fn telegram(http: &dyn Http, contacts: &Contacts, text: &str) -> Result<bool> {
    let Some((token, chat)) = &contacts.telegram else { return Ok(false) };
    let text: String = text.chars().take(MOST).collect();
    let body = serde_json::json!({ "chat_id": chat, "text": text, "link_preview_options": { "is_disabled": true } });
    let url = format!("https://api.telegram.org/bot{}/sendMessage", token.expose());
    let answer = http.send(&Ask::post(url, "application/json", body.to_string()).within(Duration::from_secs(20)))?;
    if answer.status == 200 {
        return Ok(true);
    }
    let json = answer.json();
    let why = json.get("description").and_then(serde_json::Value::as_str).unwrap_or("no reason given");
    Err(Trouble::new(format!("Telegram refused the message ({}): {why}", answer.status))
        .next("Compare TG_OPS_BOT_TOKEN and TG_OPS_CHAT_ID in .env, and check that the bot is in the group"))
}

/// Tells an outside monitor that this went well. It raises the alarm when the calls stop.
pub fn heartbeat(http: &dyn Http, url: Option<&Secret<String>>) -> Result<bool> {
    let Some(url) = url else { return Ok(false) };
    let answer = http.send(&Ask::get(url.expose().as_str()).following())?;
    if (200..300).contains(&answer.status) {
        Ok(true)
    } else {
        Err(Trouble::new(format!("The heartbeat address answered {}.", answer.status)))
    }
}
