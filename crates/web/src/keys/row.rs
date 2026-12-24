//! A key as the templates see it.

use blance_common::{Ms, Zone};
use blance_money::Micros;
use blance_money::text::{plural, rupiah};
use blance_shapes::{CapPeriod, Key};
use blance_views::{KeyRow, Raise, Step, Story};
use serde::Serialize;

/// One key with what a page says about it.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct KeyView {
    #[serde(flatten)]
    pub key: Key,
    /// Zero while it is too early to say.
    pace_idr_micro: Micros,
    /// `2026-12-29`
    reaches_on: Option<String>,
    /// Its last day comes before it reaches its cap.
    ends_first: bool,
    /// There is no credit for its requests.
    pub waits: bool,
    pub running: u32,
    pub stopped_at: Option<Ms>,
    pub refused: u64,
}

impl KeyView {
    pub fn new(row: KeyRow, zone: &Zone) -> Self {
        let is_known = !row.too_early;
        Self {
            pace_idr_micro: if is_known { row.pace_idr_micro } else { Micros::ZERO },
            reaches_on: row.reaches_on.filter(|_| is_known).map(|at| blance_views::date(zone, at)),
            ends_first: row.ends_first,
            waits: row.waits,
            running: row.running,
            stopped_at: row.stopped_at,
            refused: row.refused,
            key: row.key,
        }
    }
}

/// One amount to raise a cap by, for `keys.raise`.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct RaiseChoice {
    pub cap: i64,
    pub add: i64,
    /// `4 days`, or `a month` for a cap that starts again. Empty: too early to say.
    pub days: String,
    /// The same for everything that can be spent under the new cap.
    pub all_days: String,
    pub chosen: bool,
}

pub(crate) fn raises(raises: &[Raise], period: CapPeriod) -> Vec<RaiseChoice> {
    let whole = |days: i64| plural(u64::try_from(days).unwrap_or(0), "day", "days");
    let days = |days: Option<i64>| match (days, period) {
        (Some(0), _) => "less than a day".to_owned(),
        (Some(days), _) => whole(days),
        (None, CapPeriod::Day) => "a day".to_owned(),
        (None, CapPeriod::Week) => "a week".to_owned(),
        (None, CapPeriod::Month) => "a month".to_owned(),
        (None, CapPeriod::Total) => String::new(),
    };
    let choice = |r: &Raise| RaiseChoice {
        cap: r.cap_idr,
        add: r.add_idr,
        days: days(r.days),
        all_days: r.all_days.filter(|days| *days > 0).map(whole).unwrap_or_default(),
        chosen: r.chosen,
    };
    raises.iter().map(choice).collect()
}

/// How a key ran up to its cap, for `keys.story`.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct StoryView {
    cap_idr_micro: Micros,
    from: Ms,
    to: Ms,
    steps: Vec<Step>,
    stopped_at: Ms,
    /// The moments of the refused requests that are known.
    refused: Vec<Ms>,
    refused_count: u64,
    /// "1.286 requests in 2 days, 98% of it for gpt-5-mini. The largest cost Rp 212."
    words: String,
}

pub(crate) fn story(story: Story) -> StoryView {
    const DAY: i64 = 86_400_000;
    let days = (story.stopped_at.get() - story.from.get()).max(1).unsigned_abs().div_ceil(DAY.unsigned_abs());
    let mut words = format!("{} in {}", plural(story.requests, "request", "requests"), plural(days, "day", "days"));
    if let Some(model) = &story.model {
        words.push_str(&format!(", {}% of it for {model}", story.model_percent));
    }
    words.push('.');
    if story.largest_idr_micro.is_positive() && story.requests > 1 {
        words.push_str(&format!(" The largest cost {}.", rupiah(story.largest_idr_micro)));
    }
    StoryView {
        cap_idr_micro: story.cap_idr_micro,
        from: story.from,
        to: story.to,
        steps: story.steps,
        stopped_at: story.stopped_at,
        refused: story.refused.iter().flat_map(|refused| [refused.first_at, refused.at]).collect(),
        refused_count: story.refused_count,
        words,
    }
}
