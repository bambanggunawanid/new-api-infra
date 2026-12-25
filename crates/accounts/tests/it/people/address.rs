use blance_accounts::people::{Begun, EmailError};

use super::password::follow;
use super::sign_up::begin;
use super::*;

async fn code_from(shop: &Shop, email: &str) -> String {
    shop.settle().await;
    shop.smtp.mails_to(email).last().unwrap().code(6).unwrap()
}

/// Changes the address, as the pages do it.
pub async fn change(shop: &Shop, browser: &mut Browser, email: &str) {
    let visit = shop.visit(browser).await;
    shop.accounts.change_email(&visit, email).await.unwrap();
    let code = code_from(shop, email).await;
    shop.accounts.confirm_email(&visit, &code).await.unwrap();
}

async fn email_of(shop: &Shop, buyer: &Buyer) -> String {
    shop.accounts.account(&buyer.customer).await.unwrap().email.unwrap().expose().clone()
}

/// E03: address change and undo.
#[tokio::test]
async fn an_address_changes_with_a_code_and_the_old_one_can_bring_it_back() {
    let shop = Shop::open().await;
    let budi = shop.customer("budi").await;
    let mut thief = shop.browser_of("budi").await;
    change(&shop, &mut thief, "thief@example.org").await;
    assert_eq!(email_of(&shop, &budi).await, "thief@example.org");
    change(&shop, &mut thief, "thief2@example.org").await;
    shop.settle().await;
    let mail = shop.smtp.mails_to("budi@example.com").last().unwrap().clone();
    assert!(mail.text().contains("is now t…@example.org"), "{}", mail.text());
    let link = mail.links().into_iter().find(|link| link.contains("/email/undo?t=")).unwrap();

    // Nobody can take the old address while the link works.
    let mut stranger = Browser::new("203.0.113.1");
    begin(&shop, &mut stranger, SignUp { username: "other".to_owned(), ..sign_up_form("budi") }).await.unwrap();
    shop.settle().await;
    assert_eq!(
        shop.smtp.mails_to("budi@example.com").last().unwrap().subject(),
        "You already have an account at BlanceAI"
    );

    shop.db.clock.advance(days(6));
    let mut owner = Browser::new("198.51.100.9");
    follow(&shop, &mut owner, Begun::Undo, &link).await;
    assert_eq!(shop.accounts.undo_page(&owner.stranger()).await.unwrap().as_deref(), Some("b…@example.com"));
    let cookies = shop.accounts.undo_email(&owner.stranger(), &owner.net).await.unwrap();
    owner.take(&cookies);
    assert_eq!(email_of(&shop, &budi).await, "budi@example.com");
    assert!(shop.try_visit(&mut thief).await.is_err(), "every sign-in ended");
    assert!(
        matches!(shop.sign_in(&mut thief, "budi", PASSWORD).await, Err(SignInError::MustReset)),
        "the thief may know it"
    );

    // The owner goes on to choose a new password at once.
    let new = secret("hujan deras di bulan Juni");
    let stranger = owner.stranger();
    owner.take(&shop.accounts.reset_password(&stranger, &new, &owner.net).await.unwrap());
    shop.sign_in(&mut owner, "budi", new.expose()).await.unwrap();
    // The thief's own way back is closed too.
    let theirs = shop.smtp.mails_to("thief@example.org").last().unwrap().links();
    let theirs = theirs.iter().find(|link| link.contains("/email/undo?t=")).unwrap();
    follow(&shop, &mut thief, Begun::Undo, theirs).await;
    assert!(matches!(shop.accounts.undo_email(&thief.stranger(), &thief.net).await, Err(EmailError::DeadLink)));
    assert_eq!(shop.events(budi.user).await.iter().filter(|kind| *kind == "email_restored").count(), 1);
}

#[tokio::test]
async fn the_way_back_closes_after_seven_days() {
    let shop = Shop::open().await;
    shop.customer("budi").await;
    let mut browser = shop.browser_of("budi").await;
    change(&shop, &mut browser, "new@example.org").await;
    shop.settle().await;
    let links = shop.smtp.mails_to("budi@example.com").last().unwrap().links();
    let link = links.iter().find(|link| link.contains("/email/undo?t=")).unwrap();
    shop.db.clock.advance(days(7));
    let mut owner = Browser::new("198.51.100.9");
    follow(&shop, &mut owner, Begun::Undo, link).await;
    assert!(shop.accounts.undo_page(&owner.stranger()).await.unwrap().is_none());
    assert!(matches!(shop.accounts.undo_email(&owner.stranger(), &owner.net).await, Err(EmailError::DeadLink)));
}

