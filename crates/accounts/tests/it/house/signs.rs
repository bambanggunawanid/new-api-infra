//! Signs of stolen keys (accounts.md 15): said to the customer and the operators, rarely, and never a reason to stop a key.

use blance_common::{Id, Key};
use blance_money::Micros;
use blance_shapes::{KeyState, Notice};
use blance_store::facts;
use blance_testkit::{TestKey, TestModel};

use super::common::{Shop, hours, minutes};
use super::market::market;

/// A request of this key from a place.
async fn from(shop: &Shop, key: &TestKey, model: &TestModel, ip: &str, country: &str, rupiah: u64) {
    shop.db.request(key, model, rupiah).await;
    shop.db
        .sql(format!(
            "UPDATE requests SET ip = '{ip}', country = '{country}' WHERE id = (SELECT max(id) FROM requests)"
        ))
        .await;
}

/// Runs the job a minute later and gives back what the customer and the operators hear.
async fn look(shop: &Shop) -> (Vec<Notice>, i64) {
    shop.db.later(minutes(1));
    let job = shop.accounts.jobs().into_iter().find(|job| job.name == "stolen_keys").unwrap();
    let before: i64 = shop.db.one("SELECT count(*) FROM outbox WHERE kind = 'oddity'").await;
    (job.run)(shop.db.store.now()).await.unwrap();
    let after: i64 = shop.db.one("SELECT count(*) FROM outbox WHERE kind = 'oddity'").await;
    (shop.mails().await, after - before)
}

fn countries(notice: &Notice) -> (Id<Key>, Vec<String>) {
    match notice {
        Notice::KeyUnusual { key_id, new_countries, .. } => (*key_id, new_countries.clone()),
        other => panic!("{other:?}"),
    }
}

async fn events(shop: &Shop) -> i64 {
    shop.db.one("SELECT count(*) FROM security_events WHERE kind = 'key_unusual'").await
}

#[tokio::test]
async fn a_country_that_a_key_was_never_used_from_is_told_once_and_the_key_goes_on() {
    let (shop, budi, _, model) = market().await;
    let key = shop.db.key(&budi).await;
    from(&shop, &key, &model, "203.0.113.7", "ID", 10).await;
    from(&shop, &key, &model, "203.0.113.8", "MY", 10).await;
    assert_eq!(look(&shop).await, (vec![], 0), "on its first day a key has no home yet");
    shop.db.later(hours(24));
    from(&shop, &key, &model, "203.0.113.8", "MY", 10).await;
    assert_eq!(look(&shop).await, (vec![], 0), "known");

    from(&shop, &key, &model, "198.51.100.7", "SG", 10).await;
    let (mails, notices) = look(&shop).await;
    assert_eq!((mails.len(), notices), (1, 1));
    assert_eq!(countries(&mails[0]), (key.id, vec!["Singapore".to_owned()]));
    let what: i64 = shop.db.one("SELECT count(*) FROM outbox WHERE channel = 'telegram_ops' AND kind = 'oddity'").await;
    assert_eq!(what, 1);
    // It goes on from there, also after a new server took over the jobs.
    for _ in 0..3 {
        from(&shop, &key, &model, "198.51.100.7", "SG", 10).await;
        assert_eq!(look(&shop).await, (vec![], 0));
    }
    let other = Shop::on(shop.db.second());
    from(&other, &key, &model, "198.51.100.7", "SG", 10).await;
    assert_eq!(look(&other).await, (vec![], 0));
    assert_eq!(shop.db.read(move |c| facts::key(c, key.row)).await.state, KeyState::Working, "nobody stopped it");
}

#[tokio::test]
async fn quiet_limits_hold_mails_back_and_the_page_still_lists_the_signs() {
    let (shop, budi, _, model) = market().await;
    let mut keys = Vec::new();
    for _ in 0..5 {
        let key = shop.db.key(&budi).await;
        from(&shop, &key, &model, "203.0.113.7", "ID", 1).await;
        keys.push(key);
    }
    look(&shop).await;
    shop.db.later(hours(25));
    // Five keys at once: three mails a day for one customer.
    for key in &keys {
        from(&shop, key, &model, "198.51.100.7", "SG", 1).await;
    }
    let (mails, notices) = look(&shop).await;
    assert_eq!((mails.len(), notices, events(&shop).await), (3, 3, 5));
    // Another country of the same key on the same day: written down only.
    let told = countries(&mails[0]).0;
    let key = keys.iter().find(|key| key.id == told).unwrap();
    from(&shop, key, &model, "192.0.2.7", "NL", 1).await;
    assert_eq!((look(&shop).await, events(&shop).await), ((vec![], 0), 6));
    // One a day, and three in thirty days.
    let mut count = 0;
    for country in ["DE", "FR", "BR", "JP"] {
        shop.db.later(hours(25));
        from(&shop, key, &model, "192.0.2.9", country, 1).await;
        count += look(&shop).await.0.len();
    }
    assert_eq!((count, events(&shop).await), (2, 10));
}

