//! The largest account that is allowed: 1.000 keys (PAR-062), each used in every hour of the last week.

use blance_money::Micros;
use blance_shapes::{CapPeriod, KeyKind};
use blance_store::ledger::{self, AddKey};
use blance_testkit::TestDb;
use blance_views::{KeyFilter, Period, RequestFilter};

use crate::speed;

const HOUR: i64 = 3_600_000;

#[tokio::test]
async fn par_062_a_thousand_busy_keys_are_read_nearly_once_for_every_page() {
    let db = TestDb::new();
    let end = db.store.now();
    db.clock.set(blance_common::Ms::new(end.get() - 240 * HOUR));
    let rina = db.customer_with("rina", |new| new.credit = Micros::rupiah(900_000_000)).await;
    let provider = db.provider_with("Anthropic", |_| ()).await;
    let model = db.model("m", provider).await;
    let first = db.key(&rina).await;
    let user = rina.user;
    db.clock.set(end);
    db.write(move |tx| {
        for n in 1..1_000 {
            ledger::add_key(
                tx,
                &AddKey {
                    id: blance_common::Id::random(),
                    user,
                    kind: KeyKind::Normal,
                    name: format!("key {n}"),
                    tile: n,
                    secret: blance_common::Secret::new(format!("sk-blc-{n:0>40}")),
                    shown_prefix: "sk-blc-7Kq2".to_owned(),
                    shown_last4: format!("{n:0>4}"),
                    cap: Micros::rupiah(1_000_000),
                    period: CapPeriod::Total,
                    expires_at: None,
                    models: None,
                    addresses: None,
                    device: None,
                    token: None,
                    spent: Micros::ZERO,
                },
            )?;
        }
        let hour = tx.now().get() / HOUR * HOUR;
        // What the ledger writes for one request of Rp 1 by each key in each hour.
        tx.execute(
            "WITH RECURSIVE h(n) AS (SELECT 0 UNION ALL SELECT n + 1 FROM h WHERE n < 167)
             INSERT INTO usage_hours (user_id, hour, key_id, model_id, provider_id, requests, tokens_out, cost)
             SELECT ?1, ?2 - h.n * 3600000, k.id, ?3, ?4, 1, 1, 1000000 FROM h, api_keys k",
            (user, hour, model.id, provider.id),
        )?;
        Ok(())
    })
    .await;
    assert_eq!(db.one::<i64>("SELECT count(*) FROM usage_hours").await, 168_000);
    let who = rina.customer.clone();
    let id = first.id;
    // Smaller accounts are measured in `large`. The limits lie half above what it was when this was written.
    macro_rules! walks {
        ($most:literal, $name:literal, $ask:expr) => {{
            let who = who.clone();
            speed::walks(&db, $name, $most, move |c| $ask(c, &who)).await
        }};
    }
    walks!(8.0, "frame", blance_views::frame);
    walks!(8.0, "floor", blance_views::floor);
    walks!(8.0, "home", blance_views::home);
    walks!(8.0, "keys", |c, who| blance_views::keys(c, who, &KeyFilter::default()));
    walks!(0.1, "one key", |c, who| blance_views::key(c, who, id, 7));
    walks!(0.1, "key floor", |c, who| blance_views::key_floor(c, who, id));
    walks!(8.0, "statement", |c, who| blance_views::statement(c, who, Period::Last(7)));
    walks!(8.0, "requests", |c, who| blance_views::requests(c, who, &RequestFilter::default(), None, 25));
    walks!(8.0, "find", |c, who| blance_views::find(c, who, "key 7"));
}
