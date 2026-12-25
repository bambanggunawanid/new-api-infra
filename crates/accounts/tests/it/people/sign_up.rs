use std::time::Duration;

use blance_accounts::people::{LetterState, SignUp, SignUpCodeError, SignUpDoor, SignUpError, SignUpField};
use blance_money::Micros;
use blance_store::switches::{self, NewSwitch, Target};
use blance_testkit::{MockTurnstile, SmtpStage, SmtpTrouble};
use serde_json::json;

use super::*;

/// Sends the form and keeps the cookie.
pub async fn begin(shop: &Shop, browser: &mut Browser, form: SignUp) -> Result<(), SignUpError> {
    let stranger = browser.stranger();
    let cookie = shop.accounts.sign_up(form, &stranger, &browser.net).await?;
    browser.take(&[cookie]);
    Ok(())
}

pub async fn finish(shop: &Shop, browser: &mut Browser, code: &str) -> Result<SignedIn, SignUpCodeError> {
    let stranger = browser.stranger();
    let result = shop.accounts.finish_sign_up(code, &stranger, &browser.headers(), &browser.net).await;
    if let Ok(signed_in) = &result {
        browser.take(&signed_in.set_cookies);
    }
    result
}

fn wrong_fields(error: &SignUpError) -> Vec<SignUpField> {
    let SignUpError::Fields(fields) = error else { panic!("{error:?}") };
    fields.iter().map(|(field, _)| *field).collect()
}

/// A code that is not this one.
fn other(code: &str) -> String {
    format!("{:06}", (code.parse::<u32>().unwrap() + 1) % 1_000_000)
}

/// PAR-021, PAR-299: without a setting nobody gets a gift.
#[tokio::test]
async fn a_code_by_mail_makes_the_account_and_signs_it_in() {
    let shop = Shop::open().await;
    let mut browser = Browser::new("198.51.100.7");
    begin(&shop, &mut browser, SignUp { username: " Budi ".to_owned(), ..sign_up_form("budi") }).await.unwrap();
    let waiting = shop.accounts.sign_up_waiting(&browser.stranger()).await.unwrap().unwrap();
    assert_eq!(
        (waiting.email.expose().as_str(), waiting.letter, waiting.tries_left),
        ("budi@example.com", LetterState::Sending, 5)
    );
    assert_eq!(shop.db.one::<i64>("SELECT count(*) FROM users").await, 0, "nothing exists before the code is right");
    shop.settle().await;
    let waiting = shop.accounts.sign_up_waiting(&browser.stranger()).await.unwrap().unwrap();
    assert_eq!(waiting.letter, LetterState::Sent, "said only when the mail server has taken it");

    let mail = shop.smtp.wait_for("budi@example.com", 1).await;
    assert_eq!(mail.subject(), "Your code for signing up at BlanceAI");
    let code = mail.code(6).unwrap();
    assert!(matches!(finish(&shop, &mut browser, &other(&code)).await, Err(SignUpCodeError::Wrong { left: 4 })));
    let signed_in = finish(&shop, &mut browser, &format!(" {} {} ", &code[..3], &code[3..])).await.unwrap();
    assert_eq!(signed_in.to, "/app");

    let visit = shop.visit(&mut browser).await;
    let page = shop.accounts.account(&visit.customer).await.unwrap();
    assert_eq!((page.username.as_str(), page.email.unwrap().expose().as_str()), ("budi", "budi@example.com"));
    assert_eq!((page.terms_version.as_deref(), page.privacy_version.as_deref()), (Some("1"), Some("1")));
    assert!(page.terms_at.is_some() && page.password_changed_at.is_some() && page.country == Country::parse("ID"));
    assert_eq!(shop.events(visit.customer.user).await, ["signed_up", "signed_in"]);
    assert_eq!(shop.db.one::<i64>("SELECT count(*) FROM ledger").await, 0, "no gift, no row");
    shop.db.is_sound().await;

    // The code and the browser's secret are used up, and the password works from now on.
    assert!(matches!(finish(&shop, &mut browser, &code).await, Err(SignUpCodeError::Over)));
    shop.sign_in(&mut Browser::new("198.51.100.8"), "budi@example.com", PASSWORD).await.unwrap();
}

