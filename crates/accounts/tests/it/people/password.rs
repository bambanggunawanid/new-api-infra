use blance_accounts::Role;
use blance_accounts::operators::By;
use blance_accounts::people::{Begun, PasswordError, ResetPage};
use blance_store::names::ResetPurpose;
use blance_testkit::{Fault, MockBreachList};

use super::codes::{enter_code, turn_on};
use super::*;

pub const NEW: &str = "hujan deras di bulan Juni";

/// Follows a link as the page does: the secret of a link that works goes into the cookie.
pub async fn follow(shop: &Shop, browser: &mut Browser, kind: Begun, link: &str) {
    assert!(link.starts_with(SITE), "links lead to our own site: {link}");
    let secret = link.split("?t=").nth(1).unwrap();
    let cookie = shop.accounts.open_link(kind, &browser.stranger(), secret).await.unwrap();
    browser.take(cookie.as_slice());
}

/// Asks for a link and takes it out of the newest mail.
pub async fn reset_link(shop: &Shop, email: &str) -> String {
    let before = shop.smtp.mails_to(email).len();
    shop.accounts.forgot(email, "", &Browser::new("198.51.100.7").net).await.unwrap();
    shop.settle().await;
    let link = |mail: &blance_testkit::Mail| mail.links().into_iter().find(|link| link.contains("/reset?t="));
    shop.smtp.mails_to(email)[before..].iter().find_map(link).unwrap()
}

pub async fn reset(shop: &Shop, browser: &mut Browser, password: &str) -> Result<(), PasswordError> {
    let stranger = browser.stranger();
    let cookies = shop.accounts.reset_password(&stranger, &secret(password), &browser.net).await?;
    browser.take(&cookies);
    Ok(())
}

/// PAR-296
/// E03: a reset works once, for 30 minutes, and the second factor stays on.
#[tokio::test]
async fn a_reset_link_works_once_and_ends_everything_that_was_signed_in() {
    let shop = Shop::open().await;
    let budi = shop.customer("budi").await;
    let mut old = shop.browser_of("budi").await;
    let (phone, _) = turn_on(&shop, &mut old).await;
    let link = reset_link(&shop, &budi.email).await;
    let mut browser = Browser::new("198.51.100.9");
    follow(&shop, &mut browser, Begun::Reset, &link).await;
    for _ in 0..3 {
        // Opening the page uses nothing up: mail programs open links too.
        let page = shop.accounts.reset_page(&browser.stranger()).await.unwrap();
        assert_eq!(page, Some(ResetPage { purpose: ResetPurpose::Reset, username: "budi".to_owned() }));
    }
    let short = reset(&shop, &mut browser, "short").await.unwrap_err();
    assert_eq!(short.to_string(), "Use at least 12 characters. A sentence is easy to remember.");
    let mut copy = browser.clone();
    reset(&shop, &mut browser, NEW).await.unwrap();
    assert!(matches!(reset(&shop, &mut copy, NEW).await, Err(PasswordError::DeadLink)));
    assert!(shop.try_visit(&mut browser).await.unwrap().is_none(), "nobody is signed in by a reset");
    assert!(shop.try_visit(&mut old).await.is_err());
    assert!(matches!(shop.sign_in(&mut old, "budi", PASSWORD).await, Err(SignInError::Wrong)));
    shop.db.clock.advance(Duration::from_secs(30));
    assert_eq!(
        shop.sign_in(&mut old, "budi", NEW).await.unwrap().to,
        "/login/code",
        "a mailbox never removes the codes"
    );
    enter_code(&shop, &mut old, &phone.code(&shop)).await.unwrap();
    shop.settle().await;
    assert_eq!(shop.smtp.mails_to(&budi.email).last().unwrap().subject(), "Your password was changed");
}

