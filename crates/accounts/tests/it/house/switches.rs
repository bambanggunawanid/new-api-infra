//! Emergency stops and settings (accounts.md 15, 80-server.md 1).

use blance_accounts::OpsError;
use blance_accounts::Role;
use blance_accounts::operators::By;
use blance_common::{Country, Id};
use blance_store::switches::{NewSwitch, Target};
use serde_json::json;

use super::common::{Shop, hours, says};

fn stop(target: Target) -> NewSwitch {
    NewSwitch { target, reason: "odd traffic".to_owned(), public_text: None, stop_running: true, until: None }
}

#[tokio::test]
async fn setting_a_stop_is_fast_and_lifting_it_needs_a_code() {
    let shop = Shop::new();
    let (ayu, rina) = (shop.boss("ayu", Role::Owner).await, shop.boss("rina", Role::Staff).await);
    let accounts = &shop.accounts;
    let staff = || By::operator(&rina.visit);
    accounts.set_switch(staff(), stop(Target::All)).await.unwrap();
    assert_eq!(shop.signals().await, [("all".to_owned(), String::new())]);
    assert!(shop.db.store.catalogue().switch(&Target::All, shop.db.store.now()).is_some(), "in force at once");
    let note = || "traffic is normal again".to_owned();
    let budi = shop.boss("budi", Role::Staff).await;
    assert!(matches!(accounts.lift_switch(shop.with_code(&budi), Target::All, note()).await, Err(OpsError::OwnerOnly)));
    assert!(matches!(
        accounts.lift_switch(By::operator(&ayu.visit), Target::All, note()).await,
        Err(OpsError::CodeNeeded)
    ));
    assert!(matches!(
        accounts.lift_switch(shop.with_code(&ayu), Target::All, String::new()).await,
        Err(OpsError::NoteNeeded)
    ));
    assert!(accounts.lift_switch(shop.with_code(&ayu), Target::All, note()).await.unwrap());
    assert!(!accounts.lift_switch(shop.with_code(&ayu), Target::All, note()).await.unwrap(), "it was not set");
    // The same from the console of the machine.
    let country = Target::Country(Country::parse("SG").unwrap());
    let until = Some(shop.db.store.now().plus(hours(1)));
    accounts.set_switch(By::host("root"), NewSwitch { until, ..stop(country) }).await.unwrap();
    assert_eq!(shop.db.one::<String>("SELECT set_by FROM switches").await, "host:root");
    assert!(accounts.lift_switch(By::host("root"), country, note()).await.unwrap());
    assert_eq!(
        shop.log().await[4..],
        [
            "switch.set",
            "operator.invited",
            "operator.second_factor_set",
            "switch.lifted",
            "switch.set",
            "switch.lifted"
        ]
    );
    assert_eq!(shop.notices().await.iter().filter(|kind| *kind == "switch_set").count(), 2);
}

#[tokio::test]
async fn a_stop_names_something_that_exists() {
    let shop = Shop::new();
    let (budi, _) = shop.buyer("budi").await;
    let provider = shop.db.provider("maker", "https://maker.example.com", "secret-key-1").await;
    let model = shop.db.model("sample-1", provider).await;
    let key = shop.db.key(&budi).await;
    let set = |target| shop.accounts.set_switch(By::host("root"), stop(target));
    for target in [
        Target::Signup,
        Target::DeviceFlow,
        Target::Customer(budi.id),
        Target::Key(key.id),
        Target::Model(model.id),
        Target::Provider(provider.id),
        Target::CustomerProvider(budi.id, provider.id),
    ] {
        set(target).await.unwrap();
    }
    for target in [
        Target::Customer(Id::random()),
        Target::Key(Id::random()),
        Target::Model(blance_common::ModelId(99)),
        Target::Provider(blance_common::ProviderId(99)),
        Target::CustomerProvider(Id::random(), provider.id),
    ] {
        assert_eq!(says(set(target).await), "The thing to stop was not found.");
    }
    let wrong = |switch| shop.accounts.set_switch(By::host("root"), switch);
    assert!(
        says(wrong(NewSwitch { reason: "x".to_owned(), ..stop(Target::All) }).await).starts_with("Write the reason")
    );
    let past = Some(shop.db.store.now());
    assert!(says(wrong(NewSwitch { until: past, ..stop(Target::All) }).await).starts_with("Choose a time"));
    let long = Some("x".repeat(301));
    assert!(says(wrong(NewSwitch { public_text: long, ..stop(Target::All) }).await).starts_with("Use at most 300"));
}

#[tokio::test]
async fn a_setting_changes_only_from_what_the_page_showed() {
    let shop = Shop::new();
    let (ayu, rina) = (shop.boss("ayu", Role::Owner).await, shop.boss("rina", Role::Staff).await);
    let by = || By::operator(&ayu.visit);
    let set = |by: By, key: &str, seen, value| shop.accounts.change_setting(by, key.to_owned(), seen, value);
    let minutes = "pay.minutes";
    assert!(matches!(set(By::operator(&rina.visit), minutes, None, Some(json!(30))).await, Err(OpsError::OwnerOnly)));
    set(by(), minutes, Some(json!(60)), Some(json!(30))).await.unwrap();
    assert_eq!(shop.db.store.settings().pay.minutes, 30);
    assert!(matches!(set(by(), minutes, Some(json!(60)), Some(json!(45))).await, Err(OpsError::Changed)));
    assert!(says(set(by(), minutes, None, Some(json!(1))).await).starts_with("Write minutes"));
    set(by(), minutes, Some(json!(30)), None).await.unwrap();
    assert_eq!(shop.db.store.settings().pay.minutes, 60);
    assert_eq!(says(set(by(), "vault.reseal", None, Some(json!(1))).await), "The setting was not found.");
    // A gift for new accounts gives money away.
    let gift = "signup.welcome_idr";
    assert!(matches!(set(by(), gift, None, Some(json!(5_000))).await, Err(OpsError::CodeNeeded)));
    set(shop.with_code(&ayu), gift, None, Some(json!(5_000))).await.unwrap();
    set(by(), gift, Some(json!(5_000)), Some(json!(0))).await.unwrap();
    assert_eq!(shop.log().await.iter().filter(|a| *a == "setting.changed").count(), 4);
}
