//! What a stranger sees must not depend on whether an account exists: not the words, not the cookies, not the time.

use std::time::Instant;

use blance_accounts::operators::By;
use blance_accounts::people::{ForgotError, SignUpCodeError};
use blance_common::Id;

use super::sign_up::{begin, finish};
use super::*;

/// The names of the cookies that were set, with the length of their values: the values themselves are random.
fn shape(browser: &Browser) -> Vec<(String, usize)> {
    browser.cookies.iter().map(|(name, value)| (name.clone(), value.len())).collect()
}

/// Measures two ways in turns, each beginning every other turn. The work that goes on after an answer is over before the
/// next one is measured.
///
/// Two comparisons, because one of them always works: on a quiet machine the fastest runs show a difference of a few
/// milliseconds, and on a busy one, where a fast run is a matter of luck, the middle ones are alike.
async fn takes_the_same_time(shop: &Shop, most: u8, within: Duration, mut run: impl AsyncFnMut(bool, u8)) {
    let mut times = [Vec::new(), Vec::new()];
    for round in 0..most {
        for way in [round % 2 == 0, round % 2 != 0] {
            let began = Instant::now();
            run(way, round).await;
            times[usize::from(way)].push(began.elapsed());
            shop.accounts.finish(Duration::from_secs(10)).await;
        }
        if round >= 8 && are_alike(&mut times, within / 2) {
            return;
        }
    }
    assert!(are_alike(&mut times, within), "unknown and known, sorted: {times:?}");
}

fn are_alike(times: &mut [Vec<Duration>; 2], within: Duration) -> bool {
    times.iter_mut().for_each(|times| times.sort());
    let at = |part: usize| times.each_ref().map(|times| times[times.len() * part / 100]);
    let ([fast, other_fast], [middle, other_middle]) = (at(0), at(50));
    println!("fastest {fast:?} and {other_fast:?}, middle {middle:?} and {other_middle:?}");
    fast.abs_diff(other_fast) <= within || middle.abs_diff(other_middle) <= middle.max(other_middle) / 8
}

#[tokio::test]
async fn a_wrong_password_and_an_unknown_name_look_and_take_the_same() {
    // As in the real service: with the smallest time for a wrong answer.
    let shop = Shop::open_with(|config| config.answer_after = Duration::from_millis(150)).await;
    shop.customer("known").await;
    takes_the_same_time(&shop, 12, Duration::from_millis(5), async |known, round| {
        let mut browser = Browser::new(&format!("203.0.113.{round}"));
        let name = if known { "known" } else { "nobody" };
        let error = shop.sign_in(&mut browser, name, "not the password").await.unwrap_err();
        assert_eq!((error.status(), error.to_string().as_str()), (422, "The username or password is wrong."));
        assert_eq!(shape(&browser), []);
    })
    .await;
}

#[tokio::test]
async fn even_without_the_smallest_time_the_work_is_the_same() {
    let shop = Shop::open().await;
    shop.customer("known").await;
    takes_the_same_time(&shop, 80, Duration::from_millis(3), async |known, round| {
        let name = if known { "known" } else { "nobody" };
        shop.sign_in(&mut Browser::new(&format!("203.0.113.{round}")), name, "not the password").await.unwrap_err();
    })
    .await;
}

#[tokio::test]
async fn every_wrong_attempt_gets_the_same_answer_for_known_and_unknown_names() {
    let shop = Shop::open().await;
    shop.customer("known").await;
    for round in 0..25u8 {
        let mut said = Vec::new();
        for name in ["known", "nobody", "known@example.com", "nobody@example.com"] {
            let mut browser = Browser::new(&format!("203.0.113.{round}"));
            let error = shop.sign_in(&mut browser, name, "not the password").await.unwrap_err();
            said.push((error.status(), error.to_string(), shape(&browser)));
        }
        assert!(said.iter().all(|one| *one == said[0]), "attempt {round}: {said:?}");
    }
}

#[tokio::test]
async fn a_known_address_at_sign_up_shows_the_same_page_and_only_the_mail_differs() {
    let shop = Shop::open().await;
    shop.db.customer_with("somebody", |new| new.email = Some("known@example.com".to_owned())).await;
    let mut pages = Vec::new();
    for (name, email) in [("budi", "known@example.com"), ("citra", "knowx@example.com")] {
        let mut browser = Browser::new("198.51.100.7");
        begin(&shop, &mut browser, SignUp { email: email.to_owned(), ..sign_up_form(name) }).await.unwrap();
        let before = shop.accounts.sign_up_waiting(&browser.stranger()).await.unwrap().unwrap();
        shop.accounts.send_mail().await.unwrap();
        let after = shop.accounts.sign_up_waiting(&browser.stranger()).await.unwrap().unwrap();
        let mut said =
            vec![shape(&browser).into_iter().map(|(name, length)| format!("{name} {length}")).collect::<String>()];
        said.push(format!("{:?} {} {:?}", before.letter, before.tries_left, before.code_until));
        said.push(format!("{:?} {} {:?} {}", after.letter, after.tries_left, after.send_again_at, after.masked_email));
        for _ in 0..5 {
            let error = finish(&shop, &mut browser, "abcdef").await.unwrap_err();
            said.push(error.to_string());
        }
        pages.push(said);
    }
    assert_eq!(pages[0], pages[1]);
    let subject = |to: &str| shop.smtp.mails_to(to)[0].subject();
    assert_eq!(subject("known@example.com"), "You already have an account at BlanceAI");
    assert!(shop.smtp.mails_to("known@example.com")[0].code(6).is_none());
    assert_eq!(subject("knowx@example.com"), "Your code for signing up at BlanceAI");
}

