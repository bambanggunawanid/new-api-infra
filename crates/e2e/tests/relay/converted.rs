//! Chat programs with Claude models, and Claude Code with OpenAI models: text, tools, pictures and PDF files, as a stream
//! and in one piece (E17).

use blance_e2e::{Told, chat, messages, streamed, with};
use blance_testkit::recorded::{CLAUDE_CODE, Recorded};
use blance_testkit::{Answer, ApiError, Endpoint};
use serde_json::{Value, json};

use crate::{CHAT, MESSAGES, RP, Shop, gpt};

const PICTURE: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC";
const PDF: &str = "JVBERi0xLjQK";
const INPUT: &str = r#"{"zone":"WIB","city":"Jakarta"}"#;

fn weather() -> Value {
    json!({"type": "object", "properties": {"zone": {"type": "string"}, "city": {"type": "string"}}, "required": ["city"]})
}

/// Text, input of the tool, reason to stop, output tokens, whatever the format and whether it was a stream.
fn heard(told: &Told, is_chat: bool, stream: bool) -> (String, String, String, i64) {
    let words = |values: Vec<Value>| values.iter().filter_map(Value::as_str).collect::<String>();
    let of = |event: &Value, path: &str| event.pointer(path).cloned().unwrap_or(Value::Null);
    if stream {
        let events: Vec<Value> = told.events().into_iter().map(|(_, event)| event).collect();
        let all = |path: &str| words(events.iter().map(|event| of(event, path)).collect());
        let number = |path: &str| events.iter().rev().find_map(|event| of(event, path).as_i64()).unwrap();
        return if is_chat {
            let input = all("/choices/0/delta/tool_calls/0/function/arguments");
            (
                all("/choices/0/delta/content"),
                input,
                all("/choices/0/finish_reason"),
                number("/usage/completion_tokens"),
            )
        } else {
            let input = all("/delta/partial_json");
            (all("/delta/text"), input, all("/delta/stop_reason"), number("/usage/output_tokens"))
        };
    }
    let answer = told.json();
    let text = |path: &str| of(&answer, path).as_str().unwrap_or_default().to_owned();
    if is_chat {
        let input = text("/choices/0/message/tool_calls/0/function/arguments");
        let output = answer["usage"]["completion_tokens"].as_i64().unwrap();
        return (text("/choices/0/message/content"), input, text("/choices/0/finish_reason"), output);
    }
    let parts = answer["content"].as_array().unwrap();
    let part = |kind: &str| parts.iter().find(|part| part["type"] == kind).cloned().unwrap_or(Value::Null);
    let output = answer["usage"]["output_tokens"].as_i64().unwrap();
    let said = part("text")["text"].as_str().unwrap_or_default().to_owned();
    (said, part("tool_use")["input"].to_string(), text("/stop_reason"), output)
}

#[tokio::test]
async fn e17_text_tools_and_pictures_are_converted_both_ways_as_a_stream_and_in_one_piece() {
    let shop = Shop::open().await;
    let address = format!("data:image/png;base64,{PICTURE}");
    let asked = json!([
        {"role": "system", "content": "Be brief."},
        {"role": "user", "content": [
            {"type": "text", "text": "Apa ini?"}, {"type": "image_url", "image_url": {"url": address}},
        ]},
    ]);
    let tool = json!([{"type": "function", "function": {"name": "weather", "parameters": weather()}}]);
    let from_chat = with(with(chat("x"), "messages", asked), "tools", tool);
    let source = json!({"type": "base64", "media_type": "image/png", "data": PICTURE});
    let asked = json!([{"role": "user", "content": [
        {"type": "text", "text": "Apa ini?"}, {"type": "image", "source": source},
    ]}]);
    let tool = json!([{"name": "weather", "input_schema": weather()}]);
    let from_messages = gpt(with(with(messages("x"), "messages", asked), "tools", tool));

    for (path, body, to, end) in
        [(CHAT, from_chat, MESSAGES, "tool_calls"), (MESSAGES, from_messages, "/v1/responses", "tool_use")]
    {
        for stream in [false, true] {
            shop.maker().next(Answer::text("satu dua ").and_tool("weather", INPUT).think(30));
            let mut body = if stream { streamed(body.clone()) } else { body.clone() };
            if stream && path == CHAT {
                body["stream_options"] = json!({"include_usage": true});
            }
            let told = shop.ask(path, &body).await;
            assert_eq!((told.status, told.broken), (200, false), "{}", told.text);
            let call = shop.maker().last();
            assert_eq!(
                (call.path.as_str(), call.json()["stream"].as_bool()),
                (to, Some(true)),
                "always a stream there"
            );
            assert!(call.text().contains(PICTURE) && call.text().contains(&weather().to_string()), "{}", call.text());
            let (text, input, reason, output) = heard(&told, path == CHAT, stream);
            assert_eq!((text.trim(), input.as_str(), reason.as_str()), ("satu dua", INPUT, end), "{}", told.text);
            let row = shop.row(told.id()).await;
            assert_eq!((row.state.as_str(), row.output), ("ok", output), "{row:?}");
            assert!(row.output > 30 && row.cost == RP(row.input + row.output), "{row:?}");
        }
    }
    shop.is_clean().await;
}

