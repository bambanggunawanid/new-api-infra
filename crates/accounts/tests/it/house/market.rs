//! A customer with credit, a model to spend it on, and a token that may make keys.

use blance_accounts::Visit;
use blance_accounts::house::keys::find_key;
use blance_accounts::house::programs::{Grant, NewToken};
use blance_common::{Id, Key, Ms, Network, Secret};
use blance_money::Micros;
use blance_shapes::{CapPeriod, NewKey, Scope};
use blance_testkit::{Buyer, TestKey, TestModel};

use super::common::Shop;

pub(super) fn new_token(rupiah: i64) -> NewToken {
    NewToken {
        name: "deploy".to_owned(),
        scopes: Scope::ALL.to_vec(),
        allowance: Micros::rupiah(rupiah),
        ..NewToken::default()
    }
}

pub(super) async fn grant(shop: &Shop, visit: &Visit, new: NewToken) -> Grant {
    let made = shop.accounts.create_token(visit, new, None).await.unwrap();
    shop.accounts.token(made.secret.expose(), Scope::KeysWrite, &Network::local()).await.unwrap()
}

pub(super) fn wish(name: &str, rupiah: i64, cap_period: CapPeriod) -> NewKey {
    NewKey {
        name: name.to_owned(),
        cap_idr_micro: Some(Micros::rupiah(rupiah)),
        cap_period,
        models: None,
        addresses: None,
        expires_at: None,
    }
}

/// A shop with something to spend money on.
pub(super) async fn market() -> (Shop, Buyer, Visit, TestModel) {
    let shop = Shop::new();
    let provider = shop.db.provider("maker", "https://maker.example.com", "secret-key-1").await;
    let model = shop.db.model("sample-1", provider).await;
    let (budi, visit) = shop.buyer("budi").await;
    shop.db.credit(budi.user, Micros::rupiah(10_000_000)).await;
    (shop, budi, visit, model)
}

/// The key of a request with this id.
pub(super) async fn as_test_key(shop: &Shop, budi: &Buyer, secret: Secret<String>, id: Id<Key>) -> TestKey {
    let again = secret.clone();
    let row = shop.db.read(move |c| find_key(c, &again)).await.unwrap();
    TestKey { row, id, user: budi.user, secret }
}

/// The same, for a key that was just made.
pub(super) async fn made(shop: &Shop, budi: &Buyer, token: &Grant, new: NewKey) -> TestKey {
    let made = shop.accounts.create_key(token, new, None).await.unwrap();
    as_test_key(shop, budi, made.secret, made.key.id).await
}

/// Rupiah charged since a moment.
pub(super) async fn charged(shop: &Shop, since: Ms) -> i64 {
    let sql = format!("SELECT coalesce(sum(cost), 0) / 1000000 FROM usage_hours WHERE hour >= {}", since.get());
    shop.db.one(sql).await
}

/// Moves the clock forward to a moment.
pub(super) fn go_to(shop: &Shop, text: &str) {
    let (at, now) = (Ms::parse(text).unwrap(), shop.db.store.now());
    assert!(at > now);
    shop.db.later(at.since(now));
}
