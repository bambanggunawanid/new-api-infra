//! Signing in with the browser, with a code, with a key; signing out.

use std::time::Duration;

use blance_shapes::{ApiError, Code, DeviceStart, OAuthCode, OAuthError};

use crate::common::{error, facts, json};
use crate::house::{House, Person, files_below};

fn token(house: &House) {
    let port = house.stand.port;
    house.stand.on("POST /oauth/token", move |_| json(200, &facts::token_answer(port)));
}

fn oauth(code: OAuthCode) -> axum::response::Response {
    json(400, &OAuthError { error: code, error_description: String::new() })
}

fn code(house: &House) {
    let page = house.stand.origin().at("/device");
    house.stand.on("POST /oauth/device/code", move |_| {
        json(
            200,
            &DeviceStart {
                device_code: "d".repeat(40),
                user_code: "WDJB-MJHT".into(),
                verification_uri: page.clone(),
                expires_in: 600,
                interval: 5,
            },
        )
    });
}

/// What the program answers to a browser on this computer.
async fn visit(port: u16, path: &str) -> String {
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let ask = format!("GET {path} HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\n\r\n");
    tokio::io::AsyncWriteExt::write_all(&mut stream, ask.as_bytes()).await.unwrap();
    let mut answer = String::new();
    tokio::io::AsyncReadExt::read_to_string(&mut stream, &mut answer).await.unwrap();
    answer
}

/// Does what a browser does when the customer says yes: follows the link to the site, and the way back to the program.
async fn allow(link: &str) -> String {
    assert!(!link.contains("state="), "every user of the computer can read what a browser is started with: {link}");
    let link = url::Url::parse(link).unwrap();
    let forward = visit(link.port().unwrap(), link.path()).await;
    let address =
        forward.lines().find_map(|line| line.strip_prefix("location: ")).unwrap_or_else(|| panic!("{forward}"));
    let address = url::Url::parse(address).unwrap();
    let field = |name: &str| address.query_pairs().find(|(n, _)| n == name).unwrap().1.into_owned();
    assert_eq!(field("client_id"), "blance-cli");
    assert_eq!(field("code_challenge_method"), "S256");
    let back = url::Url::parse(&field("redirect_uri")).unwrap();
    visit(back.port().unwrap(), &format!("{}?code=abc&state={}", back.path(), field("state"))).await
}

