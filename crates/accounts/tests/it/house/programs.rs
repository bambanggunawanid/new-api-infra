//! How the command line and the desktop app sign in (60-clients.md 7, accounts.md 8 and 17).

use std::time::Duration;

use blance_accounts::KeyError;
use blance_accounts::Visit;
use blance_accounts::keys::find_key;
use blance_accounts::programs::{Allow, Authorize, CodeAsk, CodeProblem, TokenError, TokenForm};
use blance_common::{Network, Secret, random_base62};
use blance_money::Micros;
use blance_shapes::{CapPeriod, DeviceStart, KeyChange, KeyKind, Notice, OAuthCode, Scope, TokenAnswer};
use blance_store::switches::{NewSwitch, Target};
use blance_store::{facts, switches};
use data_encoding::BASE64URL_NOPAD;
use sha2::{Digest as _, Sha256};

use super::common::{Shop, hours, minutes, network};

const REDIRECT: &str = "http://127.0.0.1:49152/callback";
const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";

fn allow(rupiah: i64) -> Allow {
    Allow { cap: Micros::rupiah(rupiah), period: CapPeriod::Month, keys_write: false, same_person: false }
}

fn ask(verifier: &str) -> Authorize {
    Authorize {
        client_id: "blance-cli".to_owned(),
        redirect_uri: REDIRECT.to_owned(),
        response_type: "code".to_owned(),
        code_challenge: BASE64URL_NOPAD.encode(&Sha256::digest(verifier.as_bytes())),
        code_challenge_method: "S256".to_owned(),
        state: "state-1".to_owned(),
        scope: "account:read keys:read keys:write".to_owned(),
        device_name: "budi-laptop".to_owned(),
    }
}

/// Approves in the browser and returns what the program sends then.
async fn approved(shop: &Shop, visit: &Visit, rupiah: i64) -> TokenForm {
    let verifier = random_base62(43);
    let address = shop.accounts.approve_program(visit, ask(&verifier), allow(rupiah)).await.unwrap();
    let query = address.expose().strip_prefix(&format!("{REDIRECT}?code=")).unwrap();
    let (code, state) = query.split_once("&state=").unwrap();
    assert_eq!(state, "state-1");
    TokenForm {
        grant_type: "authorization_code".to_owned(),
        client_id: "blance-cli".to_owned(),
        code: code.to_owned(),
        code_verifier: verifier,
        redirect_uri: REDIRECT.to_owned(),
        ..TokenForm::default()
    }
}

async fn is_open(shop: &Shop, answer: &TokenAnswer) -> bool {
    shop.accounts.token(&answer.access_token, Scope::AccountRead, &Network::local()).await.is_ok()
}

async fn pays(shop: &Shop, answer: &TokenAnswer) -> bool {
    let key = Secret::new(answer.api_key.clone());
    shop.db.read(move |c| find_key(c, &key)).await.is_some()
}

