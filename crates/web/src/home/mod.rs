//! Home: how much is left, what needs somebody, what runs (PAR-034 to PAR-044).

mod example;
mod needs;
mod offers;

use std::collections::HashMap;

use blance_common::Ms;
use blance_money::Micros;
use blance_shapes::{Balance, Floor, KeyState};
use blance_store::{Conn, StoreError};
use blance_ui::Section;
use blance_views::{Entry, ModelUse, Period, RequestFilter, RequestLine, Status, StatusWord, Steps};
use serde::{Deserialize, Serialize};

use crate::base::{Asks, Broken, Console, Outcome, Pages, Who as _};
use crate::live::{self, View};
use needs::{Alert, More as MoreKeys, Need};
use offers::{Answer, Offer};

pub(crate) fn pages() -> Pages {
    Pages::new().get("/app", page)
}

/// Rows of running requests on a page. The others are one line with their number.
pub(crate) const RUNNING: usize = 8;
/// Models with a row of their own.
const MODELS: usize = 6;

#[derive(Default, Deserialize)]
#[serde(default)]
struct Asked {
    /// `1`: the numbers of the floor as a table.
    table: String,
}

#[derive(Serialize)]
struct Shown {
    status: StatusView,
    floor: Floor,
    /// What the legend says about the keys that spent the floor.
    keys_by_id: HashMap<String, KeyWord>,
    alert: Option<Alert>,
    problems: Vec<Need>,
    more_keys: Option<MoreKeys>,
    running: Vec<Running>,
    running_more: Option<More>,
    finished: Vec<Entry>,
    models: Vec<Model>,
    /// Amounts to buy while credit is short.
    offers: Option<Vec<Offer>>,
    broken: Broken,
    table: bool,
}

/// The page of an account that has not sent anything yet.
#[derive(Serialize)]
struct New {
    status: StatusView,
    floor: Floor,
    keys_by_id: HashMap<String, KeyWord>,
    alert: Option<Alert>,
    table: bool,
    steps: [Step; 3],
    offers: Vec<Offer>,
    answer: Option<Answer>,
    least_idr: i64,
    example: Floor,
}

#[derive(Serialize)]
struct Step {
    is: &'static str,
    done: bool,
}

#[derive(Serialize)]
struct KeyWord {
    state: KeyState,
    waits: bool,
    left_idr_micro: Micros,
}

/// The first line of Home, on the page and in its live updates.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct StatusView {
    pub is: &'static str,
    pub running: u32,
    pub last_answer_at: Option<Ms>,
    since: Option<Ms>,
    says: Option<String>,
    free_idr_micro: Micros,
    /// What the newest request could have cost, when it was refused for want of credit and nothing was answered since.
    pub needed_idr_micro: Option<Micros>,
}

impl StatusView {
    pub fn new(status: Status, balance: &Balance) -> Self {
        let mut view = Self {
            is: match status.is {
                StatusWord::Ready => "ready",
                StatusWord::Working => "working",
                StatusWord::Refusing => "refusing",
                StatusWord::Short => "short",
                StatusWord::Paused => "paused",
                StatusWord::OnHold => "on_hold",
            },
            running: status.running,
            last_answer_at: status.last_answer_at,
            since: status.since,
            says: status.says,
            free_idr_micro: balance.free_idr_micro,
            needed_idr_micro: status.needed_idr_micro,
        };
        view.follow(balance);
        view
    }

    /// The same with another balance.
    pub fn follow(&mut self, balance: &Balance) {
        self.running = balance.running_requests;
        self.free_idr_micro = balance.free_idr_micro;
        // More credit than the refused request needed, and it counts no more.
        self.needed_idr_micro = self.needed_idr_micro.filter(|needed| *needed > balance.free_idr_micro);
        if matches!(self.is, "paused" | "on_hold") {
            return;
        }
        let least = Micros::rupiah(1);
        self.is = if balance.balance_idr_micro < least {
            self.needed_idr_micro = None;
            if self.is == "ready" { "ready" } else { "refusing" }
        } else if balance.free_idr_micro < least {
            "reserved"
        } else if self.is == "ready" && self.running == 0 {
            "ready"
        } else if self.needed_idr_micro.is_some() && self.running == 0 && matches!(self.is, "refusing" | "short") {
            self.is
        } else {
            "working"
        };
    }
}

