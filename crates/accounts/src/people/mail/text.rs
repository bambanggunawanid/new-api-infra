//! From a notice to a mail: the texts of `templates/mail`, one per kind and language.

use std::sync::OnceLock;

use blance_common::{Id, Ms, Out, Zone, month_name};
use blance_money::{Micros, text};
use blance_shapes::{Notice, NoticeKind, Sender};
use minijinja::value::Serde;
use minijinja::{AutoEscape, Environment, Error, ErrorKind, State, UndefinedBehavior, Value, context};

use super::Letter;
use crate::Language;

macro_rules! texts {
    (customers: $($kind:literal)*; operators: $($ops:literal)*;) => {
        /// Every text, by `<kind>.<language>`.
        const TEXTS: &[(&str, &str)] = &[
            $((concat!($kind, ".en"), include_str!(concat!("../../../templates/mail/", $kind, ".en.txt"))),
              (concat!($kind, ".id"), include_str!(concat!("../../../templates/mail/", $kind, ".id.txt"))),)*
            $((concat!($ops, ".ops"), include_str!(concat!("../../../templates/mail/", $ops, ".ops.txt"))),)*
        ];
    };
}

texts! {
    customers:
        "signup_code" "signup_have_account" "email_code" "email_changed" "password_reset" "password_changed"
        "sign_in_attack" "wrong_codes" "session_reused" "totp_on" "totp_off" "totp_removal" "recovery_code_used" "keys_changed"
        "key_blocked" "key_leaked" "key_unusual" "program_ends_soon" "program_ended" "telegram_linked" "payment_problem" "credit_taken_back" "account_frozen"
        "account_closing" "account_erased" "privacy_answer" "breach_notice" "terms_changed" "new_sign_in" "new_device"
        "low_balance" "key_near_cap" "key_at_cap" "payment_credited";
    operators:
        "order_review" "order_alert" "unknown_payment" "payments_silent" "provider_tripped" "provider_failing"
        "provider_back" "provider_spend" "loss_high" "ledger_failed" "mail_failing" "privacy_due" "switch_set"
        "operator_signed_in" "oddity" "daily_summary" "test_mail";
}

/// What a text needs besides the facts of its notice.
#[derive(Clone, Debug)]
pub(crate) struct Around<'a> {
    pub brand: &'a str,
    pub site: &'a str,
    pub support: &'a str,
    pub ops: &'a str,
    pub language: Language,
    pub zone: &'a Zone,
}

fn templates() -> &'static Environment<'static> {
    static TEMPLATES: OnceLock<Environment<'static>> = OnceLock::new();
    TEMPLATES.get_or_init(|| {
        let mut env = Environment::new();
        env.set_undefined_behavior(UndefinedBehavior::Strict);
        // These are plain texts. The HTML is made from the finished text, where everything is escaped.
        env.set_auto_escape_callback(|_| AutoEscape::None);
        env.add_filter("rupiah", |micros: i64| text::rupiah(Micros::new(micros)));
        env.add_filter("date", |state: &State<'_, '_>, at: &str| {
            let (at, zone, language) = moment(state, at)?;
            let day = zone.civil(at);
            Ok::<_, Error>(format!("{} {} {}", day.day, month(day.month, language), day.year))
        });
        env.add_filter("time", |state: &State<'_, '_>, at: &str| {
            let (at, zone, _) = moment(state, at)?;
            let clock = zone.civil(at);
            Ok::<_, Error>(format!("{:02}:{:02} {}", clock.hour, clock.minute, zone.label(at)))
        });
        for (name, text) in TEXTS {
            if let Err(error) = env.add_template(name, text) {
                tracing::error!(name, %error, "the text of a mail is broken");
            }
        }
        env
    })
}

fn moment(state: &State<'_, '_>, at: &str) -> Result<(Ms, Zone, Language), Error> {
    let word = |name: &str| state.lookup(name).and_then(|value| value.as_str().map(str::to_owned)).unwrap_or_default();
    let at = Ms::parse(at).ok_or_else(|| Error::new(ErrorKind::InvalidOperation, "not a time"))?;
    let zone = Zone::parse(&word("own_zone")).unwrap_or_else(|_| Zone::jakarta());
    Ok((at, zone, Language::parse(&word("own_language")).unwrap_or_default()))
}

fn month(number: i8, language: Language) -> &'static str {
    match (language, number) {
        (Language::Indonesian, 5) => "Mei",
        (Language::Indonesian, 8) => "Agu",
        (Language::Indonesian, 10) => "Okt",
        (Language::Indonesian, 12) => "Des",
        _ => {
            let long = month_name(number);
            long.get(..3).unwrap_or(long)
        }
    }
}