#[tokio::test]
async fn a_browser_sign_in_gives_one_token_and_a_key_with_the_chosen_cap() {
    let shop = Shop::new();
    let (budi, visit) = shop.buyer("budi").await;
    let form = approved(&shop, &visit, 50_000).await;
    let answer = shop.accounts.exchange(form).await.unwrap();
    assert_eq!((answer.api_base.as_str(), answer.token_type.as_str()), ("https://api.example.com", "Bearer"));
    assert_eq!((answer.scope.as_str(), answer.expires_in), ("account:read keys:read keys:write", 365 * 24 * 3_600));
    assert!(is_open(&shop, &answer).await && pays(&shop, &answer).await);
    let keys = shop.db.read(move |c| facts::keys(c, budi.user)).await;
    assert_eq!((keys[0].kind, keys[0].name.as_str()), (KeyKind::Device, "budi-laptop"));
    assert_eq!((keys[0].cap_idr_micro, keys[0].cap_period), (Micros::rupiah(50_000), CapPeriod::Month));
    let devices = shop.accounts.devices(&visit.customer).await.unwrap();
    assert_eq!((devices.len(), devices[0].keys.len(), devices[0].ended), (1, 1, None));
    assert_eq!((devices[0].keys[0].id, devices[0].keys[0].is_own), (keys[0].id, true));
    let maker = keys[0].made_by.clone().unwrap();
    assert_eq!((maker.id, maker.name), (devices[0].id.to_string(), Some("budi-laptop".to_owned())));
    let Some(Notice::NewDevice { name, place, .. }) = shop.mails().await.pop() else { panic!() };
    assert_eq!((name.as_str(), place.as_str()), ("budi-laptop", "Indonesia, 203.0.113.7"));

    // The token does not pay and the key does not open account data.
    let wrong = shop.accounts.token(&answer.api_key, Scope::AccountRead, &Network::local()).await;
    assert!(matches!(wrong, Err(TokenError::Invalid)));

    shop.accounts.remove_device(&visit, devices[0].id).await.unwrap();
    assert!(!is_open(&shop, &answer).await && !pays(&shop, &answer).await);
    let kinds: Vec<String> = shop.signals().await.into_iter().map(|s| s.0).collect();
    assert_eq!(kinds, ["device", "key"], "live streams and running requests end");
    assert!(matches!(shop.accounts.remove_device(&visit, devices[0].id).await, Err(KeyError::NotFound)));
}

#[tokio::test]
async fn clients_7_3_a_code_that_comes_twice_ends_the_device_and_its_key() {
    let shop = Shop::new();
    let (_, visit) = shop.buyer("budi").await;
    let form = approved(&shop, &visit, 50_000).await;
    let answer = shop.accounts.exchange(form.clone()).await.unwrap();
    let again = shop.accounts.exchange(form).await.unwrap_err();
    assert_eq!((again.status, again.body.error), (400, OAuthCode::InvalidGrant));
    assert!(!is_open(&shop, &answer).await && !pays(&shop, &answer).await);
}

#[tokio::test]
async fn a_caught_code_is_worth_nothing_without_the_secret_behind_it() {
    let shop = Shop::new();
    let (_, visit) = shop.buyer("budi").await;
    for change in [
        (|f| f.code_verifier = random_base62(43)) as fn(&mut TokenForm),
        |f| f.redirect_uri = "http://127.0.0.1:1/callback".to_owned(),
        |f| f.client_id = "blance-desktop".to_owned(),
    ] {
        let good = approved(&shop, &visit, 50_000).await;
        let mut bad = good.clone();
        change(&mut bad);
        assert_eq!(shop.accounts.exchange(bad).await.unwrap_err().body.error, OAuthCode::InvalidGrant);
        // Whoever has the right secret comes too late as well: the code is spoiled.
        assert_eq!(shop.accounts.exchange(good).await.unwrap_err().body.error, OAuthCode::InvalidGrant);
    }
    let old = approved(&shop, &visit, 50_000).await;
    shop.db.later(minutes(1));
    assert_eq!(shop.accounts.exchange(old).await.unwrap_err().body.error, OAuthCode::InvalidGrant);
    let strange = TokenForm { client_id: "other".to_owned(), ..TokenForm::default() };
    assert_eq!(shop.accounts.exchange(strange).await.unwrap_err().status, 401);
    let grant = TokenForm { client_id: "blance-cli".to_owned(), ..TokenForm::default() };
    assert_eq!(shop.accounts.exchange(grant).await.unwrap_err().body.error, OAuthCode::UnsupportedGrantType);
    assert_eq!(shop.db.one::<i64>("SELECT count(*) FROM devices").await, 0);
}

#[tokio::test]
async fn letting_a_program_in_needs_a_fresh_confirmation_and_an_active_account() {
    let shop = Shop::new();
    let (budi, visit) = shop.buyer("budi").await;
    shop.db.later(minutes(15));
    let refused = shop.accounts.approve_program(&visit, ask("x"), allow(1)).await;
    assert!(matches!(refused, Err(KeyError::ConfirmFirst)));
    let visit = shop.visit(&budi);
    let refused = shop.accounts.approve_program(&visit, ask("x"), allow(0)).await;
    assert!(matches!(refused, Err(KeyError::Wrong(_))));
    let form = approved(&shop, &visit, 1).await;
    shop.db.sql("UPDATE users SET state = 'frozen'").await;
    assert_eq!(shop.accounts.exchange(form).await.unwrap_err().body.error, OAuthCode::AccessDenied);
    assert!(matches!(shop.accounts.approve_program(&visit, ask("x"), allow(1)).await, Err(KeyError::OnHold)));
}

