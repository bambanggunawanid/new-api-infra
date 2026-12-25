//! Top-up codes (E28).

use std::time::Duration;

use blance_accounts::Role;
use blance_common::{Network, Secret};
use blance_money::Micros;
use blance_pay::{CodeFilter, NewCodes, close_code_again};
use blance_shapes::Code;
use blance_store::names::CodeState;
use blance_testkit::Staff;
use futures_util::future::join_all;

use crate::common::{HOUR, Shop, code, form, indonesia, new_form};

fn new(count: u32) -> NewCodes {
    NewCodes { name: "Meetup".to_owned(), count, rupiah: 50_000, expires_at: None }
}

async fn make(shop: &Shop, ayu: &Staff, new: NewCodes) -> Vec<Secret<String>> {
    shop.pay.create_codes(new, &ayu.visit, ayu.step_up(), &form()).await.unwrap().codes
}

fn network(ip: &str) -> Network {
    Network { ip: ip.parse().unwrap(), ..indonesia() }
}

#[tokio::test]
async fn e28_only_an_owner_with_a_fresh_code_makes_codes_and_sees_them_once() {
    let shop = Shop::new().await;
    let (ayu, rina) = (shop.operator("ayu", Role::Owner).await, shop.operator("rina", Role::Staff).await);
    let make = |by: &Staff, proof: &Staff, new| {
        let (visit, proof, shop) = (by.visit.clone(), proof.step_up(), &shop);
        async move { shop.pay.create_codes(new, &visit, proof, "one-form").await }
    };
    assert_eq!(code(make(&rina, &rina, new(1)).await), Code::OwnerRequired);
    assert_eq!(code(make(&ayu, &rina, new(1)).await), Code::StepUpRequired);
    assert_eq!(code(make(&ayu, &ayu, new(0)).await), Code::InvalidRequest);
    assert_eq!(code(make(&ayu, &ayu, new(101)).await), Code::InvalidRequest);
    assert_eq!(code(make(&ayu, &ayu, NewCodes { name: " ".to_owned(), ..new(1) }).await), Code::InvalidRequest);
    assert_eq!(code(make(&ayu, &ayu, NewCodes { rupiah: 0, ..new(1) }).await), Code::AmountInvalid);
    let past = NewCodes { expires_at: Some(shop.store.now()), ..new(1) };
    assert_eq!(code(make(&ayu, &ayu, past).await), Code::InvalidRequest);

    let batch = make(&ayu, &ayu, new(100)).await.unwrap();
    assert_eq!((batch.codes.len(), batch.csv().lines().count()), (100, 101));
    assert_eq!(code(make(&ayu, &ayu, new(100)).await), Code::AlreadyCreated);
    let row: String =
        shop.one("SELECT count(*) || ' ' || max(amount) FROM audit_log WHERE action = 'codes.created'").await;
    assert_eq!(row, "1 5000000000000", "one entry with the total");
    // The database has nothing that could be used.
    let first = batch.codes[0].expose().replace('-', "");
    let bytes = std::fs::read(shop.path()).unwrap();
    assert!(!bytes.windows(16).any(|w| w == &first.as_bytes()[3..]));
    let listed = shop.pay.list_codes(CodeFilter::default(), &ayu.visit).await.unwrap();
    assert_eq!((listed.len(), listed[0].created_by.as_str()), (50, "operator:ayu"));
    let filter = CodeFilter { before: Some(listed[49].id), batch: Some(batch.batch), state: Some(CodeState::Unused) };
    assert_eq!(shop.pay.list_codes(filter, &ayu.visit).await.unwrap().last().unwrap().id, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e28_sixty_four_redemptions_at_once_credit_once() {
    let shop = Shop::new().await;
    let other = shop.second().await;
    let ayu = shop.operator("ayu", Role::Owner).await;
    let code_text = make(&shop, &ayu, new(1)).await.remove(0);
    let mut buyers = Vec::new();
    for n in 0..64 {
        buyers.push(shop.customer(&format!("buyer{n}")).await);
    }
    let uses = buyers.iter().enumerate().map(|(n, buyer)| {
        let (pay, code_text) = (if n % 2 == 0 { &shop.pay } else { &other.pay }, code_text.expose());
        async move { pay.redeem(&buyer.customer, code_text, &network(&format!("203.0.113.{n}")), &form()).await }
    });
    let results = join_all(uses).await;
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    for refused in results.into_iter().filter(Result::is_err) {
        assert_eq!(code(refused), Code::TopupCodeInvalid);
    }
    assert_eq!(shop.one::<i64>("SELECT sum(balance) FROM wallets").await, 50_000 * 1_000_000);
    shop.is_sound().await;
}

// PAR-142
#[tokio::test]
async fn e28_one_answer_for_wrong_used_off_and_expired() {
    let shop = Shop::new().await;
    let ayu = shop.operator("ayu", Role::Owner).await;
    let rina = shop.operator("rina", Role::Staff).await;
    let (budi, sari) = (shop.customer("budi").await, shop.customer("sari").await);
    let soon = NewCodes { expires_at: Some(shop.store.now().plus(HOUR)), ..new(1) };
    let codes = [make(&shop, &ayu, new(3)).await, make(&shop, &ayu, soon).await].concat();
    let redeem = |text: &str| {
        let text = text.to_owned();
        let (shop, budi) = (&shop, &budi);
        async move { shop.pay.redeem(&budi.customer, &text, &indonesia(), &form()).await }
    };
    let first = redeem(&codes[0].expose().to_lowercase().replace('-', " ")).await.unwrap();
    assert_eq!((first.amount, first.balance, first.is_new), (Micros::rupiah(50_000), Micros::rupiah(50_000), true));
    assert_eq!(code(shop.pay.switch_code(2, false, &rina.visit).await), Code::OwnerRequired);
    shop.pay.switch_code(2, false, &ayu.visit).await.unwrap();
    shop.later(HOUR);
    for text in ["", "BLC-2222-2222-2222-2222", "hello", codes[0].expose(), codes[1].expose(), codes[3].expose()] {
        let error = redeem(text).await.unwrap_err();
        assert_eq!(error.to_string(), "This code is not valid or was already used.", "{text}");
    }
    let listed = shop.pay.list_codes(CodeFilter::default(), &rina.visit).await.unwrap();
    let states: Vec<_> = listed.iter().map(|c| (c.id, c.state, c.is_expired)).collect();
    assert_eq!(
        states,
        [
            (4, CodeState::Unused, true),
            (3, CodeState::Unused, false),
            (2, CodeState::Off, false),
            (1, CodeState::Used, false)
        ]
    );
    assert_eq!(listed[3].used_by, Some((budi.id, "budi".to_owned())));

    // On again, deleted, and never touched once it was used.
    assert_eq!(code(shop.pay.switch_code(2, true, &rina.visit).await), Code::OwnerRequired);
    shop.pay.switch_code(2, true, &ayu.visit).await.unwrap();
    assert!(redeem(codes[1].expose()).await.is_ok());
    assert_eq!(code(shop.pay.delete_code(3, &rina.visit).await), Code::OwnerRequired);
    shop.pay.delete_code(3, &ayu.visit).await.unwrap();
    for gone in [shop.pay.delete_code(1, &ayu.visit).await, shop.pay.switch_code(1, false, &ayu.visit).await] {
        assert_eq!(code(gone), Code::OrderChanged);
    }
    assert_eq!(
        code(shop.pay.redeem(&sari.customer, codes[2].expose(), &indonesia(), "").await),
        Code::TopupCodeInvalid
    );
    shop.is_sound().await;
}

#[tokio::test]
async fn payments_14_ten_wrong_tries_an_hour_for_an_account_and_thirty_for_a_network() {
    let shop = Shop::new().await;
    let ayu = shop.operator("ayu", Role::Owner).await;
    let budi = shop.customer("budi").await;
    let good = make(&shop, &ayu, new(3)).await;
    for _ in 0..10 {
        let wrong = shop.pay.redeem(&budi.customer, "BLC-2222-2222-2222-2222", &network("203.0.113.1"), "").await;
        assert_eq!(code(wrong), Code::TopupCodeInvalid);
    }
    let blocked = shop.pay.redeem(&budi.customer, good[0].expose(), &network("203.0.113.2"), "").await.unwrap_err();
    assert_eq!(
        (blocked.code(), blocked.wait()),
        (Code::TooManyAttempts, Some(HOUR)),
        "also the right one, from anywhere"
    );
    for name in ["sari", "tono"] {
        let buyer = shop.customer(name).await;
        for _ in 0..10 {
            let _ = shop.pay.redeem(&buyer.customer, "nothing", &network("203.0.113.1"), "").await;
        }
    }
    let fresh = shop.customer("wati").await;
    let blocked = shop.pay.redeem(&fresh.customer, good[0].expose(), &network("203.0.113.1"), "").await;
    assert_eq!(code(blocked), Code::TooManyAttempts);
    assert!(shop.pay.redeem(&fresh.customer, good[0].expose(), &network("203.0.113.9"), "").await.is_ok());
    shop.later(HOUR + Duration::from_secs(1));
    assert!(shop.pay.redeem(&budi.customer, good[1].expose(), &network("203.0.113.1"), "").await.is_ok());
}

#[tokio::test]
async fn a_double_click_on_a_code_shows_its_credit_and_adds_nothing() {
    let shop = Shop::new().await;
    let ayu = shop.operator("ayu", Role::Owner).await;
    let budi = shop.customer("budi").await;
    let codes = make(&shop, &ayu, new(2)).await;
    let click = |at: usize| shop.pay.redeem(&budi.customer, codes[at].expose(), &DESK, "the-form");
    let results: Vec<_> = join_all((0..8).map(|_| click(0))).await.into_iter().map(Result::unwrap).collect();
    assert_eq!(results.iter().filter(|r| r.is_new).count(), 1);
    assert_eq!(code(click(1).await), Code::IdempotencyConflict);
    assert_eq!(shop.balance(&budi).await, 50_000);
    // What did not work leaves the form usable.
    let typo = shop.pay.redeem(&budi.customer, "BLC-2222-2222-2222-2222", &DESK, "next-form").await;
    assert_eq!(code(typo), Code::TopupCodeInvalid);
    assert!(shop.pay.redeem(&budi.customer, codes[1].expose(), &DESK, "next-form").await.is_ok());
    shop.is_sound().await;
}

static DESK: std::sync::LazyLock<Network> = std::sync::LazyLock::new(indonesia);

#[tokio::test]
async fn a_code_that_is_too_much_for_the_balance_stays_unused() {
    let shop = Shop::new().await;
    let ayu = shop.operator("ayu", Role::Owner).await;
    let rich = shop.customer_with("rich", |new| new.credit = Micros::rupiah(999_990_000)).await;
    let codes = make(&shop, &ayu, new(1)).await;
    assert_eq!(code(shop.pay.redeem(&rich.customer, codes[0].expose(), &indonesia(), "").await), Code::BalanceLimit);
    assert_eq!(shop.one::<String>("SELECT state FROM topup_codes").await, "unused");
    // After a restore the journal closes it again by the start of its hash.
    let name: String = shop.one("SELECT lower(hex(substr(code_hash, 1, 16))) FROM topup_codes").await;
    assert!(shop.write(move |tx| close_code_again(tx, &name)).await);
    assert_eq!(shop.one::<String>("SELECT state FROM topup_codes").await, "off");
}

#[tokio::test]
async fn payments_14_one_answer_for_codes_that_are_wrong_used_or_off_also_on_a_used_form() {
    let shop = Shop::new().await;
    let (budi, sari) = (shop.customer("budi").await, shop.customer("sari").await);
    let ayu = shop.operator("ayu", Role::Owner).await;
    let new = NewCodes { name: "gift".to_owned(), count: 3, rupiah: 50_000, expires_at: None };
    let batch = shop.pay.create_codes(new, &ayu.visit, ayu.step_up(), new_form()).await.unwrap();
    let code = |n: usize| batch.codes[n].expose().clone();
    let net = indonesia();
    shop.pay.redeem(&sari.customer, &code(1), &net, "sari-form").await.unwrap();
    let off: i64 = shop.one("SELECT id FROM topup_codes WHERE state = 'unused' ORDER BY id DESC LIMIT 1").await;
    shop.pay.switch_code(off, false, &ayu.visit).await.unwrap();
    shop.pay.redeem(&budi.customer, &code(0), &net, "budi-form").await.unwrap();
    let mut answers = Vec::new();
    for typed in [code(1), code(2), "BLC-2222-3333-4444-5555".to_owned()] {
        answers.push(shop.pay.redeem(&budi.customer, &typed, &net, "budi-form").await.unwrap_err().code());
    }
    assert!(answers.iter().all(|a| *a == answers[2]), "used, off, wrong: {answers:?}");
}
