//! What an operator can change while the server runs: the table `settings`, one typed field per key (80-server.md 1 B).
//!
//! A key without a row has its default. A row that this version cannot read is reported in the log and has its default
//! too: a bad value must not stop the server.

use std::hash::{DefaultHasher, Hash as _, Hasher as _};

use blance_common::Ms;
use rusqlite::{Connection, OptionalExtension as _};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::names::Theme;
use crate::{Conn, StoreError, Tx};

/// Why a setting was not changed. The text is for the operator.
#[derive(Clone, Debug, thiserror::Error)]
pub enum SettingError {
    #[error("There is no setting with the name {0}.")]
    Unknown(String),
    #[error("{key}: {why}.")]
    Wrong { key: &'static str, why: String },
    #[error(transparent)]
    Store(#[from] StoreError),
}

impl From<rusqlite::Error> for SettingError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Store(error.into())
    }
}

/// Whether people with a throw-away address may sign up.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Disposable {
    #[default]
    Allow,
    Refuse,
}

type Check<T> = fn(&T) -> Result<(), &'static str>;

macro_rules! settings {
    ($($(#[$doc:meta])* $group:ident: $Group:ident {
        $($(#[$field_doc:meta])* $field:ident: $type:ty = $default:expr, $key:literal, $check:expr;)*
    })*) => {
        /// All settings. Get them from [`Store::settings`](crate::Store::settings).
        #[derive(Clone, Debug, Default, PartialEq)]
        pub struct Settings {
            $($(#[$doc])* pub $group: $Group,)*
            /// Requests that started before this moment are only kept as hourly totals. Set by the purge.
            pub requests_from: Ms,
        }

        $(
            $(#[$doc])*
            #[derive(Clone, Debug, PartialEq)]
            pub struct $Group { $($(#[$field_doc])* pub $field: $type),* }

            impl Default for $Group {
                fn default() -> Self { Self { $($field: $default),* } }
            }
        )*

        /// Every key an operator can set, in the order of the page.
        pub const KEYS: &[&str] = &[$($($key),*),*];

        impl Settings {
            /// The value of a key as JSON, whether it was set or is the default. `None`: there is no such key.
            pub fn value(&self, key: &str) -> Option<Value> {
                match key {
                    $($($key => serde_json::to_value(&self.$group.$field).ok(),)*)*
                    _ => None,
                }
            }

            /// Reads one value and checks it.
            fn take(&mut self, key: &str, value: &Value) -> Result<(), SettingError> {
                match key {
                    $($($key => { self.$group.$field = parse::<$type>($key, value, $check)?; Ok(()) })*)*
                    _ => Err(SettingError::Unknown(key.to_owned())),
                }
            }
        }
    };
}

settings! {
    /// Making an account.
    signup: Signup {
        /// Whether new customers can sign up. Whatever stands here, it is closed while no mail can be sent and while the
        /// facts about the operator are missing.
        open: bool = true, "signup.open", any;
        /// Credit for a new account, whole rupiah.
        welcome_idr: i64 = 0, "signup.welcome_idr", amount_or_zero;
        /// All welcome credit of one day in Jakarta together, whole rupiah.
        welcome_daily_idr: i64 = 0, "signup.welcome_daily_idr", amount_or_zero;
        disposable: Disposable = Disposable::Allow, "signup.disposable", any;
    }
    /// Buying credit.
    pay: Pay {
        /// The amounts offered as buttons, whole rupiah.
        packs_idr: Vec<i64> = vec![50_000, 100_000, 250_000, 500_000], "pay.packs_idr", amounts;
        min_idr: i64 = 20_000, "pay.min_idr", amount;
        max_idr: i64 = 5_000_000, "pay.max_idr", amount;
        /// The most one customer can pay in any 24 hours.
        daily_idr: i64 = 10_000_000, "pay.daily_idr", amount;
        crypto_min_idr: i64 = 50_000, "pay.crypto_min_idr", amount;
        /// Payments one customer can have open at once.
        open_orders: u32 = 3, "pay.open_orders", above_zero;
        /// How long a payment page stays valid. No provider takes less than 15 minutes (PAR-200).
        minutes: u32 = 60, "pay.minutes", minutes;
        /// Shown where credit is bought, for example who to write to. Empty: nothing is shown.
        note: String = String::new(), "pay.note", text;
    }
    /// API keys made on the website.
    keys: Keys {
        default_cap_idr: i64 = 100_000, "keys.default_cap_idr", amount;
        presets_idr: Vec<i64> = vec![25_000, 50_000, 100_000, 250_000], "keys.presets_idr", amounts;
        /// Keys one customer can have.
        max: u32 = 1_000, "keys.max", above_zero;
    }
    /// The key of a signed-in command line or desktop app.
    device: Device {
        /// Its cap a month, unless the customer chooses another one.
        cap_idr: i64 = 50_000, "device.cap_idr", amount;
    }
    /// The key of the Telegram bot.
    telegram: Telegram {
        /// Its cap a month, unless the customer chooses another one.
        cap_idr: i64 = 25_000, "telegram.cap_idr", amount;
    }
    /// The key of the page "Try".
    playground: Playground {
        /// Its cap a month.
        cap_idr: i64 = 25_000, "playground.cap_idr", amount;
    }
    /// How much one account may ask at once.
    limits: Limits {
        /// Requests a minute.
        per_minute: u32 = 300, "limits.per_minute", above_zero;
        /// Requests at the same time.
        running: u32 = 32, "limits.running", above_zero;
        /// Requests a minute until the first payment.
        new_per_minute: u32 = 20, "limits.new_per_minute", above_zero;
        /// Requests at the same time until the first payment.
        new_running: u32 = 4, "limits.new_running", above_zero;
        /// Calls of the free token counter a minute.
        count_per_minute: u32 = 30, "limits.count_per_minute", above_zero;
        /// Wrong keys a minute from one network.
        bad_keys_per_minute: u32 = 60, "limits.bad_keys_per_minute", above_zero;
        /// Memory for request bodies of all customers together.
        body_budget_mb: u32 = 512, "limits.body_budget_mb", budget;
    }
    /// The first page after sign-in.
    home: Home {
        /// "Your credit lasts about N days" becomes a warning below this many days.
        low_days: u32 = 3, "home.low_days", any;
    }
    /// Name and contacts.
    brand: Brand {
        name: String = "BlanceAI".to_owned(), "brand.name", name;
        support_email: String = String::new(), "brand.support_email", email;
        /// Where credit is bought when no payment method is switched on.
        sales_url: String = String::new(), "brand.sales_url", link;
        status_url: String = String::new(), "brand.status_url", link;
        theme: Theme = Theme::System, "brand.theme", any;
    }
    /// Who runs the service: shown in the terms, the privacy policy, the footer and in mails.
    operator: Operator {
        company: String = String::new(), "operator.company", text;
        address: String = String::new(), "operator.address", text;
        /// The number under which the business is registered.
        registration: String = String::new(), "operator.registration", text;
        /// Who answers questions about personal data.
        privacy_contact: String = String::new(), "operator.privacy_contact", text;
    }
    /// The terms of service.
    terms: Terms { version: String = "1".to_owned(), "terms.version", name; }
    /// The privacy page.
    privacy: Privacy { version: String = "1".to_owned(), "privacy.version", name; }
    /// The notice before a payment in crypto.
    crypto: Crypto { notice_version: String = "1".to_owned(), "crypto.notice_version", name; }
    /// The helper that turns a provider's dollar prices into rupiah prices, once, when a price is saved.
    helper: Helper {
        /// Whole rupiah for one US dollar. 0: the helper asks for it.
        usd_rate: i64 = 0, "helper.usd_rate", rate;
        /// Percent added to the provider's price.
        markup: u32 = 0, "helper.markup", percent;
    }
    /// When the operators are told.
    alert: Alert {
        /// Cost in one day that could not be charged to customers, whole rupiah.
        absorbed_idr_day: i64 = 50_000, "alert.absorbed_idr_day", amount_or_zero;
    }
}

impl Operator {
    /// While something is missing nobody can sign up, because terms and privacy policy would name nobody.
    pub fn is_complete(&self) -> bool {
        [&self.company, &self.address, &self.registration, &self.privacy_contact].iter().all(|t| !t.trim().is_empty())
    }
}

/// The largest amount of the product: Rp 1.000.000.000.
const MOST_IDR: i64 = 1_000_000_000;

fn any<T>(_: &T) -> Result<(), &'static str> {
    Ok(())
}

fn amount(value: &i64) -> Result<(), &'static str> {
    if (1..=MOST_IDR).contains(value) { Ok(()) } else { Err("write whole rupiah from 1 to 1.000.000.000") }
}

fn amount_or_zero(value: &i64) -> Result<(), &'static str> {
    if (0..=MOST_IDR).contains(value) { Ok(()) } else { Err("write whole rupiah from 0 to 1.000.000.000") }
}

#[expect(clippy::ptr_arg, reason = "a check takes a reference to the type of its setting")]
fn amounts(values: &Vec<i64>) -> Result<(), &'static str> {
    if (1..=8).contains(&values.len()) && values.iter().all(|v| amount(v).is_ok()) && values.is_sorted() {
        Ok(())
    } else {
        Err("write one to eight amounts in whole rupiah, the smallest first")
    }
}

fn above_zero(value: &u32) -> Result<(), &'static str> {
    if (1..=1_000_000).contains(value) { Ok(()) } else { Err("write a whole number from 1 to 1.000.000") }
}

fn minutes(value: &u32) -> Result<(), &'static str> {
    if (15..=1_440).contains(value) { Ok(()) } else { Err("write minutes from 15 to 1.440") }
}

fn budget(value: &u32) -> Result<(), &'static str> {
    if (64..=8_192).contains(value) { Ok(()) } else { Err("write megabytes from 64 to 8.192") }
}

fn rate(value: &i64) -> Result<(), &'static str> {
    if (0..=1_000_000).contains(value) { Ok(()) } else { Err("write whole rupiah for one dollar") }
}

