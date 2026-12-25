//! Account: every page of 50-web.md 3, last lines (PAR-104, PAR-105).

use std::time::Duration;

use blance_common::Network;
use blance_shapes::LinkClaim;
use blance_testkit::authenticator_code;

use crate::auth::programs::{authorize, signed_in};
use crate::auth::{link, mail_with};
use crate::stage::{Agent, PASSWORD, Stage};

const NEW: &str = "rendang padang siang hari";
/// Longer than any confirmation counts, shorter than a session.
const LATER: Duration = Duration::from_secs(16 * 60);

pub async fn open() -> (Stage, Agent) {
    let stage = Stage::open().await;
    stage.customer("rina").await;
    let agent = stage.agent_of("rina").await;
    (stage, agent)
}

#[tokio::test]
async fn par_104_the_page_says_how_the_account_stands_and_leads_to_every_change() {
    let (_stage, mut agent) = open().await;
    let page = agent.get("/app/account").await;
    page.keeps_the_rules();
    assert_eq!(
        page.text("h1").replace('\u{a0}', " "),
        "3 of 4 protections are in place. Your password alone opens this account."
    );
    assert_eq!((page.count(".guards .is-laid"), page.count(".guards .is-bare")), (3, 1));
    assert_eq!(page.attr(".guards .is-bare .button", "href").as_deref(), Some("/app/account/2fa"));
    for path in ["email", "password", "2fa", "sessions", "devices", "tokens", "telegram", "notices", "export", "close"]
    {
        assert_eq!(page.count(&format!("main a[href='/app/account/{path}']")), 1, "{path}");
        let got = agent.get(&format!("/app/account/{path}")).await;
        got.keeps_the_rules();
        assert_eq!(got.text(".back"), "Account", "{path}");
        assert_eq!(got.attr(".me", "aria-current").as_deref(), Some("page"), "{path}");
    }
    agent.get("/app/account").await;
    let fields = [("display_name", "Rina Wijaya"), ("zone", "Asia/Makassar"), ("language", "id")];
    let got = agent.send("/app/account", &fields).await;
    let page = agent.follow(got).await;
    assert!(
        page.attr(".me", "aria-label").as_deref() == Some("Account of Rina Wijaya")
            && page.words().contains("Times are WITA."),
        "{}",
        page.words()
    );
    assert_eq!(page.attr("#language option[selected]", "value").as_deref(), Some("id"));
    let got = agent.send("/app/account", &[("display_name", &"x".repeat(61))]).await;
    assert_eq!((got.status, got.error("display_name").as_str()), (422, "Use at most 60 characters."));
    got.keeps_the_rules();
    let got = agent.send("/app/account", &[("display_name", ""), ("zone", "Asia/Kolkata")]).await;
    assert_eq!(got.error("zone"), "Choose a time zone from the list.");
    agent.get("/app/account").await;
    let got = agent.send("/app/account/theme", &[("theme", "dark")]).await;
    let page = agent.follow(got).await;
    assert_eq!(page.attr("html", "data-theme").as_deref(), Some("dark"));
}

/// accounts.md 4.9
#[tokio::test]
async fn a_new_address_counts_after_its_code_and_the_old_one_is_told() {
    let (stage, mut agent) = open().await;
    let page = agent.get("/app/account/email").await;
    assert!(page.text(".half").starts_with("rina@example.com counts now"), "{}", page.text(".half"));
    let got = agent.send("/app/account/email", &[("email", "rina")]).await;
    assert_eq!((got.status, got.error("email").is_empty()), (422, false));
    let got = agent.send("/app/account/email", &[("email", "new@example.com")]).await;
    let page = agent.follow(got).await;
    page.keeps_the_rules();
    assert_eq!(page.text(".mailbox"), "new@example.com");
    let mail = mail_with(&stage, "new@example.com", "code").await;
    let page = agent.get("/app/account/email").await;
    assert!(page.text(".account-task p").starts_with("We sent a 6-digit code."), "{}", page.text(".account-task"));
    assert!(page.text(".half").contains("new@example.com waits for its code"));
    assert_eq!(agent.get("/app/account/email?another").await.count("#email"), 1);
    agent.get("/app/account/email").await;
    let got = agent.send("/app/account/email/code", &[("code", "000000")]).await;
    assert_eq!((got.status, got.error("code").as_str()), (422, "That code is wrong. 4 tries left."));
    let got = agent.send("/app/account/email", &[]).await;
    let page = agent.follow(got).await;
    assert!(page.text(".flash").starts_with("You can send a new code in"), "{}", page.text(".flash"));
    let code: String =
        mail.text().split_whitespace().find(|w| w.len() == 6 && w.parse::<u32>().is_ok()).unwrap().into();
    let got = agent.send("/app/account/email/code", &[("code", &code)]).await;
    let page = agent.follow(got).await;
    assert!(page.words().contains("new@example.com") && page.text(".flash").contains("is changed"));
    let told = mail_with(&stage, "rina@example.com", "changed").await;
    assert!(link(&told, "/email/undo").contains("t="));
}