#[tokio::test]
async fn e17_a_pdf_is_counted_by_the_provider_before_anything_is_held() {
    let shop = Shop::open().await;
    let file = json!({"type": "file", "file": {"filename": "a.pdf", "file_data": format!("data:application/pdf;base64,{PDF}")}});
    let source = json!({"type": "base64", "media_type": "application/pdf", "data": PDF});
    let document = json!({"type": "document", "source": source});
    let turn = |part: Value| json!([{"role": "user", "content": [part, {"type": "text", "text": "Apa ini?"}]}]);
    for (path, body, counter, model) in [
        (CHAT, with(chat("x"), "messages", turn(file)), Endpoint::CountTokens, MESSAGES),
        (MESSAGES, gpt(with(messages("x"), "messages", turn(document))), Endpoint::CountInput, "/v1/responses"),
    ] {
        for stream in [false, true] {
            shop.maker().next_for(counter.clone(), Answer::count(90_000));
            shop.maker().next(Answer::text("Sebuah faktur."));
            let told = shop.ask(path, &with(body.clone(), "stream", stream)).await;
            assert_eq!(told.status, 200, "{}", told.text);
            assert!(told.text.contains("faktur"), "{}", told.text);
            let call = shop.maker().last();
            assert!(call.path == model && call.text().contains(PDF), "{}", call.path);
            assert_eq!(
                shop.row(told.id()).await.hold_first,
                RP(94_500 + 1_024 + 100),
                "the count, 5 % more, and the frame"
            );
        }
        // Without a count nobody knows what it can cost, so it is not sent.
        let calls = shop.maker().paid_calls();
        shop.maker().next_for(counter, Answer::error(ApiError::internal()));
        assert_eq!(shop.ask(path, &body).await.refusal(), (503, "model_unavailable".to_owned()), "{path}");
        assert_eq!(shop.maker().paid_calls(), calls, "{path}");
    }
    shop.is_clean().await;
}

/// Every text that stands somewhere in a conversation.
fn all_texts(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(text) => out.push(text.clone()),
        Value::Array(parts) => parts.iter().for_each(|part| all_texts(part, out)),
        Value::Object(fields) => {
            for name in ["text", "content"] {
                fields.get(name).into_iter().for_each(|part| all_texts(part, out));
            }
        }
        _ => {}
    }
}

#[tokio::test]
async fn e17_the_recorded_request_of_claude_code_is_answered_by_an_openai_model() {
    let shop = Shop::with(async |stack, openai| {
        let new = stack.db.model_with("gpt-big", openai, |new| {
            new.max_output = 128_000;
            new.features.extend(["forced_tools", "json"].map(str::to_owned));
        });
        new.await;
    })
    .await;
    let said = Recorded::read(CLAUDE_CODE);
    let mut body = with(said.body.clone(), "model", "gpt-big");
    // What only Claude models have is told apart by the relay: it is named, or it is refused.
    let mut told = shop.ask(&said.path, &body).await;
    if told.status == 400 {
        body.as_object_mut().unwrap().shift_remove("safeguards");
        told = shop.ask(&said.path, &body).await;
    }
    assert_eq!(told.status, 200, "{}", told.text);
    assert_eq!(told.events().last().unwrap().0, "message_stop");
    let call = shop.maker().last();
    assert_eq!(call.path, "/v1/responses");
    let tools = |body: &Value| -> Vec<String> {
        body["tools"].as_array().unwrap().iter().map(|tool| tool["name"].as_str().unwrap().to_owned()).collect()
    };
    // Everything that was said arrives, in its order, and so do the instructions.
    let sent = call.text();
    let mut words = Vec::new();
    all_texts(&said.body["system"], &mut words);
    all_texts(&said.body["messages"], &mut words);
    assert!(words.len() >= 3, "{words:?}");
    let own_input = call.json();
    let mut arrived = Vec::new();
    all_texts(&own_input["instructions"], &mut arrived);
    all_texts(&own_input["input"], &mut arrived);
    for word in &words {
        assert!(arrived.iter().any(|text| text.contains(word.as_str())), "this did not arrive: {word}");
    }
    // Schemas are carried over as they were written: models fill in the fields in the order of the schema.
    for tool in said.body["tools"].as_array().unwrap() {
        if tool["name"] != "DeferredToolPlaceholder" {
            assert!(sent.contains(&tool["input_schema"].to_string()), "the schema of {}", tool["name"]);
        }
    }
    assert_eq!((call.json()["stream"].as_bool(), call.json()["model"].as_str()), (Some(true), Some("gpt-big")));
    assert_eq!(shop.row(told.id()).await.state, "ok");
    // All but the place-holder for tools that are loaded later, which only Claude models know.
    let mut own = tools(&said.body);
    own.retain(|name| name != "DeferredToolPlaceholder");
    assert_eq!(tools(&call.json()), own);
    shop.is_clean().await;
}