/// The finished mail for `to`.
pub(crate) fn letter(id: Id<Out>, to: &str, notice: &Notice, around: &Around<'_>) -> Result<Letter, Error> {
    let kind = notice.kind();
    let ending = match kind.sender() {
        Sender::Operators => "ops",
        _ => around.language.as_str(),
    };
    let template = templates().get_template(&format!("{}.{ending}", kind.as_str()))?;
    let facts = Value::from(Serde(notice));
    let text = template.render(context! {
        brand => around.brand,
        site => around.site,
        support => around.support,
        ops => around.ops,
        own_zone => around.zone.name(),
        own_language => around.language.as_str(),
        ..facts
    })?;
    let broken = || Error::new(ErrorKind::InvalidOperation, "a text begins with \"Subject: \" and an empty line");
    let (subject, text) = text.split_once("\n\n").ok_or_else(broken)?;
    let subject = subject.strip_prefix("Subject: ").ok_or_else(broken)?;
    let subject: String = subject.chars().map(|c| if c.is_control() { ' ' } else { c }).take(200).collect();
    let text = text.trim_end().to_owned();
    Ok(Letter { id, to: to.to_owned(), html: html(&subject, &text), subject, text })
}

/// The same text as simple HTML: no picture, no script, nothing from outside, readable in every mail program.
fn html(subject: &str, text: &str) -> String {
    const PAGE: &str = "font:16px/1.5 system-ui,-apple-system,'Segoe UI',sans-serif;color:#1b1a17;max-width:36rem;margin:0 auto;padding:24px 16px";
    const CODE: &str = "font:600 28px/1.3 ui-monospace,Menlo,Consolas,monospace;letter-spacing:.18em";
    let mut body = String::new();
    for paragraph in text.split("\n\n").map(str::trim).filter(|p| !p.is_empty()) {
        let is_code = paragraph.len() == 6 && paragraph.bytes().all(|b| b.is_ascii_digit());
        let style = if is_code { format!(" style=\"{CODE}\"") } else { String::new() };
        let lines: Vec<String> = paragraph.lines().map(linked).collect();
        body.push_str(&format!("<p{style}>{}</p>\n", lines.join("<br>\n")));
    }
    format!(
        "<!doctype html>\n<html><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\">\
         <title>{}</title></head>\n<body style=\"{PAGE}\">\n{body}</body></html>\n",
        escape(subject)
    )
}

