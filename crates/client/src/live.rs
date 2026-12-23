use std::time::Duration;

use blance_shapes::Live;
use blance_wire::sse::{Event, Reader};
use reqwest::Response;
use reqwest::header::ACCEPT;
use serde_json::{Map, Value};
use tokio::time::{Instant, timeout, timeout_at};

use crate::Error;
use crate::http::{Call, Caller, decode, header, trouble};
use crate::pause::growing;

/// An event is a request, a key or a balance. A megabyte holds a key with all its limits many times.
const LARGEST_EVENT: usize = 1024 * 1024;
/// The first wait after a broken connection.
const FIRST_WAIT: Duration = Duration::from_millis(500);
const LONGEST_WAIT: Duration = Duration::from_secs(60);

/// What the live stream gives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LiveItem {
    /// Connected, the first time or again. Events may have been missed: load what is shown.
    Connected,
    Event(Box<Live>),
    /// The connection is gone and is made again after this time. Nothing has to be done.
    Waiting(Duration),
}

/// `GET /api/v1/live`, which never ends by itself: the server closes it every 30 minutes and before a deploy.
///
/// It uses no memory for events that nobody takes: what is not read stays in the connection, and the server then drops
/// events and sends `resync`.
pub struct LiveStream {
    caller: Caller,
    connection: Option<Connection>,
    /// Attempts since the last event or comment.
    failures: u32,
    /// The server's own wish, in milliseconds.
    retry: Option<u64>,
    wait_first: Option<Duration>,
}

struct Connection {
    response: Response,
    reader: Reader,
    /// Something arrived on it, so the way to the server works.
    alive: bool,
}

impl LiveStream {
    pub(crate) const fn new(caller: Caller) -> Self {
        Self { caller, connection: None, failures: 0, retry: None, wait_first: None }
    }

    /// The next event. Dropping the future loses nothing.
    ///
    /// # Errors
    /// Only what trying again cannot repair: the sign-in was ended, or this token may not listen.
    pub async fn next(&mut self) -> Result<LiveItem, Error> {
        if self.connection.is_some() {
            return Ok(match self.read().await {
                Some(event) => LiveItem::Event(Box::new(event)),
                None => self.lost(),
            });
        }
        if let Some(wait) = self.wait_first {
            self.caller.http.pause(wait).await;
            self.wait_first = None;
        }
        let error = match self.connect().await {
            Ok(connection) => {
                self.connection = Some(connection);
                return Ok(LiveItem::Connected);
            }
            Err(error) => error,
        };
        let hopeless = match &error {
            Error::Refused(refused) => !refused.can_retry(),
            Error::Moved { .. } | Error::Unexpected { .. } => true,
            _ => false,
        };
        if hopeless {
            return Err(error);
        }
        let asked = error.refused().and_then(|r| r.retry_after).map(Duration::from_secs);
        Ok(match (self.lost(), asked) {
            (LiveItem::Waiting(own), Some(asked)) => {
                let wait = asked.min(LONGEST_WAIT).max(own);
                self.wait_first = Some(wait);
                LiveItem::Waiting(wait)
            }
            (item, _) => item,
        })
    }

    fn lost(&mut self) -> LiveItem {
        // A connection that worked and was closed is the usual end after 30 minutes: come back soon.
        if self.connection.take().is_some_and(|c| c.alive) {
            self.failures = 0;
        }
        let first = self.retry.map_or(FIRST_WAIT, |ms| Duration::from_millis(ms.min(30_000)).max(FIRST_WAIT / 2));
        let wait = growing(first, self.failures, LONGEST_WAIT);
        self.failures = self.failures.saturating_add(1);
        self.wait_first = Some(wait);
        LiveItem::Waiting(wait)
    }

    async fn connect(&self) -> Result<Connection, Error> {
        let until = Instant::now() + self.caller.http.limits().answer;
        let request = self.caller.request(&Call::get("/api/v1/live")).header(ACCEPT, "text/event-stream");
        let response = timeout_at(until, request.send())
            .await
            .map_err(|_| Error::Timeout(self.caller.base.host().to_owned()))?
            .map_err(|error| trouble(&error, &self.caller.base))?;
        let response = self.caller.good(response, until).await?;
        if !is_event_stream(&response) {
            return Err(Error::Unexpected {
                host: self.caller.base.host().to_owned(),
                what: "it is not a stream of events",
            });
        }
        Ok(Connection { response, reader: Reader::new(LARGEST_EVENT), alive: false })
    }

    /// The next event of this connection, `None` when it is over. Everything that is kept lives in `self`.
    async fn read(&mut self) -> Option<Live> {
        let silence = self.caller.http.limits().live_silence;
        let connection = self.connection.as_mut()?;
        loop {
            while let Some(event) = connection.reader.next() {
                if let Some(event) = understand(&event, &self.caller) {
                    return Some(event);
                }
            }
            self.retry = connection.reader.retry().or(self.retry);
            let piece = timeout(silence, connection.response.chunk()).await.ok()?.ok()??;
            connection.alive = true;
            connection.reader.push(&piece);
        }
    }
}

/// Reads one event. Events of a newer server are passed over.
fn understand(event: &Event, caller: &Caller) -> Option<Live> {
    if event.too_large {
        // Something was missed, and what it was is not known.
        return Some(Live::Resync);
    }
    let mut fields: Map<String, Value> =
        if event.data.is_empty() { Map::new() } else { serde_json::from_str(&event.data).ok()? };
    // The name stands in the `event:` line; the fields alone are the data.
    if !fields.contains_key("event") {
        fields.insert("event".to_owned(), Value::from(event.name.as_str()));
    }
    decode(&serde_json::to_vec(&fields).ok()?, &caller.base).ok()
}

pub(crate) fn is_event_stream(response: &Response) -> bool {
    header(response.headers(), "content-type").is_some_and(|kind| kind.trim_start().starts_with("text/event-stream"))
}
