use std::time::Duration;

use blance_common::{Id, Key as KeyRef, Zone};
use blance_money::Micros;
use blance_shapes::{Balance, KeyKind, KeyState};

use super::{Demo, sample};
use crate::engine::{Command, Event};
use crate::model::{Session, SignIn};

impl Demo {
    /// Everything the server says first after a sign-in.
    pub(super) fn greet(&mut self, at: Duration) {
        self.at(at, Event::Online(true));
        self.at(at, Event::Session(Session::SignedIn { name: "Rina".to_owned() }));
        self.at(at, Event::Zone(Zone::jakarta()));
        self.at(at, Event::Models(sample::models()));
        self.refresh(at);
    }

    fn refresh(&mut self, at: Duration) {
        let own = self.own_key();
        self.at(at, Event::Keys { keys: self.keys.clone(), own: Some(own), usable: vec![own] });
        self.at(at, Event::Requests(self.requests.clone()));
        self.balance_now(at);
    }

    /// Balance and floor at a time.
    pub(super) fn balance_now(&mut self, at: Duration) {
        let held = self.held() + sample::HELD;
        let running = self.running() + sample::RUNNING;
        let balance = Balance {
            balance_idr_micro: self.balance,
            held_idr_micro: held,
            free_idr_micro: self.balance.minus_or_zero(held),
            running_requests: running,
        };
        self.at(at, Event::Balance(balance));
        self.at(at, Event::Floor(Box::new(sample::floor_with(self.balance, held, running))));
    }

    pub(super) fn own_key(&self) -> Id<KeyRef> {
        sample::own_key()
    }

    pub(super) fn account(&mut self, now: Duration, soon: Duration, command: Command) {
        match command {
            Command::SignIn { device: false } => {
                self.at(now, Event::SigningIn(Some(SignIn::Browser)));
                self.greet(now + Duration::from_secs(3));
            }
            Command::SignIn { device: true } => {
                let until = self.clock(now + Duration::from_secs(600));
                let (code, page) = ("KQ7M-2XWP".to_owned(), "blance.example/device".to_owned());
                self.at(now, Event::SigningIn(Some(SignIn::Code { code, page, until })));
            }
            Command::CancelSignIn => {
                self.out.clear();
                self.at(now, Event::SigningIn(None));
            }
            Command::SignOut => {
                self.signed_in = false;
                self.at(soon, Event::Session(Session::SignedOut));
            }
            Command::Refresh => self.refresh(now),
            Command::MakeKey { name, cap, period } => {
                self.made += 1;
                let tile = self.keys.iter().map(|k| k.tile + 1).max().unwrap_or(0);
                let key = sample::key(
                    &format!("key_DemoMade{:08}", self.made),
                    (&name, KeyKind::Normal, tile),
                    ("sk-blc-9Xw4", "Qe7T"),
                    (cap, period, Micros::ZERO),
                    KeyState::Unused,
                    self.clock(now),
                );
                self.keys.push(key.clone());
                let secret = "sk-blc-9Xw4demoOnlyNotARealKeyQe7T".to_owned();
                self.at(soon, Event::KeyMade { key: Box::new(key), secret: secret.into() });
            }
            Command::SetCap { key, cap } => self.change(soon, key, |k| {
                k.cap_idr_micro = cap;
                k.left_idr_micro = cap.minus_or_zero(k.spent_idr_micro);
            }),
            Command::Pause { key, paused } => {
                self.change(soon, key, |k| k.state = if paused { KeyState::Paused } else { KeyState::Working });
            }
            _ => {}
        }
    }

    fn change(&mut self, at: Duration, id: Id<KeyRef>, change: impl FnOnce(&mut blance_shapes::Key)) {
        let Some(key) = self.keys.iter_mut().find(|k| k.id == id) else { return };
        change(key);
        key.version += 1;
        if key.state != KeyState::Paused {
            let (spent, cap) = (key.spent_idr_micro.get(), key.cap_idr_micro.get());
            key.state = match () {
                () if spent >= cap => KeyState::AtCap,
                () if spent * 10 >= cap * 8 => KeyState::NearCap,
                () if spent == 0 => KeyState::Unused,
                () => KeyState::Working,
            };
        }
        let key = key.clone();
        self.at(at, Event::Key(Box::new(key)));
    }
}