#[tokio::test]
async fn a_reset_link_dies_after_half_an_hour_or_with_a_newer_one() {
    let shop = Shop::open().await;
    let budi = shop.customer("budi").await;
    let first = reset_link(&shop, &budi.email).await;
    let second = reset_link(&shop, &budi.email).await;
    let mut browser = Browser::new("198.51.100.9");
    follow(&shop, &mut browser, Begun::Reset, &first).await;
    assert!(shop.accounts.reset_page(&browser.stranger()).await.unwrap().is_none());
    assert!(matches!(reset(&shop, &mut browser, NEW).await, Err(PasswordError::DeadLink)));
    follow(&shop, &mut browser, Begun::Reset, &second).await;
    shop.db.clock.advance(minutes(30));
    assert!(matches!(reset(&shop, &mut browser, NEW).await, Err(PasswordError::DeadLink)));
    assert!(shop.accounts.open_link(Begun::Reset, &browser.stranger(), "x.y").await.unwrap().is_none());
}

#[tokio::test]
async fn a_reset_lets_the_owner_in_when_strangers_have_filled_the_counters() {
    let shop = Shop::open().await;
    let budi = shop.customer("budi").await;
    for number in 0..25 {
        shop.sign_in(&mut Browser::new(&format!("203.0.113.{number}")), "budi", "not the password").await.unwrap_err();
    }
    shop.settle().await;
    let mut browser = Browser::new("198.51.100.9");
    assert!(matches!(shop.sign_in(&mut browser, "budi", PASSWORD).await, Err(SignInError::Wait(_))));
    let link = reset_link(&shop, &budi.email).await;
    follow(&shop, &mut browser, Begun::Reset, &link).await;
    reset(&shop, &mut browser, NEW).await.unwrap();
    shop.sign_in(&mut browser, "budi", NEW).await.unwrap();
}

/// PAR-296
#[tokio::test]
async fn changing_the_password_signs_the_others_out_and_keeps_api_keys() {
    let shop = Shop::open().await;
    let budi = shop.customer("budi").await;
    let key = shop.db.key(&budi).await;
    let mut other = shop.browser_of("budi").await;
    let mut browser = shop.browser_of("budi").await;
    let visit = shop.visit(&mut browser).await;
    let same_name = shop.accounts.change_password(&visit, &secret("budi budi budi"), false).await;
    assert!(matches!(same_name, Err(PasswordError::Rule(_))));
    browser.take(&shop.accounts.change_password(&visit, &secret(NEW), false).await.unwrap());
    shop.visit(&mut browser).await;
    assert!(shop.try_visit(&mut other).await.is_err());
    let state: String = shop.db.one(format!("SELECT state FROM api_keys WHERE id = {}", key.row.0)).await;
    assert_eq!(state, "active", "a changed password must not stop a product");
    shop.settle().await;
    assert_eq!(shop.smtp.mails_to(&budi.email)[0].subject(), "Your password was changed");
}

#[tokio::test]
async fn programs_end_with_a_reset_and_the_keys_they_made_stop() {
    let shop = Shop::open().await;
    let budi = shop.customer("budi").await;
    let plain = shop.db.key(&budi).await;
    let user = budi.user.0;
    shop.db
        .sql(format!(
            "INSERT INTO devices (id, public_id, user_id, client, flow, name, scopes, token_hash, created_at, last_seen_at, expires_at)
             VALUES (1, '{}', {user}, 'blance-cli', 'browser', 'laptop', '[]', randomblob(32), 1, 1, 9999999999999)",
            blance_common::Id::<blance_common::Dev>::random()
        ))
        .await;
    let own = shop.db.key_with(&budi, |key| (key.kind, key.device) = (blance_shapes::KeyKind::Device, Some(1))).await;
    let made = shop.db.key_with(&budi, |key| key.device = Some(1)).await;
    let link = reset_link(&shop, &budi.email).await;
    let mut browser = Browser::new("198.51.100.9");
    follow(&shop, &mut browser, Begun::Reset, &link).await;
    reset(&shop, &mut browser, NEW).await.unwrap();
    let state = async |key: &blance_testkit::TestKey| {
        shop.db.one::<String>(format!("SELECT state FROM api_keys WHERE id = {}", key.row.0)).await
    };
    assert_eq!(
        (state(&plain).await, state(&own).await, state(&made).await),
        ("active".into(), "deleted".into(), "paused".into())
    );
    assert_eq!(
        shop.db.one::<i64>("SELECT count(*) FROM devices WHERE ended_at IS NOT NULL AND token_hash IS NULL").await,
        1
    );
}