#[test]
fn a_device_name_cannot_turn_the_question_around_it() {
    let ask = Authorize { device_name: "\u{202e}potpal-idub".to_owned(), ..ask("x") };
    assert_eq!(ask.check().unwrap().device_name, "potpal-idub");
}

async fn start(shop: &Shop, from: &Network) -> DeviceStart {
    let scope = "account:read keys:read keys:write";
    shop.accounts.start_code_sign_in("blance-cli", scope, "build-server", from).await.unwrap()
}

fn poll(start: &DeviceStart) -> TokenForm {
    TokenForm {
        grant_type: DEVICE_GRANT.to_owned(),
        client_id: "blance-cli".to_owned(),
        device_code: start.device_code.clone(),
        ..TokenForm::default()
    }
}

async fn asked(shop: &Shop, start: &DeviceStart) -> OAuthCode {
    shop.accounts.exchange(poll(start)).await.unwrap_err().body.error
}

async fn look(shop: &Shop, visit: &Visit, start: &DeviceStart) -> CodeAsk {
    shop.accounts.look_up_code(visit, &start.user_code.to_lowercase()).await.unwrap()
}

#[tokio::test]
async fn a_machine_without_a_browser_signs_in_with_a_typed_code() {
    let shop = Shop::new();
    let (budi, _) = shop.buyer("budi").await;
    let started = start(&shop, &network("203.0.113.50", "ID")).await;
    assert_eq!(
        (started.verification_uri.as_str(), started.expires_in, started.interval),
        ("https://example.com/device", 600, 5)
    );
    assert!(started.device_code.starts_with("blc_dc_"));
    assert_eq!(asked(&shop, &started).await, OAuthCode::AuthorizationPending);
    shop.db.later(Duration::from_secs(2));
    assert_eq!(asked(&shop, &started).await, OAuthCode::SlowDown);
    shop.db.later(Duration::from_secs(5));
    assert_eq!(asked(&shop, &started).await, OAuthCode::SlowDown, "the pause has grown to 10 seconds");
    shop.db.later(Duration::from_secs(15));
    assert_eq!(asked(&shop, &started).await, OAuthCode::AuthorizationPending);

    let visit = shop.visit(&budi);
    let ask = look(&shop, &visit, &started).await;
    assert_eq!(
        (ask.device_name.as_str(), ask.network.as_str(), ask.is_elsewhere),
        ("build-server", "203.0.113.50", false)
    );
    shop.accounts.approve_code(&visit, ask.id, allow(20_000)).await.unwrap();
    let answer = shop.accounts.exchange(poll(&started)).await.unwrap();
    assert_eq!(answer.scope, "account:read keys:read", "the box for keys was not ticked");
    assert!(is_open(&shop, &answer).await && pays(&shop, &answer).await);
    assert_eq!(asked(&shop, &started).await, OAuthCode::InvalidGrant);
    assert!(!is_open(&shop, &answer).await, "the second use has ended it");
}

