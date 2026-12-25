//! What each task says as a row of "Needs you".

use blance_common::Ms;
use blance_money::{Micros, text};
use blance_store::names::{PrivacyKind, Scope};
use blance_views::ops::{Obstacle, OrderRow, SwitchRow, Task};

use super::needs::{Need, Place, Rank};
use crate::act::rp;
use crate::desk::Desk;
use crate::fields::piece;
use crate::service::health::Trouble;
use crate::service::stops::{lift, who};
use crate::words;

/// What a job or a provider said, as the end of a headline: short, or nothing.
fn because(said: &str) -> String {
    let said = words::text(said.trim().trim_end_matches('.'));
    if said.is_empty() || said.chars().count() > 90 {
        return String::new();
    }
    let mut letters = said.chars();
    let first = letters.next().map(|c| c.to_lowercase().to_string()).unwrap_or_default();
    // `SMTP 554` and `A key` begin differently: only a single capital letter becomes small.
    let is_word = letters.clone().next().is_some_and(|c| c.is_uppercase() || c.is_ascii_digit());
    format!(": {}", if is_word { said } else { first + letters.as_str() })
}

/// `3 models cannot be answered: a, b, c.`
fn silent(models: &[String]) -> String {
    let shown = models.iter().take(6).cloned().collect::<Vec<_>>().join(", ");
    let more = if models.len() > 6 { format!(" and {} more", models.len() - 6) } else { String::new() };
    match models.len() {
        0 => "Other providers answer for its models.".to_owned(),
        n => format!("{} cannot be answered: {shown}{more}.", text::plural(n as u64, "model", "models")),
    }
}

fn order(order: &OrderRow) -> (String, String) {
    let p = &order.payment;
    let how = format!("paid with {}", words::method(p.method, p.channel.as_deref()));
    (format!("/money/{}", p.id), format!("{} of {}, {how}.", p.id, order.customer.name))
}

/// What a stop stops, in the middle of a sentence.
fn stopped(s: &SwitchRow) -> String {
    match s.scope {
        Scope::All => "all model requests".to_owned(),
        Scope::Signup => "new accounts".to_owned(),
        Scope::DeviceFlow => "signing in with a typed code".to_owned(),
        Scope::Country => {
            let country = blance_common::Country::parse(&s.target).map(blance_accounts::countries::name);
            format!("requests from {}", country.unwrap_or(&s.target))
        }
        Scope::Key => format!("the key {}", s.name),
        _ if s.name.is_empty() => words::scope(s.scope).to_lowercase(),
        _ => s.name.clone(),
    }
}

const SERVICE_FIRST: (Place, Rank) = (Place::Service, Rank::First);
const SERVICE_BROKEN: (Place, Rank) = (Place::Service, Rank::Broken);
const SERVICE_DUE: (Place, Rank) = (Place::Service, Rank::Due);

pub(super) fn switch(desk: &Desk, s: &SwitchRow, models: &[String]) -> Need {
    let end = if s.until.is_some() { " It ends by itself." } else { "" };
    let models = if models.is_empty() { String::new() } else { format!(" {}", silent(models)) };
    let head = format!("{} stopped {}", who(desk, &s.set_by), stopped(s));
    let detail = format!("“{}”.{models}{end}", words::text(s.reason.trim_end_matches('.')));
    let is_all = s.scope == Scope::All;
    let kind = (Place::Service, if is_all { Rank::First } else { Rank::Own });
    let (href, action) = match lift(desk, s) {
        Some(href) => (href, "Lift the stop"),
        None => ("/service/switches".to_owned(), "Open the stops"),
    };
    let need = Need::new(kind, head, detail, href, action).time("since", Some(s.set_at));
    if is_all { need.stopped() } else { need }
}

