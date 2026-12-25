use std::time::Duration;

use blance_common::{Id, Key};
use blance_shapes::{Code, Scope};
use blance_store::StoreError;
use blance_store::ledger::LedgerError;
use blance_store::settings::SettingError;

use crate::people::hashing::Busy;
use crate::people::{NameProblem, PasswordError};
use crate::text::minutes;

/// One field of a form or a body that is not right.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    /// The name in the shape: `name`, `cap`, `models`, `addresses`, `expires_at` …
    pub name: &'static str,
    pub says: String,
}

impl Field {
    /// `says` is a whole sentence for the person who typed it.
    pub fn new(name: &'static str, says: impl Into<String>) -> Self {
        Self { name, says: says.into() }
    }
}

/// Why a customer's wish about keys, programs or Telegram was not done. Nothing was changed.
#[derive(Clone, Debug, thiserror::Error)]
pub enum KeyError {
    /// There is no such thing in this account. The same answer for a thing of somebody else.
    #[error("There is nothing with this id in your account.")]
    NotFound,
    /// The session, the device or the token ended while this call was under way.
    #[error("You are signed out.")]
    SignedOut,
    /// The page asks for the password or a code inside the same form, then the same call works.
    #[error("Confirm that it is you.")]
    ConfirmFirst,
    /// A token asked for more than it may give itself. The page of the website does it.
    #[error("This has to be confirmed on the website.")]
    ConfirmInBrowser(Option<Id<Key>>),
    #[error("This token does not have the scope {}.", .0.as_str())]
    ScopeMissing(Scope),
    #[error("{}", .0.first().map_or("Something in this form is not right.", |f| f.says.as_str()))]
    Wrong(Vec<Field>),
    #[error("Every key needs a cap.")]
    CapRequired,
    #[error("This account has {most} keys, the largest number. Delete one that is not used any more.")]
    TooManyKeys { most: u32 },
    /// Devices, tokens, Telegram users: things with a small fixed limit.
    #[error("{0}")]
    TooMany(&'static str),
    #[error("This key was changed in the meantime. Load it again.")]
    VersionConflict,
    #[error("This Idempotency-Key was already used for another request.")]
    IdempotencyConflict,
    /// The same form or `Idempotency-Key` made this key more than 10 minutes ago, so its secret is not shown any more.
    #[error("This was already created. The key is shown only for 10 minutes.")]
    AlreadyCreated(Option<Id<Key>>),
    #[error("This key was stopped by our team. Contact support.")]
    StoppedByUs,
    #[error("This account is on hold. Contact support.")]
    OnHold,
    #[error("Too many attempts. Try again in {}.", minutes(*.0))]
    Wait(Duration),
    /// The operators have not switched this on, or have switched it off.
    #[error("{0}")]
    NotOffered(&'static str),
    #[error("Something went wrong on our side. Try again.")]
    Store(#[from] StoreError),
}

impl KeyError {
    /// The code for `/api/v1`.
    pub const fn code(&self) -> Code {
        match self {
            Self::NotFound => Code::NotFound,
            Self::SignedOut => Code::TokenInvalid,
            Self::ConfirmFirst | Self::ConfirmInBrowser(_) => Code::ConfirmInBrowser,
            Self::ScopeMissing(_) => Code::ScopeMissing,
            Self::Wrong(_) | Self::TooMany(_) | Self::NotOffered(_) => Code::InvalidRequest,
            Self::CapRequired => Code::CapRequired,
            Self::TooManyKeys { .. } => Code::TooManyKeys,
            Self::VersionConflict => Code::VersionConflict,
            Self::IdempotencyConflict => Code::IdempotencyConflict,
            Self::AlreadyCreated(_) => Code::AlreadyCreated,
            Self::StoppedByUs => Code::KeyBlocked,
            Self::OnHold => Code::AccountOnHold,
            Self::Wait(_) => Code::TooManyAttempts,
            Self::Store(StoreError::Busy | StoreError::Closed) => Code::Busy,
            Self::Store(_) => Code::Internal,
        }
    }

    pub(crate) fn wrong(name: &'static str, says: impl Into<String>) -> Self {
        Self::Wrong(vec![Field::new(name, says)])
    }
}

/// Why an operator's action was not done. Nothing was changed, except that a wrong code was counted.
#[derive(Clone, Debug, thiserror::Error)]
pub enum OpsError {
    #[error("{0} was not found.")]
    NotFound(&'static str),
    #[error("Only an owner can do this.")]
    OwnerOnly,
    /// The operator was switched off, or the session has ended.
    #[error("You are signed out.")]
    SignedOut,
    #[error("This needs a code from your authenticator app.")]
    CodeNeeded,
    #[error("This code is not right, or it was used already. Wait for the next one.")]
    WrongCode,
    /// After a hundred wrong codes in a row. A recovery code still signs in; for everything else another owner or the host
    /// removes the second factor.
    #[error("Codes from the app no longer work here, because too many were wrong. Use a recovery code.")]
    OnlyRecovery,
    #[error("Too many attempts. Try again in {}.", minutes(*.0))]
    Wait(Duration),
    /// Somebody else has changed the same thing since the page was opened.
    #[error("This was changed in the meantime. Load the page again.")]
    Changed,
    #[error("{}", .0.first().map_or("Something in this form is not right.", |f| f.says.as_str()))]
    Wrong(Vec<Field>),
    #[error("Write a note of at least 3 characters.")]
    NoteNeeded,
    /// A rule of the house; the sentence says which.
    #[error("{0}")]
    Refused(String),
    #[error("The database could not do this. The log says why.")]
    Store(#[from] StoreError),
}

impl OpsError {
    pub(crate) fn wrong(name: &'static str, says: impl Into<String>) -> Self {
        Self::Wrong(vec![Field::new(name, says)])
    }

    pub(crate) fn refused(says: impl Into<String>) -> Self {
        Self::Refused(says.into())
    }
}

impl From<Busy> for OpsError {
    fn from(_: Busy) -> Self {
        Self::refused("Sign-in is busy. Try again in a moment.")
    }
}

impl From<NameProblem> for Field {
    fn from(problem: NameProblem) -> Self {
        Self::new("username", problem.to_string())
    }
}

impl From<PasswordError> for OpsError {
    fn from(error: PasswordError) -> Self {
        match error {
            PasswordError::Rule(problem) => Self::wrong("password", problem.to_string()),
            PasswordError::Busy => Busy.into(),
            PasswordError::Store(error) => Self::Store(error),
            other => Self::refused(other.to_string()),
        }
    }
}

impl From<LedgerError> for OpsError {
    fn from(error: LedgerError) -> Self {
        match error {
            LedgerError::NotPositive => Self::wrong("amount", "Enter an amount above zero."),
            LedgerError::TooLarge => Self::refused("The balance would be above Rp 1.000.000.000."),
            LedgerError::NotFree { free } => Self::refused(format!(
                "Only {} can be taken now. Running requests hold the rest.",
                blance_money::text::rupiah(free)
            )),
            LedgerError::Conflict => Self::refused("This form was already used for another account or amount."),
            LedgerError::Store(error) => Self::Store(error),
        }
    }
}

impl From<SettingError> for OpsError {
    fn from(error: SettingError) -> Self {
        match error {
            SettingError::Store(error) => Self::Store(error),
            SettingError::Unknown(_) => Self::NotFound("The setting"),
            SettingError::Wrong { why, .. } => {
                let mut why = why;
                if let Some(first) = why.get(..1).map(str::to_uppercase) {
                    why.replace_range(..1, &first);
                }
                Self::wrong("value", format!("{why}."))
            }
        }
    }
}

macro_rules! from_the_database {
    ($($name:ident),*) => {$(
        impl From<rusqlite::Error> for $name {
            fn from(error: rusqlite::Error) -> Self {
                Self::Store(error.into())
            }
        }
    )*};
}
from_the_database!(KeyError, OpsError);

#[cfg(test)]
mod tests {
    use blance_money::Micros;

    use super::*;

    #[test]
    fn a_waiting_time_is_said_in_minutes() {
        assert_eq!(OpsError::Wait(Duration::from_secs(720)).to_string(), "Too many attempts. Try again in 12 minutes.");
    }

    #[test]
    fn what_goes_wrong_inside_is_never_told() {
        let inside = KeyError::from(StoreError::Unreadable("api_keys.models".to_owned()));
        assert!(!inside.to_string().contains("api_keys"));
        assert_eq!(inside.code(), Code::Internal);
        assert_eq!(KeyError::from(StoreError::Busy).code(), Code::Busy);
        assert_eq!(KeyError::ConfirmInBrowser(None).code().info().http, 403);
    }

    #[test]
    fn refusals_of_the_ledger_and_the_settings_become_sentences() {
        let error = OpsError::from(LedgerError::NotFree { free: Micros::rupiah(2_500) });
        assert_eq!(error.to_string(), "Only Rp 2.500 can be taken now. Running requests hold the rest.");
        let error = SettingError::Wrong { key: "pay.minutes", why: "write minutes from 5 to 1.440".to_owned() };
        assert_eq!(OpsError::from(error).to_string(), "Write minutes from 5 to 1.440.");
    }
}
