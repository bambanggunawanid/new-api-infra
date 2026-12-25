//! `/service/settings`: every key of the table `settings`, one at a time, and what the settings file has switched on
//! (PAR-163, PAR-164, 80-server.md 1).

use axum::extract::Path;
use blance_accounts::Field;
use blance_accounts::people::MailState;
use blance_common::random_base62;
use blance_money::{Micros, text};
use blance_shapes::Notice;
use blance_store::names::PayProvider;
use blance_store::outbox::{self, To};
use blance_store::settings::Settings;
use blance_store::switches::Target;
use blance_ui::Section;
use blance_views::ops::{self, Task};
use serde_json::{Value, json};

use super::tabs;
use crate::act::{Choice, Done, Input, Review, Sheet, checked, rp, run, whole};
use crate::desk::{Answer, Desk};
use crate::fault::Fault;
use crate::fields::Fields;
use crate::{today, words};

/// How a value is typed and shown.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Switch,
    Rupiah,
    RupiahList,
    Number,
    Text,
    Long,
    Choice(&'static [(&'static str, &'static str)]),
}

struct Entry {
    key: &'static str,
    kind: Kind,
    label: &'static str,
    hint: &'static str,
}

const fn entry(key: &'static str, kind: Kind, label: &'static str, hint: &'static str) -> Entry {
    Entry { key, kind, label, hint }
}

use Kind::{Long, Number, Rupiah, RupiahList, Switch, Text};

/// The groups of the page: id, name, entries.
const GROUPS: &[(&str, &str, &[Entry])] = &[
    (
        "operator",
        "Who runs this",
        &[
            entry(
                "operator.company",
                Text,
                "Company",
                "Shown in the terms, the privacy policy, the footer and in mails.",
            ),
            entry("operator.address", Long, "Address", "Where letters arrive."),
            entry("operator.registration", Text, "Registration", "The number under which the business is registered."),
            entry("operator.privacy_contact", Text, "Privacy contact", "Who answers questions about personal data."),
        ],
    ),
    (
        "signup",
        "New accounts",
        &[
            entry(
                "signup.open",
                Switch,
                "Sign-up",
                "Closed by itself while mail is off or the facts about the company are missing.",
            ),
            entry(
                "signup.disposable",
                Kind::Choice(&[("allow", "Allowed"), ("refuse", "Refused")]),
                "Throw-away addresses",
                "They never get welcome credit.",
            ),
            entry("signup.welcome_idr", Rupiah, "Welcome credit", "For each new account. 0 gives nothing."),
            entry(
                "signup.welcome_daily_idr",
                Rupiah,
                "Welcome credit of one day",
                "All new accounts together. When it is used up, no more is given that day.",
            ),
        ],
    ),
    (
        "pay",
        "Buying credit",
        &[
            entry("pay.packs_idr", RupiahList, "Amounts to choose", "One to eight, the smallest first."),
            entry("pay.min_idr", Rupiah, "Least", "Of one payment."),
            entry("pay.max_idr", Rupiah, "Most", "Of one payment."),
            entry("pay.daily_idr", Rupiah, "Most in 24 hours", "Of one customer. Waiting payments count too."),
            entry("pay.crypto_min_idr", Rupiah, "Least in crypto", "Below that the fees of the network eat it up."),
            entry("pay.open_orders", Number, "Open payments", "How many one customer may have waiting."),
            entry("pay.minutes", Number, "Minutes to pay", "From 15 to 1.440."),
            entry("pay.note", Long, "Note on the page", "For example whom to write to. Empty: nothing is shown."),
        ],
    ),
    (
        "keys",
        "API keys",
        &[
            entry("keys.default_cap_idr", Rupiah, "Usual cap", "What stands in the form of a new key."),
            entry("keys.presets_idr", RupiahList, "Caps to choose", "One to eight, the smallest first."),
            entry("keys.max", Number, "Most keys", "Of one customer."),
            entry("device.cap_idr", Rupiah, "Cap for programs", "A month, for the command line and the desktop app."),
            entry("telegram.cap_idr", Rupiah, "Cap for the Telegram bot", "A month."),
            entry("playground.cap_idr", Rupiah, "Cap for the page Try", "A month."),
        ],
    ),
    (
        "limits",
        "Limits for everybody",
        &[
            entry("limits.per_minute", Number, "Requests a minute", "Of one account."),
            entry("limits.running", Number, "Requests at once", "Of one account."),
            entry("limits.new_per_minute", Number, "Requests a minute, new accounts", "Until their first payment."),
            entry("limits.new_running", Number, "Requests at once, new accounts", "Until their first payment."),
            entry(
                "limits.count_per_minute",
                Number,
                "Token counts a minute",
                "Counting is free, so it has a limit of its own.",
            ),
            entry(
                "limits.bad_keys_per_minute",
                Number,
                "Wrong keys a minute",
                "From one network, before it has to wait.",
            ),
            entry(
                "limits.body_budget_mb",
                Number,
                "Memory for requests, MB",
                "For the bodies of all customers together.",
            ),
        ],
    ),
    (
        "helper",
        "Price helper",
        &[
            entry(
                "helper.usd_rate",
                Number,
                "Rupiah for one dollar",
                "Used once, when a price is set. 0: the helper asks for it.",
            ),
            entry("helper.markup", Number, "Markup, percent", "The helper adds it to what the provider charges."),
        ],
    ),
    (
        "brand",
        "Name and contacts",
        &[
            entry("brand.name", Text, "Name", "On every page and in every mail."),
            entry("brand.support_email", Text, "Support address", "Where customers write to."),
            entry(
                "brand.sales_url",
                Text,
                "Where credit is bought by hand",
                "Used while no online payment is on. An address with https:// or mailto:.",
            ),
            entry("brand.status_url", Text, "Status page", "Empty: no link."),
            entry(
                "brand.theme",
                Kind::Choice(&[("system", "As the system"), ("light", "Light"), ("dark", "Dark")]),
                "Colours for visitors",
                "Each visitor can choose another.",
            ),
            entry("home.low_days", Number, "Warn below days of credit", "The line above the pages of a customer."),
        ],
    ),
    (
        "versions",
        "Terms and alerts",
        &[
            entry(
                "terms.version",
                Text,
                "Version of the terms",
                "A new one is accepted at the next sign-up. Tell customers before you change it.",
            ),
            entry("privacy.version", Text, "Version of the privacy policy", ""),
            entry("crypto.notice_version", Text, "Version of the crypto notice", ""),
            entry(
                "alert.absorbed_idr_day",
                Rupiah,
                "Loss of one day",
                "Cost that nobody could be charged for. Above it Today tells you.",
            ),
        ],
    ),
];

