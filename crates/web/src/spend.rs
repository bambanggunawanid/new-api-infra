//! "It may spend at most": an amount to choose or to type, and how often it starts again. For everything that gets a key
//! or an allowance of its own: programs, personal tokens, Telegram.

use blance_common::Zone;
use blance_money::Micros;
use blance_money::text::{parse_rupiah, rupiah};
use blance_shapes::{CapPeriod, Scope};
use serde::{Deserialize, Serialize};

use crate::base::{Console, amount};

/// What was chosen. The fields of a form: `cap`, `own`, `period`.
#[derive(Clone, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Spend {
    /// Whole rupiah, or `own`.
    cap: String,
    own: String,
    period: String,
}

/// The same for `form.amounts` and `form.periods`.
#[derive(Serialize)]
pub(crate) struct SpendField {
    presets: Vec<Amount>,
    own: Own,
    own_amount: Option<Drawn>,
    period: &'static str,
}

#[derive(Serialize)]
struct Amount {
    value: i64,
    name: String,
    note: &'static str,
    chosen: bool,
}

#[derive(Default, Serialize)]
struct Own {
    value: String,
    error: Option<String>,
    chosen: bool,
}

/// The amount that was typed, once it can be drawn beside the form.
#[derive(Serialize)]
struct Drawn {
    value: i64,
    name: String,
}

impl Spend {
    fn period(&self) -> CapPeriod {
        // Programs of people spend as people do: by the month.
        CapPeriod::parse(&self.period).unwrap_or(CapPeriod::Month)
    }

    /// The amount and its period.
    pub fn read(&self) -> Result<(Micros, CapPeriod), &'static str> {
        let cap = amount(if self.cap == "own" { &self.own } else { &self.cap })?;
        Ok((cap, self.period()))
    }

    /// The fields again. `usual` is chosen when nothing was, in whole rupiah.
    pub fn show(&self, who: &Console, usual: i64) -> SpendField {
        let settings = who.web().store.settings();
        let mut amounts: Vec<i64> = settings.keys.presets_idr.iter().copied().filter(|a| *a != usual).take(3).collect();
        amounts.push(usual);
        amounts.sort_unstable();
        let wish = parse_rupiah(&self.cap).ok();
        let is_own = self.cap == "own";
        let is_known = wish.is_some_and(|wish| amounts.iter().any(|a| Micros::rupiah(*a) == wish));
        let presets = amounts.into_iter().map(|value| Amount {
            value,
            name: rupiah(Micros::rupiah(value)),
            note: "",
            chosen: !is_own && if is_known { wish == Some(Micros::rupiah(value)) } else { value == usual },
        });
        let typed = is_own.then(|| amount(&self.own));
        let own_amount = typed.and_then(Result::ok).map(|cap| Drawn { value: cap.whole_rupiah(), name: rupiah(cap) });
        let error = typed.and_then(Result::err).map(str::to_owned);
        SpendField {
            presets: presets.collect(),
            own: Own { value: self.own.clone(), error, chosen: is_own },
            own_amount,
            period: self.period().as_str(),
        }
    }
}

/// What a scope means, for people.
pub(crate) const fn may(scope: Scope) -> &'static str {
    match scope {
        Scope::AccountRead => "See your balance, your usage and your requests",
        Scope::KeysRead => "See the list of your keys, but never a key itself",
        Scope::KeysWrite => "Make keys within the amount below, and pause or delete any of your keys",
    }
}

/// `3 Dec 2026` in this zone, for sentences.
pub(crate) fn day_words(zone: &Zone, at: blance_common::Ms) -> String {
    let at = zone.civil(at);
    let month = blance_common::month_name(at.month).get(..3).unwrap_or_default();
    format!("{}\u{a0}{month}\u{a0}{}", at.day, at.year)
}