pub(super) fn provider(task: &Task) -> Option<Need> {
    let page = |id: &i64| format!("/service/providers/{id}");
    Some(match task {
        Task::ProviderTripped { provider, name, reason, since, needs_key, models } => {
            let (path, action) = if *needs_key {
                ("/keys/new", format!("Give {name} a new key"))
            } else {
                ("/on", format!("Switch {name} on"))
            };
            let why = because(reason);
            let head =
                if why.is_empty() { format!("{name} is off after errors") } else { format!("{name} is off{why}") };
            Need::new(SERVICE_BROKEN, head, silent(models), page(provider) + path, action)
                .stopped()
                .owners()
                .time("since", *since)
        }
        Task::ProviderFailing { provider, name, failed, requests, code } => {
            let requests = text::plural(*requests, "request", "requests");
            let head = format!("{name} is failing: {} of {requests}", text::count(*failed));
            let need =
                Need::new(SERVICE_BROKEN, head, "In the last 15 minutes.", page(provider), format!("Open {name}"));
            Need { code: code.clone(), ..need.stopped() }
        }
        Task::ProviderSilent { provider, name, why, models } => {
            let (head, path, action) = match why {
                Obstacle::NoKey => (format!("{name} has no key that works"), "/keys/new", format!("Give {name} a key")),
                Obstacle::NotApproved => {
                    (format!("{name} may not be sold on yet"), "/approval", "Record the approval".to_owned())
                }
                _ => (format!("{name} is switched off"), "/on", format!("Switch {name} on")),
            };
            Need::new(SERVICE_BROKEN, head, silent(models), page(provider) + path, action).stopped().owners()
        }
        Task::NoProvider { known: None } => {
            let detail = "Without one no request can be answered. The console then says what comes next.";
            Need::new(SERVICE_FIRST, "No provider is there", detail, "/service/providers/new", "Add a provider")
                .stopped()
                .owners()
        }
        Task::NoProvider { known: Some((id, name)) } => {
            let detail = "Without one no request can be answered.";
            Need::new(SERVICE_FIRST, "No provider is on", detail, page(id), format!("Set {name} up")).stopped().owners()
        }
        Task::ProviderSpend { provider, name, percent, cost_idr_micro, limit_idr } => Need::new(
            SERVICE_DUE,
            format!("{percent}% of this month’s limit at {name} is spent"),
            format!("The limit is {}.", rp(Micros::rupiah(*limit_idr))),
            page(provider),
            format!("Open {name}"),
        )
        .amount(*cost_idr_micro),
        _ => return None,
    })
}

pub(super) fn model(task: &Task) -> Option<Need> {
    let page = |slug: &str| format!("/service/models/{}", piece(slug));
    Some(match task {
        Task::NothingOnSale { models: 0 } => {
            let detail = "Every request is refused until there is one.";
            Need::new(SERVICE_FIRST, "No model is on sale", detail, "/service/models/new", "Add a model")
                .stopped()
                .owners()
        }
        Task::NothingOnSale { models } => {
            let detail = format!(
                "{} there, and all of them off. Every request is refused.",
                if *models == 1 { "One is".to_owned() } else { format!("{models} are") }
            );
            let href = "/service/models?view=all";
            Need::new(SERVICE_FIRST, "No model is on sale", detail, href, "Open the models").stopped().owners()
        }
        Task::NoRoute { model } => Need::new(
            SERVICE_BROKEN,
            format!("Nobody can answer for {model}"),
            "It is on sale, but no provider is there for it.",
            page(model) + "/routes/new",
            "Add its provider",
        )
        .stopped()
        .owners(),
        Task::PriceBelowCost { model, what, price, cost } => {
            let part = match *what {
                "request" => "a request",
                "input" => "1M tokens in",
                "output" => "1M tokens out",
                "cache_read" => "1M tokens read from cache",
                _ => "1M tokens written to cache",
            };
            let (price, cost) = (rp(Micros::rupiah(*price)), rp(Micros::rupiah(*cost)));
            Need::new(
                SERVICE_DUE,
                format!("{model} costs more than it brings"),
                format!("Customers pay {price} for {part}, and we pay {cost}."),
                page(model) + "/price?by=rupiah",
                "Change the price",
            )
            .owners()
        }
        Task::CostUnknown { models } => {
            let (first, more) = (models.first().cloned().unwrap_or_default(), models.len().saturating_sub(1));
            let others = if more == 0 { String::new() } else { format!(" and {more} more") };
            Need::new(
                SERVICE_DUE,
                format!("Nobody knows what {first}{others} costs you"),
                "Without it neither the margin nor a price that is too low can be seen.",
                page(&first) + "/price",
                "Write the cost down",
            )
            .owners()
        }
        Task::ModelRetires { model, at } => Need::new(
            SERVICE_DUE,
            format!("{model} is switched off by its maker soon"),
            "Customers see the date in the list of models. Offer them another one in time.",
            page(model),
            "Open the model",
        )
        .time("on", Some(*at)),
        _ => return None,
    })
}

