//! Signing in, both ways, with a test that plays the browser and the website.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a test ends where something is wrong")]

mod common;

use std::collections::HashMap;
use std::time::Duration;

use blance_client::signin::browser::{self, Opener};
use blance_client::signin::{SignInError, Wish, device, sign_out, with_key};
use blance_client::{Error, Http, Kind, Limits, Site};
use blance_shapes::{ApiError, Code, DeviceStart, OAuthCode, OAuthError};
use common::facts::{self, KEY, TOKEN};
use common::{Stand, cut, error, http, json, text};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const EXCHANGE: &str = "POST /oauth/token";

fn oauth(status: u16, code: OAuthCode) -> axum::response::Response {
    json(status, &OAuthError { error: code, error_description: "No.".into() })
}

fn query(address: &str) -> HashMap<String, String> {
    url::Url::parse(address).unwrap().query_pairs().into_owned().collect()
}

async fn ready() -> (Stand, Http, Site, common::NoPause) {
    let (stand, (http, pause, _)) = (Stand::new().await, http());
    let site = stand.site(&http).await;
    stand.on("GET /api/v1/me", |_| json(200, &facts::me("bad")));
    (stand, http, site, pause)
}

/// Sends a request to the listener as a browser would, and gives the whole answer.
async fn knock(port: u16, request: &str) -> String {
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut answer = String::new();
    let _ = stream.read_to_string(&mut answer).await;
    answer
}

fn port_of(address: &str) -> u16 {
    url::Url::parse(&query(address)["redirect_uri"]).unwrap().port().unwrap()
}

async fn come_back(address: &str, with: &str) -> String {
    let port = port_of(address);
    let state = &query(address)["state"];
    knock(port, &format!("GET /callback?state={state}&{with} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n")).await
}

#[tokio::test]
async fn the_browser_brings_the_code_and_the_verifier_proves_who_asked() {
    let (stand, http, site, _) = ready().await;
    let port = stand.port;
    stand.on(EXCHANGE, move |_| json(200, &facts::token_answer(port)));
    let pending = browser::begin(&http, &site, &Wish::everything("budi-laptop")).await.unwrap();
    let address = pending.address.clone();
    let sent = query(&address);
    assert!(address.starts_with(&format!("http://localhost:{port}/authorize?")));
    assert_eq!((sent["client_id"].as_str(), sent["code_challenge_method"].as_str()), ("blance-cli", "S256"));
    assert_eq!(
        (sent["scope"].as_str(), sent["device_name"].as_str()),
        ("account:read keys:read keys:write", "budi-laptop")
    );
    assert_eq!(sent["redirect_uri"], format!("http://127.0.0.1:{}/callback", port_of(&address)));
    assert!(sent["state"].len() == 43 && sent["code_challenge"].len() == 43);

    let (credential, page) = tokio::join!(pending.finish(), come_back(&address, "code=abc-123"));
    let credential = credential.unwrap();
    assert!(page.starts_with("HTTP/1.1 200") && page.contains("You can close this window"));
    assert!(page.contains("content-security-policy: default-src 'none'") && !page.contains("abc-123"));
    assert_eq!(credential.token.as_ref().unwrap().expose(), TOKEN);
    assert_eq!(credential.key.expose(), KEY);
    assert_eq!((credential.site.clone(), credential.api.clone()), (stand.origin(), stand.api()));
    assert_eq!(credential.key_id, Some(facts::key_id()));
    assert!(!format!("{credential:?}").contains("blc_at_"));

    let form = stand.seen(EXCHANGE)[0].form();
    let challenge = data_encoding::BASE64URL_NOPAD.encode(&Sha256::digest(form["code_verifier"].as_bytes()));
    assert_eq!(challenge, sent["code_challenge"]);
    assert_eq!((form["grant_type"].as_str(), form["code"].as_str()), ("authorization_code", "abc-123"));
    assert_eq!(form["redirect_uri"], sent["redirect_uri"]);
}

