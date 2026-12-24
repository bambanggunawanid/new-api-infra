//! What a bot tells Telegram about itself at every start. All of it can be told twice.

use serde::Deserialize;
use serde_json::{Value, json};

use crate::home::Home;
use crate::telegram::{Telegram, Trouble};
use crate::words::{self, Lang};

/// Asks Telegram for the bot's own name. Waits until it answers; `None`: the program stops.
pub async fn name_of(telegram: &Telegram, home: &Home, bot: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct Me {
        username: String,
    }
    let mut failures = 0_u32;
    while !home.stop.is_stopping() {
        match telegram.call::<Me>("getMe", &json!({})).await {
            Ok(me) => return Some(me.username),
            Err(trouble) => {
                failures += 1;
                if failures == 1 || failures.is_multiple_of(60) {
                    // 401: the token is wrong or was revoked.
                    tracing::error!(bot, error = %trouble, failures, "Telegram does not know this bot");
                }
                home.pause(home.times.pause).await;
            }
        }
    }
    None
}

/// The customers' bot: commands and description in both languages, private chats only.
pub async fn introduce(telegram: &Telegram, home: &Home, chat: bool) {
    // An address from earlier would keep `getUpdates` from working.
    tell(telegram, "deleteWebhook", &json!({})).await;
    tell(
        telegram,
        "setMySettings",
        &json!({"can_join_groups": false, "supports_inline_queries": false, "supports_guest_queries": false,
                "can_connect_to_business": false}),
    )
    .await;
    let brand = home.facts().brand;
    for lang in [Lang::En, Lang::Id] {
        let commands: Vec<Value> = words::commands(lang, chat)
            .into_iter()
            .map(|(name, about)| json!({"command": name, "description": about}))
            .collect();
        let about = words::description(lang, &brand);
        let with_language = |mut body: Value| {
            // Without a language it is for everybody who has none of their own.
            if lang == Lang::Id {
                body["language_code"] = "id".into();
            }
            body
        };
        tell(telegram, "setMyCommands", &with_language(json!({"commands": commands}))).await;
        tell(telegram, "setMyDescription", &with_language(json!({"description": about}))).await;
        tell(telegram, "setMyShortDescription", &with_language(json!({"short_description": about}))).await;
    }
}

/// The operators' bot has no commands and stays in its group.
pub async fn introduce_operators(telegram: &Telegram) {
    tell(telegram, "deleteWebhook", &json!({})).await;
    tell(telegram, "deleteMyCommands", &json!({})).await;
}

async fn tell(telegram: &Telegram, method: &str, body: &Value) {
    match telegram.call::<Value>(method, body).await {
        Ok(_) => {}
        Err(Trouble::TooMany(_)) => tracing::info!(method, "Telegram wants to hear this later"),
        // The bot works without it.
        Err(trouble) => tracing::warn!(method, error = %trouble, "Telegram did not take this"),
    }
}
