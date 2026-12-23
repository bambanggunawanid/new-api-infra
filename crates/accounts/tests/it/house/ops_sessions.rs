//! Sessions of operators: when they end, how their secret changes, and that a page does nothing after its session.

use blance_accounts::OpsError;
use blance_accounts::Role;
use blance_accounts::operators::{By, step_up};
use http::HeaderMap;

use super::common::{PASSWORD, Shop, hours, minutes, peer, says, secret, sent_back};
use super::operators::{signed_in, ticket};

#[tokio::test]
async fn a_page_whose_session_has_ended_acts_no_more() {
    let shop = Shop::new();
    let boss = shop.boss("ayu", Role::Owner).await;
    let (budi, _) = shop.buyer("budi").await;
    let give = |by: By| {
        let form = blance_common::random_base62(22);
        shop.accounts.add_credit(by, budi.id, blance_money::Micros::rupiah(900_000), "for me".to_owned(), form)
    };
    shop.accounts.ops_sign_out(&boss.visit).await.unwrap();
    assert!(matches!(give(By::operator(&boss.visit)).await, Err(OpsError::SignedOut)));
    assert!(matches!(give(shop.with_code(&boss)).await, Err(OpsError::SignedOut)));
    let code = shop.code(&boss);
    assert!(matches!(shop.accounts.step_up(&boss.visit, code.clone()).await, Err(OpsError::SignedOut)));
    let visit = boss.visit.clone();
    let inside = shop.db.write(move |tx| step_up(tx, &visit, &code)).await;
    assert!(matches!(inside, Err(OpsError::SignedOut)));
    assert_eq!(shop.db.one::<i64>("SELECT coalesce(sum(balance), 0) FROM wallets").await, 0);
}

#[tokio::test]
async fn a_session_ends_after_30_quiet_minutes_or_12_hours() {
    let shop = Shop::new();
    let boss = shop.boss("ayu", Role::Owner).await;
    shop.db.later(minutes(29));
    assert!(signed_in(&shop, &boss.cookie, "ayu").await.is_some());
    shop.db.later(minutes(30));
    assert_eq!(signed_in(&shop, &boss.cookie, "ayu").await, None);
    assert_eq!(shop.db.one::<String>("SELECT end_reason FROM operator_sessions").await, "expired");

    let first = ticket(&shop, "ayu").await;
    let mut cookie = shop.accounts.ops_sign_in_code(&first, &shop.code(&boss), &peer("ayu")).await.unwrap().set_cookies
        [0]
    .value()
    .to_owned();
    let mut hours_open = 0;
    while let Some(new) = signed_in(&shop, &cookie, "ayu").await {
        cookie = new.into_iter().next().unwrap_or(cookie);
        shop.db.later(minutes(20));
        hours_open += 1;
        assert!(hours_open <= 36, "twelve hours are thirty-six times twenty minutes");
    }
    assert_eq!(hours_open, 36);
}

#[tokio::test]
async fn a_new_secret_is_offered_every_hour_and_a_lost_answer_signs_nobody_out() {
    let shop = Shop::new();
    let boss = shop.boss("ayu", Role::Owner).await;
    let old = boss.cookie.clone();
    shop.db.later(minutes(25));
    signed_in(&shop, &old, "ayu").await.unwrap();
    shop.db.later(minutes(25));
    signed_in(&shop, &old, "ayu").await.unwrap();
    shop.db.later(minutes(10));
    // Many requests at the same moment get one offer together.
    let mut offers = Vec::new();
    for _ in 0..5 {
        offers.extend(signed_in(&shop, &old, "ayu").await.unwrap());
    }
    assert_eq!(offers.len(), 1);
    // The answer was lost: the old one goes on, and later there is another offer.
    shop.db.later(minutes(6));
    let new = signed_in(&shop, &old, "ayu").await.unwrap().pop().unwrap();
    assert_eq!(signed_in(&shop, &offers[0], "ayu").await, None, "the lost one is worth nothing");
    assert!(signed_in(&shop, &new, "ayu").await.unwrap().is_empty());
    assert!(signed_in(&shop, &old, "ayu").await.unwrap().is_empty(), "requests on their way");
    shop.db.later(minutes(2));
    assert_eq!(signed_in(&shop, &old, "ayu").await, None, "now it is a copy in other hands");
    assert_eq!(signed_in(&shop, &new, "ayu").await, None, "and the session is over");
    assert!(shop.log().await.contains(&"operator.session_ended".to_owned()));
}

