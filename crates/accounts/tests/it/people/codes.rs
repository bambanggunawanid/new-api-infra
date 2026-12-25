use blance_accounts::Visit;
use blance_accounts::operators::By;
use blance_accounts::people::{CodeError, ConfirmError, ConfirmWith, FactorError, RecoveryCodes};
use data_encoding::BASE32_NOPAD;

use super::*;

/// The app on the customer's phone.
pub struct Phone(Vec<u8>);

impl Phone {
    pub fn code(&self, shop: &Shop) -> String {
        use hmac::{KeyInit as _, Mac as _};
        let mut mac = hmac::Hmac::<sha1::Sha1>::new_from_slice(&self.0).unwrap();
        mac.update(&shop.db.store.now().get().div_euclid(30_000).to_be_bytes());
        let hash = mac.finalize().into_bytes();
        let at = usize::from(hash[19] & 15);
        let number = u32::from_be_bytes(hash[at..at + 4].try_into().unwrap()) & 0x7fff_ffff;
        format!("{:06}", number % 1_000_000)
    }

    /// A code that is certainly wrong.
    pub fn wrong(&self, shop: &Shop) -> String {
        let mut near: Vec<String> = Vec::new();
        for away in -1i64..=1 {
            shop.db.clock.set(blance_common::Ms::new(shop.db.store.now().get() + away * 30_000));
            near.push(self.code(shop));
            shop.db.clock.set(blance_common::Ms::new(shop.db.store.now().get() - away * 30_000));
        }
        (0..10).map(|n| format!("{n:06}")).find(|code| !near.contains(code)).unwrap()
    }
}

/// Turns two-factor sign-in on, as the page does it.
pub async fn turn_on(shop: &Shop, browser: &mut Browser) -> (Phone, RecoveryCodes) {
    let visit = shop.visit(browser).await;
    let visit = shop.accounts.confirm(&visit, &secret(PASSWORD)).await.unwrap();
    browser.take(&visit.set_cookies);
    let setup = shop.accounts.start_codes(&visit).await.unwrap();
    let phone = Phone(BASE32_NOPAD.decode(setup.secret.expose().replace(' ', "").as_bytes()).unwrap());
    assert!(setup.address.expose().starts_with("otpauth://totp/BlanceAI:"));
    let error = shop.accounts.finish_codes(&visit, &phone.wrong(shop)).await.unwrap_err();
    assert!(matches!(error, FactorError::WrongCode));
    let again = shop.accounts.unfinished_codes(&visit).await.unwrap().unwrap();
    assert_eq!(again.secret.expose(), setup.secret.expose(), "the page shows the same picture again");
    let done = shop.accounts.finish_codes(&visit, &phone.code(shop)).await.unwrap();
    browser.take(&done.set_cookies);
    (phone, done.value)
}

pub async fn enter_code(shop: &Shop, browser: &mut Browser, code: &str) -> Result<SignedIn, CodeError> {
    let headers = browser.headers();
    let result = shop.accounts.sign_in_code(code, &Stranger::read(&headers), &headers, &browser.net).await;
    if let Ok(signed_in) = &result {
        browser.take(&signed_in.set_cookies);
    }
    result
}

/// A new browser that has given the right password and stands before the page for the code.
async fn halfway(shop: &Shop) -> Browser {
    let mut browser = Browser::new("198.51.100.8");
    browser.stranger();
    let signed_in = shop.sign_in(&mut browser, "budi", PASSWORD).await.unwrap();
    assert_eq!(signed_in.to, "/login/code");
    assert!(shop.try_visit(&mut browser).await.unwrap().is_none(), "nobody is signed in yet");
    browser
}

pub fn next_step(shop: &Shop) {
    shop.db.clock.advance(Duration::from_secs(30));
}