#[tokio::test]
async fn a_new_password_wants_the_old_one_and_signs_out_the_others() {
    let (stage, mut agent) = open().await;
    let mut other = stage.agent_of("rina").await;
    stage.db.later(LATER);
    let page = agent.get("/app/account/password").await;
    page.keeps_the_rules();
    assert_eq!(page.count("#_proof"), 1, "the confirmation is older than 15 minutes");
    let got = agent.send("/app/account/password", &[("password", NEW)]).await;
    assert_eq!(got.status, 422);
    let got = agent.send("/app/account/password", &[("password", NEW), ("_proof", "no no no no no")]).await;
    assert_eq!((got.status, got.error("_proof").as_str()), (422, "That password is wrong."));
    let got = agent.send("/app/account/password", &[("password", "short"), ("_proof", PASSWORD)]).await;
    assert_eq!((got.status, got.error("password").is_empty()), (422, false));
    assert_eq!(got.attr("#password", "value").unwrap_or_default(), "", "a password never comes back");
    let got = agent.send("/app/account/password", &[("password", NEW)]).await;
    let page = agent.follow(got).await;
    assert_eq!(page.text(".flash"), "Your password is changed. Other browsers and programs are signed out.");
    assert_eq!(other.get("/app/account").await.leads_to(), "/login?ended=1&return_to=/app/account");
}

/// accounts.md 4.10
#[tokio::test]
async fn a_second_factor_begins_with_a_right_code_and_its_recovery_codes_are_shown_once() {
    let (stage, mut agent) = open().await;
    let page = agent.get("/app/account/2fa").await;
    assert!(page.text("h1").starts_with("Your password alone opens this account."));
    let got = agent.send("/app/account/2fa/start", &[]).await;
    let page = agent.follow(got).await;
    page.keeps_the_rules();
    assert_eq!(page.count("svg.qr"), 1);
    let secret = page.text("#secret");
    let got = agent.send("/app/account/2fa/finish", &[("code", "12")]).await;
    assert_eq!((got.status, got.error("code").is_empty(), got.text("#secret")), (422, false, secret.clone()));
    let code = authenticator_code(&secret, stage.db.store.now());
    let page = agent.send("/app/account/2fa/finish", &[("code", &code)]).await;
    page.keeps_the_rules();
    assert_eq!((page.status, page.count(".recovery li")), (200, 10));
    let page = agent.get("/app/account/2fa").await;
    page.keeps_the_rules();
    assert_eq!(page.text("h1"), "Two-factor sign-in is on. 10\u{a0}recovery codes are left.");
    assert_eq!(page.count(".recovery"), 0);
    let page = agent.send("/app/account/2fa/codes", &[]).await;
    page.keeps_the_rules();
    assert!(page.words().contains("The old ones no longer work."));
    // A quarter of an hour later both want a code first.
    stage.db.later(LATER);
    let page = agent.get("/app/account/2fa").await;
    assert_eq!(page.attr(".account-task .button", "href").as_deref(), Some("/confirm?next=/app/account/2fa"));
    agent.get("/confirm?next=/app/account/2fa").await;
    let code = authenticator_code(&secret, stage.db.store.now());
    let got = agent.send("/confirm", &[("_proof", &code)]).await;
    let page = agent.follow(got).await;
    assert_eq!(page.path, "/app/account/2fa");
    let got = agent.send("/app/account/2fa/stop", &[]).await;
    let page = agent.follow(got).await;
    assert!(page.text("h1").starts_with("Your password alone opens this account."));
}

