//! What the page offers, and the list of channels behind it.

use blance_pay::Visitor;
use blance_shapes::Code;
use blance_store::names::{PayMethod, PayProvider};
use blance_testkit::Fault;
use blance_testkit::pay::Operation;
use futures_util::future::join_all;
use serde_json::json;

use crate::common::{HOUR, MINUTE, Shop, bank, code, from, indonesia};

// PAR-197, PAR-200
#[tokio::test]
async fn par_197_200_the_options_come_from_the_settings() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let network = from("SG");
    let options = shop.pay.options(&Visitor { network: &network, customer: None }).await.unwrap();
    assert_eq!(options.packs, [50_000, 100_000, 250_000, 500_000]);
    assert_eq!((options.least, options.most, options.daily, options.minutes), (20_000, 5_000_000, 10_000_000, 60));
    assert_eq!((options.left, options.open, options.most_open, options.is_paused), (None, 0, 3, false));
    let bank_offer = options.method(PayMethod::Bank).unwrap();
    assert_eq!((bank_offer.provider, bank_offer.picks_channel, bank_offer.least), (PayProvider::Tripay, true, 20_000));
    let coin = options.method(PayMethod::Crypto).unwrap();
    assert_eq!((coin.provider, coin.picks_channel, coin.least), (PayProvider::Oxapay, false, 50_000));

    shop.set("pay.min_idr", json!(75_000)).await;
    shop.set("pay.note", json!("Transfers on Sunday take longer.")).await;
    shop.waiting(&budi).await;
    let visitor = Visitor { network: &network, customer: Some(&budi.customer) };
    let options = shop.pay.options(&visitor).await.unwrap();
    assert_eq!(options.packs, [100_000, 250_000, 500_000], "a pack that cannot be bought is not shown");
    assert_eq!(options.method(PayMethod::Crypto).unwrap().least, 75_000, "the larger of the two");
    assert_eq!(
        (options.left, options.open, options.note.as_str()),
        (Some(9_900_000), 1, "Transfers on Sunday take longer.")
    );
}

#[tokio::test]
async fn par_094_without_a_provider_nothing_is_offered() {
    let shop = Shop::with(&[("PAY_PROVIDER", "none"), ("CRYPTO_ENABLED", "false")]).await;
    let budi = shop.customer("budi").await;
    let network = from("SG");
    let options = shop.pay.options(&Visitor { network: &network, customer: Some(&budi.customer) }).await.unwrap();
    assert!(!options.is_open());
    assert_eq!(shop.pay.channels(100_000).await.unwrap(), []);
    assert_eq!(code(shop.start(&budi, bank(100_000)).await), Code::MethodUnavailable);
}

#[tokio::test]
async fn par_225_channels_are_ours_open_and_right_for_the_amount_and_asked_for_every_ten_minutes() {
    let shop = Shop::with(&[("TRIPAY_CHANNELS", "BCAVA,OVO,PERMATAVA,QRIS2")]).await;
    let codes = async |amount: i64| {
        let channels = shop.pay.channels(amount).await.unwrap();
        channels.into_iter().map(|c| (c.code, c.needs_phone)).collect::<Vec<_>>()
    };
    let named = |codes: &[(&str, bool)]| codes.iter().map(|(c, p)| ((*c).to_owned(), *p)).collect::<Vec<_>>();
    assert_eq!(codes(100_000).await, named(&[("BCAVA", false), ("OVO", true), ("QRIS2", false)]), "in our order");
    assert_eq!(codes(5_000).await, named(&[("OVO", true), ("QRIS2", false)]));
    assert_eq!(codes(5_000_001).await, named(&[("BCAVA", false), ("OVO", true)]));
    let first = shop.pay.channels(100_000).await.unwrap().remove(0);
    assert_eq!((first.name.as_str(), first.group.as_str()), ("BCA Virtual Account", "Virtual Account"));
    assert_eq!(shop.tills.tripay.seen().len(), 1);
    shop.later(10 * MINUTE);
    join_all((0..8).map(|_| codes(100_000))).await;
    assert_eq!(shop.tills.tripay.seen().len(), 2, "whoever comes first asks for all");
}

#[tokio::test]
async fn an_old_list_of_channels_is_used_for_an_hour_when_tripay_does_not_answer() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    shop.pay.channels(100_000).await.unwrap();
    shop.tills.tripay.always(Operation::Channels, Fault::Status(503, String::new()));
    shop.later(30 * MINUTE);
    assert_eq!(shop.pay.channels(100_000).await.unwrap().len(), 9);
    assert_eq!(shop.pay.channels(100_000).await.unwrap().len(), 9);
    assert_eq!(shop.tills.tripay.seen().len(), 2, "asked once a minute, not by every visitor");
    shop.later(HOUR);
    assert_eq!(code(shop.pay.channels(100_000).await), Code::PaymentUnavailable);
    assert_eq!(code(shop.pay.start(&budi.customer, bank(100_000), &indonesia()).await), Code::PaymentUnavailable);
    shop.tills.tripay.heal();
    shop.later(MINUTE);
    assert!(shop.start(&budi, bank(100_000)).await.is_ok());
}
