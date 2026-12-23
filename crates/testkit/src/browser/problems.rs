use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use chromiumoxide::cdp::browser_protocol::log::{EventEntryAdded, LogEntryLevel};
use chromiumoxide::cdp::browser_protocol::network::{
    EventLoadingFailed, EventRequestWillBeSent, EventResponseReceived, ResourceType,
};
use chromiumoxide::cdp::browser_protocol::page::{EventJavascriptDialogOpening, HandleJavaScriptDialogParams};
use chromiumoxide::cdp::js_protocol::runtime::{
    ConsoleApiCalledType, EventConsoleApiCalled, EventExceptionThrown, RemoteObject,
};
use chromiumoxide::error::CdpError;
use futures_util::stream::{BoxStream, SelectAll};
use futures_util::{Stream, StreamExt as _};
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

/// More problems than this are not kept.
const MOST: usize = 1_000;
const MOST_REQUESTS: usize = 10_000;
pub(super) const EMPTY_ERROR_PAGE: &str = "net::ERR_HTTP_RESPONSE_CODE_FAILURE";

/// Something on a page that a visitor or an engineer would call wrong.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// An error or failed assertion in the console, or an error Chromium itself reports.
    Console(String),
    /// A script stopped with an error that nobody caught.
    Exception(String),
    /// The content security policy kept something out.
    Policy(String),
    /// A request that got no answer, or one with a status of 400 or more.
    Request {
        /// The address.
        url: String,
        /// The status, or 0.
        status: i64,
        /// The reason when there was no answer.
        reason: String,
    },
    /// An `alert`, `confirm` or `prompt`. It is always answered with OK.
    Dialog(String),
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Console(text) => write!(f, "console: {text}"),
            Self::Exception(text) => write!(f, "script error: {text}"),
            Self::Policy(text) => write!(f, "content security policy: {text}"),
            Self::Request { url, status: 0, reason } => write!(f, "request failed: {url} ({reason})"),
            Self::Request { url, status, .. } => write!(f, "request answered {status}: {url}"),
            Self::Dialog(text) => write!(f, "dialog: {text}"),
        }
    }
}

enum Seen {
    Problem(Problem),
    Asked(String, String),
    Answered {
        id: String,
        url: String,
        status: i64,
        is_page: bool,
    },
    /// Without a reason: the page itself broke it off.
    Lost {
        id: String,
        reason: Option<String>,
    },
    Dialog(String),
}

/// What was noted since the last question, and the status of the page itself.
#[derive(Debug, Default)]
pub(super) struct Notes {
    pub(super) problems: Vec<Problem>,
    pub(super) status: Option<u16>,
}

/// Asks for the notes. They are given when every request of the page has its answer, or after [`MOST_PATIENCE`].
pub(super) struct Question {
    pub(super) forget: bool,
    pub(super) answer: oneshot::Sender<Notes>,
}

/// A page may have a request on purpose that is never answered; nobody waits longer than this for one.
const MOST_PATIENCE: Duration = Duration::from_secs(1);

/// Listens to everything a page reports.
pub(super) struct Listener {
    events: SelectAll<BoxStream<'static, Option<Seen>>>,
    page: chromiumoxide::Page,
}

fn values(args: &[RemoteObject]) -> String {
    let one = |arg: &RemoteObject| match &arg.value {
        Some(serde_json::Value::String(text)) => text.clone(),
        Some(value) => value.to_string(),
        None => arg.description.clone().unwrap_or_default(),
    };
    args.iter().map(one).collect::<Vec<_>>().join(" ")
}

