//! Live events: all of them, and the way back after every kind of break.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a test ends where something is wrong")]

mod common;

use std::time::Duration;

use blance_client::{Account, Kind, Limits, LiveItem};
use blance_shapes::{ApiError, Code, Live};
use common::facts::{self, TOKEN};
use common::{EVIL, Stand, assert_safe, cut, error, hang, http, http_with, secret, text};

const LIVE: &str = "GET /api/v1/live";
const EVENTS: &str = "text/event-stream";

/// `event: <name>` with the fields as data.
fn frame(event: &Live) -> String {
    let mut fields = serde_json::to_value(event).unwrap();
    fields.as_object_mut().unwrap().remove("event");
    format!("event: {}\ndata: {fields}\n\n", event.name())
}

fn account(stand: &Stand, http: &blance_client::Http) -> Account {
    Account::new(http, &stand.origin(), secret(TOKEN))
}

#[tokio::test]
async fn every_event_is_understood_and_unknown_ones_are_passed_over() {
    let (stand, (http, ..)) = (Stand::new().await, http());
    let mut body =
        "retry: 1000\n\n: hello\n\nevent: mood\ndata: {\"value\": 1}\n\nevent: balance\ndata: nonsense\n\n".to_owned();
    let wanted = facts::live("bad");
    body.extend(wanted.iter().map(frame));
    stand.on(LIVE, move |_| hang(EVENTS, body.clone()));
    let mut live = account(&stand, &http).live();
    assert_eq!(live.next().await.unwrap(), LiveItem::Connected);
    for wanted in wanted {
        let name = wanted.name();
        assert_eq!(live.next().await.unwrap(), LiveItem::Event(Box::new(wanted)), "{name}");
    }
    let seen = &stand.seen(LIVE)[0];
    assert_eq!((seen.header("accept"), seen.header("authorization")), (EVENTS, &*format!("Bearer {TOKEN}")));
}

#[tokio::test]
async fn a_stream_with_the_name_inside_the_data_is_understood_too() {
    let (stand, (http, ..)) = (Stand::new().await, http());
    let event = Live::Balance { balance: facts::balance() };
    let body = format!("data: {}\n\n", serde_json::to_string(&event).unwrap());
    stand.on(LIVE, move |_| hang(EVENTS, body.clone()));
    let mut live = account(&stand, &http).live();
    live.next().await.unwrap();
    assert_eq!(live.next().await.unwrap(), LiveItem::Event(Box::new(event)));
}

#[tokio::test]
async fn it_connects_again_after_the_usual_end_and_after_a_break() {
    let (stand, (http, pause, _)) = (Stand::new().await, http());
    let one = frame(&Live::Resync);
    let with_retry = format!("retry: 1000\n\n{one}");
    stand.once(LIVE, move |_| text(200, EVENTS, with_retry.clone()));
    stand.once(LIVE, |_| cut(EVENTS, "event: balance\ndata: {\"balance\":"));
    stand.once(LIVE, |_| error(&ApiError::new(Code::Busy).after(20)));
    stand.once(LIVE, |_| text(503, "text/html", "<html></html>"));
    stand.on(LIVE, move |_| hang(EVENTS, one.clone()));
    let mut live = account(&stand, &http).live();
    let mut waits = Vec::new();
    let mut events = 0;
    while events < 2 {
        match live.next().await.unwrap() {
            LiveItem::Connected => {}
            LiveItem::Event(event) => {
                assert_eq!(*event, Live::Resync);
                events += 1;
            }
            LiveItem::Waiting(time) => waits.push(time),
        }
    }
    assert_eq!(waits, pause.taken(), "it waited as it said");
    assert_eq!(waits.len(), 4);
    let near =
        |time: Duration, wanted: u64| time.as_millis() >= wanted.into() && time.as_millis() <= (wanted * 5 / 4).into();
    // The server's own time after a good connection, its own time again after an error, then growing.
    assert!(near(waits[0], 1000) && near(waits[1], 1000), "{waits:?}");
    assert_eq!(waits[2], Duration::from_secs(20));
    assert!(near(waits[3], 4000), "{waits:?}");
}

#[tokio::test]
async fn silence_means_that_the_connection_is_dead() {
    let limits = Limits { live_silence: Duration::from_millis(50), ..Limits::default() };
    let (stand, (http, ..)) = (Stand::new().await, http_with(limits));
    stand.on(LIVE, |_| hang(EVENTS, ": hello\n\n"));
    let mut live = account(&stand, &http).live();
    assert_eq!(live.next().await.unwrap(), LiveItem::Connected);
    assert!(matches!(live.next().await.unwrap(), LiveItem::Waiting(_)));
    assert_eq!(live.next().await.unwrap(), LiveItem::Connected);
}

#[tokio::test]
async fn a_sign_in_that_was_ended_ends_the_stream() {
    let (stand, (http, ..)) = (Stand::new().await, http());
    stand.on(LIVE, |_| error(&ApiError::new(Code::TokenInvalid)));
    let mut live = account(&stand, &http).live();
    let ended = live.next().await.unwrap_err();
    assert!(ended.signed_out() && ended.kind() == Kind::SignIn);
    stand.on(LIVE, |_| text(200, "text/html", "<html>"));
    assert!(live.next().await.is_err());
}

#[tokio::test]
async fn events_cannot_steer_a_terminal_and_a_giant_one_means_load_again() {
    let (stand, (http, ..)) = (Stand::new().await, http());
    let evil: Vec<Live> = facts::live(EVIL);
    let mut body: String = evil.iter().map(frame).collect();
    body.push_str(&format!("event: balance\ndata: {}\n\n", "x".repeat(2_000_000)));
    stand.on(LIVE, move |_| hang(EVENTS, body.clone()));
    let mut live = account(&stand, &http).live();
    live.next().await.unwrap();
    let mut shown = Vec::new();
    for _ in &evil {
        shown.push(live.next().await.unwrap());
    }
    assert_safe(&shown);
    assert_eq!(live.next().await.unwrap(), LiveItem::Event(Box::new(Live::Resync)));
}
