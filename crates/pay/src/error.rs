use std::time::Duration;

use blance_money::Micros;
use blance_shapes::Code;
use blance_store::StoreError;
use blance_store::ledger::LedgerError;

/// Why something about a payment or a code did not happen. [`PayError::code`] is stable; the text is for people.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PayError {
    /// The sentence of the code is all there is to say.
    #[error("{}", .0.info().says)]
    Plain(Code),
    #[error("The smallest amount is {}.", rupiah(*.0))]
    AmountTooLow(i64),
    #[error("The largest amount is {}.", rupiah(*.0))]
    AmountTooHigh(i64),
    /// PAR-083
    #[error(
        "This is over the daily limit of {}. Waiting and freshly cancelled payments count too. You can add up to {} now. Nothing was charged.",
        rupiah(*.most), rupiah(*.left)
    )]
    DailyLimit { most: i64, left: i64 },
    #[error("You have {0} unpaid payments. Pay or cancel one first.")]
    TooManyOpen(u32),
    #[error("Too many payments were started. Wait a few minutes and try again. Nothing was charged.")]
    RateLimited(Duration),
    #[error("Too many wrong codes. Wait an hour and try again.")]
    TooManyCodes(Duration),
    /// The form was sent before with something else in it, for example after going back and choosing another amount.
    #[error("This form was already used. Load the page again and start once more. Nothing was done.")]
    FormUsed,
    #[error("Payment not found.")]
    NotFound,
    #[error("That is more than is left of this payment's credit: {}.", blance_money::text::rupiah(*.0))]
    TooMuchToTake(Micros),
    #[error("Without a confirmed payment you may give {} more today. Ask an owner for more.", blance_money::text::rupiah(*.0))]
    StaffLimit(Micros),
    /// Codes are readable only once.
    #[error(
        "These codes were already made, and they are shown only once. If nobody has them, switch them off and make new ones."
    )]
    CodesShown,
    #[error("This code was used or changed in the meantime. Nothing was done.")]
    CodeChanged,
    /// The database. The cause is in the log, never in an answer.
    #[error("{}", Code::Busy.info().says)]
    Busy,
    #[error("Something went wrong on our side. Try again.")]
    Internal,
}

fn rupiah(whole: i64) -> String {
    blance_money::text::rupiah(Micros::rupiah(whole))
}

impl PayError {
    /// The stable name of what went wrong.
    pub const fn code(&self) -> Code {
        match self {
            Self::Plain(code) => *code,
            Self::AmountTooLow(_) => Code::AmountTooLow,
            Self::AmountTooHigh(_) | Self::TooMuchToTake(_) => Code::AmountTooHigh,
            Self::DailyLimit { .. } => Code::DailyLimit,
            Self::TooManyOpen(_) => Code::TooManyOpenOrders,
            Self::RateLimited(_) => Code::RateLimited,
            Self::TooManyCodes(_) => Code::TooManyAttempts,
            Self::FormUsed => Code::IdempotencyConflict,
            Self::NotFound => Code::NotFound,
            Self::StaffLimit(_) => Code::StaffDailyLimit,
            Self::CodesShown => Code::AlreadyCreated,
            Self::CodeChanged => Code::OrderChanged,
            Self::Busy => Code::Busy,
            Self::Internal => Code::Internal,
        }
    }

