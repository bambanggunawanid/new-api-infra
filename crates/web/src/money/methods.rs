//! The ways to pay, with names for people. A provider knows them by codes such as `BNIVA`.

use blance_common::Ms;
use blance_money::Micros;
use blance_money::text::rupiah;
use blance_pay::{Channel, MethodOption, PayOptions};
use blance_shapes::OrderState;
use blance_store::names::PayMethod;
use blance_views::Payment;
use serde::Serialize;

/// The value of the choice for a provider that asks for the bank on its own page.
const BANK: &str = "BANK";
/// The value of the choice for crypto.
const CRYPTO: &str = "CRYPTO";

/// Code, short name, whole name, kind.
const CHANNELS: &[(&str, &str, &str, Kind)] = &[
    ("QRIS", "QRIS", "QRIS", Kind::Scan),
    ("QRIS2", "QRIS", "QRIS", Kind::Scan),
    ("QRISC", "QRIS", "QRIS", Kind::Scan),
    ("BCAVA", "BCA", "BCA virtual account", Kind::Account),
    ("MANDIRIVA", "Mandiri", "Mandiri virtual account", Kind::Account),
    ("BNIVA", "BNI", "BNI virtual account", Kind::Account),
    ("BRIVA", "BRI", "BRI virtual account", Kind::Account),
    ("PERMATAVA", "Permata", "Permata virtual account", Kind::Account),
    ("OVO", "OVO", "OVO", Kind::Phone),
    ("DANA", "DANA", "DANA", Kind::Wallet),
    ("SHOPEEPAY", "ShopeePay", "ShopeePay", Kind::Wallet),
];

/// How a payment goes on after it was started.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Kind {
    /// A code to scan.
    Scan,
    /// A number to pay to.
    Account,
    /// The request arrives on a phone.
    Phone,
    /// The wallet's own page.
    Wallet,
    /// The provider's page asks for everything.
    Page,
    Crypto,
}

impl Kind {
    const fn group(self) -> &'static str {
        match self {
            Self::Scan => "Scan a code",
            Self::Account => "Bank transfer",
            Self::Phone | Self::Wallet => "E-wallet",
            Self::Page => "In rupiah",
            Self::Crypto => "Crypto",
        }
    }
}

/// How a payment is made, as people say it.
pub(super) struct Way {
    /// `BNI`
    pub short: String,
    /// `BNI virtual account`
    pub name: String,
    pub kind: Kind,
}

/// The way of a payment that exists.
pub(super) fn way(method: PayMethod, channel: Option<&str>) -> Way {
    let made = |short: &str, name: &str, kind| Way { short: short.to_owned(), name: name.to_owned(), kind };
    match (method, channel) {
        (PayMethod::Crypto, _) => made("crypto", "Crypto", Kind::Crypto),
        (PayMethod::Bank, None) => {
            made("a bank transfer, e-wallet or QRIS", "Bank transfer, e-wallet or QRIS", Kind::Page)
        }
        (PayMethod::Bank, Some(code)) => CHANNELS
            .iter()
            .find(|known| known.0 == code)
            .map_or_else(|| made(code, code, Kind::Page), |(_, short, name, kind)| made(short, name, *kind)),
    }
}

/// A payment as the templates show it.
#[derive(Serialize)]
pub(super) struct Shown {
    pub id: String,
    pub state: OrderState,
    pub partly: bool,
    /// The time to pay has run out, and the last look at the provider has not come yet.
    pub is_over: bool,
    pub amount_idr: i64,
    pub credited_idr: i64,
    pub method: String,
    pub short_method: String,
    pub started_at: Ms,
    pub expires_at: Ms,
    pub credited_at: Option<Ms>,
    pub qr_text: Option<String>,
    pub pay_code: Option<String>,
    pub checkout_url: Option<String>,
}

impl Shown {
    pub fn new(payment: &Payment, now: Ms) -> Self {
        let way = way(payment.method, payment.channel.as_deref());
        Self {
            id: payment.id.to_string(),
            state: payment.state,
            partly: payment.partly,
            is_over: matches!(payment.state, OrderState::Created | OrderState::Pending) && payment.expires_at <= now,
            amount_idr: payment.amount_idr,
            credited_idr: payment.credited_idr_micro.whole_rupiah(),
            method: way.name,
            short_method: way.short,
            started_at: payment.started_at,
            expires_at: payment.expires_at,
            credited_at: payment.credited_at,
            qr_text: None,
            pay_code: None,
            checkout_url: None,
        }
    }
}

/// Choices under one heading.
#[derive(Serialize)]
pub(super) struct Group {
    name: &'static str,
    items: Vec<Item>,
}

#[derive(Serialize)]
struct Item {
    value: String,
    name: String,
    note: String,
    /// It asks for a phone number.
    phone: bool,
    crypto: bool,
    chosen: bool,
}

/// What somebody chose, for [`blance_pay::NewOrder`].
pub(super) fn chosen(value: &str) -> (PayMethod, Option<String>) {
    match value {
        CRYPTO => (PayMethod::Crypto, None),
        BANK | "" => (PayMethod::Bank, None),
        code => (PayMethod::Bank, Some(code.to_owned())),
    }
}