#[tokio::test]
async fn a_stranger_who_sends_a_code_does_not_get_in_with_one_click() {
    let shop = Shop::new();
    let (budi, old) = shop.buyer("budi").await;
    let (_, dewi) = shop.buyer("dewi").await;
    shop.db.later(minutes(1));
    let started = start(&shop, &network("198.51.100.9", "RU")).await;
    let ask = look(&shop, &old, &started).await;
    assert!(ask.is_elsewhere && ask.country != old.network.country);
    let elsewhere = shop.accounts.approve_code(&old, ask.id.clone(), allow(1)).await;
    assert!(matches!(elsewhere, Err(CodeProblem::Elsewhere)));
    // The session was open before the program asked: the password is needed once more, also with the tick.
    let ticked = Allow { same_person: true, keys_write: true, ..allow(1) };
    let refused = shop.accounts.approve_code(&old, ask.id.clone(), ticked).await;
    assert!(matches!(refused, Err(CodeProblem::Key(KeyError::ConfirmFirst))));
    // The code belongs to whoever typed it first.
    let other = shop.accounts.look_up_code(&dewi, &started.user_code).await;
    assert!(matches!(other, Err(CodeProblem::Unknown)));
    assert!(matches!(shop.accounts.approve_code(&dewi, ask.id.clone(), ticked).await, Err(CodeProblem::Unknown)));
    assert!(matches!(shop.accounts.deny_code(&dewi, ask.id.clone()).await, Err(CodeProblem::Unknown)));
    let fresh = shop.visit(&budi);
    shop.accounts.deny_code(&fresh, ask.id.clone()).await.unwrap();
    assert_eq!(asked(&shop, &started).await, OAuthCode::AccessDenied);
    assert!(matches!(shop.accounts.approve_code(&fresh, ask.id, ticked).await, Err(CodeProblem::Unknown)));

    let started = start(&shop, &network("198.51.100.9", "RU")).await;
    let ask = look(&shop, &fresh, &started).await;
    shop.accounts.approve_code(&fresh, ask.id, ticked).await.unwrap();
    assert!(shop.accounts.exchange(poll(&started)).await.unwrap().scope.contains("keys:write"));
}

#[tokio::test]
async fn security_5_wrong_codes_are_counted_per_account_and_network() {
    let shop = Shop::new();
    let (budi, visit) = shop.buyer("budi").await;
    let started = start(&shop, &network("203.0.113.50", "ID")).await;
    for _ in 0..5 {
        assert!(matches!(shop.accounts.look_up_code(&visit, "BBBB-BBBB").await, Err(CodeProblem::Unknown)));
    }
    let again = shop.visit(&budi);
    let waits = shop.accounts.look_up_code(&again, &started.user_code).await;
    assert!(
        matches!(waits, Err(CodeProblem::Key(KeyError::Wait(w))) if w == minutes(15)),
        "a new sign-in does not help"
    );
    // Other people in the same network still can, until 20 codes were wrong together.
    for name in ["a", "b", "c"] {
        let (_, other) = shop.buyer(name).await;
        for _ in 0..5 {
            assert!(shop.accounts.look_up_code(&other, "CCCC-CCCC").await.is_err());
        }
    }
    let (_, last) = shop.buyer("d").await;
    assert!(matches!(
        shop.accounts.look_up_code(&last, &started.user_code).await,
        Err(CodeProblem::Key(KeyError::Wait(_)))
    ));
    shop.db.later(minutes(15));
    assert!(
        matches!(shop.accounts.look_up_code(&shop.visit(&budi), &started.user_code).await, Err(CodeProblem::Unknown)),
        "the program has waited too long"
    );
    assert_eq!(asked(&shop, &started).await, OAuthCode::ExpiredToken);
}

#[tokio::test]
async fn the_code_flow_can_be_switched_off_and_a_network_has_twenty_open_at_once() {
    let shop = Shop::new();
    let from = network("2001:db8:1:2::9", "ID");
    for _ in 0..20 {
        start(&shop, &from).await;
    }
    let neighbour = network("2001:db8:1:2::77", "ID");
    let refused = shop.accounts.start_code_sign_in("blance-cli", "", "x", &neighbour).await.unwrap_err();
    assert_eq!((refused.status, refused.body.error), (429, OAuthCode::SlowDown));
    start(&shop, &network("2001:db8:1:3::9", "ID")).await;
    shop.db
        .write(|tx| {
            let switch = NewSwitch {
                target: Target::DeviceFlow,
                reason: "phishing".to_owned(),
                public_text: None,
                stop_running: false,
                until: None,
            };
            switches::set(tx, &switch, "operator:test")
        })
        .await;
    let off = shop.accounts.start_code_sign_in("blance-cli", "", "x", &network("203.0.113.1", "ID")).await;
    assert_eq!(off.unwrap_err().body.error, OAuthCode::AccessDenied);
    let scope = shop.accounts.start_code_sign_in("blance-cli", "keys:everything", "x", &from).await;
    assert_eq!(scope.unwrap_err().body.error, OAuthCode::InvalidScope);
}

