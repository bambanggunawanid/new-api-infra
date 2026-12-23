//! Status and type of the shared error codes in each dialect. The codes themselves live in `blance_shapes::codes`.

use blance_shapes::Code;
use blance_shapes::codes::Retry;

use crate::Dialect;

/// The HTTP status. Never 502, 504 or 520 to 527: the edge would replace the answer by its own page.
pub(super) const fn status(code: Code, dialect: Dialect) -> u16 {
    code.http(matches!(dialect, Dialect::Messages))
}

/// The `type` of the error in this dialect.
pub(super) const fn kind(code: Code, dialect: Dialect) -> &'static str {
    match dialect {
        Dialect::Messages => code.info().anthropic,
        Dialect::Chat | Dialect::Responses => code.info().openai,
    }
}

/// Sending the same request again cannot help.
pub(super) fn is_final(code: Code) -> bool {
    code.info().retry == Retry::No
}

/// The SDKs may not try again by themselves for this status, so we ask them to.
pub(super) const fn wants_retry(code: Code) -> bool {
    matches!(code, Code::RequestTimeout | Code::CreditReserved)
}
