use std::time::{Duration, Instant};

use blance_accounts::Role;
use blance_money::Micros;
use blance_shapes::CapPeriod;
use blance_store::{ledger, places};
use blance_testkit::TestDb;
use blance_vault::Purpose;

const RP: fn(i64) -> Micros = Micros::rupiah;

#[tokio::test]
async fn a_shop_is_open_in_a_moment_and_its_ledger_is_sound() {
    let start = Instant::now();
    let db = TestDb::new();
    assert!(start.elapsed() < Duration::from_millis(500), "{:?}", start.elapsed());
    let rina = db.customer_with("rina", |new| new.credit = RP(100_000)).await;
    assert_eq!((rina.customer.username.as_str(), rina.email.as_str()), ("rina", "rina@example.com"));
    let key = db.key_with(&rina, |new| (new.cap, new.period) = (RP(20_000), CapPeriod::Day)).await;
    let provider = db.provider("Anthropic", "https://api.example.com", "sk-ant-secret-1234").await;
    let model = db.model("claude-sonnet-5-6", provider).await;
    assert_eq!(db.request(&key, &model, 700).await.cost, RP(700));
    let running = db.hold(&key, &model, 1_000).await;
    assert_eq!(running.hold, RP(1_000));
    let money = db.read(move |c| ledger::key_money(c, key.row, c.now())).await;
    assert_eq!((money.spent, money.held, money.left), (RP(700), RP(1_000), RP(18_300)));
    let wallet = db.read(move |c| ledger::wallet(c, rina.user)).await;
    assert_eq!((wallet.balance, wallet.held), (RP(99_300), RP(1_000)));
    db.is_sound().await;
}

#[tokio::test]
async fn a_long_request_costs_what_its_tokens_say() {
    let db = TestDb::new();
    let rina = db.customer_with("rina", |new| new.credit = RP(100_000)).await;
    let key = db.key_with(&rina, |new| new.cap = RP(100_000)).await;
    let provider = db.provider("Anthropic", "https://api.example.com", "sk-ant-secret-1234").await;
    let model = db.model("claude-sonnet-5-6", provider).await;
    assert_eq!(db.request(&key, &model, 30_000).await.cost, RP(30_000));
    assert_eq!(db.hold(&key, &model, 70_000).await.hold, RP(70_000), "the last rupiah, too");
    db.is_sound().await;
}

#[tokio::test]
async fn a_second_server_sees_everything_and_opens_the_same_secrets() {
    let db = TestDb::new();
    let provider = db.provider("Anthropic", "https://api.example.com", "sk-ant-secret-1234").await;
    db.model("claude-sonnet-5-6", provider).await;
    let second = db.second();
    assert_ne!(db.store.instance(), second.store.instance());
    let catalogue = second.store.catalogue();
    let key = &catalogue.provider(provider.id).unwrap().keys[0];
    assert_eq!((key.id, key.last4.as_str()), (provider.key, "1234"));
    assert_eq!(key.secret.as_ref().unwrap().expose(), "sk-ant-secret-1234");
    let budi = second.customer("budi").await;
    let email = db
        .read(move |c| {
            let sealed: Vec<u8> =
                c.query_row("SELECT email_enc FROM users WHERE id = ?1", [budi.user], |r| r.get(0))?;
            c.open_sealed_text(Purpose::Customer, &places::user_email(budi.user), &sealed)
        })
        .await;
    assert_eq!(email.expose(), "budi@example.com");
}

#[tokio::test]
async fn operators_orders_and_visits_are_ready_to_use() {
    let db = TestDb::new();
    let (owner, staff) = (db.operator("ayu", Role::Owner).await, db.operator("dewi", Role::Staff).await);
    assert!(owner.operator.is_owner() && !staff.operator.is_owner());
    assert_eq!((staff.visit.operator.row, staff.step_up().operator), (staff.row, staff.row));
    let rina = db.customer("rina").await;
    let order = db.order_with(&rina, |new| new.rupiah = 100_000).await;
    assert_eq!(db.one::<i64>(format!("SELECT rupiah FROM orders WHERE id = '{order}'")).await, 100_000);
    let visit = db.visit(&rina);
    assert!(visit.confirmed(db.store.now(), 1));
    db.later(Duration::from_secs(3_600));
    assert!(!visit.confirmed(db.store.now(), 15));
    assert_eq!(db.sql("UPDATE users SET state = 'frozen'").await, 1);
    assert_eq!(db.customer_now(rina.user).await.state.as_str(), "frozen");
}

#[tokio::test]
async fn a_database_for_measurements_lies_on_the_disk() {
    let db = TestDb::on_disk();
    assert!(db.path().starts_with(std::env::temp_dir()), "{:?}", db.path());
    assert_eq!(db.one::<i64>("SELECT count(*) FROM users").await, 0);
}