fn find(key: &str) -> Option<(&'static str, &'static Entry)> {
    GROUPS.iter().find_map(|(id, _, entries)| Some((*id, entries.iter().find(|entry| entry.key == key)?)))
}

/// What a key is called on the page.
pub(super) fn label(key: &str) -> Option<&'static str> {
    find(key).map(|(_, entry)| entry.label)
}

/// The value as a sentence shows it.
fn shown(kind: Kind, value: &Value) -> String {
    match (kind, value) {
        (Switch, value) => if value == true { "open" } else { "closed" }.to_owned(),
        (Rupiah, Value::Number(n)) => rp(Micros::rupiah(n.as_i64().unwrap_or(0))),
        (RupiahList, Value::Array(list)) => {
            list.iter().filter_map(Value::as_i64).map(|v| rp(Micros::rupiah(v))).collect::<Vec<_>>().join(", ")
        }
        (Kind::Choice(options), Value::String(word)) => {
            options.iter().find(|(value, _)| value == word).map_or(word.as_str(), |(_, name)| name).to_owned()
        }
        (_, Value::Number(n)) => n.as_u64().map_or_else(|| n.to_string(), text::count),
        (_, Value::String(text)) if text.is_empty() => "not set".to_owned(),
        (_, Value::String(text)) => text.clone(),
        (_, other) => other.to_string(),
    }
}

/// The value as it is typed.
fn typed(kind: Kind, value: &Value) -> String {
    match (kind, value) {
        (Switch, value) => if value == true { "yes" } else { "no" }.to_owned(),
        (Rupiah | Number, Value::Number(n)) => n.as_u64().map(text::count).unwrap_or_default(),
        (RupiahList, Value::Array(list)) => {
            list.iter().filter_map(Value::as_u64).map(text::count).collect::<Vec<_>>().join(", ")
        }
        (_, Value::String(text)) => text.clone(),
        (_, other) => other.to_string(),
    }
}

