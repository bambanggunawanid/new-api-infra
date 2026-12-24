use blance_testkit::MockTurnstile;

use super::*;

async fn wrong(shop: &Shop, browser: &mut Browser, name: &str) -> SignInError {
    shop.sign_in(browser, name, "not the password").await.unwrap_err()
}

#[tokio::test]
async fn name_or_address_and_password_let_a_customer_in() {
    let shop = Shop::open().await;
    let budi = shop.customer("budi").await;
    for name in ["budi", " BUDI ", "Budi@Example.com"] {
        let mut browser = Browser::new("198.51.100.7");
        let signed_in = shop.sign_in(&mut browser, name, PASSWORD).await.unwrap();
        assert_eq!((signed_in.to.as_str(), signed_in.is_reopened), ("/app", false));
        assert_eq!(shop.visit(&mut browser).await.customer.user, budi.user);
    }
    let mut browser = Browser::new("198.51.100.7");
    assert!(matches!(shop.sign_in(&mut browser, "", PASSWORD).await, Err(SignInError::NoName)));
    assert!(matches!(shop.sign_in(&mut browser, "budi", "").await, Err(SignInError::NoPassword)));
    assert!(matches!(wrong(&shop, &mut browser, "budi").await, SignInError::Wrong));
    assert!(shop.try_visit(&mut browser).await.unwrap().is_none());
}

#[tokio::test]
async fn the_page_that_asked_is_shown_next_and_no_other_website() {
    let shop = Shop::open().await;
    shop.customer("budi").await;
    for (wish, to) in [("/app/keys?state=paused", "/app/keys?state=paused"), ("//evil.example", "/app")] {
        let form = SignIn {
            name: "budi".to_owned(),
            password: secret(PASSWORD),
            return_to: wish.to_owned(),
            ..SignIn::default()
        };
        assert_eq!(shop.sign_in_with(&mut Browser::new("198.51.100.7"), form).await.unwrap().to, to);
    }
}

#[tokio::test]
async fn an_account_on_hold_is_only_told_after_the_right_password() {
    let shop = Shop::open().await;
    shop.customer("budi").await;
    shop.db.sql("UPDATE users SET state = 'frozen'").await;
    let mut browser = Browser::new("198.51.100.7");
    assert!(matches!(wrong(&shop, &mut browser, "budi").await, SignInError::Wrong));
    assert!(matches!(shop.sign_in(&mut browser, "budi", PASSWORD).await, Err(SignInError::OnHold)));
    shop.db.sql("UPDATE users SET state = 'active', must_reset = 1").await;
    assert!(matches!(wrong(&shop, &mut browser, "budi").await, SignInError::Wrong));
    assert!(matches!(shop.sign_in(&mut browser, "budi", PASSWORD).await, Err(SignInError::MustReset)));
}

#[tokio::test]
async fn a_new_browser_is_told_by_mail_and_a_known_one_is_not() {
    let shop = Shop::open().await;
    let budi = shop.customer("budi").await;
    let mut home = shop.browser_of("budi").await;
    shop.settle().await;
    assert!(shop.smtp.mails().is_empty(), "the very first sign-in is no news");
    shop.sign_in(&mut home, "budi", PASSWORD).await.unwrap();
    shop.sign_in(&mut Browser::new("203.0.113.9"), "budi", PASSWORD).await.unwrap();
    shop.settle().await;
    let mails = shop.smtp.mails_to(&budi.email);
    assert_eq!(mails.len(), 1);
    let text = mails[0].text();
    assert!(text.contains("Indonesia, 203.0.113.9") && text.contains("Firefox on Linux"), "{text}");
}

#[tokio::test]
async fn signing_in_again_in_the_same_browser_ends_its_old_session() {
    let shop = Shop::open().await;
    shop.customer("budi").await;
    let mut browser = shop.browser_of("budi").await;
    let old = browser.clone();
    shop.sign_in(&mut browser, "budi", PASSWORD).await.unwrap();
    assert_eq!(shop.db.one::<i64>("SELECT count(*) FROM sessions WHERE ended_at IS NULL").await, 1);
    assert!(shop.accounts.visit(&old.headers(), &old.net).await.is_err());
    shop.visit(&mut browser).await;
}

