//! The published examples of the three providers, and a few callbacks that must not pass.

use std::sync::Arc;

use blance_common::{Env, SharedClock, TestClock};
use http::{HeaderMap, HeaderName, HeaderValue};

use super::*;
use crate::Config;

const TRIPAY_BODY: &[u8] = br#"{"reference":"DEV-T12345000001234ABCDE","merchant_ref":"TU-20261220-7K3QF9","payment_method":"QRIS","payment_method_code":"QRIS2","total_amount":100000,"fee_merchant":1450,"fee_customer":0,"total_fee":1450,"amount_received":98550,"is_closed_payment":1,"status":"PAID","paid_at":1797750000,"note":null}"#;
const TRIPAY_SIGNATURE: &str = "93b9339c89ecc49647a723428899675bfed411a90d48e14225be45e902af840f";
const DUITKU_BODY: &str = "merchantCode=DXXXX&amount=100000&merchantOrderId=TU-20261220-8F3K2Q&productDetail=Top+up+saldo+API+Rp+100.000&additionalParam=&paymentCode=NQ&resultCode=00&merchantUserId=u-2&reference=DXXXXS875LXXXX32IJZ7&publisherOrderId=NQ26122010301234567&settlementDate=2026-12-21&issuerCode=93600014&customerName=BUYER+ONE&signature=";
const DUITKU_V1: &str = "cdb36570afbb7f3218221fe1591ff58bb9575117d3eaca15f22acf45961ae437";
const DUITKU_V2: &str = "d0efa597e6686202e26354aab661e6ae8898085783a44b97e01124e184121e67";
const DUITKU_INVOICE: &[u8] = br#"{"paymentAmount":100000,"merchantOrderId":"TU-20261220-8F3K2Q","productDetails":"Top up saldo API Rp 100.000","additionalParam":"","merchantUserInfo":"u-2","customerVaName":"buyer1","email":"buyer@example.com","itemDetails":[{"name":"Top up saldo API","price":100000,"quantity":1}],"customerDetail":{"firstName":"buyer1","email":"buyer@example.com"},"callbackUrl":"https://www.example.com/pay/callback/duitku","returnUrl":"https://www.example.com/pay/return","expiryPeriod":60}"#;
const OXAPAY_BODY: &[u8] = br#"{"track_id":"151811887","status":"Paid","type":"invoice","module_name":"OxaPay","amount":50000,"value":2.71,"sent_value":2.71,"currency":"IDR","order_id":"TOPUP-20261220-000123","email":"","note":"","fee_paid_by_payer":0,"under_paid_coverage":0,"description":"Top-up Rp 50.000","date":1797749100,"txs":[{"status":"confirmed","tx_hash":"a1b2c3","sent_amount":2.71,"received_amount":2.69916,"value":2.71,"sent_value":2.71,"currency":"USDT","network":"Tron Network","sender_address":"TSenderExample","address":"TReceiverExample","rate":1,"confirmations":21,"auto_convert_amount":0,"auto_convert_currency":"USDT","date":1797749400}]}"#;
const OXAPAY_SIGNATURE: &str = "a55e2d89e2b437d0217445e4d87407b5f2b045bb3498fe4a65e793cf8fc6ffdddcf367eeeebbb4361b29cab4d0b05d5bae4d50ba0d3028387703b36bca4684af";

fn adapters(more: &[(&str, &str)]) -> Vec<Adapters> {
    let pairs = [
        ("SITE_URL", "https://example.com"),
        ("TRIPAY_MERCHANT_CODE", "T12345"),
        ("TRIPAY_API_KEY", "k"),
        ("TRIPAY_PRIVATE_KEY", "EXAMPLEonlyPrivateKey0123456789"),
        ("DUITKU_MERCHANT_CODE", "DXXXX"),
        ("DUITKU_API_KEY", "DXXXXCX80TZJ85Q70QCI"),
        ("OXAPAY_MERCHANT_KEY", "TEST-MERCHANT-KEY-000000"),
    ];
    let config = Config::from_env(&Env::from_pairs(pairs.iter().chain(more).copied())).unwrap();
    let clock: SharedClock = Arc::new(TestClock::default());
    Adapters::connect(&config, &clock).unwrap()
}

fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
    let header =
        |(name, value): &(&'static str, &str)| (HeaderName::from_static(name), HeaderValue::from_str(value).unwrap());
    pairs.iter().map(header).collect()
}

// PAR-224, PAR-244
#[test]
fn par_224_the_published_signatures_come_out() {
    assert_eq!(sign::selftest(), Ok(6));
    // Duitku, the header of a new payment, in both versions, over exactly these bytes.
    let key = "DXXXXCX80TZJ85Q70QCI";
    assert_eq!(DUITKU_INVOICE.len(), 477);
    let hash = sign::sha256(DUITKU_INVOICE);
    assert_eq!(hash, "ce0bd41d0df54c5eafecaa956c985d84a9f8a69196786d55d678cf9acde22013");
    assert_eq!(
        sign::hmac_sha256(key, &[b"DXXXX", b"1797737400000"]),
        "deac0557ba329732247ce9030d9f30dcac40a578ea9898115882b9c2693ff4ef"
    );
    assert_eq!(
        sign::hmac_sha256(key, &[b"DXXXX", b"1797737400000", hash.as_bytes()]),
        "25f9058b4e228cd1baba2a70957711a5ea3e4a637ed8a266227eb50a1599a4ff"
    );
    // The golden file of the old service.
    assert_eq!(
        sign::hmac_sha256("mock-private-key", &[b"T0001", b"TU-20261220-7K3QF9", b"100000"]),
        "53df39ed5a295b052b17fa9c75a7e6a20949fb7fd87f20246d1f53dca8226a7f"
    );
    let body = br#"{"reference":"T1","merchant_ref":"TU-20261220-7K3QF9","total_amount":100000,"is_closed_payment":1,"status":"PAID"}"#;
    assert_eq!(
        sign::hmac_sha256("mock-private-key", &[body]),
        "5a8618c92e9a974f96d7665ac5c744d92d8cc40a2dea17e6485f973e4cadd534"
    );
}

/// PAR-231
#[test]
fn par_231_a_payment_page_has_tls_and_only_the_sandbox_may_do_without() {
    let long = format!("https://pay.example/{}", "x".repeat(2_000));
    for (link, live, sandbox) in [
        ("https://pay.example/1", true, true),
        ("http://pay.example/1", false, true),
        ("HTTP://pay.example/1", false, true),
        ("ftp://pay.example/1", false, false),
        ("javascript:alert(1)", false, false),
        ("//pay.example/1", false, false),
        ("https:", false, false),
        ("", false, false),
        (long.as_str(), false, false),
    ] {
        assert_eq!(is_safe_page(link, PayMode::Production), live, "{link}");
        assert_eq!(is_safe_page(link, PayMode::Sandbox), sandbox, "{link} in the sandbox");
    }
}

#[test]
fn a_signature_is_compared_whole() {
    let right = sign::hmac_sha256("k", &[b"text"]);
    assert!(sign::is_same(&right, &right.to_uppercase()) && sign::is_same(&right, &format!(" {right} ")));
    for wrong in ["", &right[..63], &format!("{right}0"), &format!("0{}", &right[1..])] {
        assert!(!sign::is_same(&right, wrong) || *wrong == right, "{wrong}");
    }
    assert!(!sign::is_same("", ""), "no signature never fits");
}

