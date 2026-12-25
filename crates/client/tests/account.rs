//! The account API: every call, exact errors, and what is sent a second time.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a test ends where something is wrong")]

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};

use blance_client::{Account, By, Error, Kind, RequestQuery, UsageQuery};
use blance_money::Micros;
use blance_shapes::{
    ApiError, CapPeriod, Code, Endpoint, KeyChange, KeyCreated, KeyState, KeySwitch, NewKey, Page, RequestState,
};
use common::facts::{self, TOKEN, key_id, request_id};
use common::{EVIL, Stand, assert_safe, cut, endless, error, http, json, secret, text};

fn account(stand: &Stand, http: &blance_client::Http) -> Account {
    Account::new(http, &stand.origin(), secret(TOKEN))
}

/// Answers every reading call with this text in every text field.
fn healthy(stand: &Stand, words: &'static str) {
    stand.on("GET /api/v1/me", move |_| json(200, &facts::me(words)));
    stand.on("GET /api/v1/balance", |_| json(200, &facts::balance()));
    stand.on("GET /api/v1/floor", move |_| json(200, &facts::floor(words)));
    stand.on("GET /api/v1/usage", move |_| json(200, &facts::usage(words)));
    stand.on("GET /api/v1/models", move |_| {
        json(200, &Page::whole(vec![facts::card("m", &[Endpoint::Messages], words)]))
    });
    stand.on("GET /api/v1/requests", move |_| {
        json(200, &Page::whole(vec![facts::row(facts::REQUEST, RequestState::Ok, words)]))
    });
    let one = format!("GET /api/v1/requests/{}", facts::REQUEST);
    stand.on(&one, |_| json(200, &facts::receipt(facts::REQUEST, RequestState::Ok)));
    stand.on("GET /api/v1/keys", move |_| json(200, &Page::whole(vec![facts::key(words)])));
    stand.on(&format!("GET /api/v1/keys/{}", key_id()), move |_| json(200, &facts::key(words)));
}

#[tokio::test]
async fn everything_can_be_read_with_the_right_address_and_token() {
    let (stand, (http, ..)) = (Stand::new().await, http());
    healthy(&stand, "bad");
    let account = account(&stand, &http);
    assert_eq!(account.me().await.unwrap(), facts::me("bad"));
    assert_eq!(account.balance().await.unwrap(), facts::balance());
    assert_eq!(account.floor(None).await.unwrap(), facts::floor("bad"));
    account.floor(Some(key_id())).await.unwrap();
    assert_eq!(account.models().await.unwrap()[0].id, "m");
    let query = UsageQuery { from: "2026-12-16".into(), to: "2026-12-23".into(), by: By::Model };
    assert_eq!(account.usage(&query).await.unwrap(), facts::usage("bad"));
    let query = RequestQuery { limit: Some(20), cursor: Some("a b&c".into()), only_failed: true };
    assert_eq!(account.requests(&query).await.unwrap().data.len(), 1);
    assert_eq!(account.receipt(request_id()).await.unwrap().request.output_tokens, 312);
    assert_eq!(account.keys().await.unwrap().keys, [facts::key("bad")]);
    assert_eq!(account.key(key_id()).await.unwrap().version, 4);

    for what in ["me", "balance", "usage", "requests", "models", "keys"] {
        let seen = stand.seen(&format!("GET /api/v1/{what}"));
        assert_eq!(seen[0].header("authorization"), format!("Bearer {TOKEN}"), "{what}");
    }
    assert_eq!(stand.seen("GET /api/v1/floor")[1].query, format!("key={}", key_id()));
    assert_eq!(stand.seen("GET /api/v1/usage")[0].query, "from=2026-12-16&to=2026-12-23&group_by=model");
    assert_eq!(stand.seen("GET /api/v1/requests")[0].query, "limit=20&cursor=a%20b%26c&failed=1");
}

