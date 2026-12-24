//! Keys: list, create, change, delete, reveal.

use blance_money::Micros;
use blance_shapes::{
    ApiError, CapPeriod, Code, ErrorDetail, Key, KeyChange, KeyCreated, KeyState, KeySwitch, NewKey, Page,
};
use insta::assert_snapshot;

use crate::common::{error, facts, json, text};
use crate::house::{House, Person, sample};

fn keys() -> Vec<Key> {
    sample("keys")
}

/// The stand-in keeps one key and changes it as the real server does.
fn change(house: &House, name: &str) -> Key {
    let key = keys().into_iter().find(|key| key.name == name).unwrap();
    let (first, address) = (key.clone(), format!("/api/v1/keys/{}", key.id));
    house.stand.on(&format!("GET {address}"), move |_| json(200, &first));
    let old = key.clone();
    house.stand.on(&format!("PATCH {address}"), move |seen| {
        let change: KeyChange = serde_json::from_slice(&seen.body).unwrap();
        assert_eq!(change.version, old.version, "the version that was read");
        let mut key = old.clone();
        key.version += 1;
        key.cap_idr_micro = change.cap_idr_micro.unwrap_or(key.cap_idr_micro);
        key.cap_period = change.cap_period.unwrap_or(key.cap_period);
        match change.switch {
            Some(KeySwitch::Paused) => key.state = KeyState::Paused,
            Some(KeySwitch::Working) => key.state = KeyState::Working,
            None => {}
        }
        json(200, &key)
    });
    house.stand.on(&format!("DELETE {address}"), |_| text(204, "application/json", ""));
    key
}

#[tokio::test]
async fn the_list_begins_with_what_needs_somebody() {
    let house = House::new().await;
    let person = Person::signed_in(&house);
    assert_snapshot!("keys_in_a_pipe", person.run("keys").await.good());
    let narrow = Person::signed_in(&house).at_terminal(44).plain().run("keys list").await.good();
    assert_snapshot!("keys_on_a_narrow_terminal", narrow);
    house.stand.on("GET /api/v1/keys", |_| json(200, &Page::<Key>::whole(vec![])));
    let none = person.run("keys").await;
    assert_eq!(none.err, "There is no key yet. Create one: blance keys create my-app --cap 50.000\n");
}

#[tokio::test]
async fn a_new_key_is_the_only_thing_on_standard_output() {
    let house = House::new().await;
    house.stand.on("POST /api/v1/keys", |seen| {
        let new: NewKey = serde_json::from_slice(&seen.body).unwrap();
        assert_eq!((new.cap_idr_micro, new.cap_period), (Some(Micros::rupiah(50_000)), CapPeriod::Total));
        assert_eq!(seen.header("idempotency-key").len(), 32);
        let key = Key { name: new.name, cap_period: new.cap_period, ..facts::key("x") };
        json(201, &KeyCreated { key, secret: facts::KEY.into() })
    });
    let ran = Person::signed_in(&house).run("keys create ci --cap 50.000").await;
    assert_eq!(
        ran.err,
        "Created the key \"ci\" with a cap of Rp 50.000 in total.\nSee it again: blance keys reveal ci\n"
    );
    assert_eq!(ran.good(), format!("{}\n", facts::KEY));
}

#[tokio::test]
async fn every_key_needs_a_cap() {
    let house = House::new().await;
    let ran = Person::signed_in(&house).run("keys create ci").await;
    assert_eq!((ran.code, ran.err.lines().next()), (2, Some("Error: Every key needs a cap.")));
    house.stand.on("POST /api/v1/keys", |seen| {
        let new: NewKey = serde_json::from_slice(&seen.body).unwrap();
        assert_eq!((new.cap_idr_micro, new.cap_period), (Some(Micros::rupiah(25_000)), CapPeriod::Month));
        json(201, &KeyCreated { key: facts::key("ci"), secret: facts::KEY.into() })
    });
    let mut person = Person::signed_in(&house).at_terminal(90).plain();
    person.typed = "25k\n25.000\n".into();
    let ran = person.run("keys create ci --period month").await;
    assert!(ran.err.contains("The most \"ci\" may spend per month, in rupiah: Write an amount in rupiah"), "{ran:?}");
    ran.good();
    let refused = person.run("keys create ci --cap 50k").await;
    assert_eq!(refused.code, 2);
    assert!(refused.err.contains("write rupiah in digits, for example 50.000"), "{refused:?}");
}

