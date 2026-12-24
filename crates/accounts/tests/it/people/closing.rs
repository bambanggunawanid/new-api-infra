use blance_accounts::Role;
use blance_accounts::people::Waits;
use blance_money::Micros;
use blance_store::ledger;

use super::codes::turn_on;
use super::*;

async fn close(shop: &Shop, browser: &mut Browser, gives_up: bool) -> blance_common::Ms {
    let visit = shop.visit(browser).await;
    let closed = shop.accounts.close_account(&visit, gives_up).await.unwrap();
    browser.take(&closed.set_cookies);
    closed.on
}

async fn state(shop: &Shop, user: UserId) -> String {
    shop.db.one(format!("SELECT state FROM users WHERE id = {}", user.0)).await
}

#[tokio::test]
async fn closing_stops_everything_and_signing_in_opens_it_again() {
    let shop = Shop::open().await;
    let budi = shop.customer("budi").await;
    let key = shop.db.key(&budi).await;
    let mut other = shop.browser_of("budi").await;
    let mut browser = shop.browser_of("budi").await;
    let on = close(&shop, &mut browser, true).await;
    assert_eq!(on, shop.db.store.now().plus(days(7)));
    assert!(shop.try_visit(&mut browser).await.unwrap().is_none());
    assert!(shop.try_visit(&mut other).await.is_err());
    assert_eq!(
        shop.db.one::<i64>("SELECT count(*) FROM signals WHERE kind = 'user'").await,
        1,
        "running requests are stopped"
    );
    shop.settle().await;
    let mails = shop.smtp.mails_to(&budi.email);
    assert!(mails.iter().any(|mail| mail.subject() == "Your account will be erased on 30 Dec 2026"), "{mails:?}");

    shop.db.clock.advance(days(6));
    assert_eq!(shop.accounts.erase_due().await.unwrap(), 0);
    let signed_in = shop.sign_in(&mut browser, "budi", PASSWORD).await.unwrap();
    assert!(signed_in.is_reopened);
    assert_eq!(state(&shop, budi.user).await, "active");
    shop.db.clock.advance(days(30));
    assert_eq!(shop.accounts.erase_due().await.unwrap(), 0);
    let state: String = shop.db.one(format!("SELECT state FROM api_keys WHERE id = {}", key.row.0)).await;
    assert_eq!(state, "active", "the keys work again");
}

