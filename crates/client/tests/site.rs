//! Finding the server: what a site may say about itself, and what is not believed.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a test ends where something is wrong")]

mod common;

use blance_client::{Error, Fit, Kind, Limits, Site};
use common::{Stand, cut, endless, facts, http, http_with, json, text};
use std::time::Duration;

#[tokio::test]
async fn a_site_tells_everything_from_its_address() {
    let (stand, (http, ..)) = (Stand::new().await, http());
    let site = stand.site(&http).await;
    assert_eq!((site.origin.clone(), site.api.clone()), (stand.origin(), stand.api()));
    assert_eq!(site.fit, Fit::Newer("1.2.0".into()));
    assert_eq!(site.page("/app/keys"), format!("http://localhost:{}/app/keys", stand.port));
    assert!(site.need_current().is_ok());
    let asked = &stand.seen("GET /.well-known/blance.json")[0];
    assert!(asked.header("user-agent").starts_with("blance/1.0.0 ("));
    assert_eq!(asked.header("authorization"), "");
}

#[tokio::test]
async fn an_api_address_outside_the_site_is_refused_and_nothing_is_sent_there() {
    let (stand, other, (http, ..)) = (Stand::new().await, Stand::new().await, http());
    for api in ["https://api.evil.net", "http://api.example.com", "https://localhost.evil.net", "\u{1b}[2Jx"] {
        let mut info = facts::site_info(stand.port);
        info.api_base = api.into();
        stand.once("GET /.well-known/blance.json", move |_| json(200, &info));
        let error = Site::find(&http, &stand.origin()).await.unwrap_err();
        assert!(matches!(error, Error::ForeignApi { .. }), "{api}");
        assert!(!error.to_string().contains('\u{1b}'));
        assert_eq!((error.kind(), error.code()), (Kind::Failed, "foreign_api_address"));
    }
    assert!(other.seen("GET /").is_empty());
}

#[tokio::test]
async fn a_sign_in_path_on_another_host_is_refused() {
    let (stand, (http, ..)) = (Stand::new().await, http());
    for path in ["https://evil.net/oauth/token", "//evil.net/token", "token"] {
        let mut info = facts::site_info(stand.port);
        info.oauth.token = path.into();
        stand.once("GET /.well-known/blance.json", move |_| json(200, &info));
        assert!(matches!(Site::find(&http, &stand.origin()).await, Err(Error::Unexpected { .. })), "{path}");
    }
}

#[tokio::test]
async fn a_redirect_is_named_and_not_followed() {
    let (stand, other, (http, ..)) = (Stand::new().await, Stand::new().await, http());
    let to = format!("http://localhost:{}/.well-known/blance.json", other.port);
    let target = to.clone();
    stand.on("GET /.well-known/blance.json", move |_| {
        let mut response = text(302, "text/html", "");
        response.headers_mut().insert("location", target.parse().unwrap());
        response
    });
    let error = Site::find(&http, &stand.origin()).await.unwrap_err();
    assert!(error.to_string().contains(&to), "{error}");
    assert!(error.hint().unwrap().contains("use that address"));
    assert!(other.seen("GET /.well-known/blance.json").is_empty());
}

#[tokio::test]
async fn an_old_program_is_told_to_update() {
    let (stand, (http, ..)) = (Stand::new().await, http());
    let mut info = facts::site_info(stand.port);
    info.clients.cli.as_mut().unwrap().minimum = "1.1.0".into();
    stand.on("GET /.well-known/blance.json", move |_| json(200, &info));
    let site = stand.site(&http).await;
    let error = site.need_current().unwrap_err();
    assert_eq!(error.to_string(), "This version is too old for the server. It needs 1.1.0 or newer.");
}

#[tokio::test]
async fn other_pages_and_streams_without_an_end_are_not_a_site() {
    let (stand, (http, pause, _)) = (Stand::new().await, http());
    let what = "GET /.well-known/blance.json";
    stand.once(what, |_| text(200, "text/html", "<html>Welcome to the hotel</html>"));
    assert!(matches!(Site::find(&http, &stand.origin()).await, Err(Error::Unexpected { .. })));
    stand.once(what, |_| json(200, &serde_json::json!({"site": 5})));
    assert!(matches!(Site::find(&http, &stand.origin()).await, Err(Error::Unexpected { .. })));
    stand.once(what, |_| endless("application/json", "[[[[[[[[[[[[[[[["));
    assert!(matches!(Site::find(&http, &stand.origin()).await, Err(Error::TooLarge(_))));
    stand.once(what, |_| text(200, "application/json", "[".repeat(100_000)));
    assert!(matches!(Site::find(&http, &stand.origin()).await, Err(Error::Unexpected { .. })));
    assert!(pause.taken().is_empty());
    // A cut answer is asked for again.
    stand.once(what, |_| cut("application/json", "{\"api_base\""));
    assert!(Site::find(&http, &stand.origin()).await.is_ok());
    assert_eq!(pause.taken().len(), 1);
}

#[tokio::test]
async fn nobody_there_and_nobody_answering_are_different_sentences() {
    let (http, pause, _) = http_with(Limits { answer: Duration::from_millis(80), ..Limits::default() });
    let gone = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let origin = blance_common::Origin::parse(&format!("http://127.0.0.1:{gone}")).unwrap();
    let error = Site::find(&http, &origin).await.unwrap_err();
    assert_eq!(error.to_string(), format!("127.0.0.1:{gone} cannot be reached."));
    assert_eq!((error.kind().exit_code(), pause.taken().len()), (5, 2));

    let stand = Stand::new().await;
    stand.on("GET /.well-known/blance.json", |_| common::hang("application/json", "{"));
    let error = Site::find(&http, &stand.origin()).await.unwrap_err();
    assert!(matches!(error, Error::Timeout(_)), "{error}");
}

#[tokio::test]
async fn texts_of_a_site_cannot_steer_a_terminal() {
    let (stand, (http, ..)) = (Stand::new().await, http());
    let mut info = facts::site_info(stand.port);
    info.name = common::EVIL.into();
    info.telegram_bot = Some(common::EVIL.into());
    stand.on("GET /.well-known/blance.json", move |_| json(200, &info));
    let site = stand.site(&http).await;
    common::assert_safe(&site);
    assert_eq!(site.name, "bad line");
}