fn percent(value: &u32) -> Result<(), &'static str> {
    if *value <= 1_000 { Ok(()) } else { Err("write whole percent from 0 to 1.000") }
}

#[expect(clippy::ptr_arg, reason = "a check takes a reference to the type of its setting")]
fn text(value: &String) -> Result<(), &'static str> {
    if value.chars().count() <= 500 { Ok(()) } else { Err("write at most 500 characters") }
}

#[expect(clippy::ptr_arg, reason = "a check takes a reference to the type of its setting")]
fn name(value: &String) -> Result<(), &'static str> {
    if (1..=40).contains(&value.trim().chars().count()) { Ok(()) } else { Err("write 1 to 40 characters") }
}

#[expect(clippy::ptr_arg, reason = "a check takes a reference to the type of its setting")]
fn email(value: &String) -> Result<(), &'static str> {
    let whole = value.split_once('@').is_some_and(|(user, host)| !user.is_empty() && host.contains('.'));
    if value.is_empty() || (whole && value.len() <= 254 && !value.contains(char::is_whitespace)) {
        Ok(())
    } else {
        Err("write an e-mail address, or nothing")
    }
}

#[expect(clippy::ptr_arg, reason = "a check takes a reference to the type of its setting")]
fn link(value: &String) -> Result<(), &'static str> {
    let good = value.is_empty()
        || (value.starts_with("https://") && url::Url::parse(value).is_ok_and(|u| u.host().is_some()))
        || value.strip_prefix("mailto:").is_some_and(|to| !to.is_empty() && email(&to.to_owned()).is_ok());
    if good { Ok(()) } else { Err("write an address that begins with https://, or nothing") }
}