#[tokio::test]
async fn visitors_without_our_state_change_nothing() {
    let (stand, http, site, _) = ready().await;
    let port = stand.port;
    stand.on(EXCHANGE, move |_| json(200, &facts::token_answer(port)));
    let pending = browser::begin(&http, &site, &Wish::everything("x")).await.unwrap();
    let address = pending.address.clone();
    let (own, state) = (port_of(&address), query(&address)["state"].clone());
    let strangers = async {
        let wrong = [
            format!("GET /callback?code=evil&state=wrong HTTP/1.1\r\nHost: 127.0.0.1:{own}\r\n\r\n"),
            format!("GET /callback?code=evil HTTP/1.1\r\nHost: 127.0.0.1:{own}\r\n\r\n"),
            // A page on the web that points its own name at this machine.
            format!("GET /callback?code=evil&state={state} HTTP/1.1\r\nHost: evil.net:{own}\r\n\r\n"),
            format!("GET /callback?code=evil&state={state} HTTP/1.1\r\n\r\n"),
            format!("GET /callback?code=a&code=b&state={state} HTTP/1.1\r\nHost: 127.0.0.1:{own}\r\n\r\n"),
            format!("GET /callback?code=a%0Ab&state={state} HTTP/1.1\r\nHost: 127.0.0.1:{own}\r\n\r\n"),
            format!("POST /callback?code=evil&state={state} HTTP/1.1\r\nHost: 127.0.0.1:{own}\r\n\r\n"),
            format!("GET /favicon.ico HTTP/1.1\r\nHost: 127.0.0.1:{own}\r\n\r\n"),
        ];
        for request in &wrong {
            assert!(knock(own, request).await.starts_with("HTTP/1.1 404"), "{request}");
        }
        let long = knock(own, &format!("GET /{} HTTP/1.1\r\n\r\n", "x".repeat(100_000))).await;
        assert!(long.starts_with("HTTP/1.1 431") && long.contains("too many cookies"), "{long}");
        // Somebody who says nothing does not block the others.
        let _silent = tokio::net::TcpStream::connect(("127.0.0.1", own)).await.unwrap();
        come_back(&address, "code=good").await
    };
    let (credential, _) = tokio::join!(pending.finish(), strangers);
    credential.unwrap();
    let seen = stand.seen(EXCHANGE);
    assert_eq!((seen.len(), seen[0].form()["code"].as_str()), (1, "good"));
}

#[tokio::test]
async fn a_refusal_in_the_browser_is_a_refusal_here() {
    let (_stand, http, site, _) = ready().await;
    let pending = browser::begin(&http, &site, &Wish::everything("x")).await.unwrap();
    let address = pending.address.clone();
    let (end, page) = tokio::join!(pending.finish(), come_back(&address, "error=access_denied"));
    let error = end.unwrap_err();
    assert!(matches!(error, SignInError::Denied) && page.contains("You refused"));
    assert_eq!((error.kind(), error.hint().as_deref()), (Kind::SignIn, Some("Start again with `blance login`.")));
}

#[tokio::test]
async fn a_code_goes_out_again_only_when_the_answer_was_lost() {
    // The second one ends what the first may have made. After a clear no there is nothing to end.
    for (broken, name, times) in [(true, "cut", 3), (false, "refused", 1)] {
        let (stand, http, site, _) = ready().await;
        stand.on(EXCHANGE, move |_| {
            if broken {
                cut("application/json", "{\"access_token\":\"blc")
            } else {
                oauth(400, OAuthCode::InvalidGrant)
            }
        });
        let pending = browser::begin(&http, &site, &Wish::everything("x")).await.unwrap();
        let address = pending.address.clone();
        let (end, _) = tokio::join!(pending.finish(), come_back(&address, "code=c"));
        assert!(matches!(end, Err(SignInError::Spoiled)), "{name}");
        assert_eq!(stand.seen(EXCHANGE).len(), times, "{name}");
    }
}

#[tokio::test]
async fn a_code_that_never_arrived_signs_in_the_second_time() {
    let (stand, http, site, _) = ready().await;
    let mut answer = facts::token_answer(1);
    answer.api_base = stand.api().to_string();
    stand.once(EXCHANGE, |_| common::error(&ApiError::new(Code::Busy)));
    stand.once(EXCHANGE, move |_| json(200, &answer));
    let pending = browser::begin(&http, &site, &Wish::everything("x")).await.unwrap();
    let address = pending.address.clone();
    let (end, _) = tokio::join!(pending.finish(), come_back(&address, "code=c"));
    assert!(end.is_ok(), "{end:?}");
}