#[tokio::test]
async fn what_a_program_may_not_do_leads_to_the_website() {
    let house = House::new().await;
    let page = house.stand.origin().at("/app/keys/new?name=ci");
    house.stand.on("POST /api/v1/keys", move |_| {
        let detail = ErrorDetail { url: Some(page.clone()), ..ErrorDetail::default() };
        error(&ApiError { detail, ..ApiError::new(Code::ConfirmInBrowser) })
    });
    let ran = Person::signed_in(&house).run("keys create ci --cap 900.000").await;
    assert_eq!(ran.code, 1);
    assert!(
        ran.err.contains("This has to be confirmed on the website.\nConfirm it here: http://localhost:"),
        "{ran:?}"
    );
    // The key of this computer has all that was allowed at sign-in, so there is no room for another one at first.
    let room = "Or stay here. The key of this computer counts with its whole cap of Rp 50.000 per month.\n\
                Lower it first: blance keys cap rina-laptop AMOUNT\n";
    assert!(ran.err.contains(room), "{ran:?}");
}

#[tokio::test]
async fn a_cap_is_changed_by_name() {
    let house = House::new().await;
    change(&house, "staging");
    let person = Person::signed_in(&house);
    let ran = person.run("keys cap staging 100000").await;
    assert_eq!(ran.err, "The cap of \"staging\" is now Rp 100.000 in total. It was Rp 32.600 in total.\n");
    ran.good();
    // Large and small letters do not matter, a typing error does.
    assert_eq!(person.run("keys cap Staging 100000 --period month").await.code, 0);
    let wrong = person.run("keys cap stagin 100000").await;
    assert_eq!(wrong.err, "Error: There is no key \"stagin\".\nDid you mean \"staging\"?\n");
    assert_eq!(wrong.code, 1);
}

#[tokio::test]
async fn pause_and_resume() {
    let house = House::new().await;
    change(&house, "my-app");
    let person = Person::signed_in(&house);
    assert_eq!(person.run("keys pause my-app").await.err, "Paused \"my-app\". Programs that use it are refused.\n");
    assert_eq!(person.run("keys resume my-app").await.err, "\"my-app\" works again, with Rp 16.170 left.\n");
    assert_eq!(person.run("keys pause my-app --json").await.json()["state"], "paused");
}

#[tokio::test]
async fn deleting_asks_first_and_a_script_must_say_yes() {
    let house = House::new().await;
    let key = change(&house, "my-app");
    let gone = format!("DELETE /api/v1/keys/{}", key.id);
    let script = Person::signed_in(&house).run("keys delete my-app").await;
    assert_eq!(script.code, 2);
    assert!(script.err.ends_with("Nobody can answer here.\nAdd --yes if you are sure.\n"), "{script:?}");
    let mut person = Person::signed_in(&house).at_terminal(90).plain();
    person.typed = "\n".into();
    let no = person.run("keys delete my-app").await;
    assert!(no.err.contains("[y/N] Nothing was deleted."), "{no:?}");
    assert!(house.stand.seen(&gone).is_empty());
    person.typed = "y\n".into();
    assert!(person.run("keys delete my-app").await.err.contains("Deleted \"my-app\"."));
    assert_eq!(Person::signed_in(&house).run("keys delete my-app --yes").await.code, 0);
    assert_eq!(house.stand.seen(&gone).len(), 2);
}

#[tokio::test]
async fn two_keys_with_one_name_are_not_guessed() {
    let house = House::new().await;
    house.stand.on("GET /api/v1/keys", |_| {
        let mut two = keys();
        "batch-import".clone_into(&mut two[1].name);
        json(200, &Page::whole(two))
    });
    let ran = Person::signed_in(&house).run("keys delete batch-import --yes").await;
    assert_eq!(ran.code, 2);
    assert!(
        ran.err.starts_with("Error: 2 keys have the name \"batch-import\".\nUse the id instead of the name: key_"),
        "{ran:?}"
    );
}

#[tokio::test]
async fn reveal_opens_the_page_and_never_asks_the_server_for_the_key() {
    let house = House::new().await;
    let person = Person::signed_in(&house);
    let id = keys()[0].id;
    let ran = person.run("keys reveal batch-import").await;
    let page = house.stand.origin().at(&format!("/app/keys/{id}"));
    assert_eq!(person.pages.opened.lock().unwrap().as_slice(), std::slice::from_ref(&page));
    assert_eq!(ran.good(), format!("{page}\n"));
    let mut far = Person::signed_in(&house);
    far.set("SSH_CONNECTION", "1 2 3 4");
    assert!(far.run("keys reveal batch-import").await.err.contains("Open this page"));
    assert!(far.pages.opened.lock().unwrap().is_empty(), "a browser would open where nobody sits");
}

#[tokio::test]
async fn one_key_says_everything_about_itself() {
    let house = House::new().await;
    change(&house, "batch-import");
    let ran = Person::signed_in(&house).run("keys show batch-import").await;
    assert_eq!(ran.err, "\nRaise the cap: blance keys cap batch-import AMOUNT\n");
    let out = ran.good();
    let out: Vec<&str> = out.lines().filter(|line| !line.starts_with("Id") && !line.starts_with("Begins")).collect();
    assert_snapshot!(out.join("\n"), @r"
    B batch-import  ▼ Stopped at its cap
    < Rp 1 left of Rp 48.900 in total.

    Spent        Rp 48.900
    Last used    yesterday 21:39
    ");
}