fn parse<T: DeserializeOwned>(key: &'static str, value: &Value, check: Check<T>) -> Result<T, SettingError> {
    let read: T = serde_json::from_value(value.clone()).map_err(|_| {
        let example = Settings::default().value(key).map(|v| v.to_string()).unwrap_or_default();
        SettingError::Wrong { key, why: format!("this value has the wrong form, the default is {example}") }
    })?;
    check(&read).map_err(|why| SettingError::Wrong { key, why: why.to_owned() })?;
    Ok(read)
}

const REQUESTS_FROM: &str = "requests_from";

impl Settings {
    pub(crate) fn load(c: &Connection) -> Result<Self, StoreError> {
        let mut settings = Self::default();
        let mut statement = c.prepare_cached("SELECT key, value FROM settings")?;
        let mut rows = statement.query(())?;
        while let Some(row) = rows.next()? {
            let (key, value): (String, String) = (row.get(0)?, row.get(1)?);
            let value: Value = serde_json::from_str(&value).unwrap_or(Value::Null);
            if key == REQUESTS_FROM {
                settings.requests_from = Ms::new(value.as_i64().unwrap_or(0));
            } else if KEYS.contains(&key.as_str())
                && let Err(error) = settings.take(&key, &value)
            {
                tracing::warn!(key, %error, "a setting could not be read, its default is used");
            }
        }
        Ok(settings)
    }
}

/// Changes one setting. It is in force here as soon as the change has committed, and within a second everywhere else.
pub fn set(tx: &Tx, key: &str, value: &Value, by: &str) -> Result<(), SettingError> {
    Settings::default().take(key, value)?;
    write(tx, key, value, by)?;
    Ok(())
}