#[tokio::test]
async fn an_answer_that_names_another_api_or_strange_tokens_is_not_stored() {
    let mut answers = vec![facts::token_answer(1), facts::token_answer(1), facts::token_answer(1)];
    answers[0].api_base = "https://api.evil.net".into();
    answers[1].access_token = "blc_at_x\r\nx-evil: 1".into();
    answers[2].api_key = "nonsense".into();
    for (at, mut answer) in answers.into_iter().enumerate() {
        let (stand, http, site, _) = ready().await;
        if at > 0 {
            answer.api_base = stand.api().to_string();
        }
        stand.on(EXCHANGE, move |_| json(200, &answer));
        let pending = browser::begin(&http, &site, &Wish::everything("x")).await.unwrap();
        let address = pending.address.clone();
        let (end, _) = tokio::join!(pending.finish(), come_back(&address, "code=c"));
        assert!(matches!(end, Err(SignInError::Client(Error::ForeignApi { .. } | Error::Unexpected { .. }))), "{at}");
        assert!(stand.seen("GET /api/v1/me").is_empty());
    }
}

fn start(stand: &Stand) -> DeviceStart {
    DeviceStart {
        device_code: "blc_dc_x".into(),
        user_code: "WDJB-MJHT".into(),
        verification_uri: format!("http://localhost:{}/device", stand.port),
        expires_in: 600,
        interval: 5,
    }
}

#[tokio::test]
async fn a_code_is_typed_elsewhere_and_the_server_sets_the_pace() {
    let (stand, http, site, pause) = ready().await;
    let (port, begin) = (stand.port, start(&stand));
    stand.on("POST /oauth/device/code", move |_| json(200, &begin));
    stand.once(EXCHANGE, |_| oauth(400, OAuthCode::AuthorizationPending));
    stand.once(EXCHANGE, |_| oauth(400, OAuthCode::SlowDown));
    // The door in front of the server says it in its own words.
    stand.once(EXCHANGE, |_| text(429, "text/html", "<html>slow</html>"));
    stand.once(EXCHANGE, |_| cut("application/json", "{"));
    stand.once(EXCHANGE, move |_| json(200, &facts::token_answer(port)));
    let pending = device::begin(&http, &site, &Wish::everything("server-1")).await.unwrap();
    assert_eq!(
        (pending.code.as_str(), pending.page.as_str()),
        ("WDJB-MJHT", &*format!("http://localhost:{port}/device"))
    );
    let credential = pending.finish().await.unwrap();
    assert_eq!(credential.token.unwrap().expose(), TOKEN);
    let seconds: Vec<u64> = pause.taken().iter().map(Duration::as_secs).collect();
    assert_eq!(seconds, [5, 5, 10, 15, 20]);
    let asked = stand.seen("POST /oauth/device/code")[0].form();
    assert_eq!((asked["client_id"].as_str(), asked["device_name"].as_str()), ("blance-cli", "server-1"));
    let form = stand.seen(EXCHANGE)[0].form();
    assert_eq!(form["grant_type"], "urn:ietf:params:oauth:grant-type:device_code");
    assert_eq!(form["device_code"], "blc_dc_x");
}

#[tokio::test]
async fn a_code_ends_in_every_way_it_can() {
    for (code, name) in [
        (OAuthCode::AccessDenied, "Denied"),
        (OAuthCode::ExpiredToken, "Expired"),
        (OAuthCode::InvalidGrant, "Spoiled"),
        (OAuthCode::InvalidClient, "Client"),
        // Nobody ever types it.
        (OAuthCode::AuthorizationPending, "Expired"),
    ] {
        let (stand, http, site, pause) = ready().await;
        let begin = start(&stand);
        stand.on("POST /oauth/device/code", move |_| json(200, &begin));
        stand.on(EXCHANGE, move |_| oauth(400, code));
        let end = device::begin(&http, &site, &Wish::everything("x")).await.unwrap().finish().await.unwrap_err();
        assert!(format!("{end:?}").starts_with(name), "{end:?}");
        assert!(pause.taken().len() <= 121);
    }
}

#[tokio::test]
async fn a_page_or_a_code_that_is_not_ours_is_not_shown() {
    let (stand, http, site, _) = ready().await;
    for (page, code) in [
        ("https://evil.net/device", "WDJB-MJHT"),
        ("javascript:alert(1)", "WDJB-MJHT"),
        ("", "\u{1b}[2Jx"),
        ("", "go to evil.net"),
    ] {
        let mut begin = start(&stand);
        begin.user_code = code.into();
        if !page.is_empty() {
            begin.verification_uri = page.into();
        }
        stand.once("POST /oauth/device/code", move |_| json(200, &begin));
        assert!(device::begin(&http, &site, &Wish::everything("x")).await.is_err(), "{page} {code}");
    }
}

