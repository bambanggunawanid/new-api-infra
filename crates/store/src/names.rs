//! The closed lists of the database: one enum for every text column whose values are fixed.
//!
//! A test compares each list with the CHECK rule in the schema, so neither can change without the other. Lists that
//! clients see too live in `blance-shapes` and are only connected here.

use std::fmt;

use blance_shapes::{CapPeriod, Endpoint, KeyKind, NoticeKind, OrderState, RequestState};
use blance_vault::Purpose;
use rusqlite::types::{Assign, FromSql, FromSqlError, FromSqlResult, ToSql, ValueRef};
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A value from a closed list, as the database writes it.
pub trait Listed: Copy + Eq + 'static {
    const ALL: &'static [Self];

    fn text(self) -> &'static str;

    fn read(text: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|value| value.text() == text)
    }
}

/// A value from a list that belongs to another crate, on its way into or out of a row: `row.get::<_, Word<CapPeriod>>(3)?.0`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Word<T>(pub T);

impl<T: Listed> ToSql for Word<T> {
    fn to_sql(&self, to: Assign<'_>) -> rusqlite::Result<()> {
        self.0.text().to_sql(to)
    }
}

impl<T: Listed> FromSql for Word<T> {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        read(value.as_str()?).map(Self)
    }
}

/// The database holds a word that this version does not know: a newer server may have written it.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("unknown value {0:?}")]
pub struct UnknownWord(pub String);

fn read<T: Listed>(text: &str) -> FromSqlResult<T> {
    T::read(text).ok_or_else(|| FromSqlError::other(UnknownWord(text.to_owned())))
}

macro_rules! lists {
    ($($(#[$doc:meta])* $name:ident { $($(#[$item_doc:meta])* $item:ident = $text:literal),* $(,)? })*) => {$(
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum $name { $($(#[$item_doc])* $item),* }

        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$item),*];

            pub const fn as_str(self) -> &'static str {
                match self { $(Self::$item => $text),* }
            }

            pub fn parse(text: &str) -> Option<Self> {
                <Self as Listed>::read(text)
            }
        }

        impl Listed for $name {
            const ALL: &'static [Self] = Self::ALL;
            fn text(self) -> &'static str { self.as_str() }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str(self.as_str()) }
        }

        impl ToSql for $name {
            fn to_sql(&self, to: Assign<'_>) -> rusqlite::Result<()> { self.as_str().to_sql(to) }
        }

        impl FromSql for $name {
            fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> { read(value.as_str()?) }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(self.as_str())
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let text = String::deserialize(deserializer)?;
                Self::parse(&text).ok_or_else(|| D::Error::custom(UnknownWord(text)))
            }
        }
    )*};
}