#[tokio::test]
async fn five_countries_and_more_than_twenty_new_networks_within_an_hour_are_signs() {
    let (shop, budi, _, model) = market().await;
    let key = shop.db.key(&budi).await;
    from(&shop, &key, &model, "203.0.113.7", "ID", 1).await;
    look(&shop).await;
    for country in ["MY", "SG", "TH"] {
        from(&shop, &key, &model, "203.0.113.7", country, 1).await;
        assert_eq!(look(&shop).await.0, []);
    }
    from(&shop, &key, &model, "203.0.113.7", "VN", 1).await;
    let (mails, _) = look(&shop).await;
    let [Notice::KeyUnusual { countries: 5, new_networks: 0, new_countries, .. }] = &mails[..] else {
        panic!("{mails:?}")
    };
    assert!(new_countries.is_empty(), "a young key has no home, but nobody is in five countries at once");

    let (dewi, _) = shop.buyer("dewi").await;
    shop.db.credit(dewi.user, Micros::rupiah(1_000)).await;
    let key = shop.db.key(&dewi).await;
    for n in 0..3 {
        from(&shop, &key, &model, &format!("203.0.113.{n}"), "ID", 1).await;
    }
    look(&shop).await;
    shop.db.later(hours(25));
    // Three known ones and twenty new ones are not more than twenty.
    for n in 0..23 {
        from(&shop, &key, &model, &format!("203.0.113.{n}"), "ID", 1).await;
    }
    assert_eq!(look(&shop).await.0, []);
    // The same half of an IPv6 address is one network.
    for n in 0..40 {
        from(&shop, &key, &model, &format!("2001:db8:1:1::{n}"), "ID", 1).await;
    }
    shop.db.later(minutes(30));
    look(&shop).await;
    shop.db.later(hours(2));
    for n in 100..121 {
        from(&shop, &key, &model, &format!("203.0.113.{n}"), "ID", 1).await;
    }
    let (mails, _) = look(&shop).await;
    assert!(matches!(&mails[..], [Notice::KeyUnusual { new_networks: 21, countries: 0, .. }]), "{mails:?}");
}

#[tokio::test]
async fn ten_times_the_usual_spending_is_a_sign_once_the_usual_is_known() {
    let (shop, budi, _, model) = market().await;
    let key = shop.db.key_with(&budi, |new| new.cap = Micros::rupiah(5_000_000)).await;
    let ip = "203.0.113.7";
    from(&shop, &key, &model, ip, "ID", 300_000).await;
    assert_eq!(look(&shop).await.0, [], "nobody knows yet what is usual");
    for _ in 0..10 {
        shop.db.later(hours(1));
        from(&shop, &key, &model, ip, "ID", 1_000).await;
        assert_eq!(look(&shop).await.0, []);
    }
    // 310.000 in eleven hours: about 28.000 an hour.
    shop.db.later(hours(3));
    from(&shop, &key, &model, ip, "ID", 200_000).await;
    assert_eq!(look(&shop).await.0, []);
    from(&shop, &key, &model, ip, "ID", 90_000).await;
    let (mails, _) = look(&shop).await;
    let [Notice::KeyUnusual { spent_idr_micro, usual_idr_micro, new_networks: 0, .. }] = &mails[..] else {
        panic!("{mails:?}")
    };
    assert_eq!(*spent_idr_micro, Micros::rupiah(290_000));
    assert!(*usual_idr_micro > Micros::rupiah(28_000) && *usual_idr_micro < Micros::rupiah(29_000));
    from(&shop, &key, &model, ip, "ID", 90_000).await;
    assert_eq!(look(&shop).await.0, [], "said for a week");
}

#[tokio::test]
async fn a_small_key_and_the_bot_give_no_signs() {
    let (shop, budi, _, model) = market().await;
    let small = shop.db.key(&budi).await;
    let bot = shop.db.key_with(&budi, |new| new.kind = blance_shapes::KeyKind::Telegram).await;
    for _ in 0..12 {
        from(&shop, &small, &model, "203.0.113.7", "ID", 10).await;
        from(&shop, &bot, &model, "203.0.113.7", "ID", 10).await;
        shop.db.later(hours(3));
    }
    look(&shop).await;
    // A hundred times the usual, but only Rp 1.000.
    from(&shop, &small, &model, "203.0.113.7", "ID", 1_000).await;
    from(&shop, &bot, &model, "198.51.100.7", "SG", 10).await;
    assert_eq!(look(&shop).await, (vec![], 0));
}