#[tokio::test]
async fn an_imported_customer_gives_a_first_address() {
    let shop = Shop::open().await;
    let budi = shop.db.customer_with("budi", |new| new.email = None).await;
    shop.give_password(budi.user, PASSWORD).await;
    let mut browser = shop.browser_of("budi").await;
    shop.db.clock.advance(minutes(30));
    let visit = shop.visit(&mut browser).await;
    assert!(!visit.customer.has_email, "the pages ask for it first");
    // Whoever holds only the cookie could reset the password with an own address.
    let refused = shop.accounts.change_email(&visit, "budi@example.com").await;
    assert!(matches!(refused, Err(EmailError::ConfirmFirst)));
    let visit = shop.accounts.confirm(&visit, &secret(PASSWORD)).await.unwrap();
    browser.take(&visit.set_cookies);
    shop.accounts.change_email(&visit, " Budi@Example.com ").await.unwrap();
    let code = code_from(&shop, "budi@example.com").await;
    shop.accounts.confirm_email(&visit, &code).await.unwrap();
    assert!(shop.visit(&mut browser).await.customer.has_email);
    assert_eq!(shop.db.one::<i64>("SELECT count(*) FROM email_proofs WHERE purpose = 'undo'").await, 0);
    shop.sign_in(&mut Browser::new("198.51.100.9"), "budi@example.com", PASSWORD).await.unwrap();
}

#[tokio::test]
async fn an_imported_customer_answers_the_questions_of_the_sign_up_once() {
    use blance_accounts::people::{Questions, SignUpError, SignUpField};
    let shop = Shop::open().await;
    let budi = shop.db.customer_with("budi", |new| (new.country, new.restricted_owner) = (None, None)).await;
    let page = async || shop.accounts.account(&budi.customer).await.unwrap();
    assert!(!page().await.is_complete);
    let answers = |country: &str| Questions {
        country: country.to_owned(),
        account_kind: "company".to_owned(),
        restricted_owner: "no".to_owned(),
        accepts: true,
    };
    let refused = shop.accounts.answer_questions(&budi.customer, &answers("XX")).await.unwrap_err();
    assert!(matches!(refused, SignUpError::Fields(fields) if fields[0].0 == SignUpField::Country));
    shop.accounts.answer_questions(&budi.customer, &answers("ID")).await.unwrap();
    // 35-security.md 2: only support changes a country later.
    shop.accounts.answer_questions(&budi.customer, &answers("SG")).await.unwrap();
    let page = page().await;
    assert!(page.is_complete && page.terms_version.is_some());
    assert_eq!(page.country, Country::parse("ID"));
}

#[tokio::test]
async fn a_code_for_an_address_is_tried_five_times_and_sent_five_times() {
    let shop = Shop::open().await;
    shop.customer("budi").await;
    let mut browser = shop.browser_of("budi").await;
    let visit = shop.visit(&mut browser).await;
    let ask = async |email: &'static str| shop.accounts.change_email(&visit, email).await;
    assert!(matches!(ask("nonsense").await, Err(EmailError::Address)));
    assert!(matches!(ask("BUDI@example.com").await, Err(EmailError::Same)));
    ask("new@example.org").await.unwrap();
    assert!(matches!(ask("new@example.org").await, Err(EmailError::TooSoon(_))));
    let code = code_from(&shop, "new@example.org").await;
    for _ in 0..5 {
        assert!(matches!(shop.accounts.confirm_email(&visit, "abcdef").await, Err(EmailError::WrongCode)));
    }
    assert!(matches!(shop.accounts.confirm_email(&visit, &code).await, Err(EmailError::CodeOver)));
    for _ in 0..4 {
        shop.db.clock.advance(minutes(1));
        ask("new@example.org").await.unwrap();
    }
    shop.db.clock.advance(minutes(1));
    assert!(matches!(ask("new@example.org").await, Err(EmailError::TooMany)));
}

/// An operator has written an address down for them. The console asks them to prove it, or to give another one.
#[tokio::test]
async fn an_address_that_an_operator_wrote_down_is_proven_or_replaced() {
    let shop = Shop::open().await;
    for (name, proves) in [("budi", "budi@example.com"), ("sari", "sari@example.org")] {
        let buyer = shop.db.customer_with(name, |new| new.verified = false).await;
        shop.give_password(buyer.user, PASSWORD).await;
        let mut browser = shop.browser_of(name).await;
        assert!(!shop.visit(&mut browser).await.customer.has_email, "{name} is asked for it first");
        change(&shop, &mut browser, proves).await;
        assert!(shop.visit(&mut browser).await.customer.has_email, "{name}");
        assert_eq!(email_of(&shop, &buyer).await, proves);
        shop.settle().await;
    }
    // Nobody at an address that was never proven gets a way into the account.
    assert!(shop.smtp.mails_to("sari@example.com").is_empty(), "{:?}", shop.smtp.mails_to("sari@example.com"));
    assert_eq!(shop.db.one::<i64>("SELECT count(*) FROM email_proofs WHERE purpose = 'undo'").await, 0);
}
