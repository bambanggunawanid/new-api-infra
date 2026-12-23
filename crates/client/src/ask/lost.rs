use std::fmt;
use std::time::Duration;

use blance_common::{Id, Key, Ms, Req};
use blance_shapes::{Code, Receipt, RequestRow, RequestState};

use crate::{Account, Error, Kind, Refused, RequestQuery};

/// How far the clocks of this computer and the server may differ when a request is looked for by its time.
const CLOCKS: Duration = Duration::from_secs(5 * 60);
/// Waits between two questions for a receipt. The server settles within a second after a connection ends, and within a
/// minute when it still has to hear the maker's numbers.
const WAITS: [u64; 7] = [1, 1, 2, 4, 8, 16, 30];

/// A question without a complete answer.
#[derive(Debug)]
pub struct Lost {
    pub model: String,
    /// By this computer's clock.
    pub sent_at: Ms,
    /// Known as soon as the server had answered.
    pub request: Option<Id<Req>>,
    pub why: Why,
}

/// How far a question came.
#[derive(Debug)]
pub enum Why {
    /// It never left this computer. Not charged.
    NotSent(Error),
    /// The server refused it before it began. Not charged.
    Refused(Error),
    /// The connection ended while the model was working. What was written is charged.
    Broken(Error),
    /// The server ended the answer with this error. What was written before may be charged.
    Stopped(Box<Refused>),
}

impl Lost {
    pub(super) const fn new(model: String, sent_at: Ms, request: Option<Id<Req>>, why: Why) -> Self {
        Self { model, sent_at, request, why }
    }

    /// A question from the history whose end was never written, so that [`cost_of`] can be asked about it.
    pub fn remembered(model: String, sent_at: Ms, request: Option<Id<Req>>) -> Self {
        Self::new(model, sent_at, request, Why::Broken(Error::Broken("the server".to_owned())))
    }

    /// It may have cost something, so it must not be sent again without the customer's wish. Ask [`cost_of`].
    pub const fn may_be_charged(&self) -> bool {
        matches!(self.why, Why::Broken(_) | Why::Stopped(_))
    }

    pub fn kind(&self) -> Kind {
        match &self.why {
            Why::NotSent(error) | Why::Refused(error) => error.kind(),
            Why::Broken(_) | Why::Stopped(_) => Kind::Network,
        }
    }

    /// The code, as [`Error::code`].
    pub fn code(&self) -> &str {
        match &self.why {
            Why::NotSent(error) | Why::Refused(error) | Why::Broken(error) => error.code(),
            Why::Stopped(refused) => &refused.code,
        }
    }

    pub fn hint(&self) -> Option<String> {
        match &self.why {
            Why::NotSent(error) | Why::Refused(error) => error.hint(),
            Why::Broken(_) => None,
            Why::Stopped(refused) => refused.known().map(|code| code.info().fix.to_owned()),
        }
    }

    /// The server's answer, for amounts and the like.
    pub fn refused(&self) -> Option<&Refused> {
        match &self.why {
            Why::NotSent(error) | Why::Refused(error) | Why::Broken(error) => error.refused(),
            Why::Stopped(refused) => Some(refused),
        }
    }

    /// The number to give to support.
    pub fn request_id(&self) -> Option<Id<Req>> {
        self.request.or_else(|| self.refused().and_then(|r| r.request_id))
    }
}

impl fmt::Display for Lost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.why {
            Why::NotSent(error) | Why::Refused(error) => fmt::Display::fmt(error, f),
            Why::Broken(error) => write!(f, "The answer was cut off. {error}"),
            Why::Stopped(refused) => write!(f, "The answer was cut off. {refused}"),
        }
    }
}

impl std::error::Error for Lost {}

/// What the server says about a question whose answer was lost.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cost {
    /// The request with its arithmetic.
    Known(Box<Receipt>),
    /// It never reached the server, or was refused. Nothing was charged.
    Nothing,
    /// It is still running after a minute. The page Requests will show it.
    StillRunning,
    /// It cannot be told which of several requests it was, or the server knows none. The page Requests shows all.
    Unknown,
}

/// Asks what a lost question cost. It waits until the server has settled it, a minute at most.
///
/// `key` is the key that paid. It is needed when the connection broke before the server had told the number of the request:
/// then the request is recognised by key, model and time, and only when exactly one fits. Requests that this [`crate::Http`]
/// knows are left out, so `account` should share it with the [`super::Models`] that asked.
///
/// # Errors
/// The account cannot be read, for example without a connection. Ask again later with the same values.
pub async fn cost_of(account: &Account, lost: &Lost, key: Option<Id<Key>>) -> Result<Cost, Error> {
    if !lost.may_be_charged() {
        return Ok(Cost::Nothing);
    }
    let mut request = lost.request;
    for wait in WAITS.iter().copied().map(Some).chain([None]) {
        if request.is_none() {
            request = match key {
                Some(key) => search(account, lost, key).await?,
                None => return Ok(Cost::Unknown),
            };
        }
        if let Some(id) = request {
            match account.receipt(id).await {
                Ok(receipt) if receipt.request.state != RequestState::Running => {
                    return Ok(Cost::Known(Box::new(receipt)));
                }
                // It may not be visible yet, during a deploy for example.
                Ok(_) => {}
                Err(error) if error.is(Code::NotFound) => {}
                Err(error) => return Err(error),
            }
        }
        match wait {
            Some(seconds) => account.pause(Duration::from_secs(seconds)).await,
            None => break,
        }
    }
    Ok(if request.is_some() { Cost::StillRunning } else { Cost::Unknown })
}

async fn search(account: &Account, lost: &Lost, key: Id<Key>) -> Result<Option<Id<Req>>, Error> {
    let page = account.requests(&RequestQuery { limit: Some(50), ..RequestQuery::default() }).await?;
    let unknown: Vec<RequestRow> = page.data.into_iter().filter(|row| !account.has_seen(row.id)).collect();
    Ok(only_match(&unknown, lost, key))
}

/// The one request that fits. With two, saying either would be a guess about money.
fn only_match(rows: &[RequestRow], lost: &Lost, key: Id<Key>) -> Option<Id<Req>> {
    let (from, to) = (lost.sent_at.minus(CLOCKS), lost.sent_at.plus(CLOCKS));
    let mut fitting = rows.iter().filter(|r| r.key_id == key && r.model == lost.model && r.at >= from && r.at <= to);
    let first = fitting.next()?;
    fitting.next().is_none().then_some(first.id)
}
