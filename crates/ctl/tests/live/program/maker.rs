//! Plays the maker of a model for the real server: Anthropic's format, one word every 100 ms.

use std::convert::Infallible;
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use serde_json::{Value, json};
use tokio::net::TcpListener;

use crate::Failure;

pub async fn run(at: &str) -> Result<(), Failure> {
    let listener = TcpListener::bind(at).await?;
    axum::serve(listener, Router::new().route("/v1/messages", post(answer))).await?;
    Ok(())
}

fn message(content: &Value, stop: Option<&str>) -> Value {
    json!({
        "id": "msg_live", "type": "message", "role": "assistant", "model": "small-1", "content": content, "stop_reason": stop,
        "stop_sequence": null, "usage": { "input_tokens": 9, "output_tokens": 3 }
    })
}

/// The question is a number: how many words are wanted.
async fn answer(axum::Json(asked): axum::Json<Value>) -> Response {
    if asked["stream"] != true {
        let text = message(&json!([{ "type": "text", "text": "a word" }]), Some("end_turn")).to_string();
        return ([(header::CONTENT_TYPE, "application/json")], text).into_response();
    }
    let content = &asked["messages"][0]["content"];
    let words =
        content.as_str().or_else(|| content[0]["text"].as_str()).and_then(|text| text.parse().ok()).unwrap_or(8_u64);
    let (give, take) = tokio::sync::mpsc::channel::<Result<Bytes, Infallible>>(4);
    tokio::spawn(async move {
        let send = async |event: Value| {
            let text = format!("event: {}\ndata: {event}\n\n", event["type"].as_str().unwrap_or_default());
            give.send(Ok(text.into())).await.is_ok()
        };
        send(json!({ "type": "message_start", "message": message(&json!([]), None) })).await;
        send(json!({ "type": "content_block_start", "index": 0, "content_block": { "type": "text", "text": "" } }))
            .await;
        for _ in 0..words {
            if !send(json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "text_delta", "text": "word " } })).await {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        send(json!({ "type": "content_block_stop", "index": 0 })).await;
        let usage = json!({ "output_tokens": words });
        send(json!({ "type": "message_delta", "delta": { "stop_reason": "end_turn", "stop_sequence": null }, "usage": usage })).await;
        send(json!({ "type": "message_stop" })).await;
    });
    let body = Body::from_stream(tokio_stream::wrappers::ReceiverStream::new(take));
    ([(header::CONTENT_TYPE, "text/event-stream")], body).into_response()
}