#[tokio::test]
async fn no_text_field_can_steer_a_terminal() {
    let (stand, (http, ..)) = (Stand::new().await, http());
    healthy(&stand, EVIL);
    let account = account(&stand, &http);
    let me = account.me().await.unwrap();
    assert_safe(&me);
    assert_eq!(me.display_name, "bad line");
    assert_safe(&account.floor(None).await.unwrap());
    assert_safe(&account.models().await.unwrap());
    let query = UsageQuery { from: "a".into(), to: "b".into(), by: By::Key };
    assert_safe(&account.usage(&query).await.unwrap());
    assert_safe(&account.requests(&RequestQuery::default()).await.unwrap());
    assert_safe(&account.keys().await.unwrap());
    stand.once("GET /api/v1/me", |_| error(&ApiError::with(Code::InvalidRequest, EVIL).at(EVIL)));
    let refused = account.me().await.unwrap_err();
    assert_safe(&refused);
    assert_safe(&refused.to_string());
}

#[tokio::test]
async fn lists_are_read_to_their_end_and_not_beyond() {
    let (stand, (http, ..)) = (Stand::new().await, http());
    stand.on("GET /api/v1/keys", |seen| {
        let next = if seen.query.is_empty() { Some("2".to_owned()) } else { None };
        json(200, &Page { data: vec![facts::key("a")], next_cursor: next })
    });
    let keys = account(&stand, &http).keys().await.unwrap();
    assert_eq!((keys.keys.len(), keys.complete), (2, true));
    assert_eq!(stand.seen("GET /api/v1/keys")[1].query, "cursor=2");

    let count = AtomicUsize::new(0);
    stand.on("GET /api/v1/keys", move |_| {
        let next = Some(count.fetch_add(1, Ordering::SeqCst).to_string());
        json(200, &Page { data: vec![facts::key("a")], next_cursor: next })
    });
    let keys = account(&stand, &http).keys().await.unwrap();
    assert_eq!((keys.keys.len(), keys.complete), (50, false));
}

#[tokio::test]
async fn a_new_key_is_asked_for_again_with_the_same_mark() {
    let (stand, (http, ..)) = (Stand::new().await, http());
    let made = || json(201, &KeyCreated { key: facts::key("ci"), secret: facts::KEY.into() });
    stand.once("POST /api/v1/keys", |_| cut("application/json", "{\"key\""));
    stand.once("POST /api/v1/keys", |_| error(&ApiError::new(Code::Internal)));
    stand.once("POST /api/v1/keys", move |_| made());
    let new = NewKey {
        name: "ci".into(),
        cap_idr_micro: Some(Micros::rupiah(50_000)),
        cap_period: CapPeriod::Month,
        models: None,
        addresses: None,
        expires_at: None,
    };
    let account = account(&stand, &http);
    let created = account.create_key(&new).await.unwrap();
    assert_eq!(created.secret, facts::KEY);
    let seen = stand.seen("POST /api/v1/keys");
    assert_eq!(seen.len(), 3);
    assert_eq!(seen[0].json()["cap_idr_micro"], 50_000_000_000_i64);
    let marks: Vec<&str> = seen.iter().map(|s| s.header("idempotency-key")).collect();
    assert!(marks[0].len() == 32 && marks[1] == marks[0] && marks[2] == marks[0]);
    stand.once("POST /api/v1/keys", move |_| made());
    account.create_key(&new).await.unwrap();
    assert_ne!(stand.seen("POST /api/v1/keys")[3].header("idempotency-key"), marks[0]);
}