#[tokio::test]
async fn sign_up_takes_the_same_time_for_a_known_address() {
    let shop = Shop::open().await;
    for round in 0..40 {
        shop.db.customer_with(&format!("user{round}"), |_| ()).await;
    }
    takes_the_same_time(&shop, 40, Duration::from_millis(3), async |known, round| {
        let email = if known { format!("user{round}@example.com") } else { format!("new{round}@example.com") };
        begin(&shop, &mut Browser::new(&format!("203.0.113.{round}")), SignUp { email, ..sign_up_form("budi") })
            .await
            .unwrap();
    })
    .await;
}

#[tokio::test]
async fn no_code_ever_finishes_a_sign_up_with_a_known_address() {
    let shop = Shop::open().await;
    shop.db.customer_with("somebody", |new| new.email = Some("known@example.com".to_owned())).await;
    let mut browser = Browser::new("198.51.100.7");
    begin(&shop, &mut browser, SignUp { email: "known@example.com".to_owned(), ..sign_up_form("budi") }).await.unwrap();
    // Even somebody who could write the hash of a code into the row gets nowhere.
    let id: String = shop.db.one("SELECT id FROM signups").await;
    shop.db
        .write(move |tx| {
            let hash = tx.vault().mac(blance_vault::Domain::OneTimeCode, format!("code|{id}|123456").as_bytes());
            tx.execute("UPDATE signups SET code_hash = ?1", [hash])?;
            Ok(())
        })
        .await;
    assert!(matches!(finish(&shop, &mut browser, "123456").await, Err(SignUpCodeError::Wrong { .. })));
}

#[tokio::test]
async fn forgot_password_says_the_same_and_answers_before_it_looks() {
    let shop = Shop::open().await;
    shop.customer("known").await;
    let net = Browser::new("198.51.100.7").net;
    takes_the_same_time(&shop, 3, Duration::from_millis(5), async |known, round| {
        let email = if known { "known@example.com".to_owned() } else { format!("nobody{round}@example.com") };
        assert_eq!(shop.accounts.forgot(&email, "", &net).await, Ok(()));
    })
    .await;
    // Too many: the same words, only no mail.
    for _ in 0..10 {
        assert_eq!(shop.accounts.forgot("known@example.com", "", &net).await, Ok(()));
    }
    shop.settle().await;
    assert_eq!(shop.smtp.mails().len(), 3);
    assert_eq!(shop.accounts.forgot("not an address", "", &net).await, Err(ForgotError::Address));
}

#[tokio::test]
async fn somebody_elses_address_cannot_be_found_out_by_changing_ones_own() {
    let shop = Shop::open().await;
    shop.customer("budi").await;
    shop.customer("known").await;
    let mut browser = shop.browser_of("budi").await;
    let mut said = Vec::new();
    for email in ["known@example.com", "other@example.com"] {
        let visit = shop.visit(&mut browser).await;
        shop.accounts.change_email(&visit, email).await.unwrap();
        shop.settle().await;
        let waiting = shop.accounts.email_waiting(&visit).await.unwrap().unwrap();
        let wrong = shop.accounts.confirm_email(&visit, "abcdef").await.unwrap_err();
        said.push(format!("{:?} {} {wrong}", waiting.letter, waiting.tries_left));
        shop.db.clock.advance(minutes(1));
    }
    assert_eq!(said[0], said[1]);
    assert_eq!(shop.smtp.mails_to("known@example.com")[0].subject(), "You already have an account at BlanceAI");
}

#[tokio::test]
async fn a_barred_address_looks_like_any_other_and_nobody_is_written_to() {
    let shop = Shop::open().await;
    let budi = shop.customer("budi").await;
    let ayu = shop.db.operator("ayu", blance_accounts::Role::Owner).await;
    let note = || "banned by a model maker".to_owned();
    let without = shop.accounts.bar_customer(By::operator(&ayu.visit), budi.id, note()).await;
    assert!(matches!(without, Err(blance_accounts::OpsError::CodeNeeded)));
    shop.accounts.bar_customer(By::host("root"), budi.id, note()).await.unwrap();
    shop.db.sql("UPDATE users SET email_enc = NULL, email_key = NULL").await;
    let mut said = Vec::new();
    for name in ["budi", "nobody"] {
        let mut browser = Browser::new("198.51.100.7");
        let form = SignUp { username: format!("{name}-two"), ..sign_up_form(name) };
        begin(&shop, &mut browser, form).await.unwrap();
        let stranger = browser.stranger();
        let letter = async || shop.accounts.sign_up_waiting(&stranger).await.unwrap().unwrap().letter;
        let first = letter().await;
        shop.settle().await;
        shop.db.clock.advance(Duration::from_secs(3));
        said.push([first, letter().await]);
    }
    use people::LetterState::{Sending, Sent};
    assert_eq!(said, [[Sending, Sent], [Sending, Sent]]);
    assert!(shop.smtp.mails_to("budi@example.com").is_empty());
}

#[tokio::test]
async fn a_cookie_that_says_known_browser_for_somebody_else_helps_nobody() {
    let shop = Shop::open().await;
    shop.customer("budi").await;
    shop.customer("ayu").await;
    let mut browser = shop.browser_of("ayu").await;
    for _ in 0..20 {
        shop.sign_in(&mut Browser::new("203.0.113.1"), "budi", "not the password").await.unwrap_err();
    }
    assert!(matches!(shop.sign_in(&mut browser, "budi", PASSWORD).await, Err(SignInError::Wait(_))));
    browser.cookies.insert("__Host-known".to_owned(), format!("v1.{}.x.y", Id::<blance_common::Usr>::random()));
    assert!(matches!(shop.sign_in(&mut browser, "budi", PASSWORD).await, Err(SignInError::Wait(_))));
}