#[tokio::test]
async fn browsers_can_be_signed_out_one_by_one_and_all_at_once() {
    let (stage, mut agent) = open().await;
    let mut second = stage.agent_of("rina").await;
    let mut third = stage.agent_of("rina").await;
    let page = agent.get("/app/account/sessions").await;
    page.keeps_the_rules();
    assert_eq!((page.count(".session"), page.count(".session form")), (3, 2), "not this one");
    assert!(page.count(".account-events tbody tr") >= 3, "every sign-in is written down");
    let end = page.attr(".session form", "action").unwrap();
    let got = agent.send(&end, &[]).await;
    assert_eq!(agent.follow(got).await.text(".flash"), "That browser is signed out.");
    let alive = [second.get("/app/account").await.status, third.get("/app/account").await.status];
    assert_eq!(alive.iter().filter(|status| **status == 200).count(), 1);
    let form = agent.form("/app/account/sessions/others", &[("programs", "yes")]);
    let got = agent.post("/app/account/sessions/others", &form).await;
    let page = agent.follow(got).await;
    assert_eq!(page.text(".flash"), "1 other browser is signed out, and so is every program.");
    assert_eq!(page.count(".session"), 1);
    let form = agent.form("/app/account/sessions/others", &[]);
    let got = agent.post("/app/account/sessions/x/end", &form).await;
    assert_eq!(got.status, 404, "there never was such a browser in this account");
}

/// 35-security.md 5: what a program may do and spend, and what stops with it.
#[tokio::test]
async fn a_program_is_listed_with_its_key_and_is_signed_out_after_a_question() {
    let (stage, mut agent) = open().await;
    let page = agent.get("/app/account/devices").await;
    assert!(page.text("h1").starts_with("No program is signed in."));
    signed_in(&stage, &mut agent, "rina-laptop").await;
    // Another one was allowed and has not come back yet.
    agent.get(&authorize("server")).await;
    agent.send("/authorize", &[("answer", "allow")]).await;
    let page = agent.get("/app/account/devices").await;
    page.keeps_the_rules();
    let words = page.text(".programs:last-of-type");
    assert!(page.words().contains("Command line, signed in with the browser"), "{words}");
    assert!(page.words().contains("Rp\u{a0}50.000 a month") && page.words().contains("Allowed, but not signed in yet"));
    let deny = page.attr("form[action$='/deny']", "action").unwrap();
    let got = agent.send(&deny, &[]).await;
    let page = agent.follow(got).await;
    assert_eq!(page.text(".flash"), "The program cannot sign in any more.");
    let ask = page.attr("a[href$='/remove']", "href").unwrap();
    let page = agent.get(&ask).await;
    page.keeps_the_rules();
    assert_eq!(page.text("h1"), "Sign out rina-laptop?");
    let got = agent.send(&ask, &[]).await;
    let page = agent.follow(got).await;
    page.keeps_the_rules();
    assert!(page.words().contains("In the last 90 days") && page.words().contains("removed"));
    assert_eq!(agent.get(&ask).await.status, 404, "it is over");
    assert_eq!(agent.get("/app/account/devices/x/remove").await.status, 404);
    // Somebody else finds nothing there.
    stage.customer("budi").await;
    let mut budi = stage.agent_of("budi").await;
    budi.get("/app/account").await;
    let form = budi.form("/app/account/theme", &[]);
    assert_eq!(budi.post(&ask, &form).await.status, 404);
}

#[tokio::test]
async fn a_token_is_shown_once_and_says_what_it_may_spend() {
    let (stage, mut agent) = open().await;
    let page = agent.get("/app/account/tokens").await;
    page.keeps_the_rules();
    assert_eq!(page.count("input[name=scopes][checked]"), 2, "making keys is a box that is not ticked");
    let got = agent.send("/app/account/tokens", &[("name", "")]).await;
    assert_eq!((got.status, got.error("name").is_empty()), (422, false));
    got.keeps_the_rules();
    let write = "&scopes=keys%3Awrite";
    let body = agent.form("/app/account/tokens", &[("name", "monthly report"), ("cap", "own"), ("own", "x")]) + write;
    let got = agent.post("/app/account/tokens", &body).await;
    assert_eq!((got.status, got.error("own").is_empty()), (422, false), "{}", got.words());
    let body = agent.form("/app/account/tokens", &[("name", "monthly report"), ("cap", "own"), ("own", "75.000")]);
    let made = agent.post("/app/account/tokens", &body).await;
    made.keeps_the_rules();
    let token = made.text("#token");
    assert!(made.status == 200 && token.starts_with("blc_pt_"), "{}", made.words());
    assert_eq!(agent.post("/app/account/tokens", &body).await.text("#token"), token, "a double click");
    // The page was still open, and another name was typed into it.
    let other = agent.post("/app/account/tokens", &body.replace("monthly", "weekly")).await;
    assert!(other.status == 422 && other.words().contains("This form has made a token already."), "{}", other.words());
    let page = agent.get("/app/account/tokens").await;
    page.keeps_the_rules();
    assert_eq!((page.count(".program"), page.words().contains(&token)), (1, false));
    assert!(page.words().contains("Rp\u{a0}75.000 a month") && page.words().contains(&token[token.len() - 4..]));
    let grant = stage.accounts.token(&token, blance_shapes::Scope::KeysWrite, &Network::local()).await;
    assert!(grant.is_ok());
    let ask = page.attr("a[href$='/remove']", "href").unwrap();
    assert_eq!(agent.get(&ask).await.text("h1"), "Delete the token monthly report?");
    let got = agent.send(&ask, &[]).await;
    assert!(agent.follow(got).await.text("h1").starts_with("No personal tokens."));
    assert!(stage.accounts.token(&token, blance_shapes::Scope::AccountRead, &Network::local()).await.is_err());
}