#[tokio::test]
async fn signing_out_tells_the_server_and_an_ended_sign_in_is_fine() {
    let (stand, http, site, _) = ready().await;
    let mut credential = with_key(&http, &site, &format!(" {KEY}\n")).unwrap();
    assert!(sign_out(&http, &site, &credential).await.is_ok());
    assert!(stand.seen("POST /oauth/revoke").is_empty(), "a key alone is not a sign-in");
    credential.token = Some(common::secret(TOKEN));
    stand.once("POST /oauth/revoke", |_| text(200, "text/plain", ""));
    sign_out(&http, &site, &credential).await.unwrap();
    assert_eq!(stand.seen("POST /oauth/revoke")[0].form()["token"], TOKEN);
    stand.once("POST /oauth/revoke", |_| error(&ApiError::new(Code::TokenInvalid)));
    sign_out(&http, &site, &credential).await.unwrap();
    credential.site = blance_common::Origin::parse("https://other.example").unwrap();
    assert!(sign_out(&http, &site, &credential).await.is_err(), "a token never goes to another site");
    assert_eq!(stand.seen("POST /oauth/revoke").len(), 2);
    assert!(with_key(&http, &site, "blc_at_x").is_err() && with_key(&http, &site, "sk-a b").is_err());
}

#[tokio::test]
async fn a_stored_sign_in_notices_that_the_api_has_moved() {
    let (_stand, http, site, _) = ready().await;
    let credential = with_key(&http, &site, KEY).unwrap();
    assert!(credential.check(&site).is_ok());
    let mut moved = site;
    moved.api = blance_common::Origin::parse("http://127.0.0.1:1").unwrap();
    let error = credential.check(&moved).unwrap_err();
    assert_eq!((error.kind(), error.code()), (Kind::SignIn, "api_address_changed"));
}

#[test]
fn only_a_page_is_opened_in_the_browser() {
    assert!(!browser::SystemBrowser.open("file:///etc/passwd"));
}

/// Cookies do not know ports: what any other program on 127.0.0.1 has set comes along to our listener.
#[tokio::test]
async fn a_browser_with_many_local_cookies_can_sign_in() {
    let (stand, http, site, _) = ready().await;
    let port = stand.port;
    stand.on(EXCHANGE, move |_| json(200, &facts::token_answer(port)));
    let pending = browser::begin(&http, &site, &Wish::everything("x")).await.unwrap();
    let sent = query(&pending.address);
    let own = port_of(&pending.address);
    // Three cookies of 3 KB: allowed by every browser (4 KB each).
    let cookies: Vec<String> = (0..3).map(|n| format!("dev{n}={}", "a".repeat(3000))).collect();
    let request = format!(
        "GET /callback?state={}&code=good HTTP/1.1\r\nHost: 127.0.0.1:{own}\r\nCookie: {}\r\n\r\n",
        sent["state"],
        cookies.join("; ")
    );
    let finish = tokio::spawn(pending.finish());
    let page = knock(own, &request).await;
    let done = tokio::time::timeout(Duration::from_secs(3), finish).await;
    assert!(done.is_ok(), "still waiting after 3 s; the browser got {:?}", page.lines().next());
}

/// 16 silent connections, made again when they are dropped, are enough for any local program or web page.
#[tokio::test]
async fn silent_local_connections_do_not_keep_the_browser_out() {
    let (stand, http, site, _) = ready().await;
    let port = stand.port;
    stand.on(EXCHANGE, move |_| json(200, &facts::token_answer(port)));
    let pending = browser::begin(&http, &site, &Wish::everything("x")).await.unwrap();
    let sent = query(&pending.address);
    let own = port_of(&pending.address);
    let finish = tokio::spawn(pending.finish());
    let mut held = Vec::new();
    for _ in 0..48 {
        held.push(tokio::net::TcpStream::connect(("127.0.0.1", own)).await.unwrap());
    }
    let begin = std::time::Instant::now();
    let request = format!("GET /callback?state={}&code=good HTTP/1.1\r\nHost: 127.0.0.1:{own}\r\n\r\n", sent["state"]);
    knock(own, &request).await;
    let took = begin.elapsed();
    finish.await.unwrap().unwrap();
    assert!(took < Duration::from_secs(4), "48 silent connections held the browser back for {took:?}");
}