/// A request that runs, with what is known about its answer.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Running {
    #[serde(flatten)]
    pub line: RequestLine,
    /// `None`: nobody has counted yet.
    pub so_far_idr_micro: Option<Micros>,
    /// The first token has certainly not come yet.
    pub waits: bool,
}

/// The newest running requests for a page.
pub(crate) fn running(lines: &[RequestLine], most: usize) -> Vec<Running> {
    let row = |line: &RequestLine| Running { line: line.clone(), so_far_idr_micro: None, waits: false };
    lines.iter().take(most).map(row).collect()
}

/// Running requests that have no row of their own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct More {
    count: usize,
    held_idr_micro: Micros,
}

impl More {
    /// `held` are the holds of all, the newest request first.
    pub fn of(held: impl ExactSizeIterator<Item = Micros>, most: usize) -> Option<Self> {
        let count = held.len().saturating_sub(most);
        (count > 0).then(|| Self { count, held_idr_micro: held.skip(most).sum() })
    }
}

/// One model with the keys that asked for it.
#[derive(Serialize)]
struct Model {
    name: String,
    amount_idr_micro: Micros,
    by: Vec<(u32, Micros)>,
}

async fn page(who: Console, Asks(asked): Asks<Asked>) -> Outcome {
    let customer = who.customer().clone();
    let shell = who.page("Home").section(Section::Home).live(live::address(&who, View::Parts));
    let read = who.web().store.read(move |c| blance_views::home(c, &customer)).await;
    let (shell, mut home) = shell.need("Your account", read).await?;

    let table = asked.table == "1";
    let word = |row: &blance_views::KeyRow| {
        let (state, left_idr_micro) = (row.key.state, row.key.left_idr_micro);
        (row.key.id.to_string(), KeyWord { state, left_idr_micro, waits: row.waits })
    };
    let keys_by_id: HashMap<String, KeyWord> = home.keys.iter().map(word).collect();
    let status = StatusView::new(home.status, &home.balance);
    let problems = std::mem::take(&mut home.problems);
    let zone = &who.customer().zone;
    let problems: Vec<Need> = problems.into_iter().map(|problem| Need::new(problem, zone)).collect();
    let alert = Alert::of(&problems, home.counts.stopped(), &who.web().store.settings().brand.support_email);
    if let Some(steps) = home.steps {
        let (answer, offers) = offers::answers(&who).await?;
        let new = New {
            steps: three(steps),
            answer,
            offers,
            least_idr: who.web().store.settings().pay.min_idr,
            example: example::week(zone, who.web().store.now()),
            status,
            floor: home.floor,
            keys_by_id,
            alert,
            table,
        };
        return Ok(shell.show("web/home/new.html", new).await);
    }

    let mut broken = Broken::new(&who);
    let (customer, start) = (who.customer().clone(), home.floor.start);
    let used = who.web().store.read(move |c| models(c, &customer, start)).await;
    let offers = home.low.is_some().then(|| offers::days(&home.floor, zone, &who.web().store.settings().pay.packs_idr));
    let held = |lines: &[RequestLine]| lines.iter().map(|line| line.request.held_idr_micro).collect::<Vec<_>>();
    let shown = Shown {
        status,
        keys_by_id,
        alert,
        problems,
        more_keys: home.more_keys.map(MoreKeys::new),
        running_more: More::of(held(&home.running).into_iter(), RUNNING),
        running: running(&home.running, RUNNING),
        finished: home.finished,
        models: broken.or("models", used).unwrap_or_default(),
        offers: offers.filter(|offers| !offers.is_empty()),
        broken,
        table,
        floor: home.floor,
    };
    Ok(shell.show("web/home/page.html", shown).await)
}

/// PAR-034. The first one that is not done has the filled button.
fn three(steps: Steps) -> [Step; 3] {
    [
        Step { is: "credit", done: steps.credit },
        Step { is: "key", done: steps.key },
        Step { is: "request", done: false },
    ]
}