#[tokio::test]
async fn a_device_ends_after_90_quiet_days_or_one_year_and_when_it_signs_out() {
    let shop = Shop::new();
    let (budi, visit) = shop.buyer("budi").await;
    let day = hours(24);
    let used = shop.accounts.exchange(approved(&shop, &visit, 1_000).await).await.unwrap();
    let quiet = shop.accounts.exchange(approved(&shop, &visit, 1_000).await).await.unwrap();
    for _ in 0..4 {
        shop.db.later(day * 89);
        assert!(is_open(&shop, &used).await);
        assert!(shop.accounts.finish(minutes(1)).await);
        assert!(shop.accounts.finish(minutes(1)).await);
    }
    assert!(!is_open(&shop, &quiet).await);
    let visit = shop.visit(&budi);
    let grant = shop.accounts.token(&used.access_token, Scope::AccountRead, &Network::local()).await.unwrap();
    assert!(shop.accounts.token_lives(&grant).await.unwrap());
    shop.db.later(day * 9);
    assert!(!is_open(&shop, &used).await, "a year is over");
    assert!(!shop.accounts.token_lives(&grant).await.unwrap());
    assert!(shop.accounts.devices(&visit.customer).await.unwrap().iter().all(|device| device.ended.is_some()));

    let visit = shop.visit(&budi);
    let last = shop.accounts.exchange(approved(&shop, &visit, 1_000).await).await.unwrap();
    shop.accounts.revoke_token(Secret::new(last.api_key.clone())).await.unwrap();
    assert!(is_open(&shop, &last).await, "a key is no token");
    shop.accounts.revoke_token(Secret::new(last.access_token.clone())).await.unwrap();
    assert!(!is_open(&shop, &last).await && !pays(&shop, &last).await);
    shop.accounts.revoke_token(Secret::new(last.access_token.clone())).await.unwrap();
}

#[tokio::test]
async fn a_token_waits_while_the_account_is_on_hold_and_only_does_what_its_scopes_say() {
    let shop = Shop::new();
    let (budi, visit) = shop.buyer("budi").await;
    let started = start(&shop, &network("203.0.113.50", "ID")).await;
    let ask = look(&shop, &visit, &started).await;
    shop.accounts.approve_code(&visit, ask.id, allow(1_000)).await.unwrap();
    let answer = shop.accounts.exchange(poll(&started)).await.unwrap();
    let from = Network::local();
    let refused = shop.accounts.token(&answer.access_token, Scope::KeysWrite, &from).await;
    assert!(matches!(refused, Err(TokenError::ScopeMissing(Scope::KeysWrite))));
    let grant = shop.accounts.token(&answer.access_token, Scope::KeysRead, &from).await.unwrap();
    let key = shop.db.key(&budi).await;
    // Even a page that forgets to ask cannot change a key with it.
    let change = KeyChange { version: 1, ..KeyChange::default() };
    for refused in [
        shop.accounts.update_key(&grant, key.id, change).await.map(drop),
        shop.accounts.pause_key(&grant, key.id, true).await.map(drop),
        shop.accounts.delete_key(&grant, key.id).await,
        shop.accounts.stop_key_requests(&grant, key.id).await,
    ] {
        assert!(matches!(refused, Err(KeyError::ScopeMissing(Scope::KeysWrite))));
    }
    shop.db.sql("UPDATE users SET state = 'frozen'").await;
    assert!(matches!(
        shop.accounts.token(&answer.access_token, Scope::AccountRead, &from).await,
        Err(TokenError::OnHold)
    ));
    assert!(!shop.accounts.token_lives(&grant).await.unwrap());
    shop.db.sql("UPDATE users SET state = 'active'").await;
    assert!(is_open(&shop, &answer).await, "after the hold the device is still signed in");
}