/// Goes back to the default.
pub fn reset(tx: &Tx, key: &str) -> Result<(), SettingError> {
    if !KEYS.contains(&key) {
        return Err(SettingError::Unknown(key.to_owned()));
    }
    tx.prepare_cached("DELETE FROM settings WHERE key = ?1")?.execute([key])?;
    Ok(())
}

/// Keeps a fact that the program itself needs again, for example that the paper copy of the master key was confirmed.
/// It must not have the name of a setting.
pub fn remember(tx: &Tx, key: &str, value: &Value) -> Result<(), SettingError> {
    if KEYS.contains(&key) || key == REQUESTS_FROM {
        return Err(SettingError::Unknown(key.to_owned()));
    }
    write(tx, key, value, "system")?;
    Ok(())
}

/// What [`remember`] has kept.
pub fn recall(c: &Conn, key: &str) -> Result<Option<Value>, StoreError> {
    get(c, key)
}

fn get(c: &Connection, key: &str) -> Result<Option<Value>, StoreError> {
    let text: Option<String> =
        c.prepare_cached("SELECT value FROM settings WHERE key = ?1")?.query_row([key], |r| r.get(0)).optional()?;
    Ok(text.and_then(|text| serde_json::from_str(&text).ok()))
}

/// Moves the beginning of the detailed requests forward. It never moves back, also when a clock does.
pub(crate) fn set_requests_from(tx: &Tx, from: Ms) -> Result<Ms, StoreError> {
    let from = from.max(requests_from(tx)?);
    write(tx, REQUESTS_FROM, &Value::from(from.get()), "system")?;
    Ok(from)
}

pub(crate) fn requests_from(c: &Connection) -> Result<Ms, StoreError> {
    let from = get(c, REQUESTS_FROM)?.and_then(|v| v.as_i64()).unwrap_or(0);
    Ok(Ms::new(from))
}

fn write(tx: &Tx, key: &str, value: &Value, by: &str) -> Result<(), StoreError> {
    tx.prepare_cached(
        "INSERT INTO settings (key, value, updated_at, updated_by) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at,
         updated_by = excluded.updated_by",
    )?
    .execute((key, value.to_string(), tx.now(), by))?;
    Ok(())
}