#[tokio::test]
async fn every_field_says_what_is_wrong_with_it() {
    let shop = Shop::open().await;
    shop.customer("ayu").await;
    let mut browser = Browser::new("198.51.100.7");
    let everything = begin(&shop, &mut browser, SignUp::default()).await.unwrap_err();
    use SignUpField::*;
    assert_eq!(wrong_fields(&everything), [Username, Email, Password, Country, AccountKind, RestrictedOwner, Accepts]);
    for (form, field) in [
        (SignUp { username: "admin".to_owned(), ..sign_up_form("budi") }, Username),
        (SignUp { username: "ayu".to_owned(), ..sign_up_form("budi") }, Username),
        (SignUp { email: "budi@example".to_owned(), ..sign_up_form("budi") }, Email),
        (SignUp { password: secret("password1234"), ..sign_up_form("budi") }, Password),
        (SignUp { password: secret("budi budi 12"), ..sign_up_form("budi") }, Password),
        (SignUp { country: "XX".to_owned(), ..sign_up_form("budi") }, Country),
        (SignUp { accepts: false, ..sign_up_form("budi") }, Accepts),
    ] {
        let error = begin(&shop, &mut browser, form).await.unwrap_err();
        assert_eq!(wrong_fields(&error), [field]);
    }
    assert_eq!(shop.db.one::<i64>("SELECT count(*) FROM signups").await, 0);
}

#[tokio::test]
async fn a_closed_door_says_why() {
    let shop = Shop::open().await;
    let door = async |shop: &Shop| shop.accounts.sign_up_door().await.unwrap();
    assert_eq!(door(&shop).await, SignUpDoor::Open);
    shop.set("operator.company", json!("")).await;
    assert_eq!(door(&shop).await, SignUpDoor::Closed, "the terms would name nobody");
    shop.set("operator.company", json!("Example")).await;
    let stop = NewSwitch {
        target: Target::Signup,
        reason: "too many".to_owned(),
        public_text: None,
        stop_running: false,
        until: None,
    };
    shop.db.write(move |tx| switches::set(tx, &stop, "ayu")).await;
    assert_eq!(door(&shop).await, SignUpDoor::Closed);
    shop.db.write(|tx| switches::lift(tx, &Target::Signup)).await;
    shop.set("signup.open", json!(false)).await;
    assert_eq!(door(&shop).await, SignUpDoor::Closed);
    shop.set("signup.open", json!(true)).await;

    let refused = SmtpTrouble::Refuse(451, "greylisted".to_owned());
    shop.smtp.always(SmtpStage::Recipient, refused);
    let mut browser = Browser::new("198.51.100.7");
    for name in ["budi", "citra", "dewi"] {
        begin(&shop, &mut browser, sign_up_form(name)).await.unwrap();
        shop.accounts.send_mail().await.unwrap();
    }
    let waiting = shop.accounts.sign_up_waiting(&browser.stranger()).await.unwrap().unwrap();
    assert_eq!(waiting.letter, LetterState::Waiting, "the mail has not gone out yet");
    assert_eq!(door(&shop).await, SignUpDoor::MailFailing);
    assert!(matches!(
        begin(&shop, &mut browser, sign_up_form("eka")).await,
        Err(SignUpError::Closed(SignUpDoor::MailFailing))
    ));
    assert_eq!(shop.db.one::<i64>("SELECT count(*) FROM signups").await, 3, "no row is kept");

    shop.smtp.heal();
    shop.db.clock.advance(minutes(2));
    shop.accounts.send_mail().await.unwrap();
    assert_eq!(door(&shop).await, SignUpDoor::Open);

    let quiet = Shop::open_with(|config| config.mail = MailWay::Off).await;
    assert_eq!(door(&quiet).await, SignUpDoor::MailOff);
}

#[tokio::test]
async fn a_code_can_be_guessed_five_times_and_lives_fifteen_minutes() {
    let shop = Shop::open().await;
    let mut browser = Browser::new("198.51.100.7");
    begin(&shop, &mut browser, sign_up_form("budi")).await.unwrap();
    shop.settle().await;
    let code = shop.smtp.wait_for("budi@example.com", 1).await.code(6).unwrap();
    for left in (1..5).rev() {
        assert!(
            matches!(finish(&shop, &mut browser, &other(&code)).await, Err(SignUpCodeError::Wrong { left: l }) if l == left)
        );
    }
    assert!(matches!(finish(&shop, &mut browser, &other(&code)).await, Err(SignUpCodeError::CodeOver)));
    assert!(
        matches!(finish(&shop, &mut browser, &code).await, Err(SignUpCodeError::CodeOver)),
        "not even the right one"
    );

    // A new code: after a minute, and then the old one is worth nothing.
    let again = async |shop: &Shop, browser: &mut Browser| shop.accounts.sign_up_again(&browser.stranger()).await;
    assert!(matches!(again(&shop, &mut browser).await, Err(SignUpCodeError::TooSoon(60))));
    shop.db.clock.advance(minutes(1));
    again(&shop, &mut browser).await.unwrap();
    shop.accounts.send_mail().await.unwrap();
    let second = shop.smtp.wait_for("budi@example.com", 2).await.code(6).unwrap();
    if second != code {
        assert!(matches!(finish(&shop, &mut browser, &code).await, Err(SignUpCodeError::Wrong { left: 4 })));
    }
    shop.db.clock.advance(minutes(15));
    assert!(matches!(finish(&shop, &mut browser, &second).await, Err(SignUpCodeError::CodeOver)));
    again(&shop, &mut browser).await.unwrap();
    shop.accounts.send_mail().await.unwrap();
    let third = shop.smtp.wait_for("budi@example.com", 3).await.code(6).unwrap();
    finish(&shop, &mut browser, &third).await.unwrap();

    // After half an hour the whole sign-up is gone.
    let mut late = Browser::new("198.51.100.9");
    begin(&shop, &mut late, sign_up_form("citra")).await.unwrap();
    shop.db.clock.advance(minutes(30));
    assert!(shop.accounts.sign_up_waiting(&late.stranger()).await.unwrap().is_none());
    assert!(matches!(finish(&shop, &mut late, "123456").await, Err(SignUpCodeError::Over)));
}

