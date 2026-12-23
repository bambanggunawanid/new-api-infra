use std::fmt;

use blance_common::{Id, Key as KeyRef, Ms, OrderId, Usr};
use blance_money::Micros;
use serde::{Deserialize, Serialize};

use crate::CapPeriod;

/// Text that must not appear in a log: a code, a link that acts, an address. Its `Debug` prints `[private]`.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Private(pub String);

impl fmt::Debug for Private {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[private]")
    }
}

/// Who gets a notice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sender {
    /// By mail to the customer.
    CustomerMail,
    /// To the customer by mail, by Telegram, or both, as they chose.
    CustomerChoice,
    /// To the customer by mail, and by Telegram when it is linked. Cannot be switched off.
    CustomerAlways,
    /// To the operators.
    Operators,
}

/// Something done to a key, listed in the mail [`NoticeKind::KeysChanged`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyEvent {
    pub at: Ms,
    pub key_id: Id<KeyRef>,
    pub key_name: String,
    /// `made`, `cap raised`, `running again`, `limit removed`
    pub what: String,
    /// The name of the device or token, when it was not the website.
    pub by: Option<String>,
}

macro_rules! notices {
    ($($(#[$doc:meta])* $name:ident = $text:literal, $sender:ident, $hours:literal { $($(#[$about:meta])* $field:ident: $type:ty),* $(,)? })*) => {
        /// A notice with its facts. Texts are written where they are shown, in the reader's language.
        #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(tag = "kind")]
        pub enum Notice {
            $($(#[$doc])* #[serde(rename = $text)] $name { $($(#[$about])* $field: $type),* }),*
        }

        /// The closed list of notices: `outbox.kind`.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum NoticeKind { $($name),* }

        impl NoticeKind {
            pub const ALL: &'static [Self] = &[$(Self::$name),*];

            pub const fn as_str(self) -> &'static str {
                match self { $(Self::$name => $text),* }
            }

            pub const fn sender(self) -> Sender {
                match self { $(Self::$name => Sender::$sender),* }
            }

            /// After this many hours the notice is old news and is not sent any more.
            pub const fn valid_hours(self) -> u32 {
                match self { $(Self::$name => $hours),* }
            }
        }

        impl Notice {
            pub const fn kind(&self) -> NoticeKind {
                match self { $(Self::$name { .. } => NoticeKind::$name),* }
            }
        }
    };
}

notices! {
    // ── To the customer, by mail ──
    SignupCode = "signup_code", CustomerMail, 1 { code: Private, minutes: u32 }
    /// Somebody tried to sign up with an address that already has an account.
    SignupHaveAccount = "signup_have_account", CustomerMail, 1 {}
    EmailCode = "email_code", CustomerMail, 1 { code: Private, minutes: u32 }
    /// Goes to the old address, with a link that undoes the change.
    EmailChanged = "email_changed", CustomerMail, 72 { new_masked: String, undo_link: Private }
    PasswordReset = "password_reset", CustomerMail, 1 { link: Private, minutes: u32 }
    PasswordChanged = "password_changed", CustomerMail, 72 { at: Ms }
    /// Many wrong passwords for this account.
    SignInAttack = "sign_in_attack", CustomerMail, 24 { tries: u32 }
    /// Somebody typed the right password and then wrong codes of the second factor.
    WrongCodes = "wrong_codes", CustomerMail, 24 { tries: u32 }
    /// An old copy of a session cookie was used; the session was ended.
    SessionReused = "session_reused", CustomerMail, 72 { at: Ms, place: String }
    TotpOn = "totp_on", CustomerMail, 72 { at: Ms }
    TotpOff = "totp_off", CustomerMail, 72 { at: Ms }
    /// Support was asked to remove the second factor. Sent on day 0 and day 3.
    TotpRemoval = "totp_removal", CustomerMail, 24 { on: Ms, stop_link: Private }
    RecoveryCodeUsed = "recovery_code_used", CustomerMail, 72 { left: u32 }
    /// Keys were made, raised or resumed: at most one mail an hour with all of them.
    KeysChanged = "keys_changed", CustomerMail, 72 { events: Vec<KeyEvent> }
    KeyBlocked = "key_blocked", CustomerMail, 72 { key_id: Id<KeyRef>, key_name: String, reason: String }
    /// The key was found in public.
    KeyLeaked = "key_leaked", CustomerMail, 72 { key_id: Id<KeyRef>, key_name: String, place: String, cap_period: CapPeriod }
    /// Something about the use of a key does not fit it: perhaps it was stolen. Only what was noticed is filled in.
    KeyUnusual = "key_unusual", CustomerMail, 24 {
        key_id: Id<KeyRef>, key_name: String,
        /// Names of countries it was never used from before.
        new_countries: Vec<String>,
        /// Networks of the last hour that it was never used from before; 0: not noticed.
        new_networks: u32,
        /// Countries it was used from within one hour; 0: not noticed.
        countries: u32,
        /// Spent within ten minutes; 0: not noticed.
        spent_idr_micro: Micros,
        /// What it spends in an hour in which it is used.
        usual_idr_micro: Micros,
    }
    /// The sign-in of a device, or a personal token, ends by time in a week. `keys`: how many other keys it has made.
    ProgramEndsSoon = "program_ends_soon", CustomerMail, 72 { name: String, is_device: bool, on: Ms, keys: u32 }
    /// It has ended. The key a device spent with is deleted; other keys it has made go on.
    ProgramEnded = "program_ended", CustomerMail, 72 { name: String, is_device: bool, keys: u32 }
    TelegramLinked = "telegram_linked", CustomerMail, 72 { at: Ms, cap_idr_micro: Micros, cap_period: CapPeriod }
    PaymentProblem = "payment_problem", CustomerMail, 72 { order_id: OrderId, amount_idr: i64 }
    CreditTakenBack = "credit_taken_back", CustomerMail, 72 { amount_idr_micro: Micros, balance_idr_micro: Micros, reason: String }
    AccountFrozen = "account_frozen", CustomerMail, 72 { reason: String }
    AccountClosing = "account_closing", CustomerMail, 72 { on: Ms, balance_idr_micro: Micros }
    /// The last mail: afterwards the address is gone.
    AccountErased = "account_erased", CustomerMail, 72 {}
    PrivacyAnswer = "privacy_answer", CustomerMail, 72 { answer: String }
    BreachNotice = "breach_notice", CustomerMail, 72 { text: String }
    /// Terms or privacy policy: `page` is `terms` or `privacy`.
    TermsChanged = "terms_changed", CustomerMail, 240 { page: String, from: Ms, summary: String }

    // ── To the customer, always ──
    NewSignIn = "new_sign_in", CustomerAlways, 24 { at: Ms, place: String, browser: String }
    NewDevice = "new_device", CustomerAlways, 24 { at: Ms, name: String, place: String, allowance_idr_micro: Micros, allowance_period: CapPeriod }

    // ── To the customer, as they chose ──
    LowBalance = "low_balance", CustomerChoice, 24 { balance_idr_micro: Micros }
    KeyNearCap = "key_near_cap", CustomerChoice, 24 { key_id: Id<KeyRef>, key_name: String, spent_idr_micro: Micros, cap_idr_micro: Micros, cap_period: CapPeriod }
    KeyAtCap = "key_at_cap", CustomerChoice, 24 { key_id: Id<KeyRef>, key_name: String, cap_idr_micro: Micros, cap_period: CapPeriod }
    PaymentCredited = "payment_credited", CustomerChoice, 72 { order_id: OrderId, amount_idr: i64, balance_idr_micro: Micros }

    // ── To the operators ──
    OrderReview = "order_review", Operators, 72 { order_id: OrderId, amount_idr: i64, provider: String, reason: String }
    OrderAlert = "order_alert", Operators, 72 { order_id: OrderId, amount_idr: i64, provider: String, alert: String }
    /// Money for an order that this database does not know, usually after a restore.
    UnknownPayment = "unknown_payment", Operators, 72 { order: String, amount_idr: Option<i64>, provider: String }
    PaymentsSilent = "payments_silent", Operators, 24 { minutes: u32 }
    ProviderTripped = "provider_tripped", Operators, 24 { provider: String, reason: String }
    ProviderFailing = "provider_failing", Operators, 4 { provider: String, failed: u32, requests: u32, mostly: String }
    ProviderBack = "provider_back", Operators, 4 { provider: String, minutes: u32 }
    ProviderSpend = "provider_spend", Operators, 24 { provider: String, percent: u32 }
    /// More of a cost than usual could not be charged to customers.
    LossHigh = "loss_high", Operators, 24 { amount_idr_micro: Micros }
    LedgerFailed = "ledger_failed", Operators, 72 { violations: u32, first: String }
    MailFailing = "mail_failing", Operators, 24 { waiting: u32, error: String }
    PrivacyDue = "privacy_due", Operators, 24 { user_id: Id<Usr>, due: Ms }
    SwitchSet = "switch_set", Operators, 24 { scope: String, target: String, by: String, reason: String }
    OperatorSignedIn = "operator_signed_in", Operators, 24 { name: String, place: String }
    /// Something that should not happen, found by the server itself.
    Oddity = "oddity", Operators, 24 { what: String }
    DailySummary = "daily_summary", Operators, 20 {
        requests: u64, accounts: u64, spent_idr_micro: Micros, paid_in_idr: i64, orders: u64, failed: u64, backup: String,
    }
    TestMail = "test_mail", Operators, 1 { by: String }
}

impl NoticeKind {
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|k| k.as_str() == text)
    }
}