/// Reads what was typed. The rules of the values themselves are those of the store.
fn read(kind: Kind, text: &str) -> Result<Value, &'static str> {
    let whole = |text: &str| whole::<i64>(text.trim().trim_start_matches("Rp"));
    match kind {
        Switch => Ok(Value::Bool(text == "yes")),
        Rupiah => whole(text).map(Value::from).ok_or("Write whole rupiah, such as 50.000."),
        Number => whole(text).map(Value::from).ok_or("Write a whole number, such as 25 or 16.300."),
        RupiahList => {
            let list: Option<Vec<i64>> = text.split([',', ';']).map(whole).collect();
            list.map(Value::from).ok_or("Write amounts in rupiah with commas between them, such as 50.000, 100.000.")
        }
        Text | Long | Kind::Choice(_) => Ok(Value::String(text.trim().to_owned())),
    }
}

/// Everything that keeps the sign-up closed although it is switched on.
fn sign_up_closed(desk: &Desk, mail: &MailState) -> Vec<&'static str> {
    let is_complete = desk.ops.store().settings().operator.is_complete();
    let is_stopped = desk.ops.store().catalogue().switch(&Target::Signup, desk.now()).is_some();
    let all = [
        (!is_complete, "company facts are missing"),
        (*mail == MailState::Off, "mail is off"),
        (matches!(mail, MailState::Failing(_)), "mails do not go out"),
        (is_stopped, "a stop is set"),
    ];
    all.into_iter().filter(|(is_so, _)| *is_so).map(|(_, words)| words).collect()
}

pub(super) async fn page(desk: Desk) -> Answer {
    let settings = desk.ops.store().settings();
    let default = Settings::default();
    let mail_state = desk.ops.accounts.mail_state().await?;
    let is_mail_off = mail_state == MailState::Off;
    let causes = sign_up_closed(&desk, &mail_state);
    let groups: Vec<Value> = GROUPS
        .iter()
        .map(|(id, name, entries)| {
            let rows: Vec<Value> = entries
                .iter()
                .map(|e| {
                    let value = settings.value(e.key).unwrap_or_default();
                    // "Open" beside a sign-up that is closed would be a contradiction, so the row says both.
                    let shown = match (e.key, causes.is_empty()) {
                        ("signup.open", false) if value == true => {
                            format!("open when possible. Now closed: {}", causes.join(", "))
                        }
                        _ => shown(e.kind, &value),
                    };
                    json!({
                        "label": e.label, "hint": e.hint, "value": shown, "is_empty": value == "",
                        "is_default": Some(&value) == default.value(e.key).as_ref(), "href": format!("/service/settings/{}", e.key),
                    })
                })
                .collect();
            json!({"id": id, "name": name, "rows": rows})
        })
        .collect();
    // The same facts as the task on Today: two pages must not judge the same mails differently.
    let failing = desk.ask(ops::waiting).await?.into_iter().find_map(|task| match task {
        Task::MailFailing { waiting, failed, error, since } => Some((waiting, failed, error, since)),
        _ => None,
    });
    let mail = match failing {
        _ if is_mail_off => json!({"word": ("stopped", "Off", "is-stop"), "is_on": false, "is_failing": false}),
        Some((waiting, failed, error, since)) => json!({
            "word": ("stopped", "Not going out", "is-stop"), "is_on": true, "is_failing": true, "since": since, "waiting": waiting, "failed": failed,
            "error": error.as_deref().map(words::reason),
        }),
        None => json!({"word": ("working", "On", ""), "is_on": true, "is_failing": false}),
    };
    let pay = desk.ops.pay.config();
    let providers: Vec<Value> = PayProvider::ALL
        .iter()
        .map(|p| {
            let takes = pay.bank() == Some(*p) || (*p == PayProvider::Oxapay && pay.is_crypto_on());
            json!({"name": words::pay_provider(*p), "mode": words::mode(pay.mode(*p)), "takes": takes, "is_there": pay.mode(*p).is_some()})
        })
        .collect();
    let sign_up = match (settings.signup.open, causes.is_empty()) {
        (false, _) => "Sign-up is closed in the settings below.".to_owned(),
        (true, true) => "Sign-up is open.".to_owned(),
        (true, false) => format!("Sign-up is closed: {}.", causes.join(" and ")),
    };
    let data = json!({
        "tabs": tabs(), "groups": groups, "may": desk.is_owner(),
        "owners": if desk.is_owner() { String::new() } else { desk.owners().await? }, "sign_up": sign_up, "mail": mail,
        "bot_check": desk.ops.config.bot_check, "providers": providers,
        "warnings": today::warnings(&desk.ops).await?,
    });
    desk.page(Section::Service, "Settings", "ops/service/settings.html", data).await
}

