//! Requests, their sums and what was refused, for one customer or for all of them.
//!
//! Three tables tell it. `requests` has every request that began. `usage_hours` has the sums of those that ended, by hour,
//! key, model and provider. `refusals` counts what was refused before it began. A sum never reads the requests that went
//! well, because there are too many: what is asked about them is the hourly total less those that ended in another way,
//! which are few and have an index of their own.

mod refused;
mod rows;
mod sums;

use blance_common::{KeyId, ModelId, ProviderId, UserId};
use blance_shapes::RequestState;
use blance_store::facts::BROUGHT_NOTHING;
use serde::{Deserialize, Serialize};

pub use refused::RefusedGroup;
pub(crate) use refused::{refused, refused_one};
pub(crate) use rows::{Shape, rows, running};
pub use sums::Cause;
pub(crate) use sums::{ByHour, SUMS, by_key, causes, explain, finished, hourly, hourly_of, sum_up, usage};

use crate::days::Span;
use crate::sql::Where;

/// Which requests somebody wants to see, by how they ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StateFilter {
    Running,
    Ok,
    /// Cut off by the provider.
    Cut,
    /// The customer disconnected.
    Left,
    Stopped,
    /// Everything that brought nothing and cost nothing: failed at the provider, lost with our server, stopped free with
    /// an error, or refused.
    Failed,
    /// Not charged after our own crash.
    Lost,
    /// Refused before it began.
    Refused,
}

impl StateFilter {
    pub const ALL: [Self; 8] =
        [Self::Running, Self::Ok, Self::Cut, Self::Left, Self::Stopped, Self::Failed, Self::Lost, Self::Refused];

    /// The word in an address: `state=failed`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Ok => "ok",
            Self::Cut => "cut",
            Self::Left => "left",
            Self::Stopped => "stopped",
            Self::Failed => "failed",
            Self::Lost => "lost",
            Self::Refused => "refused",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|state| state.as_str() == text)
    }
}

/// The code of a request. One that failed without any was lost with our own server; one that the customer left or that
/// was cut off needs none.
const CODE: &str = "coalesce(r.error_code, CASE WHEN r.state IN ('failed', 'lost') THEN 'internal_error' END)";
/// The condition of the two partial indexes, word for word: only then the database uses them.
pub(crate) const ODD: &str = "r.state NOT IN ('running', 'ok')";

/// What is asked, with the row numbers of everything it names.
#[derive(Clone, Debug)]
pub(crate) struct Query {
    /// `None`: all customers. Only for operators.
    pub user: Option<UserId>,
    pub key: Option<KeyId>,
    pub model: Option<(ModelId, String)>,
    pub provider: Option<ProviderId>,
    pub state: Option<StateFilter>,
    /// The code of a failure or a refusal.
    pub cause: Option<String>,
    pub span: Span,
    /// Only what has ended: what runs stands above the list.
    pub ended: bool,
}

/// Where the requests of a query are found.
pub(crate) enum Source {
    /// Finished and running ones together.
    All,
    Running,
    Ok,
    /// Those that ended in another way than `ok`.
    Odd(Odd),
    /// No request can match.
    Nothing,
}

/// Which of the requests that ended in another way than `ok`.
#[derive(Clone, Copy)]
pub(crate) enum Odd {
    Every,
    /// Those that brought nothing, as the hourly totals count them. Causes are counted and listed among these.
    Failed,
    State(RequestState),
}

impl Query {
    pub fn new(user: Option<UserId>, span: Span) -> Self {
        Self { user, key: None, model: None, provider: None, state: None, cause: None, span, ended: false }
    }

    pub fn source(&self) -> Source {
        match (self.state, &self.cause) {
            (None, None) => Source::All,
            // A cause is why something brought nothing.
            (None, Some(_)) | (Some(StateFilter::Failed), _) => Source::Odd(Odd::Failed),
            (Some(StateFilter::Running), None) => Source::Running,
            (Some(StateFilter::Ok), None) => Source::Ok,
            (Some(StateFilter::Running | StateFilter::Ok | StateFilter::Refused), _) => Source::Nothing,
            (Some(StateFilter::Cut), _) => Source::Odd(Odd::State(RequestState::Cut)),
            (Some(StateFilter::Left), _) => Source::Odd(Odd::State(RequestState::Left)),
            (Some(StateFilter::Stopped), _) => Source::Odd(Odd::State(RequestState::Stopped)),
            (Some(StateFilter::Lost), _) => Source::Odd(Odd::State(RequestState::Lost)),
        }
    }

    /// Whether refused requests belong to the answer. They have no provider.
    pub fn wants_refused(&self) -> bool {
        self.provider.is_none() && matches!(self.state, None | Some(StateFilter::Failed | StateFilter::Refused))
    }

    /// `usage_hours h`. An account may have a thousand keys: the hours of one of them have an index of their own.
    pub const fn hours(&self) -> &'static str {
        if self.key.is_some() { "usage_hours h INDEXED BY usage_hours_key" } else { "usage_hours h" }
    }

    /// Conditions on `usage_hours h`.
    pub fn of_hours(&self) -> Where {
        let mut conditions = Where::default();
        conditions
            .maybe("h.user_id = ?", self.user)
            .and("h.hour >= ?", self.span.from)
            .and("h.hour < ?", self.span.to)
            .maybe("h.key_id = ?", self.key)
            .maybe("h.model_id = ?", self.model.as_ref().map(|m| m.0))
            .maybe("h.provider_id = ?", self.provider);
        conditions
    }

    /// Conditions on `requests r`: who and what, without when and how it ended.
    fn of_requests(&self) -> Where {
        let mut conditions = Where::default();
        conditions
            .maybe("r.user_id = ?", self.user)
            .maybe("r.key_id = ?", self.key)
            .maybe("r.model_id = ?", self.model.as_ref().map(|m| m.0))
            .maybe("r.provider_id = ?", self.provider);
        if self.ended {
            conditions.fixed("r.state <> 'running'");
        }
        conditions
    }

    /// Conditions on `requests r` that ended in another way than `ok`, for the partial indexes.
    fn of_odd(&self, which: Odd) -> Where {
        let mut conditions = self.of_requests();
        conditions.fixed(ODD);
        match which {
            Odd::Every => {}
            Odd::Failed => _ = conditions.fixed(BROUGHT_NOTHING),
            Odd::State(state) => _ = conditions.fixed(&format!("r.state = '{}'", state.as_str())),
        }
        conditions.maybe(&format!("{CODE} = ?"), self.cause.as_ref());
        conditions
    }

    /// The index for requests that ended in another way than `ok`.
    fn odd_index(&self) -> &'static str {
        if self.user.is_some() { "requests_odd_user" } else { "requests_odd_time" }
    }

    /// Conditions on `refusals f`.
    pub fn of_refusals(&self) -> Where {
        let mut conditions = Where::default();
        conditions
            .maybe("f.user_id = ?", self.user)
            .and("f.hour >= ?", self.span.from)
            .and("f.hour < ?", self.span.to)
            .maybe("f.key_id = ?", self.key)
            .maybe("f.model = ?", self.model.as_ref().map(|m| &m.1))
            .maybe("f.code = ?", self.cause.as_ref());
        conditions
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_of_an_address_read_back() {
        for state in StateFilter::ALL {
            assert_eq!(StateFilter::parse(state.as_str()), Some(state));
            assert_eq!(serde_json::to_string(&state).unwrap(), format!("\"{}\"", state.as_str()));
        }
        assert_eq!(StateFilter::parse("broken"), None);
    }
}