pub(super) fn money(task: &Task) -> Option<Need> {
    const MONEY: (Place, Rank) = (Place::Money, Rank::Money);
    Some(match task {
        Task::OrderReview { order: o } => {
            let (href, detail) = order(o);
            let asked = Micros::rupiah(o.payment.amount_idr);
            let head = match o.received_idr {
                Some(came) if came != o.payment.amount_idr => {
                    format!("{} arrived for a {} order", rp(Micros::rupiah(came)), rp(asked))
                }
                _ => format!("A payment of {} needs a decision", rp(asked)),
            };
            let amount = Micros::rupiah(o.received_idr.unwrap_or(o.payment.amount_idr));
            Need::new(MONEY, head, format!("{detail} Decide what to credit."), href, "Decide")
                .amount(amount)
                .time("since", Some(o.payment.started_at))
        }
        Task::OrderAlert { order: o } => {
            let (href, detail) = order(o);
            let says = words::text(o.alert.as_deref().unwrap_or_default());
            Need::new(MONEY, says, detail, href, "Open the payment")
                .amount(Micros::rupiah(o.payment.amount_idr))
                .time("since", Some(o.payment.started_at))
        }
        Task::UnknownPayments { times, amount_idr, since } => {
            let head = match times {
                1 => "A payment came in for an order we do not know".to_owned(),
                n => format!("{n} payments came in for orders we do not know"),
            };
            let detail = "Find out whose money it is, then give it to them.";
            Need::new(MONEY, head, detail, "/money/unknown", "Find the customer")
                .amount(Micros::rupiah(*amount_idr))
                .time("since", Some(*since))
        }
        Task::PaymentsSilent { since, error } => Need::new(
            (Place::Money, Rank::Broken),
            format!("Payment providers are not asked any more{}", because(error.as_deref().unwrap_or_default())),
            "Customers who have paid wait for their credit.",
            "/service/health#jobs",
            "See the jobs",
        )
        .stopped()
        .time("last at", *since),
        _ => return None,
    })
}