#[tokio::test]
async fn with_codes_on_the_password_alone_opens_nothing() {
    let shop = Shop::open().await;
    let budi = shop.customer("budi").await;
    let mut other = shop.browser_of("budi").await;
    let mut browser = shop.browser_of("budi").await;
    let (phone, codes) = turn_on(&shop, &mut browser).await;
    assert_eq!(codes.0.len(), 10);
    assert!(codes.0.iter().all(|code| code.expose().len() == 19));
    assert!(shop.try_visit(&mut other).await.is_err(), "other browsers sign in again");
    shop.visit(&mut browser).await;

    next_step(&shop);
    let mut new = halfway(&shop).await;
    assert!(matches!(enter_code(&shop, &mut new, &phone.wrong(&shop)).await, Err(CodeError::Wrong { left: 4 })));
    assert!(matches!(
        enter_code(&shop, &mut Browser::new("198.51.100.9"), &phone.code(&shop)).await,
        Err(CodeError::Over)
    ));
    enter_code(&shop, &mut new, &phone.code(&shop)).await.unwrap();
    assert_eq!(shop.visit(&mut new).await.customer.user, budi.user);
    let page = shop.accounts.account(&budi.customer).await.unwrap();
    assert!(page.has_codes && page.recovery_codes_left == 10);
    shop.settle().await;
    assert!(shop.smtp.mails_to(&budi.email).iter().any(|mail| mail.subject() == "Two-factor sign-in is on"));
}

/// E03: a replayed code.
#[tokio::test]
async fn one_code_lets_one_browser_in() {
    let shop = Shop::open().await;
    shop.customer("budi").await;
    let (phone, _) = turn_on(&shop, &mut shop.browser_of("budi").await).await;
    let mut late = halfway(&shop).await;
    assert!(
        matches!(enter_code(&shop, &mut late, &phone.code(&shop)).await, Err(CodeError::Wrong { .. })),
        "used to turn it on"
    );
    next_step(&shop);
    let (mut one, mut two) = (halfway(&shop).await, halfway(&shop).await);
    let code = phone.code(&shop);
    let (first, second) = tokio::join!(enter_code(&shop, &mut one, &code), enter_code(&shop, &mut two, &code));
    assert!(first.is_ok() != second.is_ok(), "{first:?} {second:?}");
    assert!(enter_code(&shop, &mut one, &code).await.is_err());
}

#[tokio::test]
async fn five_wrong_codes_ask_for_the_password_again_and_ten_have_to_wait() {
    let shop = Shop::open().await;
    shop.customer("budi").await;
    let (phone, codes) = turn_on(&shop, &mut shop.browser_of("budi").await).await;
    next_step(&shop);
    for _ in 0..2 {
        let mut browser = halfway(&shop).await;
        for _ in 0..4 {
            assert!(matches!(enter_code(&shop, &mut browser, &phone.wrong(&shop)).await, Err(CodeError::Wrong { .. })));
        }
        assert!(matches!(enter_code(&shop, &mut browser, &phone.wrong(&shop)).await, Err(CodeError::NoneLeft)));
        assert!(matches!(enter_code(&shop, &mut browser, &phone.code(&shop)).await, Err(CodeError::Over)));
    }
    let mut browser = halfway(&shop).await;
    let error = enter_code(&shop, &mut browser, &phone.code(&shop)).await.unwrap_err();
    assert_eq!(error.to_string(), "Too many wrong codes. Try again in 60 minutes, or use a recovery code.");
    // A recovery code cannot be guessed, so it still works.
    enter_code(&shop, &mut browser, codes.0[0].expose()).await.unwrap();
}

#[tokio::test]
async fn after_a_hundred_wrong_codes_only_a_recovery_code_helps() {
    let shop = Shop::open().await;
    let budi = shop.customer("budi").await;
    let (phone, codes) = turn_on(&shop, &mut shop.browser_of("budi").await).await;
    let bucket = format!("code:user:{}:row", budi.user.0);
    shop.db
        .write(move |tx| {
            let far = tx.now().plus(days(36_500));
            throttles::save(
                tx,
                &bucket,
                &throttles::Throttle { fails: 100, window_at: tx.now(), blocked_until: Some(far) },
            )
        })
        .await;
    shop.db.clock.advance(days(1));
    let mut browser = halfway(&shop).await;
    assert!(matches!(enter_code(&shop, &mut browser, &phone.code(&shop)).await, Err(CodeError::OnlyRecovery)));
    enter_code(&shop, &mut browser, codes.0[3].expose()).await.unwrap();
}