#[tokio::test]
async fn an_operator_hands_a_new_customer_one_link_for_the_first_password() {
    let shop = Shop::open().await;
    let ayu = shop.db.operator("ayu", Role::Staff).await;
    let new = shop.db.customer_with("toko", |new| new.email = None).await;
    let link = async |visit: blance_accounts::OpsVisit| {
        let made = shop.accounts.new_password_link(By::operator(&visit), new.id, "asked by phone".to_owned()).await;
        made.map(|made| made.link)
    };
    let first = link(ayu.visit.clone()).await.unwrap();
    let second = link(ayu.visit.clone()).await.unwrap();
    let mut browser = Browser::new("198.51.100.9");
    follow(&shop, &mut browser, Begun::Reset, first.expose()).await;
    assert!(shop.accounts.reset_page(&browser.stranger()).await.unwrap().is_none());
    follow(&shop, &mut browser, Begun::Reset, second.expose()).await;
    shop.db.clock.advance(days(2));
    assert_eq!(shop.accounts.reset_page(&browser.stranger()).await.unwrap().unwrap().purpose, ResetPurpose::Set);
    reset(&shop, &mut browser, NEW).await.unwrap();
    // Once it has a password, an operator can no longer make one.
    assert!(link(ayu.visit.clone()).await.is_err());
    shop.sign_in(&mut browser, "toko", NEW).await.unwrap();
    assert!(link(ayu.visit).await.is_err());
}

#[tokio::test]
async fn a_leaked_password_is_refused_and_only_five_letters_of_its_hash_leave() {
    let list = MockBreachList::start().await;
    list.leak("hujan deras kemarin sore", 7);
    let shop = Shop::open_with(|config| config.breach_list = Some(list.url())).await;
    shop.customer("budi").await;
    let mut browser = shop.browser_of("budi").await;
    let visit = shop.visit(&mut browser).await;
    let error = shop.accounts.change_password(&visit, &secret("hujan deras kemarin sore"), false).await.unwrap_err();
    assert_eq!(error.to_string(), "This password appears in known data leaks. Choose another one.");
    let asked = list.last();
    assert_eq!((asked.path.len(), asked.header("add-padding").as_deref()), ("/range/ABCDE".len(), Some("true")));
    // When the list does not answer in time, the shipped rules decide alone.
    list.fault(Fault::Hang);
    shop.accounts.change_password(&visit, &secret("hujan deras kemarin sore"), false).await.unwrap();
}

#[tokio::test]
async fn without_mail_nobody_is_told_that_a_link_is_on_its_way() {
    let shop = Shop::open_with(|config| config.mail = MailWay::Off).await;
    let said = shop.accounts.forgot("budi@example.com", "", &Browser::new("198.51.100.9").net).await;
    assert_eq!(said, Err(people::ForgotError::NoMail));
}

/// A link on any website can open another link in the same browser while a form is open.
#[tokio::test]
async fn a_form_belongs_to_the_link_it_was_opened_with() {
    let shop = Shop::open().await;
    let (budi, citra) = (shop.customer("budi").await, shop.customer("citra").await);
    let (his, hers) = (reset_link(&shop, &budi.email).await, reset_link(&shop, &citra.email).await);
    let mut browser = Browser::new("198.51.100.9");
    follow(&shop, &mut browser, Begun::Reset, &his).await;
    let mark = shop.accounts.link_mark(Begun::Reset, &browser.stranger());
    assert!(shop.accounts.is_same_link(Begun::Reset, &browser.stranger(), &mark));
    let secret = his.split("?t=").nth(1).unwrap();
    assert!(!mark.is_empty() && !mark.contains(secret));
    follow(&shop, &mut browser, Begun::Reset, &hers).await;
    for wrong in [mark.as_str(), "", "x"] {
        assert!(!shop.accounts.is_same_link(Begun::Reset, &browser.stranger(), wrong), "{wrong}");
    }
    let dead = "a".repeat(43);
    assert!(shop.accounts.open_link(Begun::Reset, &browser.stranger(), &dead).await.unwrap().is_none());
    assert!(shop.accounts.has_link(Begun::Reset, &browser.stranger()).await.unwrap(), "a dead link takes nothing away");
    assert!(!shop.accounts.has_link(Begun::Undo, &browser.stranger()).await.unwrap());
}
