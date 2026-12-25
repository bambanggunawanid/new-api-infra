//! Operators: invited, always with a second factor, asked for a fresh code (accounts.md 7, E29 to E31).

use blance_accounts::OpsError;
use blance_accounts::operators::{By, OpsSignIn, Ticket, step_up};
use blance_accounts::{Role, verify_audit};
use blance_store::names::OperatorState;
use blance_testkit::authenticator_code;
use http::HeaderMap;

use super::common::{PASSWORD, Shop, hours, minutes, peer, says, secret, sent_back};

pub(super) async fn signed_in(shop: &Shop, cookie: &str, login: &str) -> Option<Vec<String>> {
    let visit = shop.accounts.ops_visit(&sent_back(cookie), &peer(login)).await.unwrap();
    visit.map(|visit| visit.set_cookies.iter().map(|cookie| cookie.value().to_owned()).collect())
}

pub(super) async fn ticket(shop: &Shop, name: &str) -> Ticket {
    match shop.accounts.ops_sign_in(name, secret(PASSWORD), &peer(name)).await.unwrap() {
        OpsSignIn::Code(ticket) => ticket,
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn e29_from_the_invitation_to_the_first_session_nothing_works_without_the_second_factor() {
    let shop = Shop::new();
    let accounts = &shop.accounts;
    let invitation = accounts.invite_operator(By::host("root"), " Ayu ".to_owned(), Role::Owner).await.unwrap();
    let link = invitation.link.expose().clone();
    let token = link.strip_prefix("https://ops.example.ts.net:8443/invite?t=").unwrap().to_owned();
    let open = accounts.open_invite(&token).await.unwrap().unwrap();
    assert_eq!((open.name.as_str(), open.role), ("ayu", Role::Owner));
    assert_eq!(
        says(accounts.accept_invite(&token, secret("short"), &peer("ayu"), false).await),
        "Use at least 15 characters."
    );
    let ticket = accounts.accept_invite(&token, secret(PASSWORD), &peer("ayu"), true).await.unwrap();
    assert!(accounts.open_invite(&token).await.unwrap().is_none(), "once");
    assert!(accounts.accept_invite(&token, secret(PASSWORD), &peer("ayu"), false).await.is_err());
    // The ticket is no session, and signing in with the password leads to the same page.
    assert_eq!(signed_in(&shop, ticket.set_cookie().value(), "ayu").await, None);
    assert!(
        Ticket::read(&sent_back(ticket.set_cookie().value())).is_some() && Ticket::read(&HeaderMap::new()).is_none()
    );
    let again = accounts.ops_sign_in("ayu", secret(PASSWORD), &peer("ayu")).await.unwrap();
    assert!(matches!(again, OpsSignIn::SetUp(_)), "{again:?}");

    let second = accounts.second_factor(&ticket).await.unwrap();
    assert_eq!(accounts.second_factor(&ticket).await.unwrap().secret.expose(), second.secret.expose());
    assert!(second.address.expose().starts_with("otpauth://totp/BlanceAI%20operators:ayu?secret="));
    assert!(matches!(accounts.confirm_second_factor(&ticket, "000000", &peer("ayu")).await, Err(OpsError::WrongCode)));
    let code = authenticator_code(second.secret.expose(), shop.db.store.now());
    let (session, codes) = accounts.confirm_second_factor(&ticket, &code, &peer("ayu")).await.unwrap();
    assert_eq!(codes.0.len(), 10);
    assert!(signed_in(&shop, session.set_cookies[0].value(), "ayu").await.is_some());
    assert!(accounts.second_factor(&ticket).await.is_err(), "the ticket is used up");
    let all = accounts.operators().await.unwrap();
    assert!(all[0].has_second_factor && all[0].tailnet_login.as_deref() == Some("ayu@example.com"));
    assert_eq!(shop.log().await, ["operator.invited", "operator.second_factor_set"]);
    assert_eq!(shop.notices().await, ["operator_signed_in"]);
}

#[tokio::test]
async fn an_invitation_ends_after_half_an_hour_and_can_be_made_again() {
    let shop = Shop::new();
    let invite = || shop.accounts.invite_operator(By::host("root"), "ayu".to_owned(), Role::Owner);
    let old = invite().await.unwrap().link.expose().split_once("t=").unwrap().1.to_owned();
    shop.db.later(minutes(30));
    assert!(shop.accounts.open_invite(&old).await.unwrap().is_none());
    let new = invite().await.unwrap().link.expose().split_once("t=").unwrap().1.to_owned();
    assert!(shop.accounts.open_invite(&new).await.unwrap().is_some());
    assert!(
        says(shop.accounts.invite_operator(By::host("root"), "a b".to_owned(), Role::Staff).await)
            .starts_with("Use 2 to 40")
    );
    let boss = shop.boss("rina", Role::Staff).await;
    let refused = shop.accounts.invite_operator(shop.with_code(&boss), "dewi".to_owned(), Role::Owner).await;
    assert!(matches!(refused, Err(OpsError::OwnerOnly)));
    let twice = shop.accounts.invite_operator(By::host("root"), "rina".to_owned(), Role::Owner).await;
    assert_eq!(says(twice), "There is an operator with this name already.");
}

/// The first link reached a stranger, who used it. The owner notices and invites again.
#[tokio::test]
async fn a_new_invitation_ends_everything_the_old_one_opened() {
    let shop = Shop::new();
    let accounts = &shop.accounts;
    let invite = async |role| {
        let made = accounts.invite_operator(By::host("root"), "rina".to_owned(), role).await.unwrap();
        made.link.expose().split_once("t=").unwrap().1.to_owned()
    };
    let first = invite(Role::Staff).await;
    let stolen = accounts.accept_invite(&first, secret(PASSWORD), &peer("eve"), false).await.unwrap();
    accounts.second_factor(&stolen).await.unwrap();
    let second = invite(Role::Owner).await;
    assert!(matches!(accounts.second_factor(&stolen).await, Err(OpsError::SignedOut)));
    let code = accounts.confirm_second_factor(&stolen, "000000", &peer("eve")).await;
    assert!(matches!(code, Err(OpsError::SignedOut)));
    assert!(accounts.open_invite(&second).await.unwrap().is_some(), "the new link still works");

    // The same for everything else that ends an operator's access.
    let boss = shop.boss("ayu", Role::Owner).await;
    let dewi = shop.boss("dewi", Role::Staff).await;
    for (what, end) in [("reset", 0), ("off", 1)] {
        let begun = ticket(&shop, "dewi").await;
        let name = || "dewi".to_owned();
        if end == 0 {
            accounts.reset_operator_second_factor(shop.with_code(&boss), name()).await.unwrap();
        } else {
            accounts.switch_operator_off(shop.with_code(&boss), name()).await.unwrap();
        }
        let refused = accounts.ops_sign_in_code(&begun, &shop.code(&dewi), &peer("dewi")).await;
        assert!(matches!(refused, Err(OpsError::SignedOut)), "{what}: {refused:?}");
        if end == 0 {
            let OpsSignIn::SetUp(again) = accounts.ops_sign_in("dewi", secret(PASSWORD), &peer("dewi")).await.unwrap()
            else {
                panic!()
            };
            let new = accounts.second_factor(&again).await.unwrap();
            let code = authenticator_code(new.secret.expose(), shop.db.later(std::time::Duration::from_secs(30)));
            accounts.confirm_second_factor(&again, &code, &peer("dewi")).await.unwrap();
        }
    }
}

#[tokio::test]
async fn signing_in_needs_password_and_code_and_each_code_works_once() {
    let shop = Shop::new();
    let boss = shop.boss("ayu", Role::Owner).await;
    let accounts = &shop.accounts;
    for (name, password) in [("ayu", "wrong"), ("nobody", PASSWORD), ("", "")] {
        let answer = accounts.ops_sign_in(name, secret(password), &peer("ayu")).await.unwrap();
        assert!(matches!(answer, OpsSignIn::Wrong), "{name}");
    }
    let first = ticket(&shop, "ayu").await;
    let code = shop.code(&boss);
    assert!(matches!(accounts.ops_sign_in_code(&first, "123", &peer("ayu")).await, Err(OpsError::WrongCode)));
    let session = accounts.ops_sign_in_code(&first, &code, &peer("ayu")).await.unwrap();
    assert!(session.recovery_left.is_none() && signed_in(&shop, session.set_cookies[0].value(), "ayu").await.is_some());
    let second = ticket(&shop, "ayu").await;
    assert!(matches!(accounts.ops_sign_in_code(&second, &code, &peer("ayu")).await, Err(OpsError::WrongCode)));
    // Two forms with the same code at the same time: one wins.
    let (a, b) = (ticket(&shop, "ayu").await, ticket(&shop, "ayu").await);
    let (code, from) = (shop.code(&boss), peer("ayu"));
    let (a, b) = tokio::join!(accounts.ops_sign_in_code(&a, &code, &from), accounts.ops_sign_in_code(&b, &code, &from));
    assert!(a.is_ok() != b.is_ok());
    // Five wrong codes use a ticket up.
    let tired = ticket(&shop, "ayu").await;
    for _ in 0..5 {
        assert!(accounts.ops_sign_in_code(&tired, "111111", &peer("ayu")).await.is_err());
    }
    let late = accounts.ops_sign_in_code(&tired, &shop.code(&boss), &peer("ayu")).await;
    assert!(matches!(late, Err(OpsError::SignedOut)));
    let old = ticket(&shop, "ayu").await;
    shop.db.later(minutes(5));
    assert!(matches!(accounts.ops_sign_in_code(&old, &shop.code(&boss), &peer("ayu")).await, Err(OpsError::SignedOut)));
}

#[tokio::test]
async fn five_wrong_passwords_make_a_name_wait_whether_it_exists_or_not() {
    let shop = Shop::new();
    shop.boss("ayu", Role::Owner).await;
    for name in ["ayu", "nobody"] {
        for _ in 0..5 {
            let answer = shop.accounts.ops_sign_in(name, secret("wrong"), &peer("ayu")).await.unwrap();
            assert!(matches!(answer, OpsSignIn::Wrong));
        }
        let answer = shop.accounts.ops_sign_in(name, secret(PASSWORD), &peer("ayu")).await.unwrap();
        assert!(matches!(answer, OpsSignIn::Wait(wait) if wait == minutes(15)), "{name}: {answer:?}");
    }
    shop.db.later(minutes(15));
    ticket(&shop, "ayu").await;
}

#[tokio::test]
async fn a_recovery_code_replaces_the_phone_once() {
    let shop = Shop::new();
    let boss = shop.boss("ayu", Role::Owner).await;
    let codes = shop.accounts.new_ops_recovery_codes(&boss.visit, &shop.code(&boss)).await.unwrap();
    let typed = codes.0[3].expose().replace('-', " ");
    let first = ticket(&shop, "ayu").await;
    let session = shop.accounts.ops_sign_in_code(&first, &typed, &peer("ayu")).await.unwrap();
    assert_eq!(session.recovery_left, Some(9));
    let second = ticket(&shop, "ayu").await;
    assert!(shop.accounts.ops_sign_in_code(&second, &typed, &peer("ayu")).await.is_err());
    // It opens the door, and nothing else.
    let action = shop.accounts.invite_operator(
        By::with_code(&boss.visit, codes.0[4].expose().clone()),
        "x1".to_owned(),
        Role::Staff,
    );
    assert!(matches!(action.await, Err(OpsError::WrongCode)));
}

#[tokio::test]
async fn e31_a_code_counts_for_one_action_and_wrong_ones_are_counted_although_nothing_happens() {
    let shop = Shop::new();
    let boss = shop.boss("ayu", Role::Owner).await;
    let invite = |by: By, name: &str| shop.accounts.invite_operator(by, name.to_owned(), Role::Staff);
    assert!(matches!(invite(By::operator(&boss.visit), "one1").await, Err(OpsError::CodeNeeded)));
    let code = shop.code(&boss);
    // Refused for another reason: the code is still good.
    assert!(matches!(invite(By::with_code(&boss.visit, code.clone()), "ayu").await, Err(OpsError::Wrong(_))));
    invite(By::with_code(&boss.visit, code.clone()), "one1").await.unwrap();
    assert!(matches!(invite(By::with_code(&boss.visit, code), "two2").await, Err(OpsError::WrongCode)));
    for _ in 0..8 {
        assert!(matches!(invite(By::with_code(&boss.visit, "000000"), "two2").await, Err(OpsError::WrongCode)));
    }
    let last = invite(By::with_code(&boss.visit, "000000"), "two2").await;
    assert!(matches!(last, Err(OpsError::WrongCode)));
    let waits = invite(shop.with_code(&boss), "two2").await;
    assert_eq!(says(waits), "Too many attempts. Try again in 60 minutes.");
    shop.db.later(minutes(60));
    // For the actions of other crates: outside of a transaction, and inside of one.
    let proof = shop.accounts.step_up(&boss.visit, shop.code(&boss)).await.unwrap();
    assert_eq!(proof.operator, boss.visit.operator.row);
    let (visit, code) = (boss.visit.clone(), shop.code(&boss));
    let inside =
        shop.db.write(move |tx| Ok(step_up(tx, &visit, &code)?.is_ok() && step_up(tx, &visit, &code)?.is_err()));
    assert!(inside.await);
    assert_eq!(shop.db.one::<i64>("SELECT count(*) FROM operators WHERE name = 'two2'").await, 0);
}

#[tokio::test]
async fn an_invitation_with_a_wrong_name_can_be_taken_back_before_the_first_owner_has_come() {
    let shop = Shop::new();
    for name in ["sari", "diann"] {
        shop.accounts.invite_operator(By::host("host"), name.to_owned(), Role::Owner).await.unwrap();
    }
    shop.accounts.switch_operator_off(By::host("host"), "diann".to_owned()).await.unwrap();
    let states: Vec<OperatorState> = shop.accounts.operators().await.unwrap().into_iter().map(|o| o.state).collect();
    assert_eq!(states, [OperatorState::Off, OperatorState::Invited]);
}

#[tokio::test]
async fn e30_there_is_always_an_owner_and_whoever_is_off_can_do_nothing() {
    let shop = Shop::new();
    let ayu = shop.boss("ayu", Role::Owner).await;
    let last = "This is the last owner. Invite another one first.";
    let me = || "ayu".to_owned();
    assert_eq!(says(shop.accounts.switch_operator_off(shop.with_code(&ayu), me()).await), last);
    assert_eq!(says(shop.accounts.set_operator_role(shop.with_code(&ayu), me(), Role::Owner, Role::Staff).await), last);
    let rina = shop.boss("rina", Role::Staff).await;
    for refused in [
        shop.accounts.switch_operator_off(shop.with_code(&rina), me()).await,
        shop.accounts.reset_operator_second_factor(shop.with_code(&rina), me()).await,
        shop.accounts.set_operator_role(shop.with_code(&rina), "rina".to_owned(), Role::Staff, Role::Owner).await,
    ] {
        assert!(matches!(refused, Err(OpsError::OwnerOnly)));
    }
    let promote = || shop.accounts.set_operator_role(shop.with_code(&ayu), "rina".to_owned(), Role::Staff, Role::Owner);
    promote().await.unwrap();
    assert!(matches!(promote().await, Err(OpsError::Changed)), "the page still said staff");
    // The visit still says staff; what counts is the table.
    assert_eq!(rina.visit.operator.role, Role::Staff);
    shop.accounts.switch_operator_off(shop.with_code(&rina), me()).await.unwrap();
    assert_eq!(signed_in(&shop, &ayu.cookie, "ayu").await, None);
    let refused = shop.accounts.customer_was_viewed(By::operator(&ayu.visit), blance_common::Id::random()).await;
    assert!(matches!(refused, Err(OpsError::SignedOut)));
    let answer = shop.accounts.ops_sign_in("ayu", secret(PASSWORD), &peer("ayu")).await.unwrap();
    assert!(matches!(answer, OpsSignIn::Wrong), "like an unknown name");
    let states: Vec<OperatorState> = shop.accounts.operators().await.unwrap().into_iter().map(|o| o.state).collect();
    assert_eq!(states, [OperatorState::Off, OperatorState::Active]);
    let missing = shop.accounts.switch_operator_off(By::host("root"), "nobody".to_owned()).await;
    assert_eq!(says(missing), "The operator was not found.");
}

#[tokio::test]
async fn a_lost_second_factor_is_set_up_again_after_another_owner_or_the_host_removed_it() {
    let shop = Shop::new();
    let ayu = shop.boss("ayu", Role::Owner).await;
    let own = shop.accounts.reset_operator_second_factor(shop.with_code(&ayu), "ayu".to_owned()).await;
    assert!(says(own).starts_with("Another owner"));
    shop.accounts.reset_operator_second_factor(By::host("root"), "ayu".to_owned()).await.unwrap();
    assert_eq!(signed_in(&shop, &ayu.cookie, "ayu").await, None);
    let answer = shop.accounts.ops_sign_in("ayu", secret(PASSWORD), &peer("ayu")).await.unwrap();
    let OpsSignIn::SetUp(ticket) = answer else { panic!("{answer:?}") };
    let new = shop.accounts.second_factor(&ticket).await.unwrap().secret;
    assert_ne!(new.expose(), &ayu.secret);
    let code = authenticator_code(new.expose(), shop.db.store.now());
    assert!(shop.accounts.confirm_second_factor(&ticket, &code, &peer("ayu")).await.is_ok());
}

#[tokio::test]
async fn a_new_password_needs_a_code_and_ends_the_other_sessions() {
    let shop = Shop::new();
    let boss = shop.boss("ayu", Role::Owner).await;
    let first = ticket(&shop, "ayu").await;
    let other = shop.accounts.ops_sign_in_code(&first, &shop.code(&boss), &peer("ayu")).await.unwrap();
    let new = "kopi pagi di teras rumah";
    let wrong = shop.accounts.change_ops_password(&boss.visit, "000000", secret(new)).await;
    assert!(matches!(wrong, Err(OpsError::WrongCode)));
    shop.accounts.change_ops_password(&boss.visit, &shop.code(&boss), secret(new)).await.unwrap();
    assert!(signed_in(&shop, &boss.cookie, "ayu").await.is_some());
    assert_eq!(signed_in(&shop, other.set_cookies[0].value(), "ayu").await, None);
    let old = shop.accounts.ops_sign_in("ayu", secret(PASSWORD), &peer("ayu")).await.unwrap();
    assert!(matches!(old, OpsSignIn::Wrong));
    let fresh = shop.accounts.ops_sign_in("ayu", secret(new), &peer("ayu")).await.unwrap();
    assert!(matches!(fresh, OpsSignIn::Code(_)));
    shop.db.later(hours(1));
    assert_eq!(shop.db.read(|c| verify_audit(c, None)).await.0, None);
}
