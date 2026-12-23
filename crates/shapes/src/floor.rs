use blance_common::{Id, Key, Ms};
use blance_money::Micros;
use serde::{Deserialize, Serialize};

/// The facts behind the floor of tiles. The page, the command line, the desktop app and the bot draw the same picture from
/// it; `blance-tiles` decides how large a tile is in each place.
///
/// `opening + sum of credits = sum of spending + held + free`
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Floor {
    /// First moment of the picture. Older spending is folded into `before`.
    pub start: Ms,
    pub now: Ms,
    pub time_zone: String,
    /// Balance when the picture begins, with the spending in `before` still in it.
    pub opening_idr_micro: Micros,
    pub credits: Vec<FloorCredit>,
    /// Spending that is older than the first day shown.
    pub before_idr_micro: Micros,
    /// One entry per day, oldest first, today last. Days without spending are present.
    pub days: Vec<FloorDay>,
    pub held_idr_micro: Micros,
    pub running_requests: u32,
    pub free_idr_micro: Micros,
    /// Average spending a day over the last 7 days, today included.
    pub pace_idr_micro: Micros,
    /// `None`: too early to say, nothing spent lately, or more than 30 days.
    pub lasts_until: Option<Ms>,
    /// The first spending is less than two days old.
    pub too_early: bool,
    pub keys: Vec<FloorKey>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FloorCredit {
    pub at: Ms,
    pub amount_idr_micro: Micros,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FloorDay {
    /// `2026-12-23` in the time zone of the account.
    pub date: String,
    pub starts_at: Ms,
    /// Largest first.
    pub spent: Vec<FloorSpend>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FloorSpend {
    pub key_id: Id<Key>,
    pub amount_idr_micro: Micros,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FloorKey {
    pub id: Id<Key>,
    pub name: String,
    pub tile: u32,
}

impl Floor {
    /// Money in less money out: zero when the picture adds up.
    pub fn difference(&self) -> Micros {
        let came_in = self.opening_idr_micro + self.credits.iter().map(|c| c.amount_idr_micro).sum::<Micros>();
        let spent: Micros = self.days.iter().flat_map(|d| &d.spent).map(|s| s.amount_idr_micro).sum();
        came_in - self.before_idr_micro - spent - self.held_idr_micro - self.free_idr_micro
    }
}