#[test]
fn tripay_callbacks_are_checked_over_the_raw_bytes() {
    let tripay = &adapters(&[])[0];
    let send = |body: &[u8], pairs: &[(&'static str, &str)]| tripay.verify(&headers(pairs), body, &|_| None);
    let signed = [("x-callback-signature", TRIPAY_SIGNATURE), ("x-callback-event", "payment_status")];
    let callback = send(TRIPAY_BODY, &signed).unwrap();
    assert_eq!((callback.order.as_str(), callback.amount), ("TU-20261220-7K3QF9", Some(100_000)));
    assert_eq!((callback.reference.as_str(), callback.state), ("DEV-T12345000001234ABCDE", PaymentState::Paid));
    assert!(!callback.is_other);

    let spaced = String::from_utf8(TRIPAY_BODY.to_vec()).unwrap().replace("\":", "\": ");
    assert!(send(spaced.as_bytes(), &signed).is_err(), "the same content in other bytes");
    assert!(send(TRIPAY_BODY, &[("x-callback-signature", &"0".repeat(64))]).is_err());
    assert!(send(TRIPAY_BODY, &[]).is_err());
    let other = send(TRIPAY_BODY, &[signed[0], ("x-callback-event", "other")]).unwrap();
    assert!(other.is_other, "another event is real, but nothing for us");
    let not_json = sign::hmac_sha256("EXAMPLEonlyPrivateKey0123456789", &[b"hello"]);
    assert!(send(b"hello", &[("x-callback-signature", &not_json)]).is_err());
}

#[test]
fn par_226_duitku_callbacks_are_checked_with_the_version_of_the_order() {
    let duitku = &adapters(&[])[1];
    let send = |signature: &str, version: Option<i64>| {
        duitku.verify(&HeaderMap::new(), format!("{DUITKU_BODY}{signature}").as_bytes(), &|id| {
            assert_eq!(id, "TU-20261220-8F3K2Q");
            version
        })
    };
    let callback = send(DUITKU_V2, Some(2)).unwrap();
    assert_eq!((callback.order.as_str(), callback.word.as_str()), ("TU-20261220-8F3K2Q", "00"));
    assert_eq!((callback.reference.as_str(), callback.amount), ("DXXXXS875LXXXX32IJZ7", Some(100_000)));
    assert!(callback.record.get("customerName").is_none(), "names are not kept: {}", callback.record);
    assert!(send(DUITKU_V2, Some(1)).is_err() && send(DUITKU_V1, Some(2)).is_err());
    assert!(send(DUITKU_V1, None).is_ok(), "an order without a version is checked with the one in the settings");
    assert_eq!(
        send("42162605b3e48e8f9688d19bc07357a6", None).unwrap_err(),
        BadSignature("the old MD5 form is not accepted")
    );
    let other = DUITKU_BODY.replace("merchantCode=DXXXX", "merchantCode=DYYYY") + DUITKU_V1;
    assert_eq!(
        duitku.verify(&HeaderMap::new(), other.as_bytes(), &|_| None).unwrap_err(),
        BadSignature("the message is for another merchant")
    );
    assert!(duitku.verify(&HeaderMap::new(), b"\xff\xfe", &|_| None).is_err());
    assert_eq!(
        duitku.claimed_order(&Bytes::from_static(DUITKU_BODY.as_bytes())).as_deref(),
        Some("TU-20261220-8F3K2Q")
    );
}

#[test]
fn oxapay_callbacks_are_checked_and_read() {
    let oxapay = &adapters(&[])[2];
    let send = |body: &[u8], signature: &str| oxapay.verify(&headers(&[("hmac", signature)]), body, &|_| None);
    let callback = send(OXAPAY_BODY, OXAPAY_SIGNATURE).unwrap();
    assert_eq!((callback.order.as_str(), callback.reference.as_str()), ("TOPUP-20261220-000123", "151811887"));
    assert_eq!((callback.state, callback.word.as_str(), callback.is_other), (PaymentState::Paid, "paid", false));
    assert!(send(&[OXAPAY_BODY, b" "].concat(), OXAPAY_SIGNATURE).is_err());
    assert!(send(OXAPAY_BODY, &format!("{}00", &OXAPAY_SIGNATURE[..126])).is_err());
    assert!(oxapay.verify(&HeaderMap::new(), OXAPAY_BODY, &|_| None).is_err());

    let body: Value = serde_json::from_slice(OXAPAY_BODY).unwrap();
    let received = oxapay::received(&body);
    assert_eq!(received.share.map(|s| s.to_string()).as_deref(), Some("1"));
    assert_eq!(received.facts["stable_total"], "2.71", "a callback says sent_amount, not amount");
    assert!(!received.facts.to_string().contains("TSender"));
}

#[test]
fn par_227_several_transfers_are_added_up_and_doubt_is_shown() {
    let share = |txs: Value| {
        let received = oxapay::received(&serde_json::json!({"txs": txs}));
        received.share.map(|s| s.to_string()).unwrap_or_default()
    };
    let tx = |value: f64, sent: f64| serde_json::json!({"value": value, "sent_value": sent, "currency": "BTC", "status": "confirmed"});
    assert_eq!(share(serde_json::json!([tx(3.0, 2.97)])), "0.99");
    assert_eq!(share(serde_json::json!([tx(3.0, 1.0), tx(3.0, 2.0)])), "1", "each names the whole invoice");
    assert_eq!(share(serde_json::json!([tx(1.0, 1.0), tx(2.0, 2.0)])), "1", "each names its own part");
    assert_eq!(share(serde_json::json!([tx(1.5, 1.5), tx(1.5, 1.5)])), "2", "not clear, so somebody looks at it");
    assert_eq!(share(serde_json::json!([])), "");
}

#[test]
fn table_4_4_every_answer_to_a_callback() {
    let all = adapters(&[]);
    let answer = |at: usize, kind| {
        let answer = all[at].answer(kind);
        (answer.status, answer.body)
    };
    use AnswerKind::{Accepted, BadSignature, Ignored, TryAgain};
    assert_eq!(answer(0, Accepted), (200, r#"{"success":true}"#));
    for kind in [Ignored, BadSignature, TryAgain] {
        assert!(answer(0, kind).0 == 200 && answer(0, kind).1.starts_with(r#"{"success":false"#));
    }
    assert_eq!([Accepted, Ignored, BadSignature, TryAgain].map(|k| answer(1, k).0), [200, 200, 401, 503]);
    assert_eq!((answer(1, Accepted).1, answer(1, Ignored).1), ("OK", "Ignored"));
    assert_eq!([Accepted, Ignored, BadSignature, TryAgain].map(|k| answer(2, k).0), [200, 200, 400, 500]);
}

#[test]
fn words_of_the_providers_that_nobody_knows_change_nothing() {
    let mut states = std::collections::BTreeSet::new();
    for word in ["PAID", "SETTLED"] {
        let body = String::from_utf8(TRIPAY_BODY.to_vec()).unwrap().replace("PAID", word);
        let signature = sign::hmac_sha256("EXAMPLEonlyPrivateKey0123456789", &[body.as_bytes()]);
        let callback =
            adapters(&[])[0].verify(&headers(&[("x-callback-signature", &signature)]), body.as_bytes(), &|_| None);
        states.insert(format!("{:?}", callback.unwrap().state));
    }
    assert_eq!(states.into_iter().collect::<Vec<_>>(), ["Paid", "Unknown"]);
    assert_eq!(fee(&"700.00".into()), Some(Micros::rupiah(700)));
    assert_eq!((fee(&"-1".into()), fee(&Value::Null)), (None, None));
    assert_eq!((seconds(&1_797_750_000.into()), seconds(&5.into())), (Some(Ms::new(1_797_750_000_000)), None));
}

mod any {
    use proptest::prelude::*;

    use super::*;

    /// Values as somebody could write them into a field that we read.
    fn odd() -> impl Strategy<Value = Value> {
        let leaf = prop_oneof![
            Just(Value::Null),
            any::<bool>().prop_map(Value::from),
            any::<i64>().prop_map(Value::from),
            any::<f64>().prop_map(Value::from),
            "[0-9.eE+-]{0,40}".prop_map(Value::from),
            ".{0,20}".prop_map(Value::from),
            prop::sample::select(vec![
                "PAID",
                "Paid",
                "paid",
                "invoice",
                "IDR",
                "USDT",
                "1e999",
                "99999999999999999999"
            ])
            .prop_map(Value::from),
        ];
        leaf.prop_recursive(3, 12, 4, |inner| {
            prop_oneof![
                prop::collection::vec(inner.clone(), 0..4).prop_map(Value::from),
                prop::collection::vec(("[a-z_]{1,12}", inner), 0..4)
                    .prop_map(|all| Value::Object(all.into_iter().collect())),
            ]
        })
    }

    const NAMES: [&str; 14] = [
        "merchant_ref",
        "reference",
        "status",
        "total_amount",
        "fee_customer",
        "is_closed_payment",
        "track_id",
        "order_id",
        "amount",
        "currency",
        "type",
        "txs",
        "value",
        "sent_value",
    ];

    proptest! {
        #[test]
        fn a_callback_with_any_other_byte_is_refused(at in any::<prop::sample::Index>(), other in any::<u8>()) {
            let all = adapters(&[]);
            for (adapter, body, header) in
                [(&all[0], TRIPAY_BODY, ("x-callback-signature", TRIPAY_SIGNATURE)), (&all[2], OXAPAY_BODY, ("hmac", OXAPAY_SIGNATURE))]
            {
                let mut changed = body.to_vec();
                let at = at.index(changed.len());
                changed[at] = other;
                prop_assert_eq!(adapter.verify(&headers(&[header]), &changed, &|_| None).is_ok(), changed == body);
                changed.truncate(at);
                prop_assert!(adapter.verify(&headers(&[header]), &changed, &|_| None).is_err());
            }
            // Duitku signs some fields only. What is read of the others decides nothing: the provider is asked again.
            let signed = format!("{DUITKU_BODY}{DUITKU_V2}");
            let mut changed = signed.clone().into_bytes();
            let at = at.index(changed.len());
            changed[at] = other;
            if let (Ok(now), Ok(was)) = (
                all[1].verify(&HeaderMap::new(), &changed, &|_| Some(2)),
                all[1].verify(&HeaderMap::new(), signed.as_bytes(), &|_| Some(2)),
            ) {
                prop_assert_eq!((now.order, now.reference, now.amount, now.word), (was.order, was.reference, was.amount, was.word));
            }
        }

        /// Even a provider that signs nonsense gets an answer, and no amount appears from nowhere.
        #[test]
        fn a_signed_message_of_any_content_is_read_without_harm(values in prop::collection::vec(odd(), NAMES.len()), raw in prop::collection::vec(any::<u8>(), 0..200)) {
            let all = adapters(&[]);
            let body = Value::Object(NAMES.iter().map(|name| (*name).to_owned()).zip(values).collect()).to_string();
            for body in [body.as_bytes(), &raw] {
                let tripay = sign::hmac_sha256("EXAMPLEonlyPrivateKey0123456789", &[body]);
                let oxapay = sign::hmac_sha512("TEST-MERCHANT-KEY-000000", body);
                let signed = headers(&[("x-callback-signature", &tripay), ("x-callback-event", "payment_status"), ("hmac", &oxapay)]);
                for adapter in &all {
                    if let Ok(callback) = adapter.verify(&signed, body, &|_| None) {
                        prop_assert!(callback.amount.is_none_or(|amount| amount >= 0), "{:?} of {}", callback.amount, callback.word);
                    }
                }
                let _ = all[1].claimed_order(&Bytes::copy_from_slice(body));
            }
        }
    }
}