#[tokio::test]
async fn a_session_belongs_to_one_user_of_the_private_network() {
    let shop = Shop::new();
    let boss = shop.boss("ayu", Role::Owner).await;
    assert_eq!(signed_in(&shop, &boss.cookie, "dewi").await, None);
    assert_eq!(signed_in(&shop, &boss.cookie, "ayu").await, None, "it was ended");

    let rina = shop.boss("rina", Role::Owner).await;
    let login = |text: Option<&str>| text.map(str::to_owned);
    let by = shop.with_code(&rina);
    shop.accounts.set_operator_login(by, "ayu".to_owned(), login(Some("Ayu@example.com"))).await.unwrap();
    let from = |who: &str| peer(who);
    let refused = shop.accounts.ops_sign_in("ayu", secret(PASSWORD), &from("dewi")).await;
    assert_eq!(says(refused), "This device belongs to another user of the private network.");
    assert!(shop.accounts.ops_sign_in("ayu", secret(PASSWORD), &from("")).await.is_err(), "a device with a tag");
    ticket(&shop, "ayu").await;
    assert_eq!(shop.log().await.iter().filter(|a| *a == "operator.refused").count(), 2);
    let by = shop.with_code(&rina);
    shop.accounts.set_operator_login(by, "ayu".to_owned(), login(Some("other@example.com"))).await.unwrap();
    let by = shop.with_code(&rina);
    shop.accounts.set_operator_login(by, "ayu".to_owned(), None).await.unwrap();
    assert!(shop.accounts.ops_sign_in("ayu", secret(PASSWORD), &from("dewi")).await.is_ok());
}

#[tokio::test]
async fn an_operator_has_three_sessions_and_can_end_the_others() {
    let shop = Shop::new();
    let boss = shop.boss("ayu", Role::Owner).await;
    let mut cookies = vec![boss.cookie.clone()];
    for _ in 0..3 {
        let ticket = ticket(&shop, "ayu").await;
        let session = shop.accounts.ops_sign_in_code(&ticket, &shop.code(&boss), &peer("ayu")).await.unwrap();
        cookies.push(session.set_cookies[0].value().to_owned());
    }
    assert_eq!(signed_in(&shop, &cookies[0], "ayu").await, None, "the oldest made room");
    let visit = shop.accounts.ops_visit(&sent_back(&cookies[3]), &peer("ayu")).await.unwrap().unwrap();
    let (sessions, codes) = shop.accounts.ops_sessions(&visit).await.unwrap();
    assert_eq!((sessions.len(), codes, sessions.iter().filter(|s| s.is_this).count()), (3, 10, 1));
    assert_eq!(shop.accounts.ops_sign_out_others(&visit).await.unwrap(), 2);
    assert_eq!(signed_in(&shop, &cookies[1], "ayu").await, None);
    let token = shop.accounts.ops_form_token(&visit);
    let mut headers = HeaderMap::new();
    headers.insert("origin", "https://ops.example.ts.net:8443".parse().unwrap());
    assert!(shop.accounts.check_ops_form(&visit, &headers, &token).is_ok());
    assert!(shop.accounts.check_ops_source(&headers).is_ok());
    assert!(shop.accounts.check_ops_source(&HeaderMap::new()).is_err());
    assert!(shop.accounts.check_ops_form(&visit, &headers, "x").is_err());
    assert!(shop.accounts.check_ops_form(&visit, &HeaderMap::new(), &token).is_err());
    assert!(shop.accounts.check_ops_form(&boss.visit, &headers, &token).is_err(), "the token of another session");
    shop.accounts.ops_sign_out(&visit).await.unwrap();
    assert_eq!(signed_in(&shop, &cookies[3], "ayu").await, None);
}

/// Answers get lost and requests overtake each other: an honest browser is never signed out before the 12 hours are over.
#[tokio::test]
async fn whatever_gets_lost_on_the_way_an_honest_browser_stays_signed_in() {
    let shop = Shop::new();
    let boss = shop.boss("ayu", Role::Owner).await;
    let mut dice = 0x2545_f491_4f6c_dd1du64;
    let mut roll = move |sides: u64| {
        dice ^= dice << 13;
        dice ^= dice >> 7;
        dice ^= dice << 17;
        dice % sides
    };
    let start = shop.db.store.now();
    let mut cookie = boss.cookie.clone();
    // A request that left the browser with the cookie it had then, and arrives up to a minute later.
    let mut on_its_way: Option<String> = None;
    let (mut renewed, mut lost) = (0, 0);
    while shop.db.store.now().since(start) < hours(12) - minutes(20) {
        let sent = cookie.clone();
        let answer = signed_in(&shop, &sent, "ayu").await.expect("the browser is signed in");
        for new in answer {
            if roll(3) == 0 {
                lost += 1;
            } else {
                cookie = new;
                renewed += 1;
            }
        }
        if let Some(late) = on_its_way.take() {
            assert!(signed_in(&shop, &late, "ayu").await.is_some(), "a request that was overtaken");
        }
        if roll(2) == 0 {
            on_its_way = Some(sent);
            shop.db.later(std::time::Duration::from_secs(roll(60)));
        } else {
            shop.db.later(minutes(roll(15) + 1));
        }
    }
    assert!(renewed >= 6 && lost >= 2, "{renewed} {lost}");
}
