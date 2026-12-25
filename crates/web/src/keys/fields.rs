//! What somebody types about a key, for a new one and for a changed one, with the sentences of PAR-054. The accounts check
//! everything again; here all errors of a form are found at once.

use blance_accounts::Field;
use blance_accounts::keys::{expiry, network};
use blance_common::{Ms, Zone};
use blance_money::text::{ParseAmountError, parse_rupiah};
use blance_money::{AmountError, Micros};
use blance_shapes::CapPeriod;
use blance_store::Conn;
use blance_store::StoreError;
use blance_views::KeyRow;
use serde::{Deserialize, Serialize};

use crate::base::{F, many};

/// The form as it was sent.
#[derive(Clone, Default, Deserialize)]
#[serde(default)]
pub(super) struct Typed {
    pub name: String,
    /// An amount, or `own` for the one in the field of that name.
    pub cap: String,
    pub own: String,
    pub period: String,
    /// `all` or `some`
    pub models_are: String,
    #[serde(deserialize_with = "many")]
    pub models: Vec<String>,
    /// One in a line.
    pub addresses: String,
    /// The last day, `2026-12-31`.
    pub expires: String,
    pub version: String,
}

/// The same with what is wrong, for the template.
#[derive(Default, Serialize)]
pub(super) struct Fields {
    name: F,
    cap: F,
    own: Own,
    models_are: String,
    models: F<Vec<String>>,
    addresses: F,
    expires: F,
}

/// The field for an amount that is not among the choices.
#[derive(Default, Serialize)]
pub(super) struct Own {
    pub value: String,
    pub error: Option<String>,
    pub chosen: bool,
}

/// What was meant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Wish {
    pub name: String,
    pub cap: Micros,
    pub period: CapPeriod,
    pub models: Option<Vec<String>>,
    pub addresses: Option<Vec<String>>,
    pub expires_at: Option<Ms>,
}

/// The amount of a cap, or the sentence about it.
pub(super) fn cap(typed: &str) -> Result<Micros, String> {
    parse_rupiah(typed).map_err(|error| {
        let says = match error {
            ParseAmountError::Empty => "Enter a cap. Every key needs one.",
            ParseAmountError::NotAnAmount => "That is not an amount in rupiah. Write it like 50.000.",
            ParseAmountError::Amount(AmountError::TooLarge) => "That cap is too large. Enter a smaller amount.",
            ParseAmountError::Amount(_) => "Enter a larger cap.",
        };
        says.to_owned()
    })
}

impl Typed {
    /// The form with the facts of a key.
    pub fn of(row: &KeyRow, zone: &Zone) -> Self {
        let key = &row.key;
        // One address is shown as people write it, without the length of its range.
        let plain = |net: &String| {
            let length = if net.contains(':') { "/128" } else { "/32" };
            net.strip_suffix(length).unwrap_or(net).to_owned()
        };
        let addresses: Vec<String> = key.addresses.iter().flatten().map(plain).collect();
        Self {
            name: key.name.clone(),
            cap: blance_money::text::rupiah(key.cap_idr_micro).trim_start_matches("Rp ").to_owned(),
            own: String::new(),
            period: key.cap_period.as_str().to_owned(),
            models_are: if key.models.is_some() { "some" } else { "all" }.to_owned(),
            models: key.models.clone().unwrap_or_default(),
            addresses: addresses.join("\n"),
            expires: key.expires_at.map(|at| last_day(zone, at)).unwrap_or_default(),
            version: key.version.to_string(),
        }
    }

    /// The amount that counts: the chosen one or the typed one.
    pub fn amount(&self) -> &str {
        if self.cap == "own" { &self.own } else { &self.cap }
    }

    /// Reads all of it, or says everything that is wrong.
    pub fn read(&self, zone: &Zone, now: Ms) -> Result<Wish, Vec<Field>> {
        let mut wrong = Vec::new();
        let name = self.name.split_whitespace().collect::<Vec<_>>().join(" ");
        if name.is_empty() {
            wrong.push(Field::new("name", "Give the key a name."));
        } else if name.chars().count() > 50 {
            wrong.push(Field::new("name", "Use a name of up to 50 characters."));
        }
        let cap = cap(self.amount()).map_err(|says| wrong.push(Field::new("cap", says)));
        let models = (self.models_are == "some").then(|| self.models.clone());
        if models.as_ref().is_some_and(Vec::is_empty) {
            wrong.push(Field::new("models", "Pick at least one model, or allow all models."));
        }
        let lines: Vec<&str> = self.addresses.split([',', '\n']).map(str::trim).filter(|l| !l.is_empty()).collect();
        let addresses: Result<Vec<String>, String> =
            lines.into_iter().map(|line| network(line).map(|net| net.to_string())).collect();
        let addresses = addresses.map_err(|says| wrong.push(Field::new("addresses", says)));
        let expires = match self.expires.trim() {
            "" => None,
            date => {
                let at = expiry(zone, date).filter(|at| *at > now);
                if at.is_none() {
                    wrong.push(Field::new("expires_at", "Choose a date in the future, or leave it empty."));
                }
                at
            }
        };
        match (cap, addresses) {
            (Ok(cap), Ok(addresses)) if wrong.is_empty() => Ok(Wish {
                name,
                cap,
                period: CapPeriod::parse(&self.period).unwrap_or_default(),
                models,
                addresses: (!addresses.is_empty()).then_some(addresses),
                expires_at: expires,
            }),
            _ => Err(wrong),
        }
    }