/// A number that changes when the rows of these queries change. Reading the rows is cheap; understanding them is not,
/// so the snapshots are only built again when this number is another one.
pub(crate) fn fingerprint(c: &Connection, queries: &[&str]) -> Result<u64, StoreError> {
    use rusqlite::types::ValueRef;
    let mut hasher = DefaultHasher::new();
    for sql in queries {
        let mut statement = c.prepare_cached(sql)?;
        let columns = statement.column_count();
        let mut rows = statement.query(())?;
        while let Some(row) = rows.next()? {
            for column in 0..columns {
                match row.get_ref(column)? {
                    ValueRef::Null => 0u8.hash(&mut hasher),
                    ValueRef::Integer(n) => (1u8, n).hash(&mut hasher),
                    ValueRef::Real(n) => (2u8, n.to_bits()).hash(&mut hasher),
                    ValueRef::Text(bytes) => (3u8, bytes).hash(&mut hasher),
                    ValueRef::Blob(bytes) => (4u8, bytes).hash(&mut hasher),
                }
            }
        }
        // The end of one table and the start of the next must not be mixed up.
        5u8.hash(&mut hasher);
    }
    Ok(hasher.finish())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn server_1b_every_key_has_the_default_of_the_contract() {
        let defaults = Settings::default();
        for (key, value) in [
            ("signup.open", json!(true)),
            ("signup.welcome_idr", json!(0)),
            ("signup.welcome_daily_idr", json!(0)),
            ("signup.disposable", json!("allow")),
            ("pay.packs_idr", json!([50_000, 100_000, 250_000, 500_000])),
            ("pay.min_idr", json!(20_000)),
            ("pay.max_idr", json!(5_000_000)),
            ("pay.daily_idr", json!(10_000_000)),
            ("pay.crypto_min_idr", json!(50_000)),
            ("pay.open_orders", json!(3)),
            ("pay.minutes", json!(60)),
            ("pay.note", json!("")),
            ("keys.default_cap_idr", json!(100_000)),
            ("keys.presets_idr", json!([25_000, 50_000, 100_000, 250_000])),
            ("keys.max", json!(1_000)),
            ("device.cap_idr", json!(50_000)),
            ("telegram.cap_idr", json!(25_000)),
            ("playground.cap_idr", json!(25_000)),
            ("limits.per_minute", json!(300)),
            ("limits.running", json!(32)),
            ("limits.new_per_minute", json!(20)),
            ("limits.new_running", json!(4)),
            ("limits.count_per_minute", json!(30)),
            ("limits.bad_keys_per_minute", json!(60)),
            ("limits.body_budget_mb", json!(512)),
            ("home.low_days", json!(3)),
            ("brand.theme", json!("system")),
        ] {
            assert_eq!(defaults.value(key), Some(value), "{key}");
        }
        for key in ["brand.name", "brand.support_email", "brand.sales_url", "brand.status_url", "terms.version"] {
            assert!(KEYS.contains(&key), "{key}");
        }
        for key in
            ["privacy.version", "crypto.notice_version", "helper.usd_rate", "helper.markup", "alert.absorbed_idr_day"]
        {
            assert!(KEYS.contains(&key), "{key}");
        }
        for key in ["operator.company", "operator.address", "operator.registration", "operator.privacy_contact"] {
            assert_eq!(defaults.value(key), Some(json!("")), "{key}");
        }
        assert_eq!(KEYS.len(), 41);
        assert_eq!(defaults.value("pay.nothing"), None);
    }

    #[test]
    fn server_1b_the_operator_is_complete_only_with_every_fact() {
        let mut settings = Settings::default();
        assert!(!settings.operator.is_complete());
        for key in ["operator.company", "operator.address", "operator.registration"] {
            settings.take(key, &json!("x")).unwrap();
        }
        assert!(!settings.operator.is_complete());
        settings.take("operator.privacy_contact", &json!(" ")).unwrap();
        assert!(!settings.operator.is_complete(), "a space is not an answer");
        settings.take("operator.privacy_contact", &json!("privacy@example.com")).unwrap();
        assert!(settings.operator.is_complete());
    }

    #[test]
    fn every_default_passes_its_own_check() {
        let mut settings = Settings::default();
        for key in KEYS {
            let value = settings.value(key).unwrap();
            settings.take(key, &value).unwrap();
        }
        assert_eq!(settings, Settings::default());
    }

    #[test]
    fn wrong_values_are_refused_with_a_sentence() {
        let mut settings = Settings::default();
        for (key, value, says) in [
            ("signup.open", json!("yes"), "signup.open: this value has the wrong form, the default is true."),
            ("pay.min_idr", json!(0), "pay.min_idr: write whole rupiah from 1 to 1.000.000.000."),
            ("pay.min_idr", json!(1.5), "pay.min_idr: this value has the wrong form, the default is 20000."),
            (
                "pay.packs_idr",
                json!([]),
                "pay.packs_idr: write one to eight amounts in whole rupiah, the smallest first.",
            ),
            (
                "pay.packs_idr",
                json!([5, 2]),
                "pay.packs_idr: write one to eight amounts in whole rupiah, the smallest first.",
            ),
            ("limits.running", json!(0), "limits.running: write a whole number from 1 to 1.000.000."),
            ("pay.minutes", json!(14), "pay.minutes: write minutes from 15 to 1.440."),
            ("limits.body_budget_mb", json!(1), "limits.body_budget_mb: write megabytes from 64 to 8.192."),
            ("brand.name", json!(" "), "brand.name: write 1 to 40 characters."),
            ("brand.support_email", json!("help"), "brand.support_email: write an e-mail address, or nothing."),
            (
                "brand.sales_url",
                json!("http://a.example"),
                "brand.sales_url: write an address that begins with https://, or nothing.",
            ),
            ("helper.usd_rate", json!(-1), "helper.usd_rate: write whole rupiah for one dollar."),
            ("helper.markup", json!(5_000), "helper.markup: write whole percent from 0 to 1.000."),
            (
                "signup.disposable",
                json!("maybe"),
                "signup.disposable: this value has the wrong form, the default is \"allow\".",
            ),
            ("nothing.here", json!(1), "There is no setting with the name nothing.here."),
        ] {
            assert_eq!(settings.take(key, &value).unwrap_err().to_string(), says);
        }
        assert_eq!(settings, Settings::default());
        for (key, value) in [
            ("brand.sales_url", json!("https://wa.me/62812")),
            ("brand.sales_url", json!("mailto:sales@example.com")),
            ("brand.support_email", json!("help@example.com")),
        ] {
            settings.take(key, &value).unwrap();
        }
        assert_eq!(settings.brand.support_email, "help@example.com");
        assert!(settings.take("pay.note", &json!("x".repeat(501))).is_err());
    }
}