#[tokio::test]
async fn a_recovery_code_works_once_and_its_use_is_told() {
    let shop = Shop::open().await;
    let budi = shop.customer("budi").await;
    let mut home = shop.browser_of("budi").await;
    let (_, codes) = turn_on(&shop, &mut home).await;
    let code = codes.0[0].expose().to_lowercase().replace('-', " ");
    enter_code(&shop, &mut halfway(&shop).await, &code).await.unwrap();
    assert!(matches!(enter_code(&shop, &mut halfway(&shop).await, &code).await, Err(CodeError::Wrong { .. })));
    shop.settle().await;
    let mails = shop.smtp.mails_to(&budi.email);
    let mail = mails.iter().find(|mail| mail.subject() == "A recovery code was used to sign in").unwrap();
    assert!(mail.text().contains("9 codes are left."), "{}", mail.text());
    assert_eq!(
        shop.db.one::<String>("SELECT method FROM sessions ORDER BY rowid DESC LIMIT 1").await,
        "password+recovery"
    );

    // Ten new ones end the old ones.
    let visit = shop.visit(&mut home).await;
    let new = shop.accounts.new_recovery_codes(&visit).await.unwrap();
    assert!(enter_code(&shop, &mut halfway(&shop).await, codes.0[1].expose()).await.is_err());
    enter_code(&shop, &mut halfway(&shop).await, new.0[9].expose()).await.unwrap();
}

#[tokio::test]
async fn confirming_asks_for_a_code_when_codes_are_on() {
    let shop = Shop::open().await;
    shop.customer("budi").await;
    let mut browser = shop.browser_of("budi").await;
    let (phone, _) = turn_on(&shop, &mut browser).await;
    shop.db.clock.advance(minutes(20));
    let visit = shop.visit(&mut browser).await;
    assert_eq!(shop.accounts.confirm_with(&visit).await.unwrap(), ConfirmWith::Code);
    assert!(matches!(shop.accounts.confirm(&visit, &secret(PASSWORD)).await, Err(ConfirmError::WrongCode)));
    assert!(matches!(shop.accounts.stop_codes(&visit).await, Err(FactorError::ConfirmFirst)));
    let visit = shop.accounts.confirm(&visit, &secret(&phone.code(&shop))).await.unwrap();
    browser.take(&visit.set_cookies);
    let done = shop.accounts.stop_codes(&visit).await.unwrap();
    browser.take(&done.set_cookies);
    let signed_in = shop.sign_in(&mut Browser::new("198.51.100.8"), "budi", PASSWORD).await.unwrap();
    assert_eq!(signed_in.to, "/app");
    assert_eq!(shop.db.one::<i64>("SELECT count(*) FROM recovery_codes").await, 0);
}

pub(crate) async fn begin_removal(shop: &Shop, user: UserId) -> blance_common::Ms {
    let id = shop.db.customer_now(user).await.id;
    shop.accounts.start_totp_removal(By::host("root"), id, "knew the last payments".to_owned()).await.unwrap()
}

async fn run_jobs(shop: &Shop) {
    for job in shop.accounts.jobs() {
        (job.run)(shop.db.store.now()).await.unwrap();
    }
}

