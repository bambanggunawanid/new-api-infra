use blance_accounts::operators::By;
use blance_accounts::people::{Notices, Profile, ProfileError, Ways};
use blance_accounts::{Language, Theme};
use blance_money::Micros;
use blance_shapes::{Notice, NoticeKind};
use blance_store::outbox::{self, To};

use super::*;

#[tokio::test]
async fn the_look_of_an_account_is_saved_and_checked() {
    let shop = Shop::open().await;
    let budi = shop.customer("budi").await;
    let profile = Profile {
        display_name: " Budi \u{7}Santoso ".to_owned(),
        zone: "Asia/Jayapura".to_owned(),
        language: Language::Indonesian,
        theme: Theme::Dark,
    };
    shop.accounts.save_profile(&budi.customer, &profile).await.unwrap();
    let now = shop.db.customer_now(budi.user).await;
    assert_eq!(
        (now.display_name.as_str(), now.zone.name(), now.language),
        ("Budi Santoso", "Asia/Jayapura", Language::Indonesian)
    );
    shop.accounts.save_theme(&now, Theme::Light).await.unwrap();
    assert_eq!(shop.db.customer_now(budi.user).await.theme, Theme::Light);
    for (wrong, is) in [
        (Profile { display_name: "a".repeat(61), ..profile.clone() }, "Use at most 60 characters."),
        (Profile { zone: "Asia/Kolkata".to_owned(), ..profile.clone() }, "Choose a time zone from the list."),
        (Profile { zone: "Mars".to_owned(), ..profile }, "Choose a time zone from the list."),
    ] {
        assert_eq!(shop.accounts.save_profile(&now, &wrong).await.unwrap_err().to_string(), is);
    }
}

#[tokio::test]
async fn a_notice_that_was_switched_off_is_not_sent_and_warnings_always_are() {
    let shop = Shop::open().await;
    let budi = shop.customer("budi").await;
    let choice = Notices(vec![(NoticeKind::LowBalance, Ways { mail: false, telegram: true })]);
    shop.accounts.save_notices(&budi.customer, &choice, Micros::rupiah(7_000)).await.unwrap();
    let page = shop.accounts.account(&budi.customer).await.unwrap();
    assert_eq!(page.low_below, Micros::rupiah(7_000));
    assert_eq!(page.notices.0[0], (NoticeKind::LowBalance, Ways { mail: false, telegram: true }));
    let user = budi.user;
    shop.db
        .write(move |tx| {
            outbox::push(tx, To::Customer(user), &Notice::LowBalance { balance_idr_micro: Micros::ZERO }, "low")?;
            outbox::push(tx, To::Customer(user), &Notice::PasswordChanged { at: tx.now() }, "changed")
        })
        .await;
    shop.settle().await;
    assert_eq!(shop.smtp.mails_to(&budi.email).len(), 1);
    let negative = shop.accounts.save_notices(&budi.customer, &choice, Micros::new(-1)).await;
    assert!(matches!(negative, Err(ProfileError::Level)));
}

#[tokio::test]
async fn a_customer_sees_and_ends_only_own_sessions() {
    let shop = Shop::open().await;
    shop.customer("budi").await;
    shop.customer("ayu").await;
    let mut mine = shop.browser_of("budi").await;
    let mut phone = shop.browser_of("budi").await;
    let mut hers = shop.browser_of("ayu").await;
    let visit = shop.visit(&mut mine).await;
    let sessions = shop.accounts.sessions(&visit).await.unwrap();
    assert_eq!(sessions.len(), 2);
    assert!(sessions[0].is_this && !sessions[1].is_this);
    assert_eq!((sessions[1].browser.as_str(), sessions[1].ip.as_deref()), ("Firefox on Linux", Some("198.51.100.7")));
    let her_visit = shop.visit(&mut hers).await;
    let her_id = shop.accounts.sessions(&her_visit).await.unwrap()[0].id.clone();
    let not_there = shop.accounts.end_session(&visit, &her_id).await;
    assert!(matches!(not_there, Err(blance_store::StoreError::NotFound(_))), "somebody else's session is not there");
    assert!(shop.accounts.end_session(&visit, &sessions[1].id).await.unwrap());
    assert!(!shop.accounts.end_session(&visit, &sessions[1].id).await.unwrap(), "it was signed out already");
    assert!(shop.try_visit(&mut phone).await.is_err());
    shop.visit(&mut hers).await;
    for _ in 0..3 {
        shop.browser_of("budi").await;
    }
    assert_eq!(shop.accounts.end_other_sessions(&visit, true).await.unwrap(), 3);
    shop.visit(&mut mine).await;
    let events = shop.accounts.security_events(&visit.customer, 2).await.unwrap();
    assert_eq!(events[0].words, "Other sessions signed out");
    assert_eq!(events.len(), 2);
}

#[tokio::test]
async fn a_request_about_personal_data_is_answered_within_72_hours() {
    use blance_accounts::Role;
    use blance_store::names::{PrivacyKind, PrivacyState};
    let shop = Shop::open().await;
    let budi = shop.customer("budi").await;
    let ayu = shop.db.operator("ayu", Role::Owner).await;
    let visit = shop.db.visit(&budi);
    let due = shop.accounts.ask_privacy(&visit, PrivacyKind::Correct).await.unwrap();
    assert_eq!(due, shop.db.store.now().plus(days(3)));
    shop.db.clock.advance(minutes(5));
    assert_eq!(
        shop.accounts.ask_privacy(&visit, PrivacyKind::Correct).await.unwrap(),
        due,
        "the clock does not start again"
    );
    let reminders = "SELECT count(*) FROM outbox WHERE kind = 'privacy_due'";
    for (hours, count) in [(47, 0), (2, 1), (1, 1)] {
        shop.db.clock.advance(minutes(60 * hours));
        let job = shop.accounts.jobs().into_iter().find(|job| job.name == "privacy_due").unwrap();
        (job.run)(shop.db.store.now()).await.unwrap();
        assert_eq!(shop.db.one::<i64>(reminders).await, count);
    }
    let open = shop.accounts.all_privacy_requests(&ayu.visit).await.unwrap();
    assert_eq!((open.len(), open[0].username.as_str(), open[0].state), (1, "budi", PrivacyState::Open));
    let row = open[0].row;
    let answered = async |text: &str| {
        let by = By::operator(&ayu.visit);
        shop.accounts.answer_privacy(by, row, PrivacyState::Done, text.to_owned()).await.map_err(|e| e.to_string())
    };
    assert!(answered(" ").await.unwrap_err().starts_with("Write 3 to 4.000"));
    answered("The country is corrected.").await.unwrap();
    assert_eq!(answered("The country is corrected.").await.unwrap_err(), "This request was answered already.");
    let by_mail =
        shop.accounts.note_privacy(By::operator(&ayu.visit), budi.id, PrivacyKind::Export, "a mail".to_owned());
    assert_eq!(by_mail.await.unwrap(), shop.db.store.now().plus(days(3)));
    shop.settle().await;
    assert!(shop.smtp.mails_to(&budi.email)[0].text().contains("The country is corrected."));
    assert_eq!(shop.accounts.privacy_requests(&visit).await.unwrap()[1].state, PrivacyState::Done);
}
