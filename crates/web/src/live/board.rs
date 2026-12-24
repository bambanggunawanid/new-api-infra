//! What an open page has been told, and what it still has to be told. Nothing here waits or asks the database.

use std::collections::{HashMap, HashSet, VecDeque};

use blance_common::{Id, Key as KeyRef, Ms, Req};
use blance_money::Micros;
use blance_shapes::{Balance, Key, KeyState, Live, OrderState, RequestRow, RequestState};
use blance_ui::RenderError;
use blance_views::{RefusedGroup, RequestLine, Status};
use serde::Serialize;

use super::View;
use crate::base::Parts;
use crate::home::{More, RUNNING, Running, StatusView};

/// Requests of which it is remembered that they have ended: the bus and the database may both tell.
const REMEMBERED: usize = 256;
/// More news than that at once: the page is loaded again instead.
const MOST_NEWS: usize = 100;

/// One thing the page has to be told.
#[derive(Clone, Debug)]
enum News {
    /// The row of a running request, under the name of the event that changed it.
    Runs(&'static str, Id<Req>),
    Settled(Box<RequestLine>),
    Refused(Box<RefusedGroup>),
    Balance,
    Status,
    /// The page loads itself again; the words are read aloud.
    Load(&'static str, String),
}

/// See the module.
pub(super) struct Board {
    view: View,
    tiles: HashMap<Id<KeyRef>, u32>,
    /// What this page has been told about each key.
    keys: HashMap<Id<KeyRef>, KeyState>,
    /// The newest first.
    running: Vec<Running>,
    ended: VecDeque<Id<Req>>,
    pub balance: Balance,
    status: StatusView,
    news: Vec<News>,
    /// The longest answer that this page has seen, the scale of its bars.
    longest: i64,
    /// Something ended or began that a [`View::Whole`] page shows in its sums.
    pub is_stale: bool,
    /// How often each group of refused requests was told.
    refused: HashMap<String, u64>,
}

#[derive(Serialize)]
struct RunningPart<'a> {
    r: &'a Running,
    largest: Micros,
}

#[derive(Serialize)]
struct SettledPart<'a> {
    r: &'a RequestLine,
    largest: Micros,
    longest: i64,
}

#[derive(Serialize)]
struct RefusedPart<'a> {
    r: &'a RefusedGroup,
}

#[derive(Serialize)]
struct BalancePart<'a> {
    balance_idr_micro: Micros,
    held_idr_micro: Micros,
    running: u32,
    running_more: Option<More>,
    status: &'a StatusView,
}

#[derive(Serialize)]
struct StatusPart<'a> {
    status: &'a StatusView,
}

impl Board {
    pub fn new(view: View, balance: Balance, status: Status, keys: &[Key]) -> Self {
        Self {
            view,
            tiles: keys.iter().map(|key| (key.id, key.tile)).collect(),
            keys: keys.iter().map(|key| (key.id, key.state)).collect(),
            running: Vec::new(),
            ended: VecDeque::new(),
            status: StatusView::new(status, &balance),
            balance,
            news: Vec::new(),
            longest: 1,
            is_stale: false,
            refused: HashMap::new(),
        }
    }

    /// Requests that ran already when the page was made.
    pub fn runs_already(&mut self, rows: Vec<RequestRow>) {
        self.running = rows.into_iter().map(|row| self.row(row, false)).collect();
    }

    fn row(&self, request: RequestRow, waits: bool) -> Running {
        let tile = self.tiles.get(&request.key_id).copied().unwrap_or(0);
        Running { line: RequestLine { request, tile }, so_far_idr_micro: None, waits }
    }

    /// Takes one event of the bus.
    pub fn hear(&mut self, event: &Live, now: Ms) {
        match event {
            Live::Admitted { request } => self.began(request.clone(), true),
            Live::FirstByte { request_id, input_tokens, held_idr_micro, .. } => {
                let (tokens, held) = (*input_tokens, *held_idr_micro);
                self.change("first_byte", *request_id, |row| {
                    row.waits = false;
                    row.line.request.held_idr_micro = held;
                    if let Some(tokens) = tokens {
                        row.line.request.input_tokens = tokens;
                    }
                });
            }
            Live::Progress { request_id, output_tokens, cost_idr_micro } => {
                self.change("progress", *request_id, |row| {
                    row.waits = false;
                    row.line.request.output_tokens = *output_tokens;
                    row.so_far_idr_micro = Some(*cost_idr_micro);
                });
            }
            Live::Settled { request } => self.finished(request.clone(), now),
            // The counters behind it are written a moment later: the stream looks for the row.
            Live::Refused { .. } => self.is_stale = true,
            Live::KeyState { key } => {
                self.tiles.insert(key.id, key.tile);
                let before = self.keys.insert(key.id, key.state);
                self.load("key_state", state_of_key(&key.name, before, key.state));
            }
            Live::KeyDeleted { .. } => self.load("key_deleted", "A key was deleted.".to_owned()),
            Live::Balance { balance } => self.balance_is(*balance),
            Live::PaymentState { state, .. } => self.load("payment_state", state_of_payment(*state).to_owned()),
            Live::Resync => self.load("resync", String::new()),
        }
    }