/// Every way to pay that this visitor is offered. `wish` is the value that was chosen; without one it is the first.
pub(super) fn groups(options: &PayOptions, channels: &[Channel], wish: &str) -> Vec<Group> {
    let mut items: Vec<(Kind, Item)> = Vec::new();
    for offer in &options.methods {
        match (offer.method, offer.picks_channel) {
            (PayMethod::Bank, true) => items.extend(channels.iter().filter_map(|c| channel(c, options))),
            (PayMethod::Bank, false) => {
                items.push((Kind::Page, item(BANK, "Bank transfer, e-wallet or QRIS", range(offer, options))));
            }
            (PayMethod::Crypto, _) => {
                let shown = item(CRYPTO, "USDT or USDC", range(offer, options));
                items.push((Kind::Crypto, Item { crypto: true, ..shown }));
            }
        }
    }
    items.sort_by_key(|(kind, _)| *kind);
    // Two codes of one provider can stand for the same thing, `QRIS` and `QRIS2`.
    let mut seen = Vec::new();
    items.retain(|(_, item)| {
        let is_new = !seen.contains(&item.name);
        seen.push(item.name.clone());
        is_new
    });
    let at = items.iter().position(|(_, item)| item.value == wish).unwrap_or(0);
    if let Some((_, item)) = items.get_mut(at) {
        item.chosen = true;
    }
    let mut groups: Vec<Group> = Vec::new();
    for (kind, item) in items {
        match groups.last_mut() {
            Some(group) if group.name == kind.group() => group.items.push(item),
            _ => groups.push(Group { name: kind.group(), items: vec![item] }),
        }
    }
    groups
}

fn item(value: &str, name: &str, note: String) -> Item {
    Item { value: value.to_owned(), name: name.to_owned(), note, phone: false, crypto: false, chosen: false }
}

fn channel(channel: &Channel, options: &PayOptions) -> Option<(Kind, Item)> {
    // One without a name of ours is not on the list of the configuration.
    let (code, short, _, kind) = CHANNELS.iter().find(|known| known.0 == channel.code)?;
    let mut note = limits(channel.least, channel.most, options);
    if note.is_empty() && *kind == Kind::Scan {
        "any bank or wallet app".clone_into(&mut note);
    }
    Some((*kind, Item { phone: channel.needs_phone, ..item(code, short, note) }))
}

fn range(offer: &MethodOption, options: &PayOptions) -> String {
    limits(offer.least, offer.most, options)
}

/// What is narrower than the limits of the page: "from Rp 50.000".
fn limits(least: i64, most: i64, options: &PayOptions) -> String {
    let amount = |rupiah_: i64| rupiah(Micros::rupiah(rupiah_));
    match (least > options.least, most > 0 && most < options.most) {
        (true, true) => format!("{} to {}", amount(least), amount(most)),
        (true, false) => format!("from {}", amount(least)),
        (false, true) => format!("to {}", amount(most)),
        (false, false) => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use blance_store::names::PayProvider;

    use super::*;

    fn options(picks_channel: bool) -> PayOptions {
        let offer = |method, provider, least| MethodOption { method, provider, picks_channel, least, most: 5_000_000 };
        PayOptions {
            methods: vec![
                offer(PayMethod::Bank, PayProvider::Tripay, 20_000),
                offer(PayMethod::Crypto, PayProvider::Oxapay, 50_000),
            ],
            packs: Vec::new(),
            least: 20_000,
            most: 5_000_000,
            daily: 10_000_000,
            left: None,
            again_at: None,
            open: 0,
            most_open: 3,
            minutes: 60,
            note: String::new(),
            notice_version: String::new(),
            is_paused: false,
        }
    }

    fn offered(code: &str, least: i64, most: i64) -> Channel {
        let (code, name, group) = (code.to_owned(), code.to_owned(), String::new());
        Channel { code, name, group, least, most, needs_phone: false }
    }

    #[test]
    fn channels_have_names_and_groups_and_one_of_them_is_chosen() {
        let channels = vec![
            offered("BNIVA", 10_000, 0),
            offered("QRIS2", 1_000, 5_000_000),
            offered("QRIS", 1_000, 5_000_000),
            offered("DANA", 1_000, 2_000_000),
            offered("NEW", 1, 0),
        ];
        let groups = groups(&options(true), &channels, "BNIVA");
        let shown: Vec<_> = groups
            .iter()
            .flat_map(|g| g.items.iter().map(move |i| (g.name, i.name.as_str(), i.note.as_str(), i.chosen)))
            .collect();
        assert_eq!(
            shown,
            [
                ("Scan a code", "QRIS", "any bank or wallet app", false),
                ("Bank transfer", "BNI", "", true),
                ("E-wallet", "DANA", "to Rp 2.000.000", false),
                ("Crypto", "USDT or USDC", "from Rp 50.000", false),
            ]
        );
    }

    #[test]
    fn a_provider_with_a_page_of_its_own_is_one_choice() {
        let groups = groups(&options(false), &[], "gone");
        assert_eq!((groups.len(), groups[0].items[0].value.as_str(), groups[0].items[0].chosen), (2, BANK, true));
        assert_eq!(chosen(BANK), (PayMethod::Bank, None));
        assert_eq!(chosen(CRYPTO), (PayMethod::Crypto, None));
        assert_eq!(chosen("BNIVA"), (PayMethod::Bank, Some("BNIVA".to_owned())));
    }

    #[test]
    fn a_payment_by_a_code_we_do_not_know_keeps_that_code() {
        assert_eq!(way(PayMethod::Bank, Some("ALFAMART")).name, "ALFAMART");
        assert_eq!(way(PayMethod::Bank, None).kind, Kind::Page);
    }
}
