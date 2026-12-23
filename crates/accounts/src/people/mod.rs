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
mod breach;
mod browser;
mod closing;
mod config;
mod confirm;
pub mod cookie;
pub mod countries;
mod enter;
mod events;
mod export;
mod factor;
pub mod forms;
mod grants;
pub(crate) mod hashing;
mod jobs;
mod known;
mod lookup;
mod lost_codes;
mod mail;
mod mail_code;
mod newcomer;
pub mod outgoing;
mod password;
mod person;
pub mod privacy;
pub(crate) mod rules;
mod seats;
mod session;
mod sign_in;
mod sign_in_code;
mod sign_up;
mod stranger;
mod throttle;
pub(crate) mod totp;
mod turnstile;
mod visit;
mod waiting;

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use blance_common::{Ms, Stop};

pub use account::{AccountPage, Notices, Profile, ProfileError, Questions, SessionView, Ways};
pub use address::{EmailError, EmailWaiting};
pub use closing::{CloseError, Closed, Waits};
#[allow(unused_imports, reason = "for the other half of the crate")]
pub(crate) use closing::{begin_closing, stop_everything};
pub use config::{Config, From, MailWay, SmtpServer, SmtpTls, Testing, TurnstileKeys};
pub use confirm::{ConfirmError, ConfirmWith};
#[allow(unused_imports, reason = "for the other half of the crate")]
pub(crate) use events::event;
pub use events::{SecurityEvent, words as event_words};
pub use export::ExportError;
pub use factor::{CodeSetup, FactorError, RecoveryCodes, Renewed};
pub use forms::FormError;
pub use lost_codes::KEEP_PATH;
pub use mail::{LetterState, MailState};
#[allow(unused_imports, reason = "for the other half of the crate")]
pub(crate) use newcomer::is_email_taken;
pub use password::{FORGOT_SAID, ForgotError, PasswordError, ResetPage};
pub use rules::{NameProblem, PASSWORD_LEAST, PASSWORD_MOST, PasswordProblem};
pub use session::EndReason;
pub use sign_in::{SignIn, SignInError, SignedIn};
pub use sign_in_code::CodeError;
pub use sign_up::{Field, SignUp, SignUpCodeError, SignUpDoor, SignUpError, SignUpWaiting};
pub use stranger::{Begun, Stranger};
pub use visit::AuthError;

/// What this half keeps in memory: permits for hashing, counters, clients for mail and checks.
pub(crate) struct People {
    pub config: Config,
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

impl People {
    pub(crate) fn new(config: Config) -> Self {
        let local = config.testing.may_be_local;
        let turnstile = config.turnstile.as_ref();
        Self {
            hashing: hashing::Hashing::new(),
            throttles: throttle::Throttles::new(),
            seats: seats::Seats::default(),
            turnstile: turnstile
                .map(|keys| turnstile::Turnstile::new(&keys.address, keys.secret.clone(), config.site.host(), local)),
            breach_list: config.breach_list.as_ref().map(|address| breach::BreachList::new(address, local)),
            mailing: mail::Mailing::new(&config),
            seen: Mutex::default(),
            after: Stop::new(),
            config,
        }
    }

    /// Does something after the answer, so that nobody can measure whether it had to be done.
    async fn after<F: Future<Output = ()> + Send + 'static>(&self, work: F) {
        if self.after.running() < MOST_AFTER { self.after.spawn_to_the_end(work) } else { work.await }
    }

    /// Waits for what still goes on after answers.
    async fn finish(&self, most: Duration) -> bool {
        self.after.now();
        self.after.wait(most).await
    }
}
