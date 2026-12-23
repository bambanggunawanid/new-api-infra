//! Guessing passwords and codes: in crowds, under other spellings, over a restart. The limits must hold, and none of them
//! may tell who has an account.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use blance_accounts::people::{ConfirmError, SignUpCodeError, SignUpError};
use blance_testkit::{SmtpStage, SmtpTrouble};
use futures_util::future::join_all;

use super::codes::{enter_code, next_step, turn_on};
use super::password::{NEW, follow, reset, reset_link};
use super::sign_up::begin;
use super::*;

const WRONG: &str = "not the password";

/// A password of the old gateway, whose hash costs here about what it costs in a finished program, where cost 10 takes about
/// 60 ms. This build is not optimised, except for Argon2.
fn old_hash() -> String {
    static COST: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    let took = |cost: u32| {
        // The fastest of five: other work on the machine makes a run slower, never faster.
        let runs = (0..5).map(|_| {
            let began = Instant::now();
            bcrypt::hash(PASSWORD, cost).unwrap();
            began.elapsed()
        });
        runs.min().unwrap()
    };
    let cost = COST.get_or_init(|| (4..=10).rev().find(|cost| took(*cost).as_millis() <= 60).unwrap_or(4));
    bcrypt::hash(PASSWORD, *cost).unwrap()
}