/// The keys of a token that ended by time go on until somebody presses the button.
#[tokio::test]
async fn keys_of_an_ended_token_are_paused_with_one_button() {
    let (stage, mut agent) = open().await;
    agent.get("/app/account/tokens").await;
    let body = agent.form("/app/account/tokens", &[("name", "nightly"), ("days", "30")]) + "&scopes=keys%3Awrite";
    let token = agent.post("/app/account/tokens", &body).await.text("#token");
    let grant = stage.accounts.token(&token, blance_shapes::Scope::KeysWrite, &Network::local()).await.unwrap();
    let new = serde_json::json!({ "name": "made-by-script", "cap_idr_micro": blance_money::Micros::rupiah(10_000) });
    stage.accounts.create_key(&grant, serde_json::from_value(new).unwrap(), None).await.unwrap();
    stage.db.later(Duration::from_secs(31 * 86_400));
    let mut agent = stage.agent_of("rina").await;
    let page = agent.get("/app/account/tokens").await;
    page.keeps_the_rules();
    assert!(page.words().contains("its time was over") && page.words().contains("made-by-script"));
    let stop = page.attr("form[action$='/stop']", "action").unwrap();
    let got = agent.send(&stop, &[]).await;
    let page = agent.follow(got).await;
    assert_eq!((page.text(".flash").as_str(), page.count("form[action$='/stop']")), ("1 key is paused.", 0));
}

/// E39, the half of the website: nothing works before Allow, and a forwarded link links nothing.
#[tokio::test]
async fn e39_telegram_needs_connect_there_and_allow_here() {
    let (stage, mut agent) = open().await;
    let off = agent.get("/app/account/telegram").await;
    off.keeps_the_rules();
    assert!(off.text("h1").starts_with("Telegram is not switched on."), "{}", off.text("h1"));
    assert_eq!(off.count("form[action='/app/account/telegram']"), 0, "nothing to send while no bot runs");
    // A page from before the bot was switched off still has the form.
    let form = agent.form("/logout", &[("cap", "25000")]);
    let got = agent.post("/app/account/telegram", &form).await;
    assert_eq!((got.status, got.text(".account-problem").contains("not switched on")), (422, true));
    stage.accounts.remember_bot("example_bot".to_owned()).await.unwrap();
    agent.get("/app/account/telegram").await;
    let page = agent.send("/app/account/telegram", &[("cap", "25000")]).await;
    page.keeps_the_rules();
    let address = page.attr(".steps a", "href").unwrap();
    let code = address.strip_prefix("https://t.me/example_bot?start=").unwrap().to_owned();
    assert_eq!((page.count("svg.qr"), code.len()), (1, 22));
    let claim = |code: &str| LinkClaim {
        code: code.to_owned(),
        telegram_user_id: 77,
        name: "Budi (@budi)".to_owned(),
        username: Some("mallory".to_owned()),
        language: "en".to_owned(),
    };
    stage.accounts.claim_telegram(claim(&code)).await.unwrap();
    let page = agent.get("/app/account/telegram").await;
    page.keeps_the_rules();
    assert_eq!(page.text("h1"), "“Budi (@budi)” wants to connect. Is that you?");
    assert!(page.text(".facts").ends_with("User name@mallory"), "{}", page.text(".facts"));
    let refuse = page.attr("form[action$='/refuse']", "action").unwrap();
    let got = agent.send(&refuse, &[]).await;
    assert_eq!(agent.follow(got).await.text(".flash"), "Nothing was connected.");

    let page = agent.send("/app/account/telegram", &[("cap", "25000")]).await;
    let code = page.attr(".steps a", "href").unwrap().rsplit('=').next().unwrap().to_owned();
    assert_eq!(agent.get("/app/account/telegram").await.count(".account-offered"), 1);
    stage.accounts.claim_telegram(claim(&code)).await.unwrap();
    let page = agent.get("/app/account/telegram").await;
    let allow = page.attr("form[action$='/allow']", "action").unwrap();
    let got = agent.send(&allow, &[]).await;
    let page = agent.follow(got).await;
    page.keeps_the_rules();
    assert_eq!(page.text(".flash"), "Telegram is connected. You get a mail about it.");
    assert!(!page.words().contains("Mallory"), "the name is forgotten after the answer");
    let ask = page.attr("a[href$='/remove']", "href").unwrap();
    assert_eq!(agent.get(&ask).await.text("h1"), "Disconnect Telegram?");
    let got = agent.send(&ask, &[]).await;
    assert!(agent.follow(got).await.text("h1").starts_with("Telegram is not connected."));
}