/// Spending by model in the days of the floor. More than six: the dearest five and the rest in one row (PAR-042).
fn models(c: &Conn, who: &blance_accounts::Customer, start: Ms) -> Result<Vec<Model>, StoreError> {
    let to = who.zone.day_start_plus(c.now(), 1);
    let filter = RequestFilter { period: Period::Between { from: start, to }, ..RequestFilter::default() };
    let mut used = blance_views::models_used(c, who, &filter)?;
    used.retain(|model| model.amount_idr_micro.is_positive());
    let rest = if used.len() > MODELS { used.split_off(MODELS - 1) } else { Vec::new() };
    let parts = |of: &ModelUse| of.by.iter().map(|part| (part.tile, part.amount_idr_micro)).collect::<Vec<_>>();
    let mut models: Vec<Model> = used
        .iter()
        .map(|of| Model { name: of.name.clone(), amount_idr_micro: of.amount_idr_micro, by: parts(of) })
        .collect();
    if !rest.is_empty() {
        let mut by: Vec<(u32, Micros)> = Vec::new();
        for (tile, amount) in rest.iter().flat_map(parts) {
            match by.iter_mut().find(|part| part.0 == tile) {
                Some(part) => part.1 = part.1.saturating_add(amount),
                None => by.push((tile, amount)),
            }
        }
        by.sort_by_key(|part| std::cmp::Reverse(part.1));
        let amount_idr_micro = rest.iter().map(|of| of.amount_idr_micro).sum();
        models.push(Model { name: format!("{} other models", rest.len()), amount_idr_micro, by });
    }
    Ok(models)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn balance(rupiah: i64, held: i64, running: u32) -> Balance {
        let (whole, held) = (Micros::rupiah(rupiah), Micros::rupiah(held));
        Balance {
            balance_idr_micro: whole,
            held_idr_micro: held,
            free_idr_micro: whole.minus_or_zero(held),
            running_requests: running,
        }
    }

    #[test]
    fn the_first_line_follows_the_balance() {
        let status =
            |is| Status { is, running: 0, last_answer_at: None, since: None, says: None, needed_idr_micro: None };
        let is = |word, of: Balance| StatusView::new(status(word), &of).is;
        assert_eq!(is(StatusWord::Ready, balance(0, 0, 0)), "ready", "a new account has not been refused anything");
        assert_eq!(is(StatusWord::Ready, balance(100, 10, 1)), "working");
        assert_eq!(is(StatusWord::Working, balance(0, 0, 0)), "refusing");
        assert_eq!(is(StatusWord::Refusing, balance(5_000, 0, 0)), "working");
        assert_eq!(is(StatusWord::Working, balance(5_000, 5_000, 2)), "reserved");
        assert_eq!(is(StatusWord::Paused, balance(0, 0, 0)), "paused");
        assert_eq!(is(StatusWord::OnHold, balance(5_000, 0, 0)), "on_hold");
    }

    #[test]
    fn a_few_rupiah_are_no_credit_until_there_is_enough_for_the_request_that_was_refused() {
        let needed_idr_micro = Some(Micros::rupiah(1_076));
        let status = |is| Status { is, running: 0, last_answer_at: None, since: None, says: None, needed_idr_micro };
        for (word, name) in [(StatusWord::Refusing, "refusing"), (StatusWord::Short, "short")] {
            let mut view = StatusView::new(status(word), &balance(2, 0, 0));
            assert_eq!(view.is, name);
            view.follow(&balance(1_075, 0, 0));
            assert_eq!(view.is, name);
            view.follow(&balance(1_076, 0, 0));
            assert_eq!((view.is, view.needed_idr_micro), ("working", None));
        }
    }

    #[test]
    fn what_has_no_row_is_counted() {
        let held = |n: i64| (1..=n).map(Micros::rupiah).collect::<Vec<_>>().into_iter();
        assert_eq!(More::of(held(8), 8), None);
        assert_eq!(More::of(held(10), 8), Some(More { count: 2, held_idr_micro: Micros::rupiah(19) }));
    }
}
