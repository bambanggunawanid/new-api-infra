use blance_common::{Id, Key as KeyRef, Ms, Zone};
use blance_money::Micros;
use blance_shapes::{Balance, Floor, Key, ModelCard, RequestRow, RequestState};

/// Whether this computer may use an account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Session {
    /// The engine is still looking for the stored sign-in.
    Unknown,
    /// First start, or signed out by the customer here.
    SignedOut,
    /// The customer removed this computer on the website.
    Ended,
    SignedIn {
        name: String,
    },
}

/// How far a sign-in is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignIn {
    /// The browser is open and the app waits for it.
    Browser,
    /// The customer types this code on another device.
    Code {
        code: String,
        page: String,
        until: Ms,
    },
    Failed(String),
}

/// What the server says about versions of this app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Update {
    pub latest: String,
    /// This app is older than the server accepts: it can read, but not send.
    pub needed: bool,
    pub page: String,
}

/// What the server said last about the account. Nothing here is counted by the app.
#[derive(Clone, Debug)]
pub struct Account {
    pub session: Session,
    pub sign_in: Option<SignIn>,
    /// The address of the website, without a slash at the end. Pages for money and approvals open there.
    pub site: Option<String>,
    pub zone: Zone,
    pub balance: Option<Balance>,
    pub floor: Option<Floor>,
    pub keys: Vec<Key>,
    /// The key this app got at sign-in.
    pub own_key: Option<Id<KeyRef>>,
    /// Keys whose secret this computer has, so the app can spend with them.
    pub usable: Vec<Id<KeyRef>>,
    pub requests: Vec<RequestRow>,
    pub models: Vec<ModelCard>,
    pub update: Option<Update>,
}

impl Default for Account {
    fn default() -> Self {
        Self {
            session: Session::Unknown,
            sign_in: None,
            site: None,
            zone: Zone::jakarta(),
            balance: None,
            floor: None,
            keys: Vec::new(),
            own_key: None,
            usable: Vec::new(),
            requests: Vec::new(),
            models: Vec::new(),
            update: None,
        }
    }
}

impl Account {
    /// How many finished requests the app remembers for Home.
    pub const REQUESTS: usize = 30;

    /// Somebody is signed in.
    pub fn signed_in(&self) -> bool {
        matches!(self.session, Session::SignedIn { .. })
    }

    /// Finds a key.
    pub fn key(&self, id: Id<KeyRef>) -> Option<&Key> {
        self.keys.iter().find(|k| k.id == id)
    }

    /// Finds a model by its id.
    pub fn model(&self, id: &str) -> Option<&ModelCard> {
        self.models.iter().find(|m| m.id == id)
    }

    /// The balance is under one day of the present pace, or under Rp 5.000 while there is no pace.
    pub fn is_low(&self) -> bool {
        const LITTLE: Micros = Micros::rupiah(5_000);
        let Some(balance) = self.balance else { return false };
        let pace = self.floor.as_ref().map_or(Micros::ZERO, |f| f.pace_idr_micro);
        balance.balance_idr_micro < if pace.is_positive() { pace } else { LITTLE }
    }

    /// Puts a request into the list, newest first, or replaces what was known about it.
    pub(super) fn put_request(&mut self, row: RequestRow) {
        match self.requests.iter_mut().find(|r| r.id == row.id) {
            // A finished request never runs again, whatever order the events arrive in.
            Some(old) if old.state != RequestState::Running && row.state == RequestState::Running => {}
            Some(old) => *old = row,
            None => self.requests.push(row),
        }
        self.requests.sort_by_key(|r| std::cmp::Reverse(r.at));
        self.requests.truncate(Self::REQUESTS);
    }

    /// Puts a key into the list or replaces an older version of it.
    pub(super) fn put_key(&mut self, key: Key) {
        match self.keys.iter_mut().find(|k| k.id == key.id) {
            Some(old) if old.version > key.version => {}
            Some(old) => *old = key,
            None => self.keys.push(key),
        }
    }
}
