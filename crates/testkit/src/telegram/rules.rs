//! What the Bot API allows, read from its documentation (version 10.5).

use serde_json::{Map, Value};

const TEXT: usize = 4_096;
const CAPTION: usize = 1_024;
const RICH_TEXT: usize = 32_768;
const RICH_BLOCKS: usize = 500;

/// The fields of the methods a bot of ours may use. `None`: the stand-in does not know the method.
fn known(method: &str) -> Option<&'static [&'static str]> {
    Some(match method {
        "getMe" | "getWebhookInfo" => &[],
        "getUpdates" => &["offset", "limit", "timeout", "allowed_updates"],
        "deleteWebhook" => &["drop_pending_updates"],
        "setMyCommands" => &["commands", "scope", "language_code"],
        "deleteMyCommands" => &["scope", "language_code"],
        "setMyName" => &["name", "language_code"],
        "setMyDescription" => &["description", "language_code"],
        "setMyShortDescription" => &["short_description", "language_code"],
        "setMySettings" => {
            &["can_join_groups", "supports_inline_queries", "supports_guest_queries", "can_connect_to_business"]
        }
        "sendMessage" => &[
            "chat_id",
            "text",
            "parse_mode",
            "entities",
            "link_preview_options",
            "disable_notification",
            "protect_content",
            "reply_parameters",
            "reply_markup",
        ],
        "sendMessageDraft" => &["chat_id", "draft_id", "text", "parse_mode", "entities", "can_stop", "keep_on_stop"],
        "sendRichMessage" => {
            &["chat_id", "rich_message", "disable_notification", "protect_content", "reply_parameters", "reply_markup"]
        }
        "sendRichMessageDraft" => &["chat_id", "draft_id", "rich_message", "can_stop", "keep_on_stop"],
        "sendPhoto" | "sendDocument" => &[
            "chat_id",
            "photo",
            "document",
            "caption",
            "parse_mode",
            "caption_entities",
            "disable_notification",
            "protect_content",
            "reply_parameters",
            "reply_markup",
        ],
        "editMessageText" => &[
            "chat_id",
            "message_id",
            "text",
            "rich_message",
            "parse_mode",
            "entities",
            "link_preview_options",
            "reply_markup",
        ],
        "editMessageCaption" => &["chat_id", "message_id", "caption", "parse_mode", "caption_entities", "reply_markup"],
        "editMessageReplyMarkup" => &["chat_id", "message_id", "reply_markup"],
        "editMessageMedia" => &["chat_id", "message_id", "media", "photo", "reply_markup"],
        "leaveChat" => &["chat_id"],
        "deleteMessage" => &["chat_id", "message_id"],
        "sendChatAction" => &["chat_id", "action"],
        "answerCallbackQuery" => &["callback_query_id", "text", "show_alert", "url", "cache_time"],
        "getFile" => &["file_id"],
        _ => return None,
    })
}

/// Refuses what the documentation does not allow, with the status and the words of the real service.
pub(super) fn check(method: &str, body: &Value) -> Result<(), (u16, String)> {
    let bad = |text: String| Err((400, format!("Bad Request: {text}")));
    let Some(known) = known(method) else { return Err((404, "Not Found".to_owned())) };
    if let Some(field) = body.as_object().and_then(|fields| fields.keys().find(|key| !known.contains(&key.as_str()))) {
        return bad(format!("the stand-in knows no field {field} in {method}"));
    }
    if known.contains(&"chat_id") && !body["chat_id"].is_i64() {
        return bad("chat_id must be a number".to_owned());
    }
    if method.ends_with("Draft") && body["draft_id"].as_i64().unwrap_or(0) == 0 {
        return bad("draft_id must be non-zero".to_owned());
    }
    let rich = method.contains("Rich") || body.get("rich_message").is_some();
    if rich {
        rich_message(&body["rich_message"], method.ends_with("Draft")).or_else(bad)?;
    } else if known.contains(&"text") && method != "answerCallbackQuery" {
        length(&body["text"], TEXT, "message text is empty", "message is too long").or_else(bad)?;
    }
    if let Some(caption) = body.get("caption") {
        length(caption, CAPTION, "message caption is empty", "message caption is too long").or_else(bad)?;
    }
    if method == "editMessageMedia" {
        let media = &body["media"];
        if media["type"] != "photo" || !media["media"].as_str().is_some_and(|m| m.starts_with("attach://")) {
            return bad("wrong type of the media".to_owned());
        }
        if media.get("caption").is_some() {
            length(&media["caption"], CAPTION, "message caption is empty", "message caption is too long")
                .or_else(bad)?;
        }
    }
    if method == "answerCallbackQuery" && characters(&body["text"]) > 200 {
        return bad("MESSAGE_TOO_LONG".to_owned());
    }
    if method == "setMyCommands" {
        commands(&body["commands"]).or_else(bad)?;
    }
    keyboard(&body["reply_markup"]).or_else(bad)
}