    pub fn balance_is(&mut self, balance: Balance) {
        if balance != self.balance {
            self.balance = balance;
            self.status.follow(&balance);
            self.tell(News::Balance);
        }
    }

    /// The first line of Home as it is now: a pause comes from the operators and has no event.
    pub fn status_is(&mut self, status: Status) {
        let status = StatusView::new(status, &self.balance);
        if status != self.status {
            self.status = status;
            self.tell(News::Status);
        }
    }

    /// The page has to be loaded again.
    pub fn load(&mut self, name: &'static str, words: String) {
        self.tell(News::Load(name, words));
    }

    /// What runs according to the database. Gives back what this board believed to run and does not any more.
    pub fn compare(&mut self, rows: Vec<RequestRow>) -> Vec<Id<Req>> {
        let now: HashSet<Id<Req>> = rows.iter().map(|row| row.id).collect();
        for row in rows.into_iter().rev() {
            self.began(row, false);
        }
        self.running.iter().map(|row| row.line.request.id).filter(|id| !now.contains(id)).collect()
    }

    /// Whether something runs, here or on another server.
    pub fn is_busy(&self) -> bool {
        !self.running.is_empty() || self.balance.running_requests > 0
    }

    /// Groups of refused requests as the database counts them.
    pub fn were_refused(&mut self, groups: Vec<RefusedGroup>) {
        // The oldest first: each new one goes to the top of the list.
        for group in groups.into_iter().rev() {
            let name = format!("{:?} {} {} {}", group.key_id, group.code, group.model, group.first_at.get());
            if self.refused.insert(name, group.times) != Some(group.times) {
                self.tell(News::Refused(Box::new(group)));
            }
        }
    }

    fn began(&mut self, request: RequestRow, waits: bool) {
        let id = request.id;
        if self.ended.contains(&id) || self.running.iter().any(|row| row.line.request.id == id) {
            return;
        }
        let row = self.row(request, waits);
        self.running.insert(0, row);
        self.is_stale = true;
        self.tell(News::Runs("admitted", id));
    }

    pub fn finished(&mut self, request: RequestRow, now: Ms) {
        let id = request.id;
        if self.ended.contains(&id) || request.state == RequestState::Running {
            return;
        }
        if self.ended.len() >= REMEMBERED {
            self.ended.pop_front();
        }
        self.ended.push_back(id);
        self.is_stale = true;
        self.longest = self.longest.max(request.total_ms.unwrap_or(0));
        if !matches!(request.state, RequestState::Failed | RequestState::Lost) {
            let ended = request.total_ms.map_or(now, |ms| Ms::new(request.at.get() + ms));
            self.status.last_answer_at = self.status.last_answer_at.max(Some(ended));
            // Something was answered, so the credit was enough.
            self.status.needed_idr_micro = None;
        }
        // It keeps its place until the page has been told, so that its strip has the right scale.
        let line = self.row(request, false).line;
        self.news.retain(|news| !matches!(news, News::Runs(_, known) if *known == id));
        self.tell(News::Settled(Box::new(line)));
        self.running.retain(|row| row.line.request.id != id);
        self.tell(News::Balance);
    }

    fn change(&mut self, name: &'static str, id: Id<Req>, act: impl FnOnce(&mut Running)) {
        let Some(at) = self.running.iter().position(|row| row.line.request.id == id) else { return };
        act(&mut self.running[at]);
        // Rows that the page has no room for are in the line below its list.
        if at < RUNNING {
            // Whoever hears the first event of a request later hears it under its first name.
            let known = |news: &News| matches!(news, News::Runs(_, known) if *known == id);
            if !self.news.iter().any(known) {
                self.tell(News::Runs(name, id));
            }
        }
    }