/// Opens the browser in a process of its own, as a real program does, with a browser that only sleeps.
struct InAnotherProcess {
    browser: std::path::PathBuf,
    child: std::sync::Mutex<Option<std::process::Child>>,
}

const ADDRESS: &str = "BLANCE_TEST_ADDRESS";

impl Opener for InAnotherProcess {
    fn open(&self, address: &str) -> bool {
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "another_process_opens_the_browser"])
            .env(ADDRESS, address)
            .env("BROWSER", &self.browser)
            .stdout(std::process::Stdio::null())
            .spawn();
        *self.child.lock().unwrap() = child.ok();
        true
    }
}

#[test]
fn another_process_opens_the_browser() {
    let Ok(address) = std::env::var(ADDRESS) else { return };
    assert!(browser::SystemBrowser.open(&address));
    // Until the test has read the list of processes and ends this one.
    std::thread::sleep(Duration::from_secs(20));
}

/// Every user of a computer can read the list of processes. Whoever knows state and challenge could finish the sign-in
/// with a code of an own account, and the customer would work in the account of somebody else.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_list_of_processes_shows_nothing_of_the_sign_in() {
    use std::os::unix::fs::PermissionsExt;
    let (stand, http, site, _) = ready().await;
    let port = stand.port;
    stand.on(EXCHANGE, move |_| json(200, &facts::token_answer(port)));
    let dir = tempfile::tempdir().unwrap();
    let sleepy = dir.path().join("browser");
    std::fs::write(&sleepy, "#!/bin/sh\nsleep 20\n").unwrap();
    std::fs::set_permissions(&sleepy, std::fs::Permissions::from_mode(0o755)).unwrap();
    let opener = InAnotherProcess { browser: sleepy, child: std::sync::Mutex::default() };
    let pending = browser::begin(&http, &site, &Wish::everything("x")).await.unwrap();
    let (address, own) = (pending.address.clone(), port_of(&pending.address));
    assert!(pending.open(&opener));

    let begin = format!("http://127.0.0.1:{own}/open/");
    let until = std::time::Instant::now() + Duration::from_secs(10);
    let link = loop {
        assert!(std::time::Instant::now() < until, "the browser must be started");
        let lines: Vec<String> = std::fs::read_dir("/proc")
            .unwrap()
            .flatten()
            .filter_map(|entry| std::fs::read(entry.path().join("cmdline")).ok())
            .map(|line| String::from_utf8_lossy(&line).into_owned())
            .collect();
        assert!(!lines.iter().any(|line| line.contains(&query(&address)["state"])));
        if let Some(line) = lines.iter().find(|line| line.contains(&begin)) {
            break line[line.find(&begin).unwrap()..].trim_end_matches('\0').to_owned();
        }
        tokio::task::yield_now().await;
    };
    if let Some(mut child) = opener.child.lock().unwrap().take() {
        child.kill().unwrap();
        child.wait().unwrap();
    }
    let path = link.strip_prefix(&format!("http://127.0.0.1:{own}")).unwrap().to_owned();
    let follow = async {
        let request = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{own}\r\n\r\n");
        let first = knock(own, &request).await;
        assert!(first.starts_with("HTTP/1.1 303") && first.contains(&format!("location: {address}\r\n")), "{first}");
        assert!(knock(own, &request).await.starts_with("HTTP/1.1 404"), "the link works once");
        come_back(&address, "code=good").await
    };
    let (end, _) = tokio::join!(pending.finish(), follow);
    end.unwrap();
}

#[tokio::test]
async fn waiting_for_a_code_ends_with_the_code_also_when_the_server_is_slow() {
    let limits = Limits { answer: Duration::from_millis(700), ..common::limits() };
    let (stand, (http, pause, _)) = (Stand::new().await, common::http_with(limits));
    let site = stand.site(&http).await;
    let begin = DeviceStart { expires_in: 8, interval: 1, ..start(&stand) };
    stand.on("POST /oauth/device/code", move |_| json(200, &begin));
    stand.on(EXCHANGE, |_| common::hang("application/json", "{"));
    let pending = device::begin(&http, &site, &Wish::everything("x")).await.unwrap();
    assert!(matches!(pending.finish().await, Err(SignInError::Expired)));
    // One and six seconds of waiting, and each question took 0,7 of the eight.
    let waits: Vec<u64> = pause.taken().iter().map(Duration::as_secs).collect();
    assert_eq!((waits.as_slice(), stand.seen(EXCHANGE).len()), ([1, 6].as_slice(), 2));
}
