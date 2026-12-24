//! What operators read. The words are those of the mails to OPS_EMAIL, from the same files, so an alert says the same on
//! both ways.

use std::sync::OnceLock;

use blance_common::{Ms, Zone, month_name};
use blance_money::{Micros, text};
use blance_shapes::{BotFacts, Notice, NoticeKind};
use minijinja::value::Serde;
use minijinja::{AutoEscape, Environment, Error, ErrorKind, UndefinedBehavior, Value, context};

macro_rules! kinds {
    ($($kind:ident = $file:literal, $many:literal;)*) => {
        const TEXTS: &[(&str, &str)] = &[
            $(($file, include_str!(concat!("../../../accounts/templates/mail/", $file, ".ops.txt"))),)*
        ];

        /// The title when several of one kind came at once: `7 payments need a decision`.
        const fn many(kind: NoticeKind) -> &'static str {
            match kind {
                $(NoticeKind::$kind => $many,)*
                _ => "messages",
            }
        }
    };
}

kinds! {
    OrderReview = "order_review", "payments need a decision";
    OrderAlert = "order_alert", "payments have an alert";
    UnknownPayment = "unknown_payment", "payments for unknown orders";
    PaymentsSilent = "payments_silent", "times the payment check was silent";
    ProviderTripped = "provider_tripped", "refusals by providers";
    ProviderFailing = "provider_failing", "reports of failing providers";
    ProviderBack = "provider_back", "providers work again";
    ProviderSpend = "provider_spend", "spend limits are near";
    LossHigh = "loss_high", "reports of costs not charged";
    LedgerFailed = "ledger_failed", "ledger checks failed";
    MailFailing = "mail_failing", "reports that e-mail is not going out";
    PrivacyDue = "privacy_due", "privacy requests are due";
    SwitchSet = "switch_set", "switches were set";
    OperatorSignedIn = "operator_signed_in", "sign-ins to the console";
    Oddity = "oddity", "unexpected things";
    DailySummary = "daily_summary", "daily summaries";
    TestMail = "test_mail", "tests";
}

fn templates() -> &'static Environment<'static> {
    static TEMPLATES: OnceLock<Environment<'static>> = OnceLock::new();
    TEMPLATES.get_or_init(|| {
        let mut env = Environment::new();
        env.set_undefined_behavior(UndefinedBehavior::Strict);
        env.set_auto_escape_callback(|_| AutoEscape::None);
        env.add_filter("rupiah", |micros: i64| text::rupiah(Micros::new(micros)));
        env.add_filter("date", |at: &str| when(at).map(day));
        env.add_filter("time", |at: &str| when(at).map(clock));
        for (name, text) in TEXTS {
            if let Err(error) = env.add_template(name, text) {
                tracing::error!(name, %error, "the text of an alert is broken");
            }
        }
        env
    })
}

fn when(at: &str) -> Result<Ms, Error> {
    Ms::parse(at).ok_or_else(|| Error::new(ErrorKind::InvalidOperation, "not a time"))
}

fn day(at: Ms) -> String {
    let day = Zone::jakarta().civil(at);
    let month = month_name(day.month);
    format!("{} {} {}", day.day, month.get(..3).unwrap_or(month), day.year)
}

/// `14:32 WIB`: operators read every time in Jakarta's.
pub fn clock(at: Ms) -> String {
    let day = Zone::jakarta().civil(at);
    format!("{:02}:{:02} WIB", day.hour, day.minute)
}

/// Title and text of one alert.
pub fn alert(notice: &Notice, facts: &BotFacts) -> Result<(String, String), Error> {
    let template = templates().get_template(notice.kind().as_str())?;
    let text =
        template.render(context! { brand => &facts.brand, ops => &facts.ops_url, ..Value::from(Serde(notice)) })?;
    let broken = || Error::new(ErrorKind::InvalidOperation, "a text begins with \"Subject: \" and an empty line");
    let (title, text) = text.split_once("\n\n").ok_or_else(broken)?;
    let title = title.strip_prefix("Subject: ").ok_or_else(broken)?;
    Ok((title.to_owned(), text.trim_end().to_owned()))
}