#[tokio::test]
async fn a_change_whose_answer_is_lost_is_looked_up_and_not_repeated() {
    let (stand, (http, ..)) = (Stand::new().await, http());
    let path = format!("/api/v1/keys/{}", key_id());
    let (get, patch) = (format!("GET {path}"), format!("PATCH {path}"));
    let change = KeyChange { version: 4, cap_idr_micro: Some(Micros::rupiah(9)), ..KeyChange::default() };
    let account = account(&stand, &http);

    stand.on(&patch, |_| cut("application/json", "{"));
    stand.once(&get, |_| {
        let mut key = facts::key("a");
        (key.version, key.cap_idr_micro) = (5, Micros::rupiah(9));
        json(200, &key)
    });
    assert_eq!(account.change_key(key_id(), &change).await.unwrap().version, 5);
    // Somebody else's change is not taken for ours.
    stand.once(&get, |_| {
        let mut key = facts::key("a");
        key.version = 5;
        json(200, &key)
    });
    assert!(matches!(account.change_key(key_id(), &change).await, Err(Error::Broken(_))));
    assert_eq!(stand.seen(&patch).len(), 2, "each change went out once");
    stand.once(&patch, |_| error(&ApiError::new(Code::Internal)));
    assert!(account.change_key(key_id(), &change).await.unwrap_err().is(Code::Internal));
    assert_eq!(stand.seen(&patch).len(), 3, "a 500 may come after the work");
    stand.once(&patch, |_| error(&ApiError::new(Code::Busy).after(1)));
    stand.once(&patch, |_| json(200, &facts::key("a")));
    assert!(account.change_key(key_id(), &change).await.is_ok());
    assert_eq!(stand.seen(&patch).len(), 5, "busy is said before the work begins");
    // The version has not moved: it goes out again. That the first one was only late shows in the version afterwards.
    stand.once(&patch, |_| cut("application/json", "{"));
    stand.once(&patch, |_| error(&ApiError::new(Code::VersionConflict)));
    stand.once(&get, |_| json(200, &facts::key("a")));
    stand.once(&get, |_| {
        let mut key = facts::key("a");
        (key.version, key.cap_idr_micro) = (5, Micros::rupiah(9));
        json(200, &key)
    });
    assert_eq!(account.change_key(key_id(), &change).await.unwrap().version, 5);
    assert_eq!(stand.seen(&patch).len(), 7);
}

#[tokio::test]
async fn pausing_reads_the_version_by_itself() {
    let (stand, (http, ..)) = (Stand::new().await, http());
    let path = format!("/api/v1/keys/{}", key_id());
    stand.on(&format!("GET {path}"), |_| json(200, &facts::key("a")));
    stand.once(&format!("PATCH {path}"), |_| error(&ApiError::new(Code::VersionConflict)));
    stand.on(&format!("PATCH {path}"), |seen| {
        assert_eq!(seen.json(), serde_json::json!({"version": 4, "switch": "paused"}));
        let mut key = facts::key("a");
        key.state = KeyState::Paused;
        json(200, &key)
    });
    let account = account(&stand, &http);
    assert_eq!(account.switch_key(key_id(), KeySwitch::Paused).await.unwrap().state, KeyState::Paused);
    stand.on(&format!("PATCH {path}"), |_| error(&ApiError::new(Code::VersionConflict)));
    assert!(account.switch_key(key_id(), KeySwitch::Working).await.is_err());
}

#[tokio::test]
async fn deleting_twice_is_deleting() {
    let (stand, (http, ..)) = (Stand::new().await, http());
    let what = format!("DELETE /api/v1/keys/{}", key_id());
    let account = account(&stand, &http);
    stand.once(&what, |_| cut("text/plain", "x"));
    assert!(account.delete_key(key_id()).await.is_ok(), "the second one finds nothing, which is what was wanted");
    assert_eq!(stand.seen(&what).len(), 2);
    stand.once(&what, |_| error(&ApiError::new(Code::ScopeMissing)));
    assert!(account.delete_key(key_id()).await.unwrap_err().is(Code::ScopeMissing));
}

#[tokio::test]
async fn an_error_keeps_its_code_its_amounts_and_its_page() {
    let (stand, (http, pause, _)) = (Stand::new().await, http());
    let page = format!("http://localhost:{}/app/keys?raise=1", stand.port);
    let url = page.clone();
    stand.once("GET /api/v1/me", move |_| {
        let mut refused = ApiError::with(Code::ConfirmInBrowser, "Confirm this on the website.");
        refused.detail.url = Some(url.clone());
        refused.detail.left_idr_micro = Some(Micros::rupiah(7));
        json(403, &refused.body(Some(request_id())))
    });
    let error = account(&stand, &http).me().await.unwrap_err();
    let refused = error.refused().unwrap();
    assert_eq!((refused.known(), refused.status), (Some(Code::ConfirmInBrowser), 403));
    assert_eq!(refused.detail.left_idr_micro, Some(Micros::rupiah(7)));
    assert_eq!(error.hint().unwrap(), format!("Confirm it here: {page}"));
    assert_eq!(error.request_id(), Some(request_id()));
    assert!(pause.taken().is_empty(), "nobody asks again after a no");
}

