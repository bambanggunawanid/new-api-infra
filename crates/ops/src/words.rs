//! One word for one thing. Nothing here is translated from an id at random: an unknown word is shown as it is stored.

use blance_accounts::{AccountState, Role};
use blance_shapes::{KeyState, OrderState};
use blance_store::names::{
    LedgerKind, ModelState, OperatorState, PayMethod, PayMode, PayProvider, PrivacyKind, PrivacyState,
    ProviderKeyState, ProviderState, Scope, Wire,
};
use blance_views::ops::CodeStatus;

pub(crate) const fn role(role: Role) -> &'static str {
    match role {
        Role::Owner => "an owner",
        Role::Staff => "staff",
    }
}

/// `(shape, word, class)` as `ui/parts/state.html` draws a state.
pub(crate) type State = (&'static str, &'static str, &'static str);

pub(crate) const fn operator(state: OperatorState) -> State {
    match state {
        OperatorState::Active => ("working", "Active", ""),
        OperatorState::Invited => ("unused", "Invited", ""),
        OperatorState::Off => ("blocked", "Off", ""),
    }
}

pub(crate) const fn account(state: AccountState) -> State {
    match state {
        AccountState::Active => ("working", "Active", ""),
        AccountState::Frozen => ("stopped", "On hold", "is-stop"),
        AccountState::Closing => ("paused", "Closing", ""),
        AccountState::Erased => ("blocked", "Erased", ""),
    }
}

/// The states of a key as an operator reads them: "paused by you" would be wrong here.
pub(crate) const fn key(state: KeyState) -> State {
    match state {
        KeyState::Working => ("working", "Working", ""),
        KeyState::NearCap => ("near", "Near its cap", "is-near"),
        KeyState::AtCap => ("stopped", "Stopped at its cap", "is-stop"),
        KeyState::Paused => ("paused", "Paused by the customer", ""),
        KeyState::Expired => ("expired", "Expired", ""),
        KeyState::Blocked => ("blocked", "Stopped by us", "is-stop"),
        KeyState::Unused => ("unused", "Not used yet", ""),
    }
}

/// A provider that is on without approval serves only the owner's own accounts.
pub(crate) const fn provider(state: ProviderState, is_approved: bool) -> State {
    match (state, is_approved) {
        (ProviderState::On, true) => ("working", "On", ""),
        (ProviderState::On, false) => ("near", "On, only for internal accounts", "is-near"),
        (ProviderState::Off, _) => ("paused", "Off", ""),
        (ProviderState::Tripped, _) => ("stopped", "Off after errors", "is-stop"),
        (ProviderState::Deleted, _) => ("blocked", "Deleted", ""),
    }
}

pub(crate) const fn provider_key(state: ProviderKeyState) -> State {
    match state {
        ProviderKeyState::On => ("working", "In use", ""),
        ProviderKeyState::Off => ("paused", "Left out", ""),
        ProviderKeyState::Failed => ("stopped", "Refused by the provider", "is-stop"),
    }
}

pub(crate) const fn model(state: ModelState) -> State {
    match state {
        ModelState::On => ("working", "Served", ""),
        ModelState::Hidden => ("unused", "Served, not listed", ""),
        ModelState::Off => ("paused", "Off", ""),
    }
}

pub(crate) const fn code(status: CodeStatus) -> State {
    match status {
        CodeStatus::Unused => ("unused", "Not used", ""),
        CodeStatus::Used => ("done", "Redeemed", ""),
        CodeStatus::Off => ("paused", "Switched off", ""),
        CodeStatus::Expired => ("expired", "Expired", ""),
    }
}

pub(crate) const fn wire(wire: Wire) -> &'static str {
    match wire {
        Wire::Anthropic => "Anthropic’s format",
        Wire::OpenAi => "OpenAI’s format",
    }
}

pub(crate) const fn pay_provider(provider: PayProvider) -> &'static str {
    match provider {
        PayProvider::Tripay => "Tripay",
        PayProvider::Duitku => "Duitku",
        PayProvider::Oxapay => "OxaPay",
    }
}

pub(crate) const fn mode(mode: Option<PayMode>) -> &'static str {
    match mode {
        Some(PayMode::Production) => "live",
        Some(PayMode::Sandbox) => "sandbox, no real money",
        None => "not connected",
    }
}

/// How a customer paid: the channel of the provider in words.
pub(crate) fn method(method: PayMethod, channel: Option<&str>) -> String {
    let name = match channel {
        Some("QRIS" | "QRIS2" | "QRISC") => "QRIS",
        Some("BRIVA") => "BRI virtual account",
        Some("BNIVA") => "BNI virtual account",
        Some("BCAVA") => "BCA virtual account",
        Some("MANDIRIVA") => "Mandiri virtual account",
        Some("PERMATAVA") => "Permata virtual account",
        Some("SHOPEEPAY") => "ShopeePay",
        Some(other) => return other.to_owned(),
        None if matches!(method, PayMethod::Crypto) => "crypto",
        None => "bank or QRIS",
    };
    name.to_owned()
}

pub(crate) const fn order_moved(to: OrderState) -> &'static str {
    match to {
        OrderState::Created => "Order made",
        OrderState::Pending => "The payment page is open",
        OrderState::Credited => "Credit added",
        OrderState::Failed => "The payment failed",
        OrderState::Expired => "The time to pay ended",
        OrderState::Cancelled => "The customer cancelled",
        OrderState::NeedsReview => "Put aside for a decision",
        OrderState::Closed => "Closed without credit",
        OrderState::Reversed => "Credit taken back",
    }
}

