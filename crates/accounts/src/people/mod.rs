//! Sign-up, sign-in, second factor, sessions, addresses, mail, export and erasure.
//!
//! ```text
//! stranger ── sign_up ──► code by mail ──► finish_sign_up ─┐
//!          ── sign_in ──► (code of the app) ───────────────┼──► session ──► visit() on every page
//!          ── forgot  ──► link by mail ──► new password    ┘      └─ confirm() before dangerous steps
//! ```
//!
//! Pages are made elsewhere: every function here takes what was typed and gives back what to say and which cookies to set.
//! Nothing here tells a stranger whether an address has an account.

mod account;
mod address;
mod attempts;
pub(crate) mod breach;
mod browser;
mod closing;
mod confirm;
pub(crate) mod cookie;
mod enter;
pub(crate) mod events;
mod export;
pub(crate) mod factor;
pub(crate) mod forms;
pub(crate) mod hashing;
mod known;
pub(crate) mod lookup;
mod lost_codes;
mod mail;
mod mail_code;
mod newcomer;
mod password;
mod person;
mod privacy;
pub(crate) mod rules;
mod seats;
pub(crate) mod session;
mod sign_in;
mod sign_in_code;
mod sign_up;
pub(crate) mod stranger;
mod throttle;
mod totp;
pub(crate) mod turnstile;
mod visit;
mod waiting;

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use blance_common::{Ms, Stop};
use tokio::sync::oneshot;

use crate::{Accounts, Config};

pub use account::{AccountPage, Notices, Profile, ProfileError, Questions, SessionView, Ways};
pub use address::{EmailError, EmailWaiting};
pub use closing::{CloseError, Closed, Waits};
pub(crate) use closing::{begin_closing, erase_again, reopen};
pub use confirm::{ConfirmError, ConfirmWith};
pub use events::{SecurityEvent, words as event_words};
pub use export::ExportError;
pub use factor::{CodeSetup, FactorError, RecoveryCodes, Renewed};
pub use forms::{FormError, return_to};
pub use lost_codes::KEEP_PATH;
pub(crate) use lost_codes::{begin_code_removal, stop_code_removal};
pub use mail::{LetterState, MailState};
pub(crate) use password::first_password_link;
pub use password::{FORGOT_SAID, ForgotError, PasswordError, PasswordLink, ResetPage};
pub use privacy::PrivacyRequest;
pub use rules::{NameProblem, PASSWORD_LEAST, PASSWORD_MOST, PasswordProblem};
pub use sign_in::{SignIn, SignInError, SignedIn};
pub use sign_in_code::CodeError;
pub use sign_up::{SignUp, SignUpCodeError, SignUpDoor, SignUpError, SignUpField, SignUpWaiting};
pub use stranger::{Begun, Stranger};
pub use visit::AuthError;

/// What this part keeps in memory: permits for hashing, counters, clients for mail and checks.
pub(crate) struct People {
    pub hashing: hashing::Hashing,
    pub throttles: throttle::Throttles,
    /// Who has a password looked at right now.
    pub seats: seats::Seats,
    pub turnstile: Option<turnstile::Turnstile>,
    pub breach_list: Option<breach::BreachList>,
    pub mailing: mail::Mailing,
    /// Sessions that were used since the last time this was written down.
    pub seen: Mutex<HashMap<String, Ms>>,
    /// Work that goes on after an answer.
    after: Stop,
}

/// So many pieces of work may go on after their answers. With more, the answer waits for its own.
const MOST_AFTER: usize = 256;

impl Accounts {
    /// Runs a form to its end although the browser has gone away, because its answer is kept for the browser that comes
    /// again. `None`: it broke. [`Accounts::finish`] waits for it.
    pub async fn to_the_end<T: Send + 'static>(&self, work: impl Future<Output = T> + Send + 'static) -> Option<T> {
        self.people.to_the_end(work).await
    }
}

impl People {
    pub(crate) fn new(config: &Config) -> Self {
        let local = config.testing.may_be_local;
        let turnstile = config.turnstile.as_ref();
        Self {
            hashing: hashing::Hashing::new(),
            throttles: throttle::Throttles::new(),
            seats: seats::Seats::default(),
            turnstile: turnstile
                .map(|keys| turnstile::Turnstile::new(&keys.address, keys.secret.clone(), config.site.host(), local)),
            breach_list: config.breach_list.as_ref().map(|address| breach::BreachList::new(address, local)),
            mailing: mail::Mailing::new(config),
            seen: Mutex::default(),
            after: Stop::new(),
        }
    }

    /// Does something after the answer, so that nobody can measure whether it had to be done.
    async fn after<F: Future<Output = ()> + Send + 'static>(&self, work: F) {
        if self.after.running() < MOST_AFTER { self.after.spawn_to_the_end(work) } else { work.await }
    }

    /// Runs this to its end also when nobody waits for the result any more.
    async fn to_the_end<T: Send + 'static>(&self, work: impl Future<Output = T> + Send + 'static) -> Option<T> {
        if self.after.running() >= MOST_AFTER {
            return Some(work.await);
        }
        let (done, result) = oneshot::channel();
        self.after.spawn_to_the_end(async move {
            let _ = done.send(work.await);
        });
        result.await.ok()
    }

    /// Waits for what still goes on after answers.
    pub(crate) async fn finish(&self, most: Duration) -> bool {
        self.after.now();
        self.after.wait(most).await
    }
}