#[tokio::test]
async fn support_removes_lost_codes_after_72_hours_and_two_mails() {
    let shop = Shop::open().await;
    let budi = shop.customer("budi").await;
    let mut browser = shop.browser_of("budi").await;
    turn_on(&shop, &mut browser).await;
    let on = begin_removal(&shop, budi.user).await;
    assert_eq!(on, shop.db.store.now().plus(days(3)));
    let removals = |shop: &Shop| {
        shop.smtp.mails_to(&budi.email).iter().filter(|m| m.subject().contains("asked us to remove")).count()
    };
    for (hours, mails) in [(0, 1), (47, 1), (1, 2), (23, 2)] {
        shop.db.clock.advance(minutes(60 * hours));
        run_jobs(&shop).await;
        run_jobs(&shop).await;
        assert_eq!(removals(&shop), mails, "after {hours} more hours");
    }
    let links: Vec<_> = shop
        .smtp
        .mails_to(&budi.email)
        .iter()
        .filter(|m| m.subject().contains("asked us"))
        .map(|m| m.links()[0].clone())
        .collect();
    assert_eq!(links[0], links[1], "the link in the first mail still works");
    shop.db.clock.advance(minutes(60));
    run_jobs(&shop).await;
    let mut new = Browser::new("198.51.100.8");
    assert_eq!(shop.sign_in(&mut new, "budi", PASSWORD).await.unwrap().to, "/app");
    assert!(shop.try_visit(&mut browser).await.is_err());
}

#[tokio::test]
async fn the_link_or_the_phone_stops_the_removal() {
    let shop = Shop::open().await;
    let budi = shop.customer("budi").await;
    let (phone, _) = turn_on(&shop, &mut shop.browser_of("budi").await).await;
    begin_removal(&shop, budi.user).await;
    shop.settle().await;
    let mails = shop.smtp.mails_to(&budi.email);
    let link = mails.iter().flat_map(|mail| mail.links()).find(|link| link.contains("keep-codes")).unwrap();
    let mut browser = Browser::new("198.51.100.8");
    assert!(matches!(shop.accounts.keep_codes(&browser.stranger()).await, Err(FactorError::DeadLink)));
    let secret = link.split("?t=").nth(1).unwrap();
    let cookie = shop.accounts.open_link(people::Begun::KeepCode, &browser.stranger(), secret).await.unwrap().unwrap();
    browser.take(&[cookie]);
    shop.accounts.keep_codes(&browser.stranger()).await.unwrap();
    assert!(matches!(shop.accounts.keep_codes(&browser.stranger()).await, Err(FactorError::DeadLink)));
    shop.db.clock.advance(days(4));
    run_jobs(&shop).await;
    assert!(shop.accounts.account(&budi.customer).await.unwrap().has_codes);

    begin_removal(&shop, budi.user).await;
    assert!(shop.accounts.account(&budi.customer).await.unwrap().codes_end_at.is_some());
    enter_code(&shop, &mut halfway(&shop).await, &phone.code(&shop)).await.unwrap();
    assert!(shop.accounts.account(&budi.customer).await.unwrap().codes_end_at.is_none());
}

#[tokio::test]
async fn what_changes_who_can_sign_in_needs_a_fresh_confirmation() {
    let shop = Shop::open().await;
    shop.customer("budi").await;
    let mut browser = shop.browser_of("budi").await;
    shop.db.clock.advance(minutes(15));
    let visit: Visit = shop.visit(&mut browser).await;
    let accounts = &shop.accounts;
    assert!(matches!(accounts.start_codes(&visit).await, Err(FactorError::ConfirmFirst)));
    assert!(matches!(accounts.finish_codes(&visit, "123456").await, Err(FactorError::ConfirmFirst)));
    assert!(matches!(accounts.new_recovery_codes(&visit).await, Err(FactorError::ConfirmFirst)));
    assert!(matches!(
        accounts.change_password(&visit, &secret("ein neues Passwort"), true).await,
        Err(people::PasswordError::ConfirmFirst)
    ));
    assert!(matches!(accounts.change_email(&visit, "new@example.com").await, Err(people::EmailError::ConfirmFirst)));
    assert!(matches!(accounts.close_account(&visit, true).await, Err(people::CloseError::ConfirmFirst)));
    assert!(matches!(accounts.export(&visit).await.map(drop), Err(people::ExportError::ConfirmFirst)));
}