pub(crate) const fn ledger(kind: LedgerKind) -> &'static str {
    match kind {
        LedgerKind::Topup => "Payment",
        LedgerKind::Code => "Top-up code",
        LedgerKind::Welcome => "Welcome credit",
        LedgerKind::Add => "Added by hand",
        LedgerKind::Take => "Taken back by hand",
        LedgerKind::Reversal => "Payment taken back",
        LedgerKind::Import => "From the old gateway",
    }
}

pub(crate) const fn privacy(kind: PrivacyKind) -> &'static str {
    match kind {
        PrivacyKind::Export => "a copy of their data",
        PrivacyKind::Erase => "their data to be erased",
        PrivacyKind::Correct => "a correction",
        PrivacyKind::Restrict => "their data not to be used for now",
        PrivacyKind::Object => "a use of their data to stop",
    }
}

pub(crate) const fn privacy_state(state: PrivacyState) -> State {
    match state {
        PrivacyState::Open => ("near", "Open", "is-near"),
        PrivacyState::Done => ("done", "Done", ""),
        PrivacyState::Refused => ("blocked", "Refused", ""),
    }
}

pub(crate) const fn scope(scope: Scope) -> &'static str {
    match scope {
        Scope::All => "All model requests",
        Scope::Signup => "New accounts",
        Scope::Provider => "A provider",
        Scope::Model => "A model",
        Scope::Customer => "A customer",
        Scope::CustomerProvider => "One customer at one provider",
        Scope::Key => "An API key",
        Scope::Country => "A country",
        Scope::DeviceFlow => "Signing in with a typed code",
    }
}

/// Microseconds as `0,7 ms`: with a comma, as every other number here.
pub(crate) fn ms(micros: i64) -> String {
    let tenths = (micros.max(0) + 50) / 100;
    blance_money::text::no_break(&format!(
        "{},{} ms",
        blance_money::text::count((tenths / 10).unsigned_abs()),
        tenths % 10
    ))
}

/// With a capital letter at its beginning.
pub(crate) fn capital(text: &str) -> String {
    let (first, rest) = text.split_at_checked(1).unwrap_or((text, ""));
    first.to_uppercase() + rest
}

/// A stored reason as a sentence of its own: `its key was refused` becomes `Its key was refused.`
pub(crate) fn reason(stored: &str) -> String {
    let stored = capital(&text(stored.trim().trim_end_matches('.')));
    if stored.is_empty() { stored } else { stored + "." }
}

/// A stored sentence for a page: its amounts do not break at the end of a line.
pub(crate) fn text(stored: &str) -> String {
    let mut out = String::with_capacity(stored.len() + 4);
    let mut rest = stored;
    while let Some((before, after)) = rest.split_once("Rp ") {
        out.push_str(before);
        out.push_str(if after.starts_with(|c: char| c.is_ascii_digit()) { "Rp\u{a0}" } else { "Rp " });
        rest = after;
    }
    out + rest
}

/// `2026-12-23` as people read it. Anything else stays as it is.
pub(crate) fn day(text: &str) -> String {
    let mut parts = text.split('-');
    let (year, month, day) = (parts.next(), parts.next(), parts.next());
    let number = |part: Option<&str>| part.and_then(|part| part.parse::<i8>().ok());
    match (year, number(month).filter(|m| (1..=12).contains(m)), number(day)) {
        (Some(year), Some(month), Some(day)) => format!("{day} {} {year}", blance_common::month_name(month)),
        _ => text.to_owned(),
    }
}

/// `payment:tripay`, `operator:rina`, `host:root`, `customer`, `system` in words.
pub(crate) fn actor(actor: &str) -> String {
    match actor.split_once(':') {
        Some(("operator", name)) => name.to_owned(),
        Some(("host", name)) => format!("{name} at the machine"),
        Some(("payment", name)) => {
            PayProvider::parse(name).map_or_else(|| name.to_owned(), |p| pay_provider(p).to_owned())
        }
        _ if actor == "customer" => "the customer".to_owned(),
        _ if actor == "system" => "the server".to_owned(),
        _ => actor.to_owned(),
    }
}

/// `provider.key_added` as words: "Provider, key added".
pub(crate) fn action(action: &str) -> String {
    let (thing, what) = action.split_once('.').unwrap_or((action, ""));
    let plain = |text: &str| text.replace('_', " ").replace("totp", "second factor");
    let mut thing = plain(thing);
    if let Some(first) = thing.get(..1).map(str::to_uppercase) {
        thing.replace_range(..1, &first);
    }
    if what.is_empty() { thing } else { format!("{thing}, {}", plain(what)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whoever_acted_is_named_in_words() {
        let words = ["payment:tripay", "operator:rina", "host:root", "customer", "system", "import"].map(actor);
        assert_eq!(words, ["Tripay", "rina", "root at the machine", "the customer", "the server", "import"]);
    }

    #[test]
    fn actions_and_ways_to_pay_read_as_words() {
        assert_eq!(action("provider.key_added"), "Provider, key added");
        assert_eq!(action("customer.totp_removal_started"), "Customer, second factor removal started");
        assert_eq!(method(PayMethod::Bank, Some("QRIS2")), "QRIS");
        assert_eq!(method(PayMethod::Bank, Some("NEWVA")), "NEWVA");
        assert_eq!(method(PayMethod::Crypto, None), "crypto");
        assert_eq!(text("Rp 5 and Rp each, Rp 1.000"), "Rp\u{a0}5 and Rp each, Rp\u{a0}1.000");
        assert_eq!((day("2026-12-03"), day("soon")), ("3 December 2026".to_owned(), "soon".to_owned()));
    }
}