lists! {
    /// `data_keys.state`
    DataKeyState { Active = "active", Old = "old" }
    /// `users.state`
    AccountState {
        Active = "active",
        /// On hold: stopped by an operator.
        Frozen = "frozen",
        /// The customer asked to close it; erased after some days.
        Closing = "closing",
        Erased = "erased",
    }
    /// `users.account_kind`
    AccountKind { Person = "person", Company = "company" }
    /// `users.language`, `telegram_links.language`
    #[derive(Default)]
    Language { #[default] English = "en", Indonesian = "id" }
    /// `users.theme`
    #[derive(Default)]
    Theme { #[default] System = "system", Light = "light", Dark = "dark" }
    /// `email_proofs.purpose`
    ProofPurpose { Change = "change", Confirm = "confirm", Undo = "undo" }
    /// `password_resets.purpose`
    ResetPurpose {
        Reset = "reset",
        /// The first password of a customer that an operator made.
        Set = "set",
    }
    /// Whose second factor: `totp.subject`, `recovery_codes.subject`, `sign_in_challenges.subject`
    Subject { User = "user", Operator = "operator" }
    /// `sessions.method`
    SignInMethod {
        Password = "password",
        PasswordTotp = "password+totp",
        PasswordRecovery = "password+recovery",
        Signup = "signup",
    }
    /// `api_keys.state`. What people see is [`blance_shapes::KeyState`], which also knows caps and dates.
    KeyStatus { Active = "active", Paused = "paused", Blocked = "blocked", Deleted = "deleted" }
    /// Who changed the state of a key: `api_keys.state_by`
    StateBy { Customer = "customer", Operator = "operator", System = "system" }
    /// How a program signed in: `device_requests.flow`, `devices.flow`
    Flow { Browser = "browser", Code = "code" }
    /// `device_requests.client`, `devices.client`
    ClientProgram { Cli = "blance-cli", Desktop = "blance-desktop" }
    /// `device_requests.state`
    DeviceRequestState {
        Pending = "pending", Approved = "approved", Denied = "denied", Used = "used", Expired = "expired",
    }
    /// `telegram_links.state`
    LinkState { Offered = "offered", Claimed = "claimed", Linked = "linked", Ended = "ended" }
    /// The format a provider speaks: `providers.wire`
    Wire { Anthropic = "anthropic", OpenAi = "openai" }
    /// `providers.state`
    ProviderState {
        Off = "off",
        On = "on",
        /// Switched off by the server, because no key of it is accepted any more.
        Tripped = "tripped",
        /// Secrets wiped, row kept for old requests.
        Deleted = "deleted",
    }
    /// `provider_keys.state`
    ProviderKeyState { On = "on", Off = "off", Failed = "failed" }
    /// A customer's profile at a provider: `end_users.state`
    EndUserState { Ok = "ok", Restricted = "restricted", Banned = "banned" }
    /// `models.kind`
    ModelKind { Chat = "chat", Embedding = "embedding" }
    /// `models.state`
    ModelState {
        On = "on",
        /// Works, but is not listed.
        Hidden = "hidden",
        Off = "off",
    }
    /// `prices.unit`
    PriceUnit { Tokens = "tokens", Request = "request" }
    /// `ledger.kind`
    LedgerKind {
        Topup = "topup",
        Code = "code",
        Welcome = "welcome",
        /// Credit added by an operator.
        Add = "add",
        /// Credit taken by an operator or given up when an account closes.
        Take = "take",
        /// A payment taken back, whole or in part.
        Reversal = "reversal",
        Import = "import",
    }
    /// `orders.method`
    PayMethod { Bank = "bank", Crypto = "crypto" }
    /// `orders.provider`
    PayProvider { Tripay = "tripay", Duitku = "duitku", Oxapay = "oxapay" }
    /// `orders.provider_mode`
    PayMode { Sandbox = "sandbox", Production = "production" }
    /// `topup_codes.state`
    CodeState { Unused = "unused", Used = "used", Off = "off" }
    /// `operators.role`
    Role { Owner = "owner", Staff = "staff" }
    /// `operators.state`
    OperatorState { Invited = "invited", Active = "active", Off = "off" }
    /// `audit_log.actor_kind`
    ActorKind { Operator = "operator", Host = "host", System = "system" }
    /// What an emergency stop covers: `switches.scope`
    Scope {
        All = "all",
        Signup = "signup",
        Provider = "provider",
        Model = "model",
        Customer = "customer",
        /// One customer at one provider, after a ban there.
        CustomerProvider = "customer_provider",
        Key = "key",
        Country = "country",
        DeviceFlow = "device_flow",
    }
    /// What running work a signal stops: `signals.kind`
    SignalKind {
        Request = "request",
        Key = "key",
        User = "user",
        Session = "session",
        Device = "device",
        Provider = "provider",
        Model = "model",
        Country = "country",
        CustomerProvider = "customer_provider",
        All = "all",
    }
    /// `barred.kind`
    BarredKind { Email = "email", Telegram = "telegram" }
    /// `privacy_requests.kind`
    PrivacyKind {
        Export = "export", Erase = "erase", Correct = "correct", Restrict = "restrict", Object = "object",
    }
    /// `privacy_requests.state`
    PrivacyState { Open = "open", Done = "done", Refused = "refused" }
    /// The way a notice goes out: `outbox.channel`
    Channel {
        Email = "email",
        Telegram = "telegram",
        /// To the operators. Their bot fetches these; without a bot the mail job sends them to `OPS_EMAIL`.
        TelegramOps = "telegram_ops",
    }
    /// `outbox.state`
    OutboxState {
        Queued = "queued", Sending = "sending", Sent = "sent", Failed = "failed", Expired = "expired",
    }
}

macro_rules! from_other_crates {
    ($($name:ty: $all:expr;)*) => {$(
        impl Listed for $name {
            const ALL: &'static [Self] = $all;
            fn text(self) -> &'static str { self.as_str() }
        }
    )*};
}

from_other_crates! {
    Purpose: &Purpose::ALL;
    CapPeriod: &CapPeriod::ALL;
    Endpoint: &Endpoint::ALL;
    KeyKind: &[KeyKind::Normal, KeyKind::Playground, KeyKind::Device, KeyKind::Telegram];
    NoticeKind: NoticeKind::ALL;
    OrderState: &OrderState::ALL;
    RequestState: &RequestState::ALL;
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use rusqlite::Connection;

    use super::*;

    type Lists = BTreeMap<(String, String), BTreeSet<String>>;

    fn list<T: Listed>() -> BTreeSet<String> {
        let all: BTreeSet<String> = T::ALL.iter().map(|v| v.text().to_owned()).collect();
        assert_eq!(all.len(), T::ALL.len(), "a word stands twice in a list");
        for value in T::ALL {
            assert!(T::read(value.text()) == Some(*value));
        }
        assert!(T::read("no such word").is_none());
        all
    }

    /// Every column with a closed list, and the enum that stands for it.
    fn ours() -> Lists {
        let mut lists = Lists::new();
        let mut add = |table: &str, column: &str, words: BTreeSet<String>| {
            assert!(lists.insert((table.to_owned(), column.to_owned()), words).is_none(), "{table}.{column} twice");
        };
        add("data_keys", "purpose", list::<Purpose>());
        add("data_keys", "state", list::<DataKeyState>());
        add("users", "state", list::<AccountState>());
        add("users", "account_kind", list::<AccountKind>());
        add("users", "language", list::<Language>());
        add("users", "theme", list::<Theme>());
        add("email_proofs", "purpose", list::<ProofPurpose>());
        add("password_resets", "purpose", list::<ResetPurpose>());
        add("totp", "subject", list::<Subject>());
        add("recovery_codes", "subject", list::<Subject>());
        add("sign_in_challenges", "subject", list::<Subject>());
        add("sessions", "method", list::<SignInMethod>());
        add("api_keys", "kind", list::<KeyKind>());
        add("api_keys", "cap_period", list::<CapPeriod>());
        add("api_keys", "state", list::<KeyStatus>());
        add("api_keys", "state_by", list::<StateBy>());
        add("device_requests", "flow", list::<Flow>());
        add("device_requests", "client", list::<ClientProgram>());
        add("device_requests", "state", list::<DeviceRequestState>());
        add("devices", "client", list::<ClientProgram>());
        add("devices", "flow", list::<Flow>());
        add("devices", "allowance_period", list::<CapPeriod>());
        add("personal_tokens", "allowance_period", list::<CapPeriod>());
        add("telegram_links", "cap_period", list::<CapPeriod>());
        add("telegram_links", "language", list::<Language>());
        add("telegram_links", "state", list::<LinkState>());
        add("providers", "wire", list::<Wire>());
        add("providers", "state", list::<ProviderState>());
        add("provider_keys", "state", list::<ProviderKeyState>());
        add("end_users", "state", list::<EndUserState>());
        add("models", "kind", list::<ModelKind>());
        add("models", "state", list::<ModelState>());
        add("prices", "unit", list::<PriceUnit>());
        add("requests", "endpoint", list::<Endpoint>());
        add("requests", "state", list::<RequestState>());
        add("ledger", "kind", list::<LedgerKind>());
        add("orders", "method", list::<PayMethod>());
        add("orders", "provider", list::<PayProvider>());
        add("orders", "provider_mode", list::<PayMode>());
        add("orders", "state", list::<OrderState>());
        add("topup_codes", "state", list::<CodeState>());
        add("operators", "role", list::<Role>());
        add("operators", "state", list::<OperatorState>());
        add("audit_log", "actor_kind", list::<ActorKind>());
        add("switches", "scope", list::<Scope>());
        add("signals", "kind", list::<SignalKind>());
        add("barred", "kind", list::<BarredKind>());
        add("privacy_requests", "kind", list::<PrivacyKind>());
        add("privacy_requests", "state", list::<PrivacyState>());
        add("outbox", "channel", list::<Channel>());
        add("outbox", "state", list::<OutboxState>());
        lists
    }

    /// Reads `CHECK (column IN ('a', 'b'))` out of the schema as SQLite keeps it.
    fn schema() -> Lists {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("../migrations/0001_init.sql")).unwrap();
        let mut tables = db.prepare("SELECT name, sql FROM sqlite_schema WHERE type = 'table'").unwrap();
        let tables: Vec<(String, String)> =
            tables.query_map((), |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(Result::unwrap).collect();
        let mut lists = Lists::new();
        for (table, sql) in tables.iter().filter(|(name, _)| !name.starts_with("sqlite_")) {
            for part in sql.split("CHECK (").skip(1) {
                let Some((column, rest)) = part.split_once(" IN (") else { continue };
                if !column.chars().all(|c| c.is_ascii_lowercase() || c == '_') || !rest.starts_with('\'') {
                    continue;
                }
                let words = rest.split_once(')').unwrap().0;
                let words = words.split(',').map(|w| w.trim().trim_matches('\'').to_owned()).collect();
                lists.insert((table.clone(), column.to_owned()), words);
            }
        }
        lists
    }

    #[test]
    fn every_list_in_the_schema_has_its_enum_and_the_same_words() {
        let (ours, schema) = (ours(), schema());
        assert!(schema.len() > 45, "the test reads the schema: {}", schema.len());
        for (column, words) in &schema {
            assert_eq!(ours.get(column), Some(words), "{}.{}", column.0, column.1);
        }
        assert_eq!(ours.len(), schema.len(), "a list here has no rule in the schema");
    }

    #[test]
    fn words_travel_through_the_database_and_json() {
        let db = Connection::open_in_memory().unwrap();
        let read: (KeyStatus, Word<CapPeriod>) = db
            .query_row("SELECT ?1, ?2", (KeyStatus::Paused, Word(CapPeriod::Week)), |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap();
        assert_eq!(read, (KeyStatus::Paused, Word(CapPeriod::Week)));
        let error = db.query_row("SELECT 'sleeping'", (), |r| r.get::<_, KeyStatus>(0)).unwrap_err();
        assert!(error.to_string().contains("sleeping"), "{error}");
        assert_eq!(serde_json::to_string(&Role::Owner).unwrap(), "\"owner\"");
        assert_eq!(serde_json::from_str::<Role>("\"staff\"").unwrap(), Role::Staff);
        assert!(serde_json::from_str::<Role>("\"boss\"").is_err());
        assert_eq!(SignInMethod::PasswordTotp.to_string(), "password+totp");
        list::<NoticeKind>();
    }
}