pub(super) async fn change(desk: Desk, Path(key): Path<String>) -> Answer {
    let (group, e) = find(&key).ok_or(Fault::NotFound)?;
    let now = desk.ops.store().settings().value(e.key).ok_or(Fault::NotFound)?;
    let back = format!("/service/settings#{group}");
    let input = match e.kind {
        Switch => Input::choices("value", e.label, vec![Choice::new("yes", "Open"), Choice::new("no", "Closed")]),
        Kind::Choice(options) => {
            Input::choices("value", e.label, options.iter().map(|(value, name)| Choice::new(*value, *name)).collect())
        }
        Rupiah => Input::amount("value", e.label),
        Number => Input::number("value", e.label),
        Long => Input::area("value", e.label).optional(),
        RupiahList | Text => Input::text("value", e.label).optional(),
    };
    let sheet = Sheet::new(Section::Service, (&back, "Settings"), e.label, "")
        .ask(input.value(typed(e.kind, &now)).hint(e.hint))
        // The value on this page: when somebody else has changed it, nothing happens.
        .keep("seen", now.to_string())
        .next("Review the change")
        .for_owners()
        .says("It holds everywhere within a second.");
    let costs = matches!(e.key, "signup.welcome_idr" | "signup.welcome_daily_idr");
    let review = |form: &Fields| {
        let mut wrong = Vec::new();
        let new = read(e.kind, form.get("value")).unwrap_or_else(|says| {
            wrong.push(Field::new("value", says));
            Value::Null
        });
        let review = Review::new(format!("Change “{}”?", e.label), "Save the setting")
            .change(e.label, shown(e.kind, &now), shown(e.kind, &new))
            .code_if(costs && new.as_i64() != Some(0), "This gives credit away.")
            .warn_if(e.key == "signup.open" && new == false, "Nobody can make an account until it is open again.");
        checked(review, wrong)
    };
    run(&desk, sheet, review, async |form, by| {
        let value = read(e.kind, form.get("value")).ok();
        let seen = serde_json::from_str(form.get("seen")).ok();
        desk.ops.accounts.change_setting(by, e.key.to_owned(), seen, value).await?;
        Ok(Done::to(back.clone(), format!("“{}” is saved.", e.label)))
    })
    .await
}

/// A mail to the operators themselves, on the way that all their notices take (PAR-298).
pub(super) async fn test_mail(desk: Desk) -> Answer {
    if desk.ops.accounts.mail_state().await? == MailState::Off {
        return desk.go_wrong("/service/settings#mail", "Mail is off, so there is nothing to test.");
    }
    let by = desk.visit.operator.name.clone();
    let queued = desk.ops.store().write(move |tx| {
        outbox::push(tx, To::Operators, &Notice::TestMail { by }, &format!("test_mail:{}", random_base62(12)))
    });
    let queued: Result<u32, blance_store::StoreError> = queued.await;
    queued?;
    desk.go("/service/settings#mail", "A test is on its way to the operators. When it does not arrive in a minute, look here again: the answer of the mail server stands here.")
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use blance_store::settings::KEYS;

    use super::*;

    #[test]
    fn every_setting_has_a_place_on_the_page() {
        let here: BTreeSet<&str> = GROUPS.iter().flat_map(|(_, _, entries)| entries.iter().map(|e| e.key)).collect();
        assert_eq!(here, KEYS.iter().copied().collect());
    }

    #[test]
    fn a_value_that_is_shown_and_typed_again_is_the_same() {
        let settings = Settings::default();
        for (_, _, entries) in GROUPS {
            for e in *entries {
                let value = settings.value(e.key).unwrap();
                assert_eq!(read(e.kind, &typed(e.kind, &value)), Ok(value), "{}", e.key);
            }
        }
    }

    #[test]
    fn values_are_shown_in_words() {
        assert_eq!(shown(Rupiah, &json!(50_000)), "Rp\u{a0}50.000");
        assert_eq!(shown(RupiahList, &json!([1_000, 2_000])), "Rp\u{a0}1.000, Rp\u{a0}2.000");
        assert_eq!((shown(Switch, &json!(true)), shown(Text, &json!(""))), ("open".to_owned(), "not set".to_owned()));
        assert!(read(RupiahList, "a, b").is_err() && read(Number, "").is_err());
    }
}