    fn tell(&mut self, news: News) {
        let is_row = matches!(news, News::Runs(..) | News::Settled(_) | News::Refused(_));
        if is_row && self.view == View::Whole {
            return;
        }
        let is_same = |known: &News| match (known, &news) {
            (News::Balance, News::Balance) | (News::Status, News::Status) => true,
            (News::Load(a, _), News::Load(b, _)) => a == b,
            _ => false,
        };
        self.news.retain(|known| !is_same(known));
        if self.news.len() >= MOST_NEWS {
            self.news = vec![News::Load("resync", String::new())];
        }
        self.news.push(news);
    }

    /// Requests have come in: a page that knows only its balance is loaded again.
    pub fn reload(&mut self) {
        if self.view == View::Whole {
            self.load("resync", String::new());
        }
    }

    pub fn has_news(&self) -> bool {
        !self.news.is_empty()
    }

    /// Everything the page has not been told yet, as events of the stream.
    pub fn events(&mut self, parts: &Parts, now: Ms) -> String {
        let mut out = String::new();
        for news in std::mem::take(&mut self.news) {
            match self.event(&news, parts, now) {
                Ok(Some((name, data))) => event(&mut out, name, &data),
                Ok(None) => {}
                Err(error) => tracing::error!(%error, "a part of a page could not be made for its live updates"),
            }
        }
        out
    }

    fn event(&self, news: &News, parts: &Parts, now: Ms) -> Result<Option<(&'static str, String)>, RenderError> {
        let holds = self.running.iter().take(RUNNING).map(|row| row.line.request.held_idr_micro);
        let largest = holds.max().unwrap_or(Micros::ZERO);
        Ok(Some(match news {
            News::Runs(name, id) => {
                let row = self.running.iter().find(|row| row.line.request.id == *id);
                let Some(r) = row else { return Ok(None) };
                (name, parts.make(now, "web/live/running.html", RunningPart { r, largest })?)
            }
            News::Settled(r) => {
                let largest = largest.max(r.request.held_idr_micro);
                (
                    "settled",
                    parts.make(now, "web/live/settled.html", SettledPart { r, largest, longest: self.longest })?,
                )
            }
            News::Refused(r) => ("refused", parts.make(now, "web/live/refused.html", RefusedPart { r })?),
            News::Balance => {
                let holds = self.running.iter().map(|row| row.line.request.held_idr_micro);
                let part = BalancePart {
                    balance_idr_micro: self.balance.balance_idr_micro,
                    held_idr_micro: self.balance.held_idr_micro,
                    running: self.balance.running_requests,
                    running_more: More::of(holds, RUNNING),
                    status: &self.status,
                };
                ("balance", parts.make(now, "web/live/balance.html", part)?)
            }
            News::Status => ("status", parts.make(now, "web/home/status.html", StatusPart { status: &self.status })?),
            News::Load(name, words) => (name, words.clone()),
        }))
    }
}

/// Writes one event. A browser drops one without data, so empty words are a space.
pub(super) fn event(out: &mut String, name: &str, data: &str) {
    out.push_str("event: ");
    out.push_str(name);
    out.push('\n');
    let data = if data.trim().is_empty() { " " } else { data };
    for line in data.split(['\n', '\r']).filter(|line| !line.is_empty()) {
        out.push_str("data: ");
        out.push_str(line);
        out.push('\n');
    }
    out.push('\n');
}

/// What people hear about a key. `before`: its state as this page knew it.
fn state_of_key(name: &str, before: Option<KeyState>, state: KeyState) -> String {
    let words = match state {
        _ if before == Some(state) => "was changed",
        // Its first request, which is told already.
        KeyState::Working if before == Some(KeyState::Unused) => return String::new(),
        KeyState::Blocked => "was stopped by us",
        KeyState::Paused => "is paused",
        KeyState::Expired => "has expired",
        KeyState::AtCap => "has stopped at its cap",
        KeyState::NearCap => "is near its cap",
        KeyState::Unused | KeyState::Working if before.is_none() => "is a new key",
        KeyState::Unused | KeyState::Working => "is allowed again",
    };
    format!("{name} {words}.")
}

const fn state_of_payment(state: OrderState) -> &'static str {
    match state {
        OrderState::Created | OrderState::Pending => "A payment waits for its money.",
        OrderState::Credited => "The payment has arrived and the credit is added.",
        OrderState::Expired => "A payment has run out of time.",
        OrderState::Cancelled => "A payment was cancelled.",
        OrderState::Failed => "A payment did not go through.",
        OrderState::NeedsReview => "A payment is being checked.",
        OrderState::Closed => "A payment was closed.",
        OrderState::Reversed => "A payment was taken back.",
    }
}