/// A line with everything escaped and its addresses as links.
fn linked(line: &str) -> String {
    let words = line.split(' ').map(|word| {
        let address = word.trim_end_matches(['.', ',', ')', ';']);
        if address.starts_with("https://") || address.starts_with("http://localhost") {
            let (link, rest) = (escape(address), escape(&word[address.len()..]));
            format!("<a href=\"{link}\">{link}</a>{rest}")
        } else {
            escape(word)
        }
    });
    words.collect::<Vec<_>>().join(" ")
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// Whether every notice has its texts. The server checks this before it starts.
pub(crate) fn missing() -> Vec<String> {
    let names = NoticeKind::ALL.iter().flat_map(|kind| {
        let endings: &[&str] = if kind.sender() == Sender::Operators { &["ops"] } else { &["en", "id"] };
        endings.iter().map(move |ending| format!("{}.{ending}", kind.as_str()))
    });
    names.filter(|name| templates().get_template(name).is_err()).collect()
}

#[cfg(test)]
mod tests {
    use blance_common::OrderId;
    use blance_shapes::{CapPeriod, KeyEvent, Private};

    use super::*;

    const AT: &str = "2026-12-23T07:32:00Z";

    fn at() -> Ms {
        Ms::parse(AT).unwrap()
    }

    /// One of every kind, with values that would break a careless page.
    fn samples() -> Vec<Notice> {
        let name = "</title><form action=/logout>".to_owned();
        let secret = || Private("https://example.com/reset?t=abc".to_owned());
        let order = OrderId::new(at());
        let (key_id, amount) = (Id::random(), Micros::rupiah(162_500));
        let period = CapPeriod::Month;
        vec![
            Notice::SignupCode { code: Private("123456".to_owned()), minutes: 15 },
            Notice::SignupHaveAccount {},
            Notice::EmailCode { code: Private("123456".to_owned()), minutes: 15 },
            Notice::EmailChanged { new_masked: "n…@example.org".to_owned(), undo_link: secret() },
            Notice::PasswordReset { link: secret(), minutes: 30 },
            Notice::PasswordChanged { at: at() },
            Notice::SignInAttack { tries: 20 },
            Notice::WrongCodes { tries: 5 },
            Notice::SessionReused { at: at(), place: "Indonesia".to_owned() },
            Notice::TotpOn { at: at() },
            Notice::TotpOff { at: at() },
            Notice::TotpRemoval { on: at(), stop_link: secret() },
            Notice::RecoveryCodeUsed { left: 0 },
            Notice::KeysChanged {
                events: vec![KeyEvent {
                    at: at(),
                    key_id,
                    key_name: name.clone(),
                    what: "made".to_owned(),
                    by: Some("x".to_owned()),
                }],
            },
            Notice::KeyBlocked { key_id, key_name: name.clone(), reason: "x".to_owned() },
            Notice::KeyLeaked { key_id, key_name: name.clone(), place: "x".to_owned(), cap_period: period },
            Notice::KeyUnusual {
                key_id,
                key_name: name.clone(),
                new_countries: vec!["Singapore".to_owned()],
                new_networks: 21,
                countries: 5,
                spent_idr_micro: amount,
                usual_idr_micro: amount,
            },
            Notice::ProgramEndsSoon { name: name.clone(), is_device: true, on: at(), keys: 2 },
            Notice::ProgramEnded { name: name.clone(), is_device: false, keys: 1 },
            Notice::TelegramLinked { at: at(), cap_idr_micro: amount, cap_period: period },
            Notice::PaymentProblem { order_id: order, amount_idr: 50_000 },
            Notice::CreditTakenBack { amount_idr_micro: amount, balance_idr_micro: amount, reason: "x".to_owned() },
            Notice::AccountFrozen { reason: "x".to_owned() },
            Notice::AccountClosing { on: at(), balance_idr_micro: amount },
            Notice::AccountErased {},
            Notice::PrivacyAnswer { answer: "x".to_owned() },
            Notice::BreachNotice { text: "x".to_owned() },
            Notice::TermsChanged { page: "terms".to_owned(), from: at(), summary: "x".to_owned() },
            Notice::NewSignIn { at: at(), place: "Indonesia".to_owned(), browser: "Firefox on Linux".to_owned() },
            Notice::NewDevice {
                at: at(),
                name: name.clone(),
                place: "x".to_owned(),
                allowance_idr_micro: amount,
                allowance_period: period,
            },
            Notice::LowBalance { balance_idr_micro: amount },
            Notice::KeyNearCap {
                key_id,
                key_name: name.clone(),
                spent_idr_micro: amount,
                cap_idr_micro: amount,
                cap_period: period,
            },
            Notice::KeyAtCap { key_id, key_name: name, cap_idr_micro: amount, cap_period: period },
            Notice::PaymentCredited { order_id: order, amount_idr: 50_000, balance_idr_micro: amount },
            Notice::OrderReview {
                order_id: order,
                amount_idr: 1,
                provider: "tripay".to_owned(),
                reason: "x".to_owned(),
            },
            Notice::OrderAlert { order_id: order, amount_idr: 1, provider: "tripay".to_owned(), alert: "x".to_owned() },
            Notice::UnknownPayment { order: "x".to_owned(), amount_idr: None, provider: "tripay".to_owned() },
            Notice::PaymentsSilent { minutes: 10 },
            Notice::ProviderTripped { provider: "x".to_owned(), reason: "x".to_owned() },
            Notice::ProviderFailing { provider: "x".to_owned(), failed: 1, requests: 2, mostly: "x".to_owned() },
            Notice::ProviderBack { provider: "x".to_owned(), minutes: 3 },
            Notice::ProviderSpend { provider: "x".to_owned(), percent: 75 },
            Notice::LossHigh { amount_idr_micro: amount },
            Notice::LedgerFailed { violations: 1, first: "x".to_owned() },
            Notice::MailFailing { waiting: 1, error: "x".to_owned() },
            Notice::PrivacyDue { user_id: Id::random(), due: at() },
            Notice::SwitchSet {
                scope: "all".to_owned(),
                target: String::new(),
                by: "ayu".to_owned(),
                reason: "x".to_owned(),
            },
            Notice::OperatorSignedIn { name: "ayu".to_owned(), place: "x".to_owned() },
            Notice::Oddity { what: "x".to_owned() },
            Notice::DailySummary {
                requests: 1,
                accounts: 1,
                spent_idr_micro: amount,
                paid_in_idr: 1,
                orders: 1,
                failed: 0,
                backup: "ok".to_owned(),
            },
            Notice::TestMail { by: "ayu".to_owned() },
        ]
    }

    fn write(notice: &Notice, language: Language) -> Letter {
        let around = Around {
            brand: "BlanceAI",
            site: "https://example.com",
            support: "help@example.com",
            ops: "https://ops.example.com",
            language,
            zone: &Zone::jakarta(),
        };
        letter(Id::random(), "budi@example.com", notice, &around).unwrap_or_else(|e| panic!("{notice:?}: {e}"))
    }

    #[test]
    fn every_notice_has_a_text_in_every_language_and_every_name_is_filled() {
        assert_eq!(missing(), Vec::<String>::new());
        assert_eq!(
            TEXTS.len(),
            std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/templates/mail")).unwrap().count() - 1
        );
        let samples = samples();
        for kind in NoticeKind::ALL {
            let notice = samples.iter().find(|n| n.kind() == *kind).unwrap_or_else(|| panic!("a sample of {kind:?}"));
            for language in [Language::English, Language::Indonesian] {
                let letter = write(notice, language);
                assert!(!letter.subject.is_empty() && !letter.text.is_empty(), "{kind:?}");
                assert!(!letter.text.contains("{{") && !letter.text.contains("{%"), "{kind:?}: {}", letter.text);
                assert!(!letter.html.contains("<form"), "{kind:?}: names are escaped");
                assert!(!letter.text.contains("sk-blc-"), "no key in any mail");
                assert!(!letter.text.contains('!') && !letter.subject.contains('!'), "{kind:?}: no exclamation marks");
            }
        }
    }

    #[test]
    fn dates_and_amounts_are_written_as_the_reader_knows_them() {
        let notice = Notice::AccountClosing { on: at(), balance_idr_micro: Micros::rupiah(162_500) };
        let english = write(&notice, Language::English);
        assert_eq!(english.subject, "Your account will be erased on 23 Dec 2026");
        assert!(english.text.contains("14:32 WIB") && english.text.contains("Rp 162.500"), "{}", english.text);
        let indonesian = write(&notice, Language::Indonesian);
        assert!(indonesian.subject.contains("23 Des 2026"), "{}", indonesian.subject);
    }

    /// 35-security.md 5: what ends is the token. Nobody may read that their keys stop.
    #[test]
    fn security_5_a_token_that_ends_by_time_takes_no_key_with_it_and_its_mails_say_so() {
        for (is_device, keys) in [(true, 0), (true, 1), (false, 0), (false, 2)] {
            for notice in [
                Notice::ProgramEndsSoon { name: "deploy".to_owned(), is_device, on: at(), keys },
                Notice::ProgramEnded { name: "deploy".to_owned(), is_device, keys },
            ] {
                let english = write(&notice, Language::English).text;
                assert_eq!(
                    english.contains("keep working") || english.contains("keeps working"),
                    keys > 0,
                    "{english}"
                );
                let page = if is_device { "/app/account/devices" } else { "/app/account/tokens" };
                assert!(keys == 0 || english.contains(page), "{english}");
                let indonesian = write(&notice, Language::Indonesian).text;
                assert_eq!(indonesian.contains("tetap bekerja"), keys > 0, "{indonesian}");
            }
        }
    }

    #[test]
    fn a_mail_about_unusual_use_names_only_what_was_noticed() {
        let notice = Notice::KeyUnusual {
            key_id: Id::random(),
            key_name: "shop".to_owned(),
            new_countries: Vec::new(),
            new_networks: 0,
            countries: 0,
            spent_idr_micro: Micros::rupiah(600_000),
            usual_idr_micro: Micros::rupiah(12_000),
        };
        let text = write(&notice, Language::English).text;
        assert!(text.contains("Rp 600.000 within 10 minutes") && text.contains("Rp 12.000"), "{text}");
        assert_eq!(text.lines().filter(|line| line.starts_with("- ")).count(), 1, "{text}");
        assert!(text.contains("We did not stop the key."));
    }

    #[test]
    fn the_html_holds_links_and_a_large_code_and_nothing_from_outside() {
        let letter = write(
            &Notice::PasswordReset { link: Private("https://example.com/reset?t=a&b".to_owned()), minutes: 30 },
            Language::English,
        );
        assert!(letter.html.contains("<a href=\"https://example.com/reset?t=a&amp;b\">"));
        assert!(!letter.html.contains("<img") && !letter.html.contains("src=") && !letter.html.contains("<script"));
        let code = write(&Notice::SignupCode { code: Private("123456".to_owned()), minutes: 15 }, Language::English);
        assert!(code.html.contains("monospace;letter-spacing:.18em\">123456</p>"));
    }

    #[test]
    fn a_name_cannot_add_a_header() {
        let name = "x\r\nBcc: everybody@example.com".to_owned();
        let notice = Notice::KeyAtCap {
            key_id: Id::random(),
            key_name: name,
            cap_idr_micro: Micros::rupiah(1),
            cap_period: CapPeriod::Day,
        };
        assert!(!write(&notice, Language::English).subject.contains(['\r', '\n']));
    }
}