fn console(event: &EventConsoleApiCalled) -> Option<Seen> {
    let bad = matches!(event.r#type, ConsoleApiCalledType::Error | ConsoleApiCalledType::Assert);
    bad.then(|| Seen::Problem(Problem::Console(values(&event.args))))
}

/// What Chromium says when a busy machine shows the next page before its crossfade could begin (`@view-transition` in the
/// style sheet). It then shows the page without one. No script of the page has a part in it.
const NO_CROSSFADE: &str = "InvalidStateError: Transition was aborted because of invalid state.";

fn is_from_the_page(text: &str) -> bool {
    !text.starts_with(NO_CROSSFADE)
}

fn exception(event: &EventExceptionThrown) -> Option<Seen> {
    let details = &event.exception_details;
    let text = details.exception.as_ref().and_then(|e| e.description.clone()).unwrap_or_else(|| details.text.clone());
    is_from_the_page(&text).then_some(Seen::Problem(Problem::Exception(text)))
}

fn entry(event: &EventEntryAdded) -> Option<Seen> {
    let entry = &event.entry;
    if entry.text.contains("Content Security Policy") {
        return Some(Seen::Problem(Problem::Policy(entry.text.clone())));
    }
    // Failed requests are noted from the network itself, with their status.
    let network = entry.network_request_id.is_some() || entry.text.starts_with("Failed to load resource");
    (entry.level == LogEntryLevel::Error && !network).then(|| Seen::Problem(Problem::Console(entry.text.clone())))
}

impl Listener {
    pub(super) async fn new(page: &chromiumoxide::Page) -> Result<Self, CdpError> {
        fn note<T: Send + Sync + 'static>(
            events: impl Stream<Item = Arc<T>> + Send + 'static,
            read: impl Fn(&T) -> Option<Seen> + Send + 'static,
        ) -> BoxStream<'static, Option<Seen>> {
            events.map(move |event| read(&event)).boxed()
        }
        let mut events = SelectAll::new();
        events.push(note(page.event_listener::<EventConsoleApiCalled>().await?, console));
        events.push(note(page.event_listener::<EventExceptionThrown>().await?, exception));
        events.push(note(page.event_listener::<EventEntryAdded>().await?, entry));
        events.push(note(page.event_listener::<EventRequestWillBeSent>().await?, |event| {
            Some(Seen::Asked(event.request_id.inner().clone(), event.request.url.clone()))
        }));
        events.push(note(page.event_listener::<EventResponseReceived>().await?, |event| {
            Some(Seen::Answered {
                id: event.request_id.inner().clone(),
                url: event.response.url.clone(),
                status: event.response.status,
                is_page: event.r#type == ResourceType::Document,
            })
        }));
        events.push(note(page.event_listener::<EventLoadingFailed>().await?, |event| {
            // Leaving a page breaks off what it was still loading. An error status with an empty body is noted from
            // the answer.
            let left = event.canceled == Some(true) || event.error_text == EMPTY_ERROR_PAGE;
            let reason = (!left).then(|| event.error_text.clone());
            Some(Seen::Lost { id: event.request_id.inner().clone(), reason })
        }));
        events.push(note(page.event_listener::<EventJavascriptDialogOpening>().await?, |event| {
            Some(Seen::Dialog(event.message.clone()))
        }));
        Ok(Self { events, page: page.clone() })
    }

    /// Notes until the browser ends. A question is answered after everything that was reported before it.
    pub(super) async fn run(mut self, mut questions: mpsc::Receiver<Question>) {
        let mut notes = Notes::default();
        let mut requests = Requests::default();
        let mut waiting: Option<(Instant, Question)> = None;
        loop {
            let limit = waiting.as_ref().map(|(limit, _)| *limit);
            tokio::select! {
                biased;
                seen = self.events.next() => match seen {
                    Some(Some(seen)) => {
                        if let Some(problem) = weigh(&self.page, seen, &mut notes, &mut requests).await
                            && notes.problems.len() < MOST
                        {
                            notes.problems.push(problem);
                        }
                        continue;
                    }
                    Some(None) => continue,
                    None => return,
                },
                () = std::future::ready(()), if !requests.any_open() && waiting.is_some() => {}
                () = tokio::time::sleep_until(limit.unwrap_or_else(Instant::now)), if limit.is_some() => {}
                question = questions.recv(), if waiting.is_none() => match question {
                    Some(question) => {
                        waiting = Some((Instant::now() + MOST_PATIENCE, question));
                        continue;
                    }
                    None => return,
                },
            }
            if let Some((limit, question)) = waiting.take() {
                if Instant::now() >= limit {
                    requests.wait_no_longer();
                }
                let status = notes.status;
                let problems =
                    if question.forget { std::mem::take(&mut notes.problems) } else { notes.problems.clone() };
                // The test may have stopped waiting.
                let _ = question.answer.send(Notes { problems, status });
            }
        }
    }
}