fn checked(results: &[Result<SignedIn, SignInError>]) -> usize {
    results.iter().filter(|result| matches!(result, Err(SignInError::Wrong))).count()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn a_crowd_at_the_same_moment_gets_no_more_guesses_than_one_after_the_other() {
    let turnstile = MockTurnstile::start().await;
    let shop = Shop::open_with(|config| config.turnstile = Some(keys_of(&turnstile))).await;
    shop.customer("budi").await;
    let mut home = shop.browser_of("budi").await;
    let strangers = (0..34u8).map(|number| {
        let shop = &shop;
        async move { shop.sign_in(&mut Browser::new(&format!("203.0.113.{number}")), "budi", WRONG).await }
    });
    let results = join_all(strangers).await;
    assert!((1..=5).contains(&checked(&results)), "five without a bot check: {}", checked(&results));

    // The same for one who confirms who they are, and for a known browser.
    let visit = shop.visit(&mut home).await;
    let wrong = secret(WRONG);
    let results = join_all((0..34).map(|_| shop.accounts.confirm(&visit, &wrong))).await;
    let guessed = results.iter().filter(|r| matches!(r, Err(ConfirmError::WrongPassword))).count();
    assert!((1..=10).contains(&guessed), "{guessed} guesses at the password of a stolen session");
    let homes = (0..34).map(|_| {
        let (shop, mut home) = (&shop, home.clone());
        async move { shop.sign_in(&mut home, "budi", WRONG).await }
    });
    assert!(checked(&join_all(homes).await) <= 10);
}

/// `ex%61mple.com` is no other name than `example.com`: browsers and mail programs do not write it so, and nobody has it.
#[tokio::test]
async fn an_address_has_one_counter_however_it_is_spelled() {
    let shop = Shop::open().await;
    shop.customer("budi").await;
    shop.db.customer_with("dewi", |new| new.email = Some("dewi@xn--bcher-kva.example".to_owned())).await;
    let mut said = Vec::new();
    for names in [
        ["dewi@bücher.example", "DEWI@BÜCHER.example", "dewi@xn--bcher-kva.example"],
        ["nobody@bücher.example", "NOBODY@BÜCHER.example", "nobody@xn--bcher-kva.example"],
    ] {
        for number in 0..20usize {
            let mut browser = Browser::new(&format!("203.0.113.{number}"));
            let error = shop.sign_in(&mut browser, names[number % 3], WRONG).await.unwrap_err();
            assert!(matches!(error, SignInError::Wrong));
        }
        shop.settle().await;
        for name in names {
            let error = shop.sign_in(&mut Browser::new("198.51.100.50"), name, WRONG).await.unwrap_err();
            said.push(error.status());
        }
    }
    assert_eq!(said, [429; 6], "with an account, and without");
    let odd = shop.sign_in(&mut Browser::new("198.51.100.51"), "budi@ex%61mple.com", PASSWORD).await;
    assert!(matches!(odd, Err(SignInError::Wrong)));
}

#[tokio::test]
async fn a_restart_or_a_second_server_does_not_tell_whether_a_name_has_an_account() {
    let shop = Shop::open().await;
    shop.customer("budi").await;
    let names = ["budi", "nobody@example.com"];
    for name in names {
        for number in 0..20u8 {
            let mut browser = Browser::new(&format!("203.0.113.{number}"));
            shop.sign_in(&mut browser, name, WRONG).await.unwrap_err();
        }
    }
    shop.settle().await;
    let second = shop.second();
    for name in names {
        let browser = Browser::new("198.51.100.50");
        let form = SignIn { name: name.to_owned(), password: secret(WRONG), ..SignIn::default() };
        let headers = browser.headers();
        let error = second.sign_in(form, &Stranger::read(&headers), &headers, &browser.net).await.unwrap_err();
        assert_eq!(error.status(), 429, "{name}: {error}");
    }
    // The rows themselves say nothing either.
    let rows: String = shop.db.one("SELECT group_concat(bucket) FROM throttles").await;
    assert!(!rows.contains("budi") && !rows.contains("nobody"), "{rows}");
}

#[tokio::test]
async fn only_the_newest_hundred_thousand_typed_names_are_kept() {
    let shop = Shop::open().await;
    shop.db
        .sql(
            "WITH RECURSIVE n (i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 301000)
             INSERT INTO throttles (bucket, fails, window_at) SELECT 'sign_in:' || i || ':hour', 1, 9000000000000 + i FROM n",
        )
        .await;
    shop.db.sql("INSERT INTO throttles (bucket, fails, window_at) VALUES ('code:user:1:row', 1, 9000000000000)").await;
    let purge = shop.accounts.people_jobs().into_iter().find(|job| job.name == "purge").unwrap();
    (purge.run)(shop.db.store.now()).await.unwrap();
    let left = shop.db.one::<i64>("SELECT count(*) FROM throttles WHERE bucket LIKE 'sign_in:%'").await;
    assert_eq!((left, shop.db.one::<i64>("SELECT count(*) FROM throttles").await), (300_000, 300_001));
    assert_eq!(
        shop.db.one::<i64>("SELECT min(window_at) FROM throttles WHERE bucket LIKE 'sign_in:%'").await,
        9_000_000_001_001
    );
}

/// 300 wrong passwords within a minute, each for another name and from another network.
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn a_flood_over_the_whole_site_asks_every_new_browser_for_the_bot_check() {
    let turnstile = MockTurnstile::start().await;
    let shop = Shop::open_with(|config| config.turnstile = Some(keys_of(&turnstile))).await;
    shop.customer("budi").await;
    let mut home = shop.browser_of("budi").await;
    for part in 0..10u32 {
        let tries = (0..30).map(|number| {
            let (shop, name) = (&shop, format!("name{part}-{number}"));
            async move { shop.sign_in(&mut Browser::new(&format!("10.0.{part}.{number}")), &name, WRONG).await }
        });
        assert_eq!(checked(&join_all(tries).await), 30);
    }
    let mut new = Browser::new("198.51.100.30");
    assert!(matches!(shop.sign_in(&mut new, "budi", PASSWORD).await, Err(SignInError::CheckNeeded)));
    shop.sign_in(&mut home, "budi", PASSWORD).await.unwrap();
    shop.settle().await;
    assert_eq!(shop.db.one::<i64>("SELECT count(*) FROM outbox WHERE kind = 'oddity'").await, 1);
    shop.db.clock.advance(minutes(1));
    shop.sign_in(&mut new, "budi", PASSWORD).await.unwrap();
}

/// Old hashes take longer to check. Many at once must not add the difference up until it can be measured.
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn many_attempts_at_once_take_the_same_time_for_old_hashes_and_unknown_names() {
    let shop = Shop::open_with(|config| config.answer_after = Duration::from_millis(250)).await;
    let mut times = [Vec::new(), Vec::new()];
    for round in 0..4u8 {
        let imported = shop.db.customer(&format!("budi{round}")).await;
        shop.give_hash(imported.user, &old_hash()).await;
        for (way, name) in [format!("budi{round}"), format!("nobody{round}")].iter().enumerate() {
            let began = Instant::now();
            let tries = (0..32u8).map(|number| {
                let shop = &shop;
                async move { shop.sign_in(&mut Browser::new(&format!("10.{round}.{way}.{number}")), name, WRONG).await }
            });
            let results = join_all(tries).await;
            assert_eq!(checked(&results), 2, "two at a time, and the others are told at once that it is busy");
            assert!(results.iter().all(|r| matches!(r, Err(SignInError::Wrong | SignInError::Busy))));
            times[way].push(began.elapsed());
            shop.accounts.finish(Duration::from_secs(5)).await;
        }
    }
    times.iter_mut().for_each(|times| times.sort_unstable());
    println!("until the last of 32 answers: old hashes {:?}, unknown names {:?}", times[0], times[1]);
    // On a busy machine single rounds take longer. The fastest ones show what the program does.
    assert!(times[0][0].abs_diff(times[1][0]) <= Duration::from_millis(15));
}

/// A customer of ours with the right password confirms again and again, from as many sessions as there can be. Confirming
/// goes before signing in.
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn one_customer_cannot_keep_the_others_from_signing_in() {
    let shop = Arc::new(Shop::open().await);
    shop.customer("mallory").await;
    shop.customer("budi").await;
    let is_over = Arc::new(AtomicBool::new(false));
    let mut crowd = Vec::new();
    for _ in 0..20 {
        let visit = shop.visit(&mut shop.browser_of("mallory").await).await;
        let (shop, is_over) = (shop.clone(), is_over.clone());
        crowd.push(tokio::spawn(async move {
            let mut confirmed = 0;
            while !is_over.load(Ordering::Relaxed) {
                confirmed += usize::from(shop.accounts.confirm(&visit, &secret(PASSWORD)).await.is_ok());
                tokio::task::yield_now().await;
            }
            confirmed
        }));
    }
    for _ in 0..8 {
        shop.sign_in(&mut Browser::new("198.51.100.30"), "budi", PASSWORD).await.unwrap();
    }
    is_over.store(true, Ordering::Relaxed);
    let confirmed: usize = join_all(crowd).await.into_iter().map(Result::unwrap).sum();
    assert!((1..=10).contains(&confirmed), "ten in a quarter of an hour, right or wrong: {confirmed}");
}

/// Somebody who knows the password types wrong codes.
#[tokio::test]
async fn wrong_codes_of_a_stranger_warn_the_owner_and_do_not_keep_them_out() {
    let shop = Shop::open().await;
    let budi = shop.customer("budi").await;
    let mut home = shop.browser_of("budi").await;
    let (phone, _) = turn_on(&shop, &mut home).await;
    next_step(&shop);
    let mut last = String::new();
    for number in 0..11u8 {
        let mut thief = Browser::new(&format!("203.0.113.{number}"));
        shop.sign_in(&mut thief, "budi", PASSWORD).await.unwrap();
        last = enter_code(&shop, &mut thief, &phone.wrong(&shop)).await.unwrap_err().to_string();
    }
    assert_eq!(last, "Too many wrong codes. Try again in 60 minutes, or use a recovery code.");
    shop.settle().await;
    let mails = shop.smtp.mails_to(&budi.email);
    let warned: Vec<_> = mails.iter().filter(|mail| mail.subject() == "Somebody may know your password").collect();
    assert_eq!(warned.len(), 1, "one mail a day");
    assert!(warned[0].text().contains("then 5 wrong codes"), "{}", warned[0].text());
    assert!(shop.events(budi.user).await.contains(&"wrong_codes".to_owned()));

    // The own browser has its own count. A new one gets in after a new password.
    shop.sign_in(&mut home, "budi", PASSWORD).await.unwrap();
    enter_code(&shop, &mut home, &phone.code(&shop)).await.unwrap();
    let link = reset_link(&shop, &budi.email).await;
    let mut new = Browser::new("198.51.100.9");
    follow(&shop, &mut new, people::Begun::Reset, &link);
    reset(&shop, &mut new, NEW).await.unwrap();
    next_step(&shop);
    shop.sign_in(&mut new, "budi", NEW).await.unwrap();
    // But a mailbox gives no fresh hundred guesses.
    let row = format!("code:user:{}:row", budi.user.0);
    let in_a_row =
        shop.db.one::<i64>(format!("SELECT coalesce(sum(fails), 0) FROM throttles WHERE bucket = '{row}'")).await;
    assert!(enter_code(&shop, &mut new, &phone.wrong(&shop)).await.is_err());
    let then = shop.db.one::<i64>(format!("SELECT fails FROM throttles WHERE bucket = '{row}'")).await;
    assert_eq!(then, in_a_row + 1);
    enter_code(&shop, &mut new, &phone.code(&shop)).await.unwrap();
}

/// Somebody signs up with addresses that the mail server does not know.
#[tokio::test]
async fn strangers_with_dead_addresses_cannot_close_sign_up_and_reset_for_everybody() {
    let shop = Shop::open_with(|config| config.ops_email = Some("ops@example.com".parse().unwrap())).await;
    let budi = shop.customer("budi").await;
    for (code, said) in [(550, "5.1.1 no such mailbox"), (450, "4.1.2 no such domain")] {
        shop.smtp.always(SmtpStage::Recipient, SmtpTrouble::Refuse(code, said.to_owned()));
        for number in 0..12 {
            let mut stranger = Browser::new(&format!("203.0.113.{number}"));
            begin(&shop, &mut stranger, sign_up_form(&format!("nobody{code}-{number}"))).await.unwrap();
        }
        shop.settle().await;
        shop.smtp.heal();
    }
    assert_eq!(shop.accounts.mail_state().await.unwrap(), people::MailState::Working);
    shop.accounts.forgot(&budi.email, "", &Browser::new("198.51.100.7").net).await.unwrap();
    // If everything is refused the fault may still be ours: the operators hear of it.
    shop.db.clock.advance(minutes(1));
    shop.settle().await;
    let told = shop.smtp.mails_to("ops@example.com");
    assert!(told.iter().any(|mail| mail.text().contains("20 addresses in a row")), "{told:?}");
}

#[tokio::test]
async fn one_network_gets_five_accounts_and_two_gifts_a_day_even_at_the_same_moment() {
    let shop = Shop::open().await;
    shop.set("signup.welcome_idr", json!(10_000)).await;
    shop.set("signup.welcome_daily_idr", json!(1_000_000)).await;
    let mut waiting = Vec::new();
    for number in 0..15 {
        let mut browser = Browser::new("203.0.113.1");
        begin(&shop, &mut browser, sign_up_form(&format!("name{number:02}"))).await.unwrap();
        waiting.push(browser);
    }
    shop.settle().await;
    // A wrong code gives its place back.
    let first = waiting[0].stranger();
    let wrong = shop.accounts.finish_sign_up("abcdef", &first, &waiting[0].headers(), &waiting[0].net).await;
    assert!(matches!(wrong, Err(SignUpCodeError::Wrong { left: 4 })));
    let ends = waiting.iter_mut().enumerate().map(|(number, browser)| {
        let (shop, email) = (&shop, format!("name{number:02}@example.com"));
        async move {
            let code = shop.smtp.mails_to(&email)[0].code(6).unwrap();
            let stranger = browser.stranger();
            shop.accounts.finish_sign_up(&code, &stranger, &browser.headers(), &browser.net).await
        }
    });
    let results = join_all(ends).await;
    let refused = results.iter().filter(|r| matches!(r, Err(SignUpCodeError::TooManyFromHere))).count();
    let gifts = shop.db.one::<i64>("SELECT count(*) FROM ledger WHERE kind = 'welcome'").await;
    assert_eq!((results.iter().filter(|r| r.is_ok()).count(), refused, gifts), (5, 10, 2));
    let next = begin(&shop, &mut Browser::new("203.0.113.1"), sign_up_form("later")).await;
    assert!(matches!(next, Err(SignUpError::TooManyFromHere)));
}
