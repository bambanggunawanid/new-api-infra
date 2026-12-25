//! What a customer may start, and from where (E26).

use blance_e2e::PATIENCE;
use blance_testkit::eventually;

use crate::{ALL, By, MINUTE, Shop};

#[tokio::test]
async fn e26_three_open_orders_are_the_limit_for_16_forms_at_once() {
    for by in ALL {
        let mut shop = Shop::open(by).await;
        let mut forms = Vec::new();
        for _ in 0..16 {
            shop.visitor.get("/app/money").await;
            forms.push(shop.visitor.form("/app/money", &by.choice()));
        }
        let mut sent = Vec::new();
        for body in forms {
            let mut visitor = shop.visitor.clone();
            sent.push(tokio::spawn(async move { visitor.post("/app/money", &body).await.status }));
        }
        let mut good = 0;
        for one in sent {
            let status = one.await.unwrap();
            assert!([303, 422, 429].contains(&status), "{by:?}: {status}");
            good += usize::from(status == 303);
        }
        assert_eq!((good, shop.till().deals().len()), (3, 3), "{by:?}: what was refused never reached the provider");
        assert_eq!(shop.count("orders").await, 3);
        shop.is_sound().await;
    }
}

#[tokio::test]
async fn e26_cancelled_orders_count_for_the_day_as_long_as_they_can_still_be_paid() {
    let mut shop = Shop::open(By::Tripay).await;
    let large = [("amount", "own"), ("own", "5000000"), ("method", "QRIS")];
    let mut orders = Vec::new();
    for _ in 0..2 {
        shop.visitor.get("/app/money").await;
        let sent = shop.visitor.send("/app/money", &large).await;
        let path = sent.leads_to().to_owned();
        shop.visitor.get(&path).await;
        shop.visitor.send(&format!("{path}/cancel"), &[]).await.leads_to();
        orders.push(path);
    }
    // Rp 10.000.000 a day. A form that was open before is refused, too.
    let page = shop.visitor.get("/app/money").await;
    assert!(
        page.words().replace('\u{a0}', " ").contains("Rp 10.000.000 is the most that can be added in 24 hours"),
        "{}",
        page.words()
    );
    assert_eq!(page.count("form.pay"), 0);
    // A quarter of an hour after the end of their pages nobody can pay them any more.
    eventually(PATIENCE, || async {
        shop.advance(20 * MINUTE).await;
        shop.visitor.clone().get("/app/money").await.count("form.pay") == 1
    })
    .await;
    shop.order().await;
    shop.is_sound().await;
}

#[tokio::test]
async fn e26_amounts_channels_and_phones_are_checked_before_anything_is_written() {
    let mut shop = Shop::open(By::Tripay).await;
    for (fields, place) in [
        (vec![("amount", "own"), ("own", "19999"), ("method", "QRIS")], "#own-error"),
        (vec![("amount", "own"), ("own", "5000001"), ("method", "QRIS")], "#own-error"),
        (vec![("amount", "own"), ("own", "lima puluh"), ("method", "QRIS")], "#own-error"),
        (vec![("amount", "100000"), ("method", "OVO")], "#phone-error"),
        (vec![("amount", "100000"), ("method", "OVO"), ("phone", "12")], "#phone-error"),
    ] {
        shop.visitor.get("/app/money").await;
        let got = shop.visitor.send("/app/money", &fields).await;
        assert_eq!((got.status, got.count(place)), (422, 1), "{fields:?}: {}", got.words());
    }
    // A channel that is not on the page.
    shop.visitor.get("/app/money").await;
    let got = shop.visitor.send("/app/money", &[("amount", "100000"), ("method", "SECRETVA")]).await;
    assert_eq!(got.status, 422, "{}", got.words());
    assert_eq!((shop.count("orders").await, shop.till().deals().len()), (0, 0));
    // With a phone it works, and the number reaches the provider and nobody else.
    shop.visitor.get("/app/money").await;
    let ovo = [("amount", "100000"), ("method", "OVO"), ("phone", "0812 3456 7890")];
    shop.visitor.send("/app/money", &ovo).await.leads_to();
    let request = shop.till().deals()[0].request.to_string();
    assert!(request.contains("81234567890"), "{request}");
    assert!(!shop.log_text().contains("81234567890"));
}

#[tokio::test]
async fn e26_crypto_depends_on_the_country_and_on_the_notice_which_is_kept() {
    let mut shop = Shop::open(By::Oxapay).await;
    shop.visitor.get("/app/money").await;
    let form = shop.visitor.form("/app/money", &By::Oxapay.choice());
    for country in ["ID", "XX", "T1", ""] {
        let mut there = shop.visitor.clone();
        there.headers.retain(|(name, _)| *name != "x-test-country");
        there.headers.push(("x-test-country", country.to_owned()));
        let page = there.get("/app/money").await.words();
        assert!(!page.contains("USDT") && !page.to_lowercase().contains("crypto"), "{country:?}");
        assert_eq!(there.post("/app/money", &form).await.status, 422, "{country:?}: the form of another country");
    }
    let without: Vec<_> = By::Oxapay.choice().into_iter().filter(|(name, _)| *name != "crypto_notice").collect();
    shop.visitor.get("/app/money").await;
    let got = shop.visitor.send("/app/money", &without).await;
    assert_eq!((got.status, got.count("#crypto_notice-error")), (422, 1), "{}", got.words());
    assert_eq!((shop.count("orders").await, shop.till().deals().len()), (0, 0));

    let order = shop.order().await;
    let kept = format!("orders WHERE id = '{order}' AND notice_at IS NOT NULL AND notice_version <> ''");
    assert_eq!(shop.count(&kept).await, 1);
}
