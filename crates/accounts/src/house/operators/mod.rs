//! The people who run the service (accounts.md 7, 35-security.md 8): invited, signed in with a second factor always, and
//! asked for a fresh code before everything dangerous.

mod act;
pub(crate) mod hashing;
mod invite;
mod manage;
mod own;
mod peer;
mod session;
mod sign_in;
mod totp;

pub(crate) use act::{Acting, Told, needed_note};
pub use act::{By, step_up};
pub use invite::{Invitation, Invite, NewSecond};
pub use manage::OperatorView;
pub use own::OpsSessionView;
pub use peer::OpsPeer;
pub use session::check_ops_form;
pub use sign_in::{OpsSignIn, SignedIn, Ticket};

/// `__Host-ops`: the session of an operator.
pub const OPS_COOKIE: &str = "__Host-ops";
/// `__Host-pre`: a sign-in that is not finished yet.
pub const PRE_COOKIE: &str = "__Host-pre";