    /// The form again, with the sentences at their fields.
    pub fn shown(self, wrong: &[Field]) -> Fields {
        let says = |name: &str| wrong.iter().find(|field| field.name == name).map(|field| field.says.clone());
        let is_own = self.cap == "own";
        let (own, cap) = if is_own { (says("cap"), None) } else { (None, says("cap")) };
        Fields {
            name: F { value: self.name, error: says("name") },
            cap: F { value: self.cap, error: cap },
            own: Own { value: self.own, error: own, chosen: is_own },
            models_are: self.models_are,
            models: F { value: self.models, error: says("models") },
            addresses: F { value: self.addresses, error: says("addresses") },
            expires: F { value: self.expires, error: says("expires_at") },
        }
    }

    /// Whether the fields that a new key hides at first hold something.
    pub fn limits_something(&self) -> bool {
        self.models_are == "some" || !self.addresses.is_empty() || !self.expires.is_empty()
    }
}

/// The last day on which a key works that ends at this moment.
pub(super) fn last_day(zone: &Zone, at: Ms) -> String {
    blance_views::date(zone, Ms::new(at.get() - 1))
}

/// The choice of "The cap counts".
#[derive(Serialize)]
pub(super) struct PeriodChoice {
    value: &'static str,
    name: &'static str,
}

pub(super) const PERIODS: [PeriodChoice; 4] = [
    PeriodChoice { value: "total", name: "everything it ever spends" },
    PeriodChoice { value: "month", name: "each month, from the 1st" },
    PeriodChoice { value: "week", name: "each week, from Monday" },
    PeriodChoice { value: "day", name: "each day" },
];

/// The ids of the models a key can be limited to: those on sale, and those it names already.
pub(super) fn models(c: &Conn, who: &blance_accounts::Customer, known: &[String]) -> Result<Vec<String>, StoreError> {
    let cards = blance_views::models(c, who, who.country)?;
    let mut ids: Vec<String> = cards.into_iter().map(|card| card.id).chain(known.iter().cloned()).collect();
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: Ms = Ms::new(1_798_019_670_000);

    fn typed() -> Typed {
        Typed { name: " my   app ".into(), cap: "own".into(), own: "Rp 50.000".into(), ..Typed::default() }
    }

    fn wrong(change: impl FnOnce(&mut Typed)) -> Vec<(&'static str, String)> {
        let mut form = typed();
        change(&mut form);
        let wrong = form.read(&Zone::jakarta(), NOW).unwrap_err();
        wrong.into_iter().map(|field| (field.name, field.says)).collect()
    }

    #[test]
    fn a_plain_form_is_a_key_without_limits() {
        let wish = typed().read(&Zone::jakarta(), NOW).unwrap();
        assert_eq!((wish.name.as_str(), wish.cap, wish.period), ("my app", Micros::rupiah(50_000), CapPeriod::Total));
        assert_eq!((wish.models, wish.addresses, wish.expires_at), (None, None, None));
    }

    #[test]
    fn par_054_every_mistake_has_its_sentence_and_all_come_at_once() {
        let all = wrong(|form| {
            *form = Typed { models_are: "some".into(), addresses: "1.2.3.4\n1.2.3.999".into(), ..Typed::default() };
            form.expires = "2026-12-22".into();
        });
        assert_eq!(all.iter().map(|w| w.0).collect::<Vec<_>>(), ["name", "cap", "models", "addresses", "expires_at"]);
        assert_eq!(all[1].1, "Enter a cap. Every key needs one.");
        assert!(all[3].1.starts_with("1.2.3.999 is not an address."), "{}", all[3].1);
        assert_eq!(wrong(|form| form.name = "x".repeat(51))[0].1, "Use a name of up to 50 characters.");
        for (cap, says) in [
            ("50k", "That is not an amount in rupiah. Write it like 50.000."),
            ("0", "Enter a larger cap."),
            ("9999999999999", "That cap is too large. Enter a smaller amount."),
        ] {
            assert_eq!(wrong(|form| form.own = cap.into()), [("cap", says.to_owned())]);
        }
    }

    #[test]
    fn a_key_works_to_the_end_of_its_last_day() {
        let zone = Zone::jakarta();
        let mut form = typed();
        form.expires = "2026-12-31".into();
        let at = form.read(&zone, NOW).unwrap().expires_at.unwrap();
        assert_eq!(at, Ms::parse("2026-12-31T17:00:00Z").unwrap());
        assert_eq!(last_day(&zone, at), "2026-12-31");
    }
}
