//! Mails in a browser, as a mail program would show them: they fit a phone and load nothing.

use blance_common::{Id, OrderId};
use blance_money::Micros;
use blance_shapes::{CapPeriod, KeyEvent, Notice, Private};
use blance_store::outbox::{To, push};
use blance_testkit::{Browser, Look};
use serde_json::json;

use crate::stage::Stage;

#[tokio::test]
async fn mails_fit_a_phone_and_load_nothing() {
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::open().await;
    stage.set("operator.company", json!("PT Nusantara Contoh")).await;
    stage.set("operator.address", json!("Jalan Contoh 1, Jakarta 10110")).await;
    let rina = stage.customer("rina").await;
    let budi = stage.customer("budi").await;
    stage.db.sql("UPDATE users SET language = 'id' WHERE username = 'budi'").await;
    let (site, mut count) = (stage.url.clone(), 0);
    for buyer in [&rina, &budi] {
        let user = buyer.user;
        let site = site.clone();
        let order = OrderId::new(stage.db.store.now());
        count += stage
            .db
            .write(move |tx| {
                let at = tx.now();
                let long = "layananpelanggantokodaringnusantaraserverutama2026".to_owned();
                let link = |p: &str| Private(format!("{site}/{p}?t={}", "a1B2c3D4e5F".repeat(4)));
                let (key_id, period) = (Id::random(), CapPeriod::Month);
                let all = vec![
                    Notice::SignupCode { code: Private("482913".into()), minutes: 15 },
                    Notice::PasswordReset { link: link("reset"), minutes: 30 },
                    Notice::NewSignIn { at, place: "Singapore".into(), browser: "Firefox on Linux".into() },
                    Notice::KeyAtCap {
                        key_id,
                        key_name: long.clone(),
                        cap_idr_micro: Micros::rupiah(32_600),
                        cap_period: period,
                    },
                    Notice::LowBalance { balance_idr_micro: Micros::ZERO },
                    Notice::LowBalance { balance_idr_micro: Micros::rupiah(9_400) },
                    Notice::KeyNearCap {
                        key_id,
                        key_name: long.clone(),
                        spent_idr_micro: Micros::rupiah(28_851),
                        cap_idr_micro: Micros::rupiah(32_600),
                        cap_period: period,
                    },
                    Notice::CreditTakenBack {
                        amount_idr_micro: Micros::rupiah(50_000),
                        balance_idr_micro: Micros::rupiah(152_268),
                        reason: "The payment was returned to you.".into(),
                    },
                    Notice::PaymentCredited {
                        order_id: order,
                        amount_idr: 100_000,
                        balance_idr_micro: Micros::rupiah(999_999_999),
                    },
                    Notice::EmailChanged { new_masked: "n…@example.org".into(), undo_link: link("email/undo") },
                    Notice::KeyLeaked {
                        key_id,
                        key_name: "toko-daring".into(),
                        place: "https://github.com/rina/toko/blob/main/config/production.env".into(),
                        cap_period: period,
                    },
                    Notice::KeysChanged {
                        events: vec![
                            KeyEvent {
                                at,
                                key_id,
                                key_name: long,
                                what: "made".into(),
                                by: Some("rina-laptop".into()),
                            },
                            KeyEvent { at, key_id, key_name: "bot".into(), what: "cap raised".into(), by: None },
                        ],
                    },
                    Notice::KeyUnusual {
                        key_id,
                        key_name: "toko-daring".into(),
                        new_countries: vec!["Singapore".into()],
                        new_networks: 21,
                        countries: 5,
                        spent_idr_micro: Micros::rupiah(600_000),
                        usual_idr_micro: Micros::rupiah(0),
                    },
                    Notice::NewDevice {
                        at,
                        name: "rina-laptop".into(),
                        place: "Indonesia".into(),
                        allowance_idr_micro: Micros::rupiah(50_000),
                        allowance_period: period,
                    },
                    Notice::AccountErased {},
                    Notice::SignupHaveAccount {},
                    Notice::WrongCodes { tries: 5 },
                    Notice::PaymentProblem { order_id: order, amount_idr: 50_000 },
                    Notice::ProgramEndsSoon { name: "rina-laptop".into(), is_device: true, on: at, keys: 2 },
                ];
                for (n, notice) in all.iter().enumerate() {
                    push(tx, To::Customer(user), notice, &format!("look:{}:{n}", user.0))?;
                }
                Ok(all.len())
            })
            .await;
    }
    stage.settle().await;
    let mails = stage.smtp.mails();
    assert_eq!(mails.len(), count);
    let page = browser.page(Look::size(320, 700)).await;
    for (n, mail) in mails.iter().enumerate() {
        let file = stage.db.folder().join(format!("{n}.html"));
        std::fs::write(&file, mail.html()).unwrap();
        page.look(&Look::size(320, 700)).await;
        page.goto(&format!("file://{}", file.display())).await;
        assert!(!page.scrolls_sideways().await, "{}", mail.subject());
        page.assert_clean().await;
        stage.picture(&page, &format!("mail-{n:02}")).await;
    }
}