fn characters(value: &Value) -> usize {
    value.as_str().map_or(0, |text| text.chars().count())
}

fn length(value: &Value, most: usize, empty: &str, long: &str) -> Result<(), String> {
    match value.as_str().map(|text| (text.trim().is_empty(), text.chars().count())) {
        None | Some((true, _)) => Err(empty.to_owned()),
        Some((_, count)) if count > most => Err(long.to_owned()),
        Some(_) => Ok(()),
    }
}

fn commands(list: &Value) -> Result<(), String> {
    for command in list.as_array().ok_or("commands must be a list")? {
        let (name, text) = (command["command"].as_str().unwrap_or_default(), characters(&command["description"]));
        let plain = name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
        if name.is_empty() || name.len() > 32 || !plain {
            return Err("BOT_COMMAND_INVALID".to_owned());
        }
        if text == 0 || text > 256 {
            return Err("BOT_COMMAND_DESCRIPTION_INVALID".to_owned());
        }
    }
    Ok(())
}

/// Every button needs words and exactly one thing it does.
fn keyboard(markup: &Value) -> Result<(), String> {
    for button in markup["inline_keyboard"].as_array().into_iter().flatten().filter_map(Value::as_array).flatten() {
        if characters(&button["text"]) == 0 {
            return Err("inline keyboard button text is empty".to_owned());
        }
        if let Some(data) = button.get("callback_data") {
            let bytes = data.as_str().map_or(0, str::len);
            if bytes == 0 || bytes > 64 {
                return Err("BUTTON_DATA_INVALID".to_owned());
            }
        } else if button.get("url").is_none() {
            return Err("inline keyboard button must do something".to_owned());
        }
    }
    Ok(())
}

fn rich_message(rich: &Value, draft: bool) -> Result<(), String> {
    if ["html", "markdown", "blocks"].iter().filter(|kind| !rich[**kind].is_null()).count() != 1 {
        return Err("exactly one of html, markdown and blocks must be given".to_owned());
    }
    let mut size = (0, 0);
    measure(&rich["blocks"], &mut size);
    size.0 += characters(&rich["html"]) + characters(&rich["markdown"]);
    if size.0 == 0 {
        return Err("message text is empty".to_owned());
    }
    if size.0 > RICH_TEXT || size.1 > RICH_BLOCKS {
        return Err("rich message is too long".to_owned());
    }
    if !draft && has_thinking(rich) {
        return Err("thinking blocks are only allowed in drafts".to_owned());
    }
    Ok(())
}

fn has_thinking(value: &Value) -> bool {
    match value {
        Value::Array(items) => items.iter().any(has_thinking),
        Value::Object(fields) => {
            fields.get("type").is_some_and(|t| t == "thinking") || fields.values().any(has_thinking)
        }
        _ => false,
    }
}

/// Counts characters and blocks. Names of kinds, addresses and languages are not text.
fn measure(value: &Value, size: &mut (usize, usize)) {
    const BLOCKS: [&str; 7] = ["paragraph", "pre", "heading", "list", "table", "divider", "blockquote"];
    let is_block = |fields: &Map<String, Value>| {
        fields.contains_key("blocks")
            || fields.get("type").and_then(Value::as_str).is_some_and(|kind| BLOCKS.contains(&kind))
    };
    match value {
        Value::Array(items) => items.iter().for_each(|item| measure(item, size)),
        Value::Object(fields) => {
            size.1 += usize::from(is_block(fields));
            for (_, inner) in fields.iter().filter(|(key, _)| !matches!(key.as_str(), "type" | "url" | "language")) {
                measure(inner, size);
            }
        }
        Value::String(text) => size.0 += text.chars().count(),
        _ => {}
    }
}
