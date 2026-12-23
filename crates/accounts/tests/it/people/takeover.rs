//! Attempts to stay in or to get in after the owner has acted, or with half of what is needed.

use blance_accounts::AuthError;
use blance_accounts::people::{Begun, ConfirmError, EmailError};
use blance_store::{StoreError, ring};
use blance_testkit::{SmtpStage, SmtpTrouble};
use blance_vault::Purpose;

use super::address::change;
use super::codes::{enter_code, next_step, turn_on};
use super::password::{NEW, follow, reset, reset_link};
use super::sign_up::{begin, finish};
use super::*;

async fn undo_link(shop: &Shop, email: &str) -> String {
    shop.settle().await;
    let mails = shop.smtp.mails_to(email);
    mails.iter().flat_map(|mail| mail.links()).find(|link| link.contains("/email/undo?t=")).unwrap()
}

/// Sends sign-ins with the old password that are under way while the owner uses a reset link. Returns the browsers that
/// got in.
async fn sign_in_during_a_reset(shop: &Arc<Shop>, email: &str) -> Vec<Browser> {
    let link = reset_link(shop, email).await;
    let mut owner = Browser::new("198.51.100.9");
    follow(shop, &mut owner, Begun::Reset, &link);
    let is_over = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let thieves: Vec<_> = (0..3)
        .map(|number| {
            let (shop, is_over) = (shop.clone(), is_over.clone());
            tokio::spawn(async move {
                let mut inside = Vec::new();
                while !is_over.load(std::sync::atomic::Ordering::Relaxed) {
                    let mut thief = Browser::new(&format!("203.0.113.{number}"));
                    if shop.sign_in(&mut thief, "budi", PASSWORD).await.is_ok() {
                        inside.push(thief);
                    }
                    tokio::task::yield_now().await;
                }
                inside
            })
        })
        .collect();
    // They run until the reset has been written, so some are always between the password and the session.
    while shop.db.one::<i64>("SELECT count(*) FROM sessions").await < 3 {
        tokio::task::yield_now().await;
    }
    reset(shop, &mut owner, NEW).await.unwrap();
    is_over.store(true, std::sync::atomic::Ordering::Relaxed);
    let mut inside = Vec::new();
    for thief in thieves {
        inside.extend(thief.await.unwrap());
    }
    shop.settle().await;
    inside
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn a_reset_ends_every_session_of_the_old_password_and_it_never_comes_back() {
    for round in 0..8 {
        let shop = Arc::new(Shop::open().await);
        let budi = shop.customer("budi").await;
        if round % 2 == 0 {
            // A hash that is renewed after the first sign-in: the renewal of the old password must not win.
            shop.give_hash(budi.user, &bcrypt::hash(PASSWORD, 6).unwrap()).await;
        }
        for mut thief in sign_in_during_a_reset(&shop, &budi.email).await {
            assert!(!matches!(shop.try_visit(&mut thief).await, Ok(Some(_))), "round {round}");
        }
        assert_eq!(shop.db.one::<i64>("SELECT count(*) FROM sessions WHERE ended_at IS NULL").await, 0);
        let old = shop.sign_in(&mut Browser::new("203.0.113.200"), "budi", PASSWORD).await;
        assert!(matches!(old, Err(SignInError::Wrong)), "round {round}: {old:?}");
        shop.sign_in(&mut Browser::new("198.51.100.9"), "budi", NEW).await.unwrap();
    }
}

#[tokio::test]
async fn a_half_finished_sign_in_dies_with_the_password_it_began_with() {
    let shop = Shop::open().await;
    let budi = shop.customer("budi").await;
    let (phone, codes) = turn_on(&shop, &mut shop.browser_of("budi").await).await;
    next_step(&shop);
    let mut thief = Browser::new("203.0.113.1");
    assert_eq!(shop.sign_in(&mut thief, "budi", PASSWORD).await.unwrap().to, "/login/code");
    let link = reset_link(&shop, &budi.email).await;
    let mut owner = Browser::new("198.51.100.9");
    follow(&shop, &mut owner, Begun::Reset, &link);
    reset(&shop, &mut owner, NEW).await.unwrap();
    for code in [phone.code(&shop), codes.0[0].expose().clone()] {
        assert!(matches!(enter_code(&shop, &mut thief, &code).await, Err(people::CodeError::Over)));
    }
}

/// The thief takes every new secret that is offered and never uses one, so that the owner's browser never gets one.
#[tokio::test]
async fn whoever_takes_every_new_secret_and_uses_none_is_found_out_after_two_days() {
    let shop = Shop::open().await;
    let budi = shop.customer("budi").await;
    let mut home = shop.browser_of("budi").await;
    let mut thief = home.clone();
    // Nobody has to ask before the first day is over: nothing changes until then.
    shop.db.clock.advance(minutes(23 * 60));
    let mut hours = 23;
    let found_out = loop {
        for _ in 0..10 {
            shop.db.clock.advance(minutes(6));
            // It throws the cookies of the answer away.
            let _ = shop.accounts.visit(&thief.headers(), &thief.net).await;
        }
        hours += 1;
        match shop.try_visit(&mut home).await {
            Ok(_) => assert!(hours <= 48, "the copy works for more than two days"),
            Err(error) => break error,
        }
    };
    assert!(hours >= 48, "an honest browser has two days to get an answer: {hours}");
    assert!(matches!(found_out, AuthError::Ended { .. } | AuthError::UsedTwice { .. }));
    assert!(shop.try_visit(&mut thief).await.is_err());
    shop.settle().await;
    let mails = shop.smtp.mails_to(&budi.email);
    assert_eq!(mails.last().unwrap().subject(), "We signed you out in one browser");
}

/// A cookie that was copied days after the sign-in is not enough for anything that changes who can sign in.
#[tokio::test]
async fn a_copied_cookie_alone_never_leads_to_a_first_address_and_a_new_password() {
    let shop = Shop::open().await;
    let budi = shop.db.customer_with("budi", |new| new.email = None).await;
    shop.give_password(budi.user, PASSWORD).await;
    let mut thief = shop.browser_of("budi").await;
    let fresh = shop.visit(&mut thief).await;
    shop.accounts.change_email(&fresh, "thief@example.org").await.unwrap();
    shop.settle().await;
    let code = shop.smtp.mails_to("thief@example.org")[0].code(6).unwrap();
    shop.db.clock.advance(minutes(14));
    assert!(matches!(shop.accounts.confirm_email(&fresh, "abcdef").await, Err(EmailError::WrongCode)));
    shop.db.clock.advance(Duration::from_secs(59));
    let visit = shop.visit(&mut thief).await;
    shop.db.clock.advance(Duration::from_secs(1));
    assert!(matches!(shop.accounts.confirm_email(&visit, &code).await, Err(EmailError::ConfirmFirst)));
    assert!(matches!(shop.accounts.change_email(&visit, "x@example.org").await, Err(EmailError::ConfirmFirst)));
}

/// 35-security.md 7: lookups try the active key, then the old ones.
#[tokio::test]
async fn links_and_waiting_steps_outlive_a_change_of_our_keys() {
    let shop = Shop::open().await;
    let budi = shop.customer("budi").await;
    let mut home = shop.browser_of("budi").await;
    let mut newcomer = Browser::new("198.51.100.8");
    begin(&shop, &mut newcomer, sign_up_form("citra")).await.unwrap();
    change(&shop, &mut home, "thief@example.org").await;
    let undo = undo_link(&shop, &budi.email).await;
    let user = shop.customer("dewi").await.user;
    let (_, codes) = {
        let mut browser = Browser::new("198.51.100.20");
        shop.sign_in(&mut browser, "dewi", PASSWORD).await.unwrap();
        turn_on(&shop, &mut browser).await
    };
    let accounts = shop.accounts.clone();
    shop.db.write(move |tx| Ok(accounts.begin_code_removal(tx, user, "ayu").unwrap())).await;
    let mut half = Browser::new("198.51.100.21");
    shop.sign_in(&mut half, "dewi", PASSWORD).await.unwrap();
    let reset_of_dewi = reset_link(&shop, "dewi@example.com").await;

    shop.db.write(|tx| ring::rotate(tx, Purpose::Lookup)).await;
    shop.db.clock.advance(minutes(1));
    enter_code(&shop, &mut half, codes.0[0].expose()).await.unwrap();
    let code = shop.smtp.mails_to("citra@example.com")[0].code(6).unwrap();
    finish(&shop, &mut newcomer, &code).await.unwrap();
    let mut owner = Browser::new("198.51.100.9");
    follow(&shop, &mut owner, Begun::Undo, &undo);
    let stranger = owner.stranger();
    owner.take(&shop.accounts.undo_email(&stranger, &owner.net).await.unwrap());
    follow(&shop, &mut owner, Begun::Reset, &reset_of_dewi);
    reset(&shop, &mut owner, NEW).await.unwrap();

    // The second mail repeats the link of the first one, and it works.
    shop.db.clock.advance(minutes(48 * 60));
    let job = shop.accounts.people_jobs().into_iter().find(|job| job.name == "lost_codes").unwrap();
    (job.run)(shop.db.store.now()).await.unwrap();
    shop.settle().await;
    let mails = shop.smtp.mails_to("dewi@example.com");
    let links: Vec<_> = mails.iter().flat_map(|m| m.links()).filter(|link| link.contains("keep-codes")).collect();
    assert!(links.len() == 2 && links[0] == links[1], "{links:?}");
    follow(&shop, &mut owner, Begun::KeepCode, &links[0]);
    shop.accounts.keep_codes(&owner.stranger()).await.unwrap();
}

#[tokio::test]
async fn closing_and_signing_in_does_not_lift_a_hold() {
    let shop = Shop::open().await;
    let budi = shop.customer("budi").await;
    let mut home = shop.browser_of("budi").await;
    let visit = shop.visit(&mut home).await;
    shop.db.sql("UPDATE users SET state = 'frozen', state_reason = 'stolen cards'").await;
    // A request that was under way when the operator acted.
    assert!(shop.accounts.close_account(&visit, true).await.is_err());
    // An operator closes it with the word of the customer. Only the crate can do that, so the row is written here.
    shop.db
        .sql("UPDATE users SET state = 'closing', state_reason = 'balance given up', on_hold = 'stolen cards', close_after = 9e15")
        .await;
    assert!(matches!(shop.sign_in(&mut home, "budi", PASSWORD).await, Err(SignInError::OnHold)));
    let state: String = shop.db.one(format!("SELECT state FROM users WHERE id = {}", budi.user.0)).await;
    assert_eq!(state, "closing");
}

/// 30-accounts, accounts.md 4.9: a mailbox alone never removes the second factor, not even one that came after the
/// address was changed. Support removes it after 72 hours.
#[tokio::test]
async fn the_way_back_to_an_address_leaves_the_second_factor_on() {
    let shop = Shop::open().await;
    let budi = shop.customer("budi").await;
    let mut thief = shop.browser_of("budi").await;
    change(&shop, &mut thief, "thief@example.org").await;
    turn_on(&shop, &mut thief).await;
    let link = undo_link(&shop, &budi.email).await;
    let mut owner = Browser::new("198.51.100.9");
    follow(&shop, &mut owner, Begun::Undo, &link);
    let stranger = owner.stranger();
    owner.take(&shop.accounts.undo_email(&stranger, &owner.net).await.unwrap());
    reset(&shop, &mut owner, NEW).await.unwrap();
    assert_eq!(shop.sign_in(&mut owner, "budi", NEW).await.unwrap().to, "/login/code");
    assert!(shop.try_visit(&mut thief).await.is_err());
}

#[tokio::test]
async fn no_debug_output_holds_a_session() {
    let shop = Shop::open().await;
    shop.customer("budi").await;
    let mut home = Browser::new("198.51.100.7");
    let signed_in = shop.sign_in(&mut home, "budi", PASSWORD).await.unwrap();
    let session = home.cookies["__Host-session"].clone();
    let visit = shop.visit(&mut home).await;
    let visit = shop.accounts.confirm(&visit, &secret(PASSWORD)).await.unwrap();
    home.take(&visit.set_cookies);
    let next = home.cookies["__Host-session"].clone();
    let said = format!("{signed_in:?} {visit:?}");
    assert!(!said.contains(&session) && !said.contains(&next), "{said}");
    assert!(said.contains("SetCookie(__Host-session)"));
}

/// Two servers, the same link, code and recovery code at the same moment.
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn links_and_codes_work_once_on_two_servers_and_only_for_what_they_are() {
    let shop = Shop::open().await;
    let budi = shop.customer("budi").await;
    let second = shop.second();
    let (phone, codes) = turn_on(&shop, &mut shop.browser_of("budi").await).await;
    next_step(&shop);
    for code in [phone.code(&shop), codes.0[0].expose().clone()] {
        let (mut a, mut b) = (Browser::new("203.0.113.1"), Browser::new("203.0.113.2"));
        shop.sign_in(&mut a, "budi", PASSWORD).await.unwrap();
        shop.sign_in(&mut b, "budi", PASSWORD).await.unwrap();
        let (stranger, headers) = (b.stranger(), b.headers());
        let both =
            tokio::join!(enter_code(&shop, &mut a, &code), second.sign_in_code(&code, &stranger, &headers, &b.net));
        assert!(both.0.is_ok() != both.1.is_ok(), "{both:?}");
    }
    let link = reset_link(&shop, &budi.email).await;
    let mut browser = Browser::new("198.51.100.9");
    follow(&shop, &mut browser, Begun::Reset, &link);
    let (stranger, new) = (browser.stranger(), secret(NEW));
    let both = tokio::join!(
        shop.accounts.reset_password(&stranger, &new, &browser.net),
        second.reset_password(&stranger, &new, &browser.net)
    );
    assert!(both.0.is_ok() != both.1.is_ok());
    let link = reset_link(&shop, &budi.email).await;
    for kind in [Begun::Undo, Begun::KeepCode, Begun::SignUp, Begun::SignIn] {
        let mut other = Browser::new("198.51.100.9");
        follow(&shop, &mut other, kind, &link);
        let stranger = other.stranger();
        assert!(shop.accounts.undo_email(&stranger, &other.net).await.is_err());
        assert!(shop.accounts.keep_codes(&stranger).await.is_err());
        assert!(shop.accounts.reset_password(&stranger, &new, &other.net).await.is_err());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn two_sign_ups_with_one_name_and_address_make_one_account() {
    let shop = Shop::open().await;
    let second = shop.second();
    let (mut a, mut b) = (Browser::new("203.0.113.1"), Browser::new("203.0.113.2"));
    for browser in [&mut a, &mut b] {
        begin(&shop, browser, sign_up_form("budi")).await.unwrap();
    }
    shop.settle().await;
    let mails = shop.smtp.mails_to("budi@example.com");
    let codes: Vec<String> = mails.iter().map(|mail| mail.code(6).unwrap()).collect();
    let mut made = 0;
    for (first, other) in [(&codes[0], &codes[1]), (&codes[1], &codes[0])] {
        let (sa, sb, ha, hb) = (a.stranger(), b.stranger(), a.headers(), b.headers());
        let both = tokio::join!(
            shop.accounts.finish_sign_up(first, &sa, &ha, &a.net),
            second.finish_sign_up(other, &sb, &hb, &b.net)
        );
        made += u8::from(both.0.is_ok()) + u8::from(both.1.is_ok());
    }
    assert_eq!((made, shop.db.one::<i64>("SELECT count(*) FROM users").await), (1, 1));
}

#[tokio::test]
async fn nothing_that_a_stranger_types_gets_into_a_mail() {
    let shop = Shop::open().await;
    let budi = shop.customer("budi").await;
    shop.browser_of("budi").await;
    let mut thief = Browser::new("203.0.113.1");
    thief.net.user_agent = "Firefox\r\nBcc: x@evil.test\r\n\r\nCall https://evil.test <b>now</b>".to_owned();
    shop.sign_in(&mut thief, "budi", PASSWORD).await.unwrap();
    shop.settle().await;
    let mail = shop.smtp.mails_to(&budi.email).last().unwrap().clone();
    assert!(mail.header("Bcc").is_none());
    for bad in ["a@example.com\r\nBcc: b@evil.test", "a@example.com,b@evil.test", "a@example.com%0d%0aBcc:b@evil.test"]
    {
        assert!(shop.accounts.forgot(bad, "", &thief.net).await.is_err(), "{bad}");
    }
    assert!(shop.smtp.mails().iter().all(|mail| !format!("{mail:?}").contains("evil.test")));
}

/// Mail servers repeat the address in their answer, and the answer is kept in clear text.
#[tokio::test]
async fn no_address_is_left_when_the_last_mail_of_an_erased_account_is_put_off() {
    let shop = Shop::open().await;
    let budi = shop.customer("budi").await;
    let visit = shop.visit(&mut shop.browser_of("budi").await).await;
    shop.accounts.close_account(&visit, true).await.unwrap();
    shop.settle().await;
    shop.db.clock.advance(days(7));
    assert_eq!(shop.accounts.erase_due().await.unwrap(), 1);
    let said = format!("4.2.0 <{}>: greylisted, try again later", budi.email);
    shop.smtp.always(SmtpStage::Recipient, SmtpTrouble::Refuse(450, said));
    for wait in [0, 1, 3, 11, 61, 400, 2_000, 2_000] {
        shop.db.clock.advance(minutes(wait));
        shop.settle().await;
    }
    shop.db.store.checkpoint().await.unwrap();
    for file in std::fs::read_dir(shop.db.folder()).unwrap() {
        let path = file.unwrap().path();
        if path.is_file() {
            let bytes = std::fs::read(&path).unwrap();
            assert!(!bytes.windows(budi.email.len()).any(|part| part == budi.email.as_bytes()), "{path:?}");
        }
    }
}

#[tokio::test]
async fn a_visit_from_before_its_session_ended_changes_nothing() {
    let shop = Shop::open().await;
    shop.customer("budi").await;
    let old = shop.visit(&mut shop.browser_of("budi").await).await;
    let mut home = shop.browser_of("budi").await;
    let visit = shop.visit(&mut home).await;
    home.take(&shop.accounts.change_password(&visit, &secret(NEW), false).await.unwrap());
    let accounts = &shop.accounts;
    assert!(accounts.change_password(&old, &secret("matahari terbit di timur"), false).await.is_err());
    assert!(accounts.start_codes(&old).await.is_err());
    assert!(accounts.new_recovery_codes(&old).await.is_err());
    assert!(accounts.change_email(&old, "thief@example.org").await.is_err());
    assert!(accounts.confirm_email(&old, "123456").await.is_err());
    assert!(accounts.close_account(&old, true).await.is_err());
    let confirmed = accounts.confirm(&old, &secret(NEW)).await;
    assert!(matches!(confirmed, Err(ConfirmError::Store(StoreError::NotFound(_)))));
    shop.sign_in(&mut Browser::new("198.51.100.9"), "budi", NEW).await.unwrap();
}