#[tokio::test]
async fn a_code_is_worth_nothing_in_another_browser() {
    let shop = Shop::open().await;
    let mut browser = Browser::new("198.51.100.7");
    begin(&shop, &mut browser, sign_up_form("budi")).await.unwrap();
    shop.settle().await;
    let code = shop.smtp.wait_for("budi@example.com", 1).await.code(6).unwrap();
    let mut other = Browser::new("198.51.100.7");
    assert!(matches!(finish(&shop, &mut other, &code).await, Err(SignUpCodeError::Over)));
    // Nor is the row's name enough, which somebody with a copy of the database would have.
    let id: String = shop.db.one("SELECT id FROM signups").await;
    other.cookies.insert("__Host-pre".to_owned(), format!("{}.s.{}", "a".repeat(22), &id[..43]));
    assert!(matches!(finish(&shop, &mut other, &code).await, Err(SignUpCodeError::Over)));
}

#[tokio::test]
async fn a_name_that_was_taken_in_the_meantime_can_be_replaced() {
    let shop = Shop::open().await;
    let mut browser = Browser::new("198.51.100.7");
    begin(&shop, &mut browser, sign_up_form("budi")).await.unwrap();
    shop.settle().await;
    let code = shop.smtp.wait_for("budi@example.com", 1).await.code(6).unwrap();
    shop.db.customer_with("budi", |new| new.email = Some("other@example.com".to_owned())).await;
    assert!(matches!(finish(&shop, &mut browser, &code).await, Err(SignUpCodeError::NameTaken)));
    let rename = async |name: &str, browser: &mut Browser| shop.accounts.sign_up_name(&browser.stranger(), name).await;
    assert!(matches!(rename("budi", &mut browser).await, Err(SignUpCodeError::Name(_))));
    rename("budi-2", &mut browser).await.unwrap();
    finish(&shop, &mut browser, &code).await.unwrap();
    assert_eq!(shop.visit(&mut browser).await.customer.username, "budi-2");
}

#[tokio::test]
async fn the_bot_check_is_asked_and_believed() {
    let turnstile = MockTurnstile::start().await;
    let shop = Shop::open_with(|config| config.turnstile = Some(keys_of(&turnstile))).await;
    assert_eq!(shop.accounts.bot_check_key(), Some(turnstile.site_key()));
    let mut browser = Browser::new("198.51.100.7");
    let with = |check: String| SignUp { check, ..sign_up_form("budi") };
    for refused in
        [String::new(), "x".to_owned(), turnstile.token("login"), turnstile.token_for("signup", "evil.example")]
    {
        assert_eq!(wrong_fields(&begin(&shop, &mut browser, with(refused)).await.unwrap_err()), [SignUpField::Check]);
    }
    let token = turnstile.token("signup");
    begin(&shop, &mut browser, with(token.clone())).await.unwrap();
    assert!(begin(&shop, &mut browser, with(token)).await.is_err(), "a token works once");
    let asked = turnstile.last().form();
    assert!(asked.contains(&("remoteip".to_owned(), "198.51.100.7".to_owned())));
    turnstile.refuse_connections(true);
    turnstile.cut_connections();
    assert!(matches!(begin(&shop, &mut browser, with("t".to_owned())).await, Err(SignUpError::CheckAway)));
}

#[tokio::test]
async fn a_lost_answer_of_the_bot_check_is_asked_for_again() {
    use blance_testkit::Fault;
    let turnstile = MockTurnstile::start().await;
    let shop = Shop::open_with(|config| config.turnstile = Some(keys_of(&turnstile))).await;
    turnstile.fault(Fault::LoseAnswer);
    let form = SignUp { check: turnstile.token("signup"), ..sign_up_form("budi") };
    begin(&shop, &mut Browser::new("198.51.100.7"), form).await.unwrap();
    assert_eq!(turnstile.seen().len(), 2);
}