#[tokio::test]
async fn an_old_password_hash_is_renewed_by_the_next_sign_in() {
    let shop = Shop::open().await;
    let budi = shop.db.customer("budi").await;
    shop.give_hash(budi.user, &bcrypt::hash("pa55word-lama", 4).unwrap()).await;
    let mut browser = Browser::new("198.51.100.7");
    shop.sign_in(&mut browser, "budi", "pa55word-lama").await.unwrap();
    shop.settle().await;
    let user = budi.user;
    let stored: String = shop
        .db
        .read(move |c| {
            let sealed: Vec<u8> = c.query_row("SELECT password_enc FROM users WHERE id = ?1", [user], |r| r.get(0))?;
            let place = blance_store::places::user_password(user);
            Ok(c.open_sealed_text(blance_vault::Purpose::Customer, &place, &sealed)?.expose().clone())
        })
        .await;
    assert!(stored.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"));
    shop.sign_in(&mut browser, "budi", "pa55word-lama").await.unwrap();
}

/// PAR-297
/// E03: 200 wrong passwords by strangers while the known browser gets in.
#[tokio::test]
async fn strangers_cannot_lock_the_customer_out() {
    let shop = Shop::open().await;
    let budi = shop.customer("budi").await;
    let mut home = shop.browser_of("budi").await;
    let mut waits = 0;
    for number in 0..200 {
        // Never more than a few from one network, so that only the counter of the name is at work.
        let mut stranger = Browser::new(&format!("203.0.113.{}", number % 100));
        match wrong(&shop, &mut stranger, "budi").await {
            SignInError::Wrong => {}
            SignInError::Wait(_) => waits += 1,
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(waits, 180, "after twenty the name has to wait");
    shop.sign_in(&mut home, "budi", PASSWORD).await.unwrap();
    let mut new = Browser::new("198.51.100.99");
    let wait = shop.sign_in(&mut new, "budi", PASSWORD).await.unwrap_err();
    assert_eq!(wait.to_string(), "Too many attempts. Try again in 15 minutes, or reset your password.");
    assert_eq!(wait.status(), 429);
    // The same person by address is another name to a stranger, and has its own counter.
    shop.sign_in(&mut new, "budi@example.com", PASSWORD).await.unwrap();

    shop.settle().await;
    let mails = shop.smtp.mails_to(&budi.email);
    let attack: Vec<_> = mails.iter().filter(|mail| mail.subject().contains("trying to sign in")).collect();
    assert_eq!(attack.len(), 1, "one mail a day");
    assert!(shop.events(budi.user).await.contains(&"sign_in_attack".to_owned()));
}

#[tokio::test]
async fn a_pause_ends_and_the_right_password_ends_the_count() {
    let shop = Shop::open().await;
    shop.customer("budi").await;
    let mut browser = Browser::new("198.51.100.7");
    for _ in 0..20 {
        wrong(&shop, &mut browser, "budi").await;
    }
    assert!(matches!(wrong(&shop, &mut browser, "budi").await, SignInError::Wait(_)));
    shop.settle().await;
    assert_eq!((shop.saved("budi", "hour").await, shop.saved("budi", "row").await), (20, 20));
    shop.db.clock.advance(minutes(15));
    shop.sign_in(&mut browser, "budi", PASSWORD).await.unwrap();
    assert_eq!((shop.saved("budi", "hour").await, shop.saved("budi", "row").await), (0, 0));
    assert!(matches!(wrong(&shop, &mut Browser::new("198.51.100.8"), "budi").await, SignInError::Wrong));
}

#[tokio::test]
async fn a_restart_does_not_forget_the_wrong_attempts() {
    let shop = Shop::open().await;
    shop.customer("budi").await;
    let mut browser = Browser::new("198.51.100.7");
    for _ in 0..20 {
        wrong(&shop, &mut browser, "budi").await;
    }
    shop.settle().await;
    let other = shop.second();
    let form = SignIn { name: "budi".to_owned(), password: secret(PASSWORD), ..SignIn::default() };
    let headers = browser.headers();
    let result = other.sign_in(form, &Stranger::read(&headers), &headers, &browser.net).await;
    assert!(matches!(result, Err(SignInError::Wait(_))), "{result:?}");
}

#[tokio::test]
async fn after_a_hundred_in_a_row_only_a_known_browser_gets_in() {
    let shop = Shop::open().await;
    shop.customer("budi").await;
    let mut home = shop.browser_of("budi").await;
    // The first 97 were counted before a restart.
    shop.db
        .write(move |tx| {
            let bucket = counter(tx, "budi", "row");
            throttles::save(tx, &bucket, &throttles::Throttle { fails: 97, window_at: tx.now(), blocked_until: None })
        })
        .await;
    for _ in 0..3 {
        assert!(matches!(wrong(&shop, &mut Browser::new("203.0.113.5"), "budi").await, SignInError::Wrong));
    }
    let mut new = Browser::new("198.51.100.99");
    assert!(matches!(shop.sign_in(&mut new, "budi", PASSWORD).await, Err(SignInError::UntilReset)));
    shop.db.clock.advance(days(7));
    assert!(matches!(shop.sign_in(&mut new, "budi", PASSWORD).await, Err(SignInError::UntilReset)));
    shop.sign_in(&mut home, "budi", PASSWORD).await.unwrap();
}

#[tokio::test]
async fn a_known_browser_that_guesses_becomes_a_stranger() {
    let shop = Shop::open().await;
    shop.customer("budi").await;
    let mut home = shop.browser_of("budi").await;
    for _ in 0..30 {
        assert!(matches!(wrong(&shop, &mut home, "budi").await, SignInError::Wrong));
    }
    // Ten as a known browser, then twenty as anybody.
    assert!(matches!(shop.sign_in(&mut home, "budi", PASSWORD).await, Err(SignInError::Wait(_))));
}

#[tokio::test]
async fn after_five_wrong_ones_a_new_browser_shows_that_a_person_is_there() {
    let turnstile = MockTurnstile::start().await;
    let shop = Shop::open_with(|config| config.turnstile = Some(keys_of(&turnstile))).await;
    shop.customer("budi").await;
    let mut home = shop.browser_of("budi").await;
    for name in ["budi", "nobody"] {
        let mut browser = Browser::new("198.51.100.8");
        for _ in 0..5 {
            assert!(matches!(wrong(&shop, &mut browser, name).await, SignInError::Wrong));
        }
        assert!(matches!(wrong(&shop, &mut browser, name).await, SignInError::CheckNeeded), "{name}");
    }
    let mut browser = Browser::new("198.51.100.8");
    let with =
        |check: String| SignIn { name: "budi".to_owned(), password: secret(PASSWORD), check, ..SignIn::default() };
    let refused = shop.sign_in_with(&mut browser, with(turnstile.token("signup"))).await;
    assert!(matches!(refused, Err(SignInError::CheckFailed)));
    // Cloudflare away: nobody is locked out for that.
    turnstile.refuse_connections(true);
    turnstile.cut_connections();
    shop.sign_in_with(&mut browser, with("t".to_owned())).await.unwrap();
    shop.sign_in(&mut home, "budi", PASSWORD).await.unwrap();
}
