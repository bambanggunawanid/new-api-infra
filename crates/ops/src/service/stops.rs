//! Emergency stops on the pages of the things they stop: nobody should read "is on" about something that answers nobody.

use blance_store::names::Scope;
use blance_views::ops::{self, SwitchRow};
use serde_json::{Value, json};

use crate::desk::Desk;
use crate::fault::Fault;
use crate::fields::address;
use crate::words;

/// The stops in force now.
pub(super) struct Stops(Vec<SwitchRow>);

impl Stops {
    pub async fn now(desk: &Desk) -> Result<Self, Fault> {
        let mut rows = desk.ask(ops::switches).await?;
        rows.retain(|row| row.in_force);
        Ok(Self(rows))
    }

    /// The stop that holds for this thing: the one for everything, or its own.
    pub fn of(&self, scope: Scope, target: i64) -> Option<&SwitchRow> {
        let target = target.to_string();
        let all = self.0.iter().find(|row| row.scope == Scope::All);
        all.or_else(|| self.0.iter().find(|row| row.scope == scope && row.target == target))
    }
}

/// `ayu`, or `you` for the one who has set it.
pub(crate) fn setter(desk: &Desk, set_by: &str) -> String {
    if set_by == desk.visit.operator.actor() { "you".to_owned() } else { words::actor(set_by) }
}

/// The same at the beginning of a sentence. A name stays as it is written.
pub(crate) fn who(desk: &Desk, set_by: &str) -> String {
    if set_by == desk.visit.operator.actor() { "You".to_owned() } else { words::actor(set_by) }
}

/// Where a stop is lifted. `None`: this operator may not, because somebody else has set it.
pub(crate) fn lift(desk: &Desk, row: &SwitchRow) -> Option<String> {
    let may = desk.is_owner() || row.set_by == desk.visit.operator.actor();
    may.then(|| address("/service/switches/lift", &[("scope", row.scope.as_str()), ("target", &row.target)]))
}

/// The first half of a headline: `Anthropic is stopped by ayu.`
pub(super) fn headline(desk: &Desk, name: &str, row: &SwitchRow) -> String {
    let what = if row.scope == Scope::All { "All model requests are" } else { &format!("{name} is") };
    format!("{what} stopped by {}.", setter(desk, &row.set_by))
}

/// The sentence below it, with the way to lift it.
pub(super) fn notice(desk: &Desk, row: &SwitchRow) -> Value {
    json!({"reason": words::text(&row.reason), "at": row.set_at, "until": row.until, "lift": lift(desk, row)})
}
