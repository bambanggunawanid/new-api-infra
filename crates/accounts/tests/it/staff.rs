use std::time::Duration;

use blance_accounts::{Role, staff_room};
use blance_common::{OperatorId, random_base62};
use blance_money::Micros;
use blance_store::StoreError;
use blance_store::ledger::{self, Credit, CreditFrom};
use blance_testkit::{Buyer, TestDb};

async fn add(db: &TestDb, buyer: &Buyer, by: &str, rupiah: i64) {
    let (user, actor) = (buyer.user, format!("operator:{by}"));
    db.write(move |tx| {
        let note = blance_accounts::note(tx, Some(user), "by hand")?;
        let from = CreditFrom::Add { form: random_base62(22), note };
        ledger::credit(tx, &Credit { user, from, amount: Micros::rupiah(rupiah), actor })
            .map_err(|_| StoreError::Refused("the credit"))
    })
    .await;
}

async fn room(db: &TestDb, who: OperatorId) -> Option<i64> {
    db.read(move |c| staff_room(c, who)).await.map(Micros::whole_rupiah)
}

#[tokio::test]
async fn security_8_staff_give_a_million_a_day_in_jakarta_and_owners_as_much_as_they_want() {
    let db = TestDb::new();
    let (rina, ayu) = (db.operator("rina", Role::Staff).await, db.operator("ayu", Role::Owner).await);
    let buyer = db.customer("budi").await;
    assert_eq!((room(&db, rina.row).await, room(&db, ayu.row).await), (Some(1_000_000), None));

    add(&db, &buyer, "rina", 300_000).await;
    add(&db, &buyer, "ayu", 5_000_000).await;
    assert_eq!(room(&db, rina.row).await, Some(700_000));
    add(&db, &buyer, "rina", 900_000).await;
    assert_eq!(room(&db, rina.row).await, Some(0), "never below zero");

    // It is 14:00 in Jakarta: ten hours later the next day has begun.
    db.later(Duration::from_secs(10 * 3_600 - 1));
    assert_eq!(room(&db, rina.row).await, Some(0));
    db.later(Duration::from_secs(1));
    assert_eq!(room(&db, rina.row).await, Some(1_000_000));

    db.sql("UPDATE operators SET state = 'off' WHERE name = 'rina'").await;
    assert_eq!(room(&db, rina.row).await, Some(0));
}

#[tokio::test]
async fn security_8_of_a_payment_only_the_part_that_no_provider_confirmed_counts() {
    let db = TestDb::new();
    let rina = db.operator("rina", Role::Staff).await;
    let buyer = db.customer("budi").await;
    for (received, counts) in [("NULL", 100_000), (r#"'{"rupiah":90000}'"#, 10_000), (r#"'{"rupiah":100000}'"#, 0)] {
        let before = room(&db, rina.row).await.unwrap();
        let order = db.order_with(&buyer, |new| (new.rupiah, new.state) = (100_000, "needs_review")).await;
        let user = buyer.user;
        db.write(move |tx| {
            let (from, amount) = (CreditFrom::Topup(order), Micros::rupiah(100_000));
            ledger::credit(tx, &Credit { user, from, amount, actor: "operator:rina".to_owned() })
                .map_err(|_| StoreError::Refused("the credit"))?;
            tx.execute(
                &format!("UPDATE orders SET state = 'credited', credited = ?2, received = {received} WHERE id = ?1"),
                (order, amount),
            )?;
            Ok(())
        })
        .await;
        assert_eq!(before - room(&db, rina.row).await.unwrap(), counts, "{received}");
    }
    db.is_sound().await;
}