/// How a request stands. Chromium reports the steps in order, but they arrive here on separate ways, so a later step
/// can be seen first.
enum Step {
    Asked(String),
    /// Nobody waits for its answer any more. A live stream or a page that was left never says that it is done.
    Late(String),
    /// Lost before its address was seen.
    Lost(String),
    Done,
}

#[derive(Default)]
struct Requests(HashMap<String, Step>);

impl Requests {
    fn any_open(&self) -> bool {
        self.0.values().any(|step| matches!(step, Step::Asked(_)))
    }

    /// Without it one request that stays open would cost every later question the whole patience.
    fn wait_no_longer(&mut self) {
        for step in self.0.values_mut() {
            if let Step::Asked(url) = step {
                *step = Step::Late(std::mem::take(url));
            }
        }
    }

    fn asked(&mut self, id: String, url: String) -> Option<Problem> {
        if self.0.len() >= MOST_REQUESTS {
            self.0.clear();
        }
        match self.0.remove(&id) {
            Some(Step::Lost(reason)) => {
                self.0.insert(id, Step::Done);
                Some(Problem::Request { url, status: 0, reason })
            }
            Some(Step::Done) => {
                self.0.insert(id, Step::Done);
                None
            }
            // A redirect asks again under the same number.
            Some(Step::Asked(_) | Step::Late(_)) | None => {
                self.0.insert(id, Step::Asked(url));
                None
            }
        }
    }

    fn lost(&mut self, id: String, reason: Option<String>) -> Option<Problem> {
        match (self.0.remove(&id), reason) {
            (Some(Step::Asked(url) | Step::Late(url)), Some(reason)) => {
                self.0.insert(id, Step::Done);
                Some(Problem::Request { url, status: 0, reason })
            }
            (None, Some(reason)) => {
                self.0.insert(id, Step::Lost(reason));
                None
            }
            // It had an answer, or the page itself broke it off.
            _ => {
                self.0.insert(id, Step::Done);
                None
            }
        }
    }
}

/// Keeps the notes and says what is a problem.
async fn weigh(page: &chromiumoxide::Page, seen: Seen, notes: &mut Notes, requests: &mut Requests) -> Option<Problem> {
    match seen {
        Seen::Problem(problem) => Some(problem),
        Seen::Asked(id, url) => requests.asked(id, url),
        Seen::Lost { id, reason } => requests.lost(id, reason),
        Seen::Answered { id, url, status, is_page } => {
            requests.0.insert(id, Step::Done);
            if is_page {
                notes.status = u16::try_from(status).ok();
            }
            // Chromium asks for the icon by itself when a page names none.
            let fine = status < 400 || url.ends_with("/favicon.ico");
            (!fine).then_some(Problem::Request { url, status, reason: String::new() })
        }
        Seen::Dialog(text) => {
            // The page stands still until somebody answers.
            let _ = page.execute(HandleJavaScriptDialogParams::new(true)).await;
            Some(Problem::Dialog(text))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::is_from_the_page;

    #[test]
    fn only_the_crossfade_that_the_browser_left_out_is_no_problem() {
        assert!(!is_from_the_page(
            "InvalidStateError: Transition was aborted because of invalid state. Page already revealed"
        ));
        assert!(!is_from_the_page(
            "InvalidStateError: Transition was aborted because of invalid state. ViewTransition opt-in disabled"
        ));
        assert!(is_from_the_page("InvalidStateError: the object is in an invalid state."));
        assert!(is_from_the_page("TypeError: x is not a function"));
    }
}