#[tokio::test]
async fn one_network_makes_five_accounts_a_day() {
    let shop = Shop::open().await;
    let mut last = Browser::new("198.51.100.7");
    for number in 1..=6 {
        let name = format!("budi{number}");
        let mut browser = Browser::new("198.51.100.7");
        let begun = begin(&shop, &mut browser, sign_up_form(&name)).await;
        if number == 6 {
            assert!(matches!(begun, Err(SignUpError::TooManyFromHere)));
            break;
        }
        begun.unwrap();
        shop.accounts.send_mail().await.unwrap();
        let code = shop.smtp.wait_for(&format!("{name}@example.com"), 1).await.code(6).unwrap();
        finish(&shop, &mut browser, &code).await.unwrap();
        last = browser;
    }
    shop.visit(&mut last).await;
    begin(&shop, &mut Browser::new("198.51.100.8"), sign_up_form("citra")).await.unwrap();
    shop.db.clock.advance(days(1));
    begin(&shop, &mut Browser::new("198.51.100.7"), sign_up_form("dewi")).await.unwrap();
}

#[tokio::test]
async fn one_address_gets_five_codes_an_hour() {
    let shop = Shop::open().await;
    for number in 1..=5 {
        begin(&shop, &mut Browser::new(&format!("198.51.100.{number}")), sign_up_form("budi")).await.unwrap();
    }
    let sixth = begin(&shop, &mut Browser::new("198.51.100.6"), sign_up_form("budi")).await;
    assert!(matches!(sixth, Err(SignUpError::TooManyMails)));
    shop.db.clock.advance(minutes(60));
    begin(&shop, &mut Browser::new("198.51.100.6"), sign_up_form("budi")).await.unwrap();
}

/// Signs up with an address from a network, and says how much credit there is then.
async fn gift(shop: &Shop, name: &str, email: &str, ip: &str) -> Micros {
    let mut browser = Browser::new(ip);
    begin(shop, &mut browser, SignUp { email: email.to_owned(), ..sign_up_form(name) }).await.unwrap();
    shop.accounts.send_mail().await.unwrap();
    let code = shop.smtp.wait_for(email, 1).await.code(6).unwrap();
    finish(shop, &mut browser, &code).await.unwrap();
    let user = shop.visit(&mut browser).await.customer.user;
    shop.db.read(move |c| blance_store::ledger::wallet(c, user)).await.balance
}

/// PAR-299
#[tokio::test]
async fn a_welcome_gift_comes_once_for_a_mailbox_twice_for_a_network_and_ends_with_the_days_total() {
    let shop = Shop::open().await;
    shop.set("signup.welcome_idr", json!(5_000)).await;
    assert_eq!(
        gift(&shop, "budi0", "budi0@example.com", "198.51.100.1").await,
        Micros::ZERO,
        "no daily total, no gift"
    );
    shop.set("signup.welcome_daily_idr", json!(16_000)).await;
    let five = Micros::rupiah(5_000);
    assert_eq!(gift(&shop, "budi1", "b.udi+x@gmail.com", "198.51.100.2").await, five);
    assert_eq!(gift(&shop, "budi2", "budi@googlemail.com", "198.51.100.3").await, Micros::ZERO, "the same mailbox");
    assert_eq!(
        gift(&shop, "budi3", "x@mailinator.com", "198.51.100.4").await,
        Micros::ZERO,
        "an address for ten minutes"
    );
    assert_eq!(gift(&shop, "budi4", "a@example.com", "198.51.100.2").await, five);
    assert_eq!(gift(&shop, "budi5", "b@example.com", "198.51.100.2").await, Micros::ZERO, "the third from one network");
    assert_eq!(gift(&shop, "budi6", "c@example.com", "198.51.100.5").await, five);
    assert_eq!(gift(&shop, "budi7", "d@example.com", "198.51.100.6").await, Micros::ZERO, "the day's total is used up");
    shop.db.clock.advance(Duration::from_secs(11 * 60 * 60));
    assert_eq!(gift(&shop, "budi8", "e@example.com", "198.51.100.6").await, five, "a new day in Jakarta");
    assert_eq!(
        shop.db.one::<String>("SELECT risk_flags FROM users WHERE username = 'budi3'").await,
        "[\"disposable_email\"]"
    );
    shop.db.is_sound().await;
}

#[tokio::test]
async fn throw_away_addresses_can_be_refused() {
    let shop = Shop::open().await;
    shop.set("signup.disposable", json!("refuse")).await;
    let form = SignUp { email: "x@mailinator.com".to_owned(), ..sign_up_form("budi") };
    let error = begin(&shop, &mut Browser::new("198.51.100.1"), form).await.unwrap_err();
    assert_eq!(wrong_fields(&error), [SignUpField::Email]);
}