/// PAR-140
/// E04: seven days later nothing personal is left in the file, and the books still agree.
#[tokio::test]
async fn an_erased_account_leaves_no_name_address_or_ip_in_the_file() {
    let shop = Shop::open().await;
    let provider = shop.db.provider("maker", "https://api.example.com", "provider-secret-0001").await;
    let model = shop.db.model("small-1", provider).await;
    let name = "zulkarnaen-7731";
    let budi = shop.customer(name).await;
    shop.db.credit(budi.user, Micros::rupiah(50_000)).await;
    let key = shop
        .db
        .key_with(&budi, |key| {
            (key.name, key.addresses) = ("warungkopi-key".to_owned(), Some(vec!["192.0.2.55".to_owned()]));
        })
        .await;
    for _ in 0..3 {
        shop.db.request(&key, &model, 10).await;
    }
    let order = shop.db.order(&budi).await;
    let user = budi.user;
    shop.db
        .write(move |tx| {
            let contact = tx.seal(blance_vault::Purpose::Customer, &blance_store::places::order_contact(order), b"+62 811 777 8899")?;
            tx.execute("UPDATE orders SET contact_enc = ?1, received = '{\"from\":\"zulkarnaen-7731\"}', state = 'cancelled'", [contact])?;
            tx.execute("UPDATE requests SET ip = '192.0.2.77', country = 'ID', client = 'warungkopi-app'", ())?;
            tx.execute("UPDATE users SET display_name = 'Zulkarnaen Warungkopi', remark = 'warungkopi is nice'", ())?;
            tx.execute("INSERT INTO order_payloads (order_id, provider, at, kind, body) VALUES (?1, 'tripay', 1, 'x', 'zulkarnaen-7731')", [order])?;
            blance_accounts::note(tx, Some(user), "warungkopi waited for an hour")?;
            Ok(())
        })
        .await;
    let mut browser = Browser::new("192.0.2.77");
    shop.sign_in(&mut browser, name, PASSWORD).await.unwrap();
    // A name in the brand's place of the code page: this helper is made for "budi".
    let visit = shop.visit(&mut browser).await;
    shop.accounts.change_email(&visit, "warungkopi@example.org").await.unwrap();
    shop.settle().await;
    let code = shop.smtp.mails_to("warungkopi@example.org")[0].code(6).unwrap();
    shop.accounts.confirm_email(&visit, &code).await.unwrap();
    let spent: Micros = shop.db.one("SELECT sum(cost) FROM usage_hours").await;
    close(&shop, &mut browser, true).await;
    shop.settle().await;

    shop.db.clock.advance(days(7));
    assert_eq!(shop.accounts.erase_due().await.unwrap(), 1);
    assert_eq!(state(&shop, user).await, "erased");
    // The last mail goes to the last address, and then that is gone too.
    shop.accounts.send_mail().await.unwrap();
    assert_eq!(shop.smtp.mails_to("warungkopi@example.org").last().unwrap().subject(), "Your account has been erased");
    shop.db.store.checkpoint().await.unwrap();
    for ending in ["", "-wal"] {
        let path = format!("{}{ending}", shop.db.path().display());
        let file = std::fs::read(path).unwrap_or_default();
        for personal in [
            "zulkarnaen",
            "Zulkarnaen",
            "warungkopi",
            "Warungkopi",
            "192.0.2.77",
            "192.0.2.55",
            "example.org",
            "Firefox/146",
        ] {
            let found = file.windows(personal.len()).any(|part| part.eq_ignore_ascii_case(personal.as_bytes()));
            assert!(!found, "{personal} is still in the file{ending}");
        }
    }
    // The books stay, under the number of the account.
    shop.db.is_sound().await;
    assert_eq!(shop.db.one::<Micros>("SELECT sum(cost) FROM usage_hours").await, spent);
    let (kind, reference): (String, String) = shop
        .db
        .read(|c| {
            Ok(c.query_row("SELECT kind, ref FROM ledger ORDER BY id DESC LIMIT 1", (), |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?)
        })
        .await;
    assert_eq!((kind.as_str(), reference), ("take", format!("close:{}", budi.id)));
    assert_eq!(shop.db.read(move |c| ledger::wallet(c, user)).await.balance, Micros::ZERO);
    assert_eq!(shop.accounts.erase_due().await.unwrap(), 0);
    // The name and the address are free again.
    shop.db.customer(name).await;
}

#[tokio::test]
async fn an_erasure_waits_for_requests_payments_and_the_answer_about_credit() {
    let shop = Shop::open().await;
    let ayu = shop.db.operator("ayu", Role::Owner).await;
    let budi = shop.customer("budi").await;
    shop.db.credit(budi.user, Micros::rupiah(500)).await;
    let order = shop.db.order(&budi).await;
    close(&shop, &mut shop.browser_of("budi").await, false).await;
    let waits = async || shop.accounts.erasure_waits_for(&ayu.visit, budi.id).await.unwrap();
    assert_eq!(waits().await, Some(Waits::NotDue));
    shop.db.clock.advance(days(7));
    assert_eq!(waits().await, Some(Waits::OpenPayment));
    shop.db.sql(format!("UPDATE orders SET state = 'expired' WHERE id = '{order}'")).await;
    assert_eq!(waits().await, Some(Waits::Balance(Micros::rupiah(500))));
    assert_eq!(shop.accounts.erase_due().await.unwrap(), 0);
    // An operator pays it back and takes it off the balance.
    let user = budi.user;
    shop.db
        .write(move |tx| {
            let note = blance_accounts::note(tx, Some(user), "paid back by bank transfer")?;
            let why = ledger::DebitFor::Take { form: "f1".to_owned(), note };
            let debit = ledger::Debit { user, why, amount: Micros::rupiah(500), actor: "operator:ayu".to_owned() };
            Ok(ledger::debit(tx, &debit).unwrap())
        })
        .await;
    assert_eq!(waits().await, None);
    assert_eq!(shop.accounts.erase_due().await.unwrap(), 1);
    assert_eq!(
        shop.db.one::<i64>("SELECT count(*) FROM ledger WHERE ref LIKE 'close:%'").await,
        0,
        "nothing was left to give up"
    );
}

#[tokio::test]
async fn an_account_with_codes_is_erased_whole() {
    let shop = Shop::open().await;
    let budi = shop.customer("budi").await;
    let mut browser = shop.browser_of("budi").await;
    turn_on(&shop, &mut browser).await;
    close(&shop, &mut browser, true).await;
    shop.db.clock.advance(days(8));
    assert_eq!(shop.accounts.erase_due().await.unwrap(), 1);
    for table in ["totp", "recovery_codes", "sessions", "security_events", "email_proofs", "sign_in_challenges"] {
        assert_eq!(shop.db.one::<i64>(format!("SELECT count(*) FROM {table}")).await, 0, "{table}");
    }
    assert!(matches!(shop.sign_in(&mut browser, "budi", PASSWORD).await, Err(SignInError::Wrong)));
    let erased = shop.db.one::<String>(format!("SELECT username FROM users WHERE id = {}", budi.user.0)).await;
    assert_eq!(erased, format!("erased-{}", budi.user.0));
}