/// Several alerts of one kind in one message: the title of each, with its own address.
pub fn merged(kind: NoticeKind, alerts: &[(String, String)], facts: &BotFacts) -> (String, String) {
    const SHOWN: usize = 10;
    let title = format!("{} {}", alerts.len(), many(kind));
    let mut lines: Vec<String> = Vec::new();
    for (title, text) in alerts.iter().take(SHOWN) {
        lines.push(title.clone());
        let address = text.lines().rev().find_map(|line| line.find(&facts.ops_url).map(|at| line[at..].to_owned()));
        // The same page for all of them stands once, at the end.
        if let Some(address) = address.filter(|_| !facts.ops_url.is_empty()) {
            if lines.last_chunk::<2>().is_some_and(|[before, _]| *before == address) {
                let title = lines.pop().unwrap_or_default();
                let at = lines.len() - 1;
                lines.insert(at, title);
            } else {
                lines.push(address);
            }
        }
    }
    if alerts.len() > SHOWN {
        lines.push(format!("and {} more", alerts.len() - SHOWN));
    }
    (title, lines.join("\n"))
}

pub fn mute_is_over(kind: NoticeKind, missed: u32) -> String {
    let word = if missed == 1 { "message was" } else { "messages were" };
    format!("No longer muted: {}. Meanwhile {missed} {word} not shown. They are in the console.", name(kind))
}

/// `order_review` is `order review`.
pub fn name(kind: NoticeKind) -> String {
    kind.as_str().replace('_', " ")
}

#[cfg(test)]
mod tests {
    use blance_common::OrderId;
    use blance_shapes::Sender;

    use super::*;

    fn facts() -> BotFacts {
        BotFacts {
            brand: "BlanceAI".into(),
            support_email: String::new(),
            ops_url: "https://ops.example.ts.net".into(),
        }
    }

    fn review(at: i64) -> Notice {
        Notice::OrderReview {
            order_id: OrderId::new(Ms::new(1_798_009_200_000 + at)),
            amount_idr: 100_000,
            provider: "Tripay".into(),
            reason: "amount differs".into(),
        }
    }

    #[test]
    fn every_kind_for_operators_has_a_text_and_a_title_for_many() {
        let kinds: Vec<_> = NoticeKind::ALL.iter().filter(|kind| kind.sender() == Sender::Operators).collect();
        assert_eq!(kinds.len(), TEXTS.len());
        for kind in kinds {
            assert!(templates().get_template(kind.as_str()).is_ok(), "{kind:?}");
            assert_ne!(many(*kind), "messages", "{kind:?}");
        }
    }

    #[test]
    fn an_alert_says_the_same_as_the_mail() {
        let (title, text) = alert(&review(0), &facts()).unwrap();
        assert!(title.starts_with("Payment needs a decision: "), "{title}");
        assert!(text.starts_with("Rp 100.000 by Tripay. Reason: amount differs\nNo credit was added."), "{text}");
        assert!(text.contains("https://ops.example.ts.net/money/"));
        let due = Notice::PrivacyDue {
            user_id: "usr_7Kq2mZ0aBcDeFgHi".parse().unwrap(),
            due: Ms::parse("2026-12-23T07:32:00Z").unwrap(),
        };
        assert_eq!(alert(&due, &facts()).unwrap().0, "Privacy request due 23 Dec 2026, 14:32 WIB");
    }

    #[test]
    fn many_alerts_are_one_message_with_an_address_for_each() {
        let alerts: Vec<_> = (0..12).map(|n| alert(&review(n), &facts()).unwrap()).collect();
        let (title, text) = merged(NoticeKind::OrderReview, &alerts, &facts());
        assert_eq!(title, "12 payments need a decision");
        assert_eq!(text.lines().count(), 21);
        assert!(text.ends_with("and 2 more"));
        let sign_in = |name: &str| Notice::OperatorSignedIn { name: name.into(), place: "Jakarta".into() };
        let alerts = ["ana", "budi"].map(|name| alert(&sign_in(name), &facts()).unwrap());
        let (_, text) = merged(NoticeKind::OperatorSignedIn, &alerts, &facts());
        assert_eq!(
            text,
            "ana signed in to the console\nbudi signed in to the console\nhttps://ops.example.ts.net/operators"
        );
    }
}
