use blance_accounts::AuthError;
use blance_accounts::people::{ConfirmError, FormError};
use proptest::prelude::*;

use super::*;

async fn live(shop: &Shop) -> i64 {
    shop.db.one("SELECT count(*) FROM sessions WHERE ended_at IS NULL").await
}

#[tokio::test]
async fn a_browser_gets_a_new_secret_every_day_and_a_lost_answer_signs_nobody_out() {
    let shop = Shop::open().await;
    shop.customer("budi").await;
    let mut browser = shop.browser_of("budi").await;
    let first = browser.cookies["__Host-session"].clone();
    shop.db.clock.advance(Duration::from_secs(23 * 60 * 60));
    shop.visit(&mut browser).await;
    assert_eq!(browser.cookies["__Host-session"], first);
    shop.db.clock.advance(minutes(61));

    // The answer with the new secret is lost, and so is a second one within five minutes: there is none.
    let lost = shop.accounts.visit(&browser.headers(), &browser.net).await.unwrap().unwrap();
    assert_eq!(lost.set_cookies.len(), 1);
    let again = shop.accounts.visit(&browser.headers(), &browser.net).await.unwrap().unwrap();
    assert!(again.set_cookies.is_empty(), "one offer at a time");
    shop.db.clock.advance(Duration::from_secs(5 * 60 + 1));
    let old = browser.clone();
    shop.visit(&mut browser).await;
    assert_ne!(browser.cookies["__Host-session"], first);

    // Until the new one was seen, the old one is good.
    shop.accounts.visit(&old.headers(), &old.net).await.unwrap().unwrap();
    shop.visit(&mut browser).await;
    // Then for one more minute, for requests under way.
    shop.db.clock.advance(minutes(1));
    shop.accounts.visit(&old.headers(), &old.net).await.unwrap().unwrap();
    assert_eq!(live(&shop).await, 1);
}

/// 35-security.md 6: only when one row changed is a cookie sent.
#[tokio::test]
async fn twenty_requests_at_once_get_one_new_secret_between_them() {
    let shop = Shop::open().await;
    shop.customer("budi").await;
    let mut browser = shop.browser_of("budi").await;
    shop.db.clock.advance(days(1));
    let headers = browser.headers();
    let other = shop.second();
    let visits = (0..20).map(|number| {
        let accounts = if number % 2 == 0 { &shop.accounts } else { &other };
        accounts.visit(&headers, &browser.net)
    });
    let visits = futures_util::future::join_all(visits).await;
    let offered: Vec<_> = visits.into_iter().flat_map(|visit| visit.unwrap().unwrap().set_cookies).collect();
    assert_eq!(offered.len(), 1);
    browser.take(&offered);
    let visits = futures_util::future::join_all(
        (0..20).map(|_| async { shop.accounts.visit(&browser.headers(), &browser.net).await.unwrap().unwrap() }),
    );
    assert!(visits.await.iter().all(|visit| visit.set_cookies.is_empty()));
    shop.accounts.visit(&headers, &browser.net).await.unwrap().unwrap();
}

/// E03: a copied session cookie ends the session.
#[tokio::test]
async fn a_copied_cookie_ends_the_session_and_the_owner_is_told() {
    let shop = Shop::open().await;
    let budi = shop.customer("budi").await;
    let mut browser = shop.browser_of("budi").await;
    let mut thief = Browser { net: Browser::new("203.0.113.66").net, ..browser.clone() };
    shop.db.clock.advance(days(1));
    shop.visit(&mut browser).await;
    shop.visit(&mut browser).await;
    shop.db.clock.advance(Duration::from_secs(61));
    let AuthError::UsedTwice { clear } = shop.try_visit(&mut thief).await.unwrap_err() else { panic!("not noticed") };
    assert_eq!(clear.len(), 1);
    let ended = shop.try_visit(&mut browser).await.unwrap_err();
    assert_eq!(ended.to_string(), "Your session has ended. Sign in again.");
    shop.settle().await;
    let mail = &shop.smtp.mails_to(&budi.email)[0];
    assert!(mail.text().contains("203.0.113.66"), "{}", mail.text());
    assert!(shop.events(budi.user).await.contains(&"session_reused".to_owned()));
    assert_eq!(shop.db.one::<String>("SELECT kind FROM signals").await, "session", "open pages are told to stop");
}

/// PAR-294
#[tokio::test]
async fn a_session_ends_after_two_weeks_without_a_visit_and_after_thirty_days_in_any_case() {
    let shop = Shop::open().await;
    shop.customer("budi").await;
    let mut idle = shop.browser_of("budi").await;
    shop.db.clock.advance(days(14));
    assert!(matches!(shop.try_visit(&mut idle).await, Err(AuthError::Ended { clear }) if clear.len() == 1));
    let mut busy = shop.browser_of("budi").await;
    for _ in 0..29 {
        shop.db.clock.advance(days(1));
        shop.visit(&mut busy).await;
        assert!(shop.accounts.finish(minutes(1)).await);
    }
    shop.db.clock.advance(days(1));
    assert!(shop.try_visit(&mut busy).await.is_err());
    assert_eq!(shop.db.one::<i64>("SELECT count(*) FROM sessions WHERE end_reason = 'expired'").await, 2);
}