async fn opened(person: &Person) -> String {
    for _ in 0..4000 {
        if let Some(page) = person.pages.opened.lock().unwrap().first() {
            return page.clone();
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    panic!("no page was opened");
}

#[tokio::test]
async fn the_browser_signs_in_and_everything_works_after_it() {
    let house = House::new().await;
    token(&house);
    let person = Person::new(&house);
    let (ran, page) = tokio::join!(person.run("login"), async { allow(&opened(&person).await).await });
    assert!(page.starts_with("HTTP/1.1 200"), "{page}");
    assert!(ran.err.contains("The browser opens now. If it does not, go to:\nhttp://localhost:"), "{ran:?}");
    let end = "Signed in as rina@example.com.\nThis computer may spend up to Rp 50.000 per month. Change it on the website \
        under Keys.\nStored in the system keychain.\n";
    assert!(ran.err.ends_with(end), "{ran:?}");
    ran.good();
    // Our file knows only what lies in the keychain.
    for file in files_below(person.folder.path()) {
        let text = String::from_utf8_lossy(&std::fs::read(person.home(&file)).unwrap()).into_owned();
        assert!(!text.contains(facts::KEY) && !text.contains(facts::TOKEN), "{file}: {text}");
    }
    assert_eq!(person.run("balance").await.code, 0);
    assert!(person.run("ask hi").await.good().contains("Tiga cara"));
}

#[tokio::test]
async fn a_code_is_typed_on_another_device() {
    let house = House::new().await;
    token(&house);
    code(&house);
    house.stand.once("POST /oauth/token", |_| oauth(OAuthCode::AuthorizationPending));
    house.stand.once("POST /oauth/token", |_| oauth(OAuthCode::SlowDown));
    let person = Person::new(&house);
    let ran = person.run("login --device --name kantor").await;
    assert!(ran.err.contains("Your code:  WDJB-MJHT\n\nOpen  http://localhost:"), "{ran:?}");
    assert!(ran.err.contains("The code works for 10 minutes."), "{ran:?}");
    assert_eq!(ran.code, 0);
    let asked = house.stand.seen("POST /oauth/device/code")[0].form();
    assert_eq!(
        (asked["device_name"].as_str(), asked["scope"].as_str()),
        ("kantor", "account:read keys:read keys:write")
    );
    let waits: Vec<u64> = person.pause.taken().iter().map(Duration::as_secs).collect();
    assert_eq!(waits, [5, 5, 10], "slower after slow_down");
    assert!(person.pages.opened.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_refusal_and_an_old_code_are_told_apart() {
    let house = House::new().await;
    code(&house);
    let person = Person::new(&house);
    for (answer, says) in
        [(OAuthCode::AccessDenied, "refused on the website"), (OAuthCode::ExpiredToken, "took too long")]
    {
        house.stand.once("POST /oauth/token", move |_| oauth(answer));
        let ran = person.run("login --device").await;
        assert_eq!(ran.code, 4, "{ran:?}");
        assert!(ran.err.contains(says) && ran.err.ends_with("Start again with `blance login`.\n"), "{ran:?}");
    }
    assert_eq!(person.run("balance").await.code, 4, "nothing was stored");
}

#[tokio::test]
async fn from_afar_a_code_is_used_by_itself() {
    let house = House::new().await;
    token(&house);
    code(&house);
    let mut person = Person::new(&house);
    person.set("SSH_CONNECTION", "10.0.0.1 1 10.0.0.2 22");
    let ran = person.run("login --read-only --json").await;
    let lines: Vec<serde_json::Value> = ran.good().lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    assert_eq!(lines[0]["code"], "WDJB-MJHT", "a program can show it");
    assert_eq!(lines[1]["user"]["email"], "rina@example.com");
    assert_eq!(house.stand.seen("POST /oauth/device/code")[0].form()["scope"], "account:read keys:read");
}

#[tokio::test]
async fn signing_in_again_ends_the_old_sign_in() {
    let house = House::new().await;
    token(&house);
    code(&house);
    let person = Person::signed_in(&house);
    assert_eq!(person.run("login --device").await.code, 0);
    let ended = house.stand.seen("POST /oauth/revoke");
    assert_eq!(ended.len(), 1, "otherwise its key would go on without anybody using it");
    assert_eq!(ended[0].form()["token"], facts::TOKEN);
}

#[tokio::test]
async fn a_key_alone_can_ask_but_not_read_the_account() {
    let house = House::new().await;
    let names = serde_json::json!({"data": [{"id": "claude-haiku-5-5", "display_name": "Haiku", "max_tokens": 32000}]});
    house.stand.on("GET /v1/models", move |_| json(200, &names));
    let mut person = Person::new(&house);
    person.typed = format!("{}\n", facts::KEY);
    let ran = person.run("login --with-key").await;
    assert_eq!(ran.code, 0, "{ran:?}");
    assert!(!format!("{ran:?}").contains(facts::KEY), "the key is never printed");
    person.typed.clear();
    assert!(person.run("ask hi").await.good().contains("Tiga cara"));
    let ran = person.run("balance").await;
    assert_eq!((ran.code, ran.err.lines().last()), (4, Some("Run: blance login")));
    assert!(person.run("models").await.err.contains("Prices need a sign-in"));
    person.typed = "hello\n".into();
    assert_eq!(person.run("login --with-key").await.code, 2, "not a key");
    house.stand.on("GET /v1/models", |_| error(&ApiError::new(Code::InvalidApiKey)));
    person.typed = format!("{}\n", facts::KEY);
    assert_eq!(person.run("login --with-key").await.code, 4, "a wrong key is found now, not at the first question");
}

#[tokio::test]
async fn without_a_keychain_the_file_is_named_and_private() {
    let house = House::new().await;
    token(&house);
    code(&house);
    let person = Person { keychain: crate::house::Memory::broken(), ..Person::new(&house) };
    let ran = person.run("login --device").await;
    assert!(
        ran.err
            .ends_with("No system keychain here. Stored in ~/.config/blance/credentials.json, readable only by you.\n"),
        "{ran:?}"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let file = std::fs::metadata(person.home(".config/blance/credentials.json")).unwrap();
        assert_eq!(file.permissions().mode() & 0o777, 0o600);
    }
}

#[tokio::test]
async fn signing_out_ends_the_device_and_forgets_everything() {
    let house = House::new().await;
    let person = Person::signed_in(&house);
    person.run("models").await.good();
    let ran = person.run("logout").await;
    assert_eq!((ran.code, ran.err.as_str()), (0, "Signed out. The key of this computer has stopped.\n"));
    assert_eq!(house.stand.seen("POST /oauth/revoke").len(), 1);
    assert!(person.keychain.0.lock().unwrap().is_empty());
    assert!(!person.home(".local/state/blance/cli-known.json").exists(), "names of keys and models are gone too");
    assert_eq!(person.run("logout").await.err, "You were not signed in.\n");
}

#[tokio::test]
async fn signing_out_without_a_connection_says_that_the_key_still_works() {
    let house = House::new().await;
    house.stand.on("POST /oauth/revoke", |_| error(&ApiError::new(Code::Busy).after(1)));
    let person = Person::signed_in(&house);
    let ran = person.run("logout").await;
    assert_eq!(ran.code, 5, "{ran:?}");
    assert!(ran.err.contains("Its key still works. Remove this computer here: http://localhost:"), "{ran:?}");
    assert_eq!(person.run("balance").await.code, 4, "here it is forgotten all the same");
}

#[tokio::test]
async fn a_program_that_is_too_old_does_not_sign_in() {
    let house = House::new().await;
    house.stand.on("GET /.well-known/blance.json", {
        let mut info = facts::site_info(house.stand.port);
        info.clients.cli.as_mut().unwrap().minimum = "1.1.0".into();
        move |_| json(200, &info)
    });
    let ran = Person::new(&house).run("login").await;
    assert_eq!(
        ran.err,
        "Error: This version is too old for the server. It needs 1.1.0 or newer.\nRun: blance update\n"
    );
}

#[tokio::test]
async fn a_sign_in_never_goes_to_another_address() {
    let (house, other) = (House::new().await, House::new().await);
    let person = Person::signed_in(&house);
    let ran = person.run(&format!("balance --base-url {}", other.stand.origin())).await;
    assert_eq!(ran.code, 4);
    assert!(other.stand.seen("GET /api/v1/floor").is_empty());
}

#[tokio::test]
async fn a_locked_keychain_is_not_the_same_as_no_sign_in() {
    let house = House::new().await;
    token(&house);
    code(&house);
    house.stand.on("POST /oauth/revoke", |_| json(200, &serde_json::json!({})));
    let mut person = Person::new(&house);
    person.run("login --device").await;
    person.keychain.lock(true);
    let says = "The system keychain is locked. Unlock it and try again.\n";
    for words in ["balance", "ask hi", "token claude-code"] {
        let ran = person.run(words).await;
        assert_eq!((ran.code, ran.err), (4, format!("Error: {says}")), "{words}");
    }
    let ran = person.run("logout").await;
    let still = "Error: The sign-in is still on this computer. ";
    assert_eq!((ran.code, ran.err), (4, format!("{still}{says}Then sign out again: blance logout\n")));
    assert!(house.stand.seen("POST /oauth/revoke").is_empty());

    let again = person.run("login --device").await;
    let page = house.stand.origin().at("/app/account/devices");
    assert!(again.err.contains(&format!("could not be ended.\nRemove it on the website: {page}\n")), "{again:?}");
    again.good();
    person.run("balance").await.good();
    person.keychain.lock(false);
    person.run("logout").await.good();
    assert_eq!(person.run("balance").await.code, 4);

    // On a server the key of the environment pays, whatever the keychain says.
    person.run("login --device").await.good();
    person.keychain.lock(true);
    house.stand.on("GET /v1/models", |_| json(200, &serde_json::json!({"data": [{"id": "m"}]})));
    person.set("BLANCE_API_KEY", facts::KEY);
    person.run("ask hi").await.good();
}