pub(super) fn house(task: &Task, now: Ms) -> Option<Need> {
    let because = |error: &Option<String>| because(error.as_deref().unwrap_or_default());
    let jobs = "/service/health#jobs";
    Some(match task {
        Task::LedgerFailed { error, since } => Need::new(
            (Place::House, Rank::Broken),
            "The nightly check of the ledger failed",
            format!("{} Look at it before anything else.", words::reason(error)),
            "/log/credit",
            "Open the ledger",
        )
        .stopped()
        .time("since", *since),
        Task::MailFailing { waiting, failed, error, since } => Need {
            is_post: true,
            ..Need::new(
                SERVICE_BROKEN,
                format!("Mails do not go out{}", because(error)),
                format!("{} waiting, {} given up in the last day.", text::count(*waiting), text::count(*failed)),
                "/service/settings/test-mail",
                "Send a test mail",
            )
            .stopped()
            .time("last sent", *since)
        },
        Task::MessagesWait { waiting, since } => Need::new(
            SERVICE_BROKEN,
            "Nobody fetches the messages for Telegram",
            format!(
                "{} waiting. Look whether the bot runs. Without a bot for operators, set OPS_EMAIL in the settings file, and what \
                 you should know comes by mail.",
                text::count(*waiting)
            ),
            jobs,
            "See the machine",
        )
        .time("since", Some(*since)),
        Task::BackupOld { last_at, error } => {
            let (head, detail) = match (error, last_at) {
                (Some(_), _) => (
                    format!("The backup failed{}", because(error)),
                    "Repair it on the machine, for example free some space, or it fails again tonight.",
                ),
                (None, Some(_)) => {
                    ("The last backup is older than a day".to_owned(), "It should run every night by itself.")
                }
                (None, None) => ("There was never a backup".to_owned(), "It should run every night by itself."),
            };
            Need::new(SERVICE_BROKEN, head, detail, jobs, "See what to do").stopped().time("last", *last_at)
        }
        Task::DrillOld { last_at, error } => {
            let head = if error.is_some() {
                format!("The newest backup did not open{}", because(error))
            } else {
                "No backup was tried out for more than 8 days".to_owned()
            };
            let need =
                Need::new(SERVICE_DUE, head, "A backup counts only when it was restored once.", jobs, "See what to do")
                    .time("last", *last_at);
            if error.is_some() { Need { rank: Rank::Broken, ..need.stopped() } } else { need }
        }
        Task::DiskFull { percent } => Need::new(
            SERVICE_BROKEN,
            format!("The disk is {percent}% full"),
            "At 95% the database cannot take new requests.",
            jobs,
            "See the machine",
        ),
        Task::LossHigh { amount_idr_micro, level_idr } => Need::new(
            (Place::House, Rank::Broken),
            "More cost than usual could not be charged today",
            format!("The level for a day is {}. Look which model or customer it was.", rp(Micros::rupiah(*level_idr))),
            "/money/margin",
            "See it by model",
        )
        .amount(*amount_idr_micro),
        Task::CopyNotConfirmed => Need::new(
            SERVICE_DUE,
            "The paper copy of the master key was never compared",
            "Without that copy a lost server means lost keys and addresses.",
            "/service/health/confirm-copy",
            "Compare the paper copy",
        )
        .owners(),
        Task::OperatorUnknown => Need::new(
            SERVICE_DUE,
            "Nobody can sign up yet",
            "Terms and privacy policy must name who runs this: company, address, registration and privacy contact.",
            "/service/settings#operator",
            "Fill in the company",
        )
        .owners(),
        Task::PrivacyDue { name, kind, due_at, .. } => {
            let asks =
                PrivacyKind::parse(kind).map_or_else(|| kind.replace('_', " "), |kind| words::privacy(kind).to_owned());
            let need = Need::new(
                (Place::House, Rank::Due),
                format!("{name} asks for {asks}"),
                "The law gives 72 hours from the request.",
                "/log/privacy",
                format!("Answer {name}"),
            )
            .owners()
            .time("due", Some(*due_at));
            if *due_at <= now { Need { rank: Rank::Broken, ..need.stopped() } } else { need }
        }
        _ => return None,
    })
}

/// A job that has no row of its own in the list above.
pub(super) fn job(trouble: &Trouble) -> Need {
    let need = match &trouble.error {
        Some(error) => {
            let head = format!("“{}” failed{}", trouble.name, because(error));
            Need::new(SERVICE_BROKEN, head, trouble.advice, "/service/health#jobs", "See what to do")
        }
        None => {
            let head = format!("“{}” has not run for too long", trouble.name);
            Need::new(SERVICE_BROKEN, head, trouble.advice, "/service/health#jobs", "See what to do")
        }
    };
    need.time("last", trouble.ok_at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_said_ends_the_headline_when_it_is_short() {
        assert_eq!(because("its key was refused."), ": its key was refused");
        assert_eq!(because("The mail server does not answer"), ": the mail server does not answer");
        assert_eq!(because("SMTP says no"), ": SMTP says no");
        assert_eq!(because("554 5.7.1 denied"), ": 554 5.7.1 denied");
        assert_eq!((because(" "), because(&"x".repeat(91))), (String::new(), String::new()));
    }

    #[test]
    fn many_models_are_counted_and_the_first_ones_named() {
        let models: Vec<String> = (1..=8).map(|n| format!("m{n}")).collect();
        assert_eq!(silent(&models[..1]), "1 model cannot be answered: m1.");
        assert_eq!(silent(&models), "8 models cannot be answered: m1, m2, m3, m4, m5, m6 and 2 more.");
    }
}