#[tokio::test]
async fn notices_are_chosen_by_kind_and_way_with_a_level() {
    let (_stage, mut agent) = open().await;
    let page = agent.get("/app/account/notices").await;
    assert_eq!((page.count(".notices tbody tr"), page.count(".notices input[checked]")), (4, 8), "all are on at first");
    let token = agent.form("/app/account/notices", &[("mail", ""), ("telegram", ""), ("level", "")]);
    let body = format!("{token}&mail=low_balance&telegram=key_at_cap&level=30.000");
    let got = agent.post("/app/account/notices", &body).await;
    assert_eq!(agent.follow(got).await.text(".flash"), "Your choice of notices is saved.");
    let page = agent.get("/app/account/notices").await;
    assert_eq!(page.count(".notices input[checked]"), 2);
    assert_eq!(page.attr("#level", "value").as_deref(), Some("30.000"));
    let got = agent.send("/app/account/notices", &[("level", "much")]).await;
    assert_eq!((got.status, got.error("level").is_empty()), (422, false));
    got.keeps_the_rules();
}

/// 30-accounts.md 18
#[tokio::test]
async fn the_export_wants_a_confirmation_and_is_made_while_it_is_sent() {
    let (stage, mut agent) = open().await;
    stage.db.later(LATER);
    let page = agent.get("/app/account/export").await;
    page.keeps_the_rules();
    let confirm = page.attr(".account-task .button", "href").unwrap();
    assert_eq!(agent.get("/app/account/export.zip").await.leads_to(), confirm);
    agent.get(&confirm).await;
    let got = agent.send("/confirm", &[("_proof", PASSWORD)]).await;
    let page = agent.follow(got).await;
    assert_eq!(page.attr(".account-task .button", "href").as_deref(), Some("/app/account/export.zip"));
    let file = agent.get("/app/account/export.zip").await;
    assert_eq!((file.status, file.header("content-type")), (200, "application/zip"));
    assert!(file.header("content-disposition").starts_with("attachment; filename=\"account-2026-"));
    assert!(file.body.contains("account.json") && file.header("cache-control").contains("no-store"));
    agent.get("/app/account/export").await;
    let got = agent.send("/app/account/export", &[("kind", "correct")]).await;
    let page = agent.follow(got).await;
    page.keeps_the_rules();
    assert!(page.text(".flash").starts_with("We have your request and answer it by"));
    assert!(page.text(".asked").contains("Open, answer by"));
}

/// PAR-105, 30-accounts.md 11
#[tokio::test]
async fn par_105_closing_asks_about_the_credit_and_ends_everything() {
    let stage = Stage::open().await;
    let rina = stage.customer("rina").await;
    stage.db.credit(rina.user, blance_money::Micros::rupiah(5_000)).await;
    let mut agent = stage.agent_of("rina").await;
    let page = agent.get("/app/account/close").await;
    page.keeps_the_rules();
    assert!(page.words().contains("Rp\u{a0}5.000 of credit is left."));
    let got = agent.send("/app/account/close", &[]).await;
    assert_eq!((got.status, got.error("credit").as_str()), (422, "Say what happens to your credit."));
    let page = agent.send("/app/account/close", &[("credit", "keep")]).await;
    assert_eq!((page.status, page.text("h1").as_str()), (200, "Your account is closed"));
    assert!(page.words().contains("Rp\u{a0}5.000 of credit waits until we have talked about it."));
    let state: String = stage.db.one(format!("SELECT state FROM users WHERE id = {}", rina.user.0)).await;
    assert_eq!(state, "closing", "none of its keys works in this state");
    assert!(agent.get("/app/account").await.leads_to().starts_with("/login"));
}