    /// The field of the form that the sentence belongs to (PAR-082). `None`: above the form.
    pub const fn field(&self) -> Option<&'static str> {
        Some(match self.code() {
            Code::MethodInvalid | Code::MethodUnavailable => "method",
            Code::AmountInvalid | Code::AmountTooLow | Code::AmountTooHigh | Code::DailyLimit => "amount",
            Code::StaffDailyLimit | Code::ReceivedUnknown => "decision",
            Code::ChannelRequired | Code::ChannelInvalid => "channel",
            Code::EmailRequired | Code::EmailInvalid => "email",
            Code::PhoneRequired | Code::PhoneInvalid => "phone",
            Code::CryptoNoticeRequired => "notice",
            Code::TopupCodeInvalid | Code::TooManyAttempts => "code",
            Code::NoteRequired => "note",
            Code::StepUpRequired => "step_up",
            Code::LedgerEntryInvalid => "linked",
            _ => return None,
        })
    }

    /// When it makes sense to try again: `retry-after`.
    pub const fn wait(&self) -> Option<Duration> {
        match self {
            Self::RateLimited(wait) | Self::TooManyCodes(wait) => Some(*wait),
            _ => None,
        }
    }
}

impl From<Code> for PayError {
    fn from(code: Code) -> Self {
        Self::Plain(code)
    }
}

impl From<StoreError> for PayError {
    fn from(error: StoreError) -> Self {
        tracing::error!(%error, "a payment could not be read or stored");
        match error {
            StoreError::Busy | StoreError::Closed => Self::Busy,
            _ => Self::Internal,
        }
    }
}

impl From<rusqlite::Error> for PayError {
    fn from(error: rusqlite::Error) -> Self {
        StoreError::from(error).into()
    }
}

impl From<LedgerError> for PayError {
    fn from(error: LedgerError) -> Self {
        match error {
            LedgerError::Store(error) => error.into(),
            LedgerError::TooLarge => Code::BalanceLimit.into(),
            LedgerError::NotFree { .. } => Code::NothingToReverse.into(),
            LedgerError::NotPositive => Code::AmountInvalid.into(),
            LedgerError::Conflict => Self::Internal,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // PAR-083
    #[test]
    fn every_error_has_its_code_field_and_a_plain_sentence() {
        let most = PayError::DailyLimit { most: 10_000_000, left: 250_000 };
        assert_eq!(
            most.to_string(),
            "This is over the daily limit of Rp 10.000.000. Waiting and freshly cancelled payments count too. You can add up to Rp 250.000 now. Nothing was charged."
        );
        assert_eq!((most.code(), most.field()), (Code::DailyLimit, Some("amount")));
        let minute = Duration::from_secs(60);
        for (error, code, field) in [
            (PayError::from(Code::EmailRequired), "email_required", Some("email")),
            (PayError::AmountTooLow(20_000), "amount_too_low", Some("amount")),
            (PayError::AmountTooHigh(5), "amount_too_high", Some("amount")),
            (PayError::TooManyOpen(3), "too_many_open_orders", None),
            (PayError::RateLimited(minute), "rate_limited", None),
            (PayError::TooManyCodes(minute), "too_many_attempts", Some("code")),
            (PayError::FormUsed, "idempotency_conflict", None),
            (PayError::NotFound, "not_found", None),
            (PayError::CodesShown, "already_created", None),
            (PayError::CodeChanged, "order_changed", None),
            (PayError::TooMuchToTake(Micros::rupiah(5)), "amount_too_high", Some("amount")),
            (PayError::StaffLimit(Micros::ZERO), "staff_daily_limit", Some("decision")),
            (StoreError::Busy.into(), "busy", None),
            (StoreError::NotFound("a table").into(), "internal_error", None),
            (LedgerError::TooLarge.into(), "balance_limit", None),
            (LedgerError::Conflict.into(), "internal_error", None),
            (LedgerError::NotPositive.into(), "amount_invalid", Some("amount")),
            (LedgerError::NotFree { free: Micros::ZERO }.into(), "nothing_to_reverse", None),
            (LedgerError::Store(StoreError::Closed).into(), "busy", None),
        ] {
            assert_eq!((error.code().as_str(), error.field()), (code, field), "{error}");
            let says = error.to_string();
            assert!(says.ends_with('.') && !says.contains('!') && !says.contains("table"), "{says}");
        }
        assert_eq!((PayError::RateLimited(minute).wait(), PayError::Busy.wait()), (Some(minute), None));
    }
}