#[tokio::test]
async fn a_sign_in_that_was_ended_is_recognised() {
    let (stand, (http, ..)) = (Stand::new().await, http());
    stand.on("GET /api/v1/me", |_| error(&ApiError::new(Code::TokenInvalid)));
    let error = account(&stand, &http).me().await.unwrap_err();
    assert!(error.signed_out());
    assert_eq!((error.kind(), error.kind().exit_code()), (Kind::SignIn, 4));
    assert_eq!(stand.seen("GET /api/v1/me").len(), 1);
}

#[tokio::test]
async fn waiting_follows_the_server_but_never_for_long() {
    let (stand, (http, pause, _)) = (Stand::new().await, http());
    let account = account(&stand, &http);
    stand.once("GET /api/v1/balance", |_| common::error(&ApiError::new(Code::RateLimited).after(3)));
    stand.once("GET /api/v1/balance", |_| text(503, "text/html", "<html>busy</html>"));
    stand.once("GET /api/v1/balance", |_| json(200, &facts::balance()));
    account.balance().await.unwrap();
    let taken = pause.taken();
    assert_eq!((taken.len(), taken[0].as_secs()), (2, 3));

    stand.once("GET /api/v1/balance", |_| common::error(&ApiError::new(Code::TooManyAttempts).after(900)));
    let error = account.balance().await.unwrap_err();
    assert_eq!(error.refused().unwrap().retry_after, Some(900));
    assert_eq!(pause.taken().len(), 2, "a person is told instead");

    stand.on("GET /api/v1/balance", |_| common::error(&ApiError::new(Code::Busy)));
    assert!(account.balance().await.unwrap_err().is(Code::Busy));
    assert_eq!(stand.seen("GET /api/v1/balance").len(), 4 + 3, "three attempts at most");
}

#[tokio::test]
async fn a_token_never_follows_a_redirect_and_a_list_has_a_limit() {
    let (stand, other, (http, ..)) = (Stand::new().await, Stand::new().await, http());
    let to = format!("http://127.0.0.1:{}/api/v1/me", other.port);
    stand.once("GET /api/v1/me", move |_| {
        let mut response = text(307, "text/plain", "");
        response.headers_mut().insert("location", to.parse().unwrap());
        response
    });
    let account = account(&stand, &http);
    assert!(matches!(account.me().await, Err(Error::Moved { .. })));
    assert!(other.seen("GET /api/v1/me").is_empty());
    stand.once("GET /api/v1/me", |_| endless("application/json", "          "));
    assert!(matches!(account.me().await, Err(Error::TooLarge(_))));
}

#[tokio::test]
async fn an_answer_cut_at_any_byte_is_never_half_read() {
    let body = serde_json::to_string(&facts::balance()).unwrap();
    let whole =
        format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}", body.len());
    for cut in (0..whole.len()).step_by(7) {
        // Three attempts, all cut at the same place.
        let raw = common::raw::Raw::new(vec![whole.as_bytes()[..cut].to_vec(); 3]).await;
        let (http, ..) = http();
        let origin = blance_common::Origin::parse(&format!("http://127.0.0.1:{}", raw.port)).unwrap();
        let answer = Account::new(&http, &origin, secret(TOKEN)).balance().await;
        assert!(matches!(answer, Err(Error::Broken(_) | Error::Unreachable(_))), "{cut}: {answer:?}");
        assert_eq!(raw.asked.load(Ordering::SeqCst), 3);
    }
}

#[tokio::test]
async fn a_list_has_a_limit_for_all_its_pages_together() {
    let (stand, (http, ..)) = (Stand::new().await, http());
    // Every page is within its own limit and names another one.
    let body = serde_json::to_string(&Page::whole(vec![facts::key(LONG.as_str()); 300])).unwrap();
    let size = body.len();
    assert!(size < 8 * 1024 * 1024);
    let count = AtomicUsize::new(0);
    stand.on("GET /api/v1/keys", move |_| {
        let next = format!("\"next_cursor\":\"c{}\"", count.fetch_add(1, Ordering::SeqCst));
        text(200, "application/json", body.replace("\"next_cursor\":null", &next))
    });
    let found = account(&stand, &http).keys().await.unwrap();
    let pages = stand.seen("GET /api/v1/keys").len();
    assert!(!found.complete && !found.keys.is_empty());
    assert!((pages - 1) * size <= 16 * 1024 * 1024, "{pages} pages of {size} bytes were read");
}

static LONG: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| "x".repeat(12_000));
