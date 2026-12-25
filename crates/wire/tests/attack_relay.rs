//! Slow and broken providers, and what a client sees of them.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "helpers of tests may stop them")]

use blance_wire::error::{ApiError, Code, LastResponse, clean_body, error_frames};
use blance_wire::sse::Reader;
use blance_wire::tap::Tap;
use blance_wire::{Dialect, Endpoint, HideUsage};
use bytes::Bytes;

/// OpenRouter sends such comments while a model thinks. They keep the tunnel awake, which cuts after 125 s of silence.
#[test]
fn comments_of_the_provider_reach_the_client_at_once() {
    let mut hide = HideUsage::default();
    let mut tap = Tap::new(Endpoint::Chat, true);
    let mut out = Vec::new();
    for _ in 0..20 {
        let ping = Bytes::from_static(b": PROCESSING\n\n");
        tap.feed(&ping);
        out.extend_from_slice(&hide.push(&ping));
    }
    assert!(tap.between_events());
    assert_eq!(out.len(), 20 * 14, "20 comments came in, {} bytes went out", out.len());
}

#[test]
fn an_id_after_an_escaped_line_break_is_removed() {
    let body = br#"{"error":{"type":"invalid_request_error","message":"Not allowed for:\norg-AbCdEf123456GhIj\tproj_abc123DEF"}}"#;
    let clean = String::from_utf8(clean_body(body, "req_1").to_vec()).unwrap();
    assert!(!clean.contains("AbCdEf") && !clean.contains("abc123DEF"), "{clean}");
}

/// The provider breaks off inside a line. What was forwarded ends there, and the frames of core follow.
#[test]
fn the_last_error_can_be_read_when_the_provider_stopped_in_the_middle_of_a_line() {
    let error = ApiError::new(Code::ProviderUnreachable, "The provider had a problem.");
    let mut lost = Vec::new();
    for (dialect, half) in [
        (Dialect::Messages, "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"te"),
        (Dialect::Chat, "data: {\"choices\":[{\"delta\":{\"con"),
        (Dialect::Responses, "event: response.output_text.delta\ndata: {\"type\":\"response.output_te"),
    ] {
        let mut reader = Reader::new(1 << 20);
        reader.push(half.as_bytes());
        reader.push(&error_frames(dialect, &error, "req_1", &LastResponse::default()));
        reader.finish();
        let mut events = std::iter::from_fn(|| reader.next());
        // `Reader` joins the lines of one event with a line feed, as every client does.
        if !events.any(|e| {
            e.data.starts_with('{')
                && !e.data.contains('\n')
                && e.data.contains("had a problem")
                && !e.data.contains("data: ")
        }) {
            lost.push(dialect);
        }
    }
    assert!(lost.is_empty(), "the error is glued to the broken event: {lost:?}");
}