/// PAR-033
#[tokio::test]
async fn the_twenty_first_browser_ends_the_one_that_was_not_used_longest() {
    let shop = Shop::open().await;
    shop.customer("budi").await;
    let mut first = shop.browser_of("budi").await;
    let mut second = shop.browser_of("budi").await;
    shop.db.clock.advance(minutes(5));
    shop.visit(&mut first).await;
    assert!(shop.accounts.finish(minutes(1)).await);
    for _ in 0..19 {
        shop.browser_of("budi").await;
    }
    assert_eq!(live(&shop).await, 20);
    shop.visit(&mut first).await;
    assert!(shop.try_visit(&mut second).await.is_err());
}

#[tokio::test]
async fn an_unknown_cookie_is_not_taken_away_because_another_tab_may_have_renewed_it() {
    let shop = Shop::open().await;
    shop.customer("budi").await;
    let mut browser = shop.browser_of("budi").await;
    let other_tab = browser.clone();
    let visit = shop.visit(&mut browser).await;
    let confirmed = shop.accounts.confirm(&visit, &secret(PASSWORD)).await.unwrap();
    browser.take(&confirmed.set_cookies);
    let late = shop.accounts.visit(&other_tab.headers(), &other_tab.net).await;
    assert!(matches!(late, Err(AuthError::Ended { clear }) if clear.is_empty()));
    shop.visit(&mut browser).await;
    // What is no session cookie at all is thrown away.
    browser.cookies.insert("__Host-session".to_owned(), "odd".to_owned());
    assert!(matches!(shop.try_visit(&mut browser).await, Err(AuthError::Ended { clear }) if clear.len() == 1));
}

#[tokio::test]
async fn signing_out_ends_the_session_everywhere_at_once() {
    let shop = Shop::open().await;
    shop.customer("budi").await;
    let mut browser = shop.browser_of("budi").await;
    let visit = shop.visit(&mut browser).await;
    assert!(shop.accounts.is_signed_in(&visit).await.unwrap());
    let copy = browser.clone();
    browser.take(&shop.accounts.sign_out(&visit).await.unwrap());
    assert!(shop.try_visit(&mut browser).await.unwrap().is_none());
    assert!(shop.accounts.visit(&copy.headers(), &copy.net).await.is_err());
    assert!(!shop.accounts.is_signed_in(&visit).await.unwrap());
}

#[tokio::test]
async fn a_frozen_account_has_no_visits_even_if_a_session_was_forgotten() {
    let shop = Shop::open().await;
    shop.customer("budi").await;
    let mut browser = shop.browser_of("budi").await;
    let visit = shop.visit(&mut browser).await;
    shop.db.sql("UPDATE users SET state = 'frozen'").await;
    assert!(shop.try_visit(&mut browser).await.is_err());
    assert!(!shop.accounts.is_signed_in(&visit).await.unwrap());
}

#[tokio::test]
async fn a_visit_after_a_deploy_is_known_to_the_other_server() {
    let shop = Shop::open().await;
    shop.customer("budi").await;
    let other = shop.second();
    let browser = shop.browser_of("budi").await;
    other.visit(&browser.headers(), &browser.net).await.unwrap().unwrap();
}

/// PAR-295
#[tokio::test]
async fn a_form_needs_our_page_and_its_token() {
    let shop = Shop::open().await;
    shop.customer("budi").await;
    let mut browser = shop.browser_of("budi").await;
    let visit = shop.visit(&mut browser).await;
    let token = shop.accounts.form_token(&visit);
    let headers = browser.headers();
    assert_eq!(shop.accounts.check_form(&visit, &headers, &token), Ok(()));
    assert_eq!(shop.accounts.check_form(&visit, &headers, ""), Err(FormError::WrongToken));
    let mut foreign = headers.clone();
    foreign.insert(header::ORIGIN, "https://evil.example".parse().unwrap());
    assert_eq!(shop.accounts.check_form(&visit, &foreign, &token), Err(FormError::WrongSource));
    let mut other = shop.browser_of("budi").await;
    let other = shop.visit(&mut other).await;
    assert_eq!(shop.accounts.check_form(&other, &headers, &token), Err(FormError::WrongToken));

    let mut stranger = Browser::new("198.51.100.7");
    let page = stranger.stranger();
    let token = shop.accounts.stranger_token(&page);
    assert!(shop.accounts.check_stranger_form(&stranger.headers(), &token).is_ok());
    assert!(
        shop.accounts.check_stranger_form(&Browser::new("198.51.100.7").headers(), &token).is_err(),
        "without the cookie"
    );
    assert!(shop.accounts.check_stranger_form(&foreign, &token).is_err());

    // Sixty forms a minute, not more.
    let token = shop.accounts.form_token(&visit);
    let refused =
        (0..70).filter(|_| shop.accounts.check_form(&visit, &headers, &token) == Err(FormError::TooMany)).count();
    assert_eq!(refused, 11, "one was sent before");
    shop.db.clock.advance(minutes(1));
    assert_eq!(shop.accounts.check_form(&visit, &headers, &token), Ok(()));
}

#[tokio::test]
async fn confirming_makes_a_new_secret_and_guessing_has_to_wait() {
    let shop = Shop::open().await;
    shop.customer("budi").await;
    let mut browser = shop.browser_of("budi").await;
    shop.db.clock.advance(minutes(20));
    let visit = shop.visit(&mut browser).await;
    assert!(!visit.confirmed(shop.db.store.now(), 15));
    let old = browser.clone();
    let confirmed = shop.accounts.confirm(&visit, &secret(PASSWORD)).await.unwrap();
    assert!(confirmed.confirmed(shop.db.store.now(), 15));
    browser.take(&confirmed.set_cookies);
    assert!(shop.accounts.visit(&old.headers(), &old.net).await.is_err());
    let visit = shop.visit(&mut browser).await;
    assert!(visit.confirmed(shop.db.store.now(), 15));
    // Ten answers in a quarter of an hour, and one was right.
    for _ in 0..9 {
        let error = shop.accounts.confirm(&visit, &secret("not the password")).await.unwrap_err();
        assert!(matches!(error, ConfirmError::WrongPassword));
    }
    let error = shop.accounts.confirm(&visit, &secret(PASSWORD)).await.unwrap_err();
    assert_eq!(error.to_string(), "Too many attempts. Try again in 15 minutes.");
}

/// One step of a browser, a network that loses or delays answers, and a clock.
#[derive(Clone, Copy, Debug)]
enum Step {
    /// Sends a request with the newest cookie. Its answer waits on the way.
    Ask,
    /// One of the waiting answers arrives.
    Arrive(usize),
    /// One of the waiting answers never arrives.
    Lose(usize),
    /// Some seconds.
    Wait(u64),
    /// Nobody uses the browser for some hours; what was on its way is gone.
    Sleep(u64),
}

fn steps() -> impl Strategy<Value = Vec<Step>> {
    let step = prop_oneof![
        5 => Just(Step::Ask),
        4 => (0..8usize).prop_map(Step::Arrive),
        1 => (0..8usize).prop_map(Step::Lose),
        2 => (0..20u64).prop_map(Step::Wait),
        2 => (1..30u64).prop_map(Step::Sleep),
    ];
    proptest::collection::vec(step, 1..60)
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 24, ..ProptestConfig::default() })]

    /// 35-security.md 6: parallel requests, answers in any order, some lost. An honest browser is never signed out, and once
    /// its newest secret was used and a minute has gone by, no other one works.
    #[test]
    fn an_honest_browser_is_never_signed_out(steps in steps()) {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            let shop = Shop::open().await;
            shop.customer("budi").await;
            let mut browser = shop.browser_of("budi").await;
            let mut every = vec![browser.clone()];
            let mut waiting: Vec<(blance_common::Ms, Vec<blance_accounts::SetCookie>)> = Vec::new();
            for step in steps {
                match step {
                    Step::Ask => {
                        let visit = shop.accounts.visit(&browser.headers(), &browser.net).await;
                        waiting.push((shop.db.store.now(), visit.unwrap().unwrap().set_cookies));
                    }
                    Step::Arrive(which) if !waiting.is_empty() => {
                        let (sent, answer) = waiting.remove(which % waiting.len());
                        // No answer is on its way for five minutes: after that another secret may have been offered.
                        if shop.db.store.now().since(sent) <= minutes(5) {
                            browser.take(&answer);
                            every.push(browser.clone());
                        }
                    }
                    Step::Lose(which) if !waiting.is_empty() => drop(waiting.remove(which % waiting.len())),
                    Step::Wait(seconds) => shop.db.clock.advance(Duration::from_secs(seconds)),
                    Step::Sleep(hours) => {
                        waiting.clear();
                        shop.db.clock.advance(Duration::from_secs(hours * 3_600));
                        assert!(shop.accounts.finish(minutes(1)).await);
                    }
                    Step::Arrive(_) | Step::Lose(_) => {}
                }
            }
            // The newest secret works, and after its use and a minute no other one does.
            for _ in 0..2 { shop.visit(&mut browser).await; }
            shop.db.clock.advance(Duration::from_secs(61));
            for old in every.iter().filter(|old| old.cookies != browser.cookies) {
                assert!(shop.accounts.visit(&old.headers(), &old.net).await.is_err());
            }
        });
    }
}
