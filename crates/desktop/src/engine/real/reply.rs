//! One question and its answer, from the disk to the server and back.

use std::sync::Arc;
use std::time::{Duration, Instant};

use blance_client::Error;
use blance_client::ask::{Answer, Finished, Lost, Models, Part, Stop, Why};
use blance_client::credentials::Credential;
use blance_client::history::{End as Line, stop};
use blance_common::{Id, Key, Req};
use blance_money::Micros;
use blance_shapes::{Code, ModelCard};
use tokio::sync::{mpsc, watch};

use super::Shared;
use super::shelf::{self, lock};
use crate::engine::Ask;
use crate::model::{End, Failure, MessageId, Receipt, Refusal, Words};

/// The text so far goes to the disk this often.
const KEEP: Duration = Duration::from_secs(1);
/// After Stop the number of the request is waited for so long: with it the cost can be asked for.
const FOR_THE_NUMBER: Duration = Duration::from_millis(1_500);

/// What the customer, or the end of the app, wants from a running answer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Halt {
    #[default]
    No,
    Stop,
    /// The app ends. What is there is kept, and the cost is looked up at the next start.
    Quit,
}

/// What an answer reports. It always ends with [`Said::Ended`].
#[derive(Debug)]
pub(super) enum Said {
    /// The server has given it this number.
    Number(Id<Req>),
    Text(String),
    Ended {
        end: End,
        receipt: Option<Receipt>,
        facts: Facts,
    },
}

/// What else the end of an answer tells about the account.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Facts {
    /// The server could not be reached.
    pub offline: bool,
    /// The sign-in or its key is not valid any more, or was not when the question arrived.
    pub ask_who: bool,
}

/// Everything an answer needs.
pub(super) struct Reply {
    pub shared: Arc<Shared>,
    pub ask: Ask,
    pub credential: Option<Credential>,
    /// The sentence that says so.
    pub too_old: Option<String>,
    pub card: Option<ModelCard>,
    /// The cap of the key that pays, for the sentence of a refusal.
    pub cap: Option<Micros>,
    pub balance: Option<Micros>,
    pub halt: watch::Receiver<Halt>,
    /// The number, when the live events have told it before the answer did.
    pub number: watch::Receiver<Option<Id<Req>>>,
    pub tell: mpsc::Sender<(MessageId, Said)>,
}

/// How far an answer came.
struct Outcome {
    end: End,
    /// The name in the history.
    stop: String,
    request: Option<Id<Req>>,
    /// `None`: not known yet.
    cost: Option<Micros>,
    input: u64,
    output: u64,
    facts: Facts,
}

impl Outcome {
    /// Nothing was started and nothing was charged.
    fn free(end: End) -> Self {
        let stop = if matches!(end, End::Failed(_)) { stop::FAILED } else { stop::REFUSED };
        let (stop, cost) = (stop.to_owned(), Some(Micros::ZERO));
        Self { end, stop, request: None, cost, input: 0, output: 0, facts: Facts::default() }
    }

    fn open(end: End, stop: &str, request: Option<Id<Req>>) -> Self {
        let stop = stop.to_owned();
        Self { end, stop, request, cost: None, input: 0, output: 0, facts: Facts::default() }
    }

    fn halted(how: Halt, request: Option<Id<Req>>) -> Self {
        match how {
            Halt::Quit => Self::open(End::CutOff, stop::CUT_OFF, request),
            Halt::Stop | Halt::No => Self::open(End::Stopped, stop::STOPPED, request),
        }
    }

    fn finished(done: Finished, request: Option<Id<Req>>) -> Self {
        let end = if done.stop == Stop::Length { End::Length } else { End::Finished };
        Self {
            end,
            stop: done.stop.as_str().to_owned(),
            request: done.receipt.as_ref().map(|r| r.request_id).or(request),
            cost: done.receipt.as_ref().map(|r| r.cost_idr_micro),
            input: done.input_tokens,
            output: done.output_tokens,
            facts: Facts::default(),
        }
    }
}

/// Waits until somebody wants the answer to end.
async fn halted(halt: &mut watch::Receiver<Halt>) -> Halt {
    match halt.wait_for(|halt| *halt != Halt::No).await {
        Ok(how) => *how,
        // The engine is gone.
        Err(_) => Halt::Quit,
    }
}

impl Reply {
    /// Asks and reports until the answer has ended. The end is on the disk before it is reported.
    pub async fn run(mut self) {
        let began = Instant::now();
        let (shelf, ask) = (self.shared.shelf.clone(), self.ask.clone());
        let writer = match tokio::task::spawn_blocking(move || shelf.begin(&ask)).await {
            Ok(Ok(writer)) => writer,
            Ok(Err(error)) => return self.over(Outcome::free(refused(error.to_string())), began).await,
            Err(_) => return self.over(Outcome::free(End::Failed(Failure::Ours)), began).await,
        };
        let mut text = String::new();
        let mut outcome = self.answer(&writer, &mut text).await;
        if outcome.cost.is_none() && outcome.request.is_none() {
            outcome.request = self.number_soon().await;
        }
        let line = Line {
            stop: outcome.stop.clone(),
            input_tokens: outcome.input,
            output_tokens: outcome.output,
            cost: outcome.cost,
            millis: Some(millis(began)),
        };
        let (shelf, answer, request) = (self.shared.shelf.clone(), self.ask.answer.clone(), outcome.request);
        let written = tokio::task::spawn_blocking(move || {
            if let Some(request) = request {
                lock(&writer).request(answer.as_str(), request)?;
            }
            shelf.end(writer, &answer, &text, &line)
        });
        if let Ok(Err(error)) = written.await {
            // The answer stands in the window, so the customer can still copy it.
            self.shared.trouble(error.to_string()).await;
        }
        self.over(outcome, began).await;
    }

    async fn over(&self, outcome: Outcome, began: Instant) {
        let receipt = Receipt {
            request: outcome.request.map(|id| id.to_string()).unwrap_or_default(),
            cost: outcome.cost,
            input: outcome.input,
            output: outcome.output,
            millis: millis(began),
        };
        let free = matches!(outcome.end, End::Refused(_) | End::Failed(_));
        let receipt = (!free).then_some(receipt);
        self.tell(Said::Ended { end: outcome.end, receipt, facts: outcome.facts }).await;
    }

    async fn tell(&self, said: Said) {
        // The engine is gone: nobody waits for it.
        let _ = self.tell.send((self.ask.answer.clone(), said)).await;
    }

    /// The live events name the request as soon as the server has accepted it, often before the answer begins.
    async fn number_soon(&mut self) -> Option<Id<Req>> {
        // Nobody listens to the live events at the end of the app.
        if *self.halt.borrow() == Halt::Quit {
            return *self.number.borrow();
        }
        let number = tokio::time::timeout(FOR_THE_NUMBER, self.number.wait_for(Option::is_some)).await;
        number.ok().and_then(Result::ok).and_then(|number| *number)
    }

    /// The key that pays: the one from the settings, or the one from the sign-in.
    async fn models(&self) -> Result<Models, End> {
        let words = self.shared.shelf.words();
        let not_signed_in = || refused(words.t("You are not signed in.", "Anda belum masuk.").to_owned());
        if let Some(why) = &self.too_old {
            return Err(refused(why.clone()));
        }
        let credential = self.credential.as_ref().ok_or_else(not_signed_in)?;
        let key = match self.ask.key.filter(|key| Some(*key) != credential.key_id) {
            None => credential.key.clone(),
            Some(id) => {
                let shared = self.shared.clone();
                let read = move || shared.credentials.tool(&shared.site, &tool_name(id));
                match tokio::task::spawn_blocking(read).await {
                    Ok(Ok(Some(tool))) => tool.key,
                    Ok(Err(error)) => return Err(refused(error.to_string())),
                    Ok(Ok(None)) | Err(_) => {
                        return Err(refused(
                            words
                                .t(
                                    "This computer does not have the secret of the chosen key. Choose another key in Settings.",
                                    "Komputer ini tidak punya rahasia dari kunci yang dipilih. Pilih kunci lain di Pengaturan.",
                                )
                                .to_owned(),
                        ));
                    }
                }
            }
        };
        Ok(Models::new(&self.shared.http, &credential.site, &credential.api, key))
    }

    async fn answer(&mut self, writer: &shelf::Shared, text: &mut String) -> Outcome {
        let models = match self.models().await {
            Ok(models) => models,
            Err(end) => return Outcome::free(end),
        };
        let (shelf, ask, card) = (self.shared.shelf.clone(), self.ask.clone(), self.card.clone());
        let question = match tokio::task::spawn_blocking(move || shelf.question(&ask, card.as_ref())).await {
            Ok(Ok(question)) => question,
            Ok(Err(why)) => return Outcome::free(refused(why)),
            Err(_) => return Outcome::free(End::Failed(Failure::Ours)),
        };
        if *self.halt.borrow() != Halt::No {
            return Outcome { cost: Some(Micros::ZERO), ..Outcome::halted(*self.halt.borrow(), None) };
        }
        let asked = tokio::select! {
            asked = models.ask(&question) => asked,
            how = halted(&mut self.halt) => return Outcome::halted(how, None),
        };
        drop(question);
        let mut answer = match asked {
            Ok(answer) => answer,
            Err(lost) => return self.lost(&lost, text),
        };
        if let Some(request) = answer.request_id() {
            let (writer, id) = (writer.clone(), self.ask.answer.clone());
            let _ = tokio::task::spawn_blocking(move || lock(&writer).request(id.as_str(), request)).await;
            self.tell(Said::Number(request)).await;
        }
        self.listen(&mut answer, writer, text).await
    }

    async fn listen(&mut self, answer: &mut Answer, writer: &shelf::Shared, text: &mut String) -> Outcome {
        // The next time that the text goes to the disk, when there is more than last time.
        let mut keep_at: Option<tokio::time::Instant> = None;
        loop {
            let part = tokio::select! {
                biased;
                how = halted(&mut self.halt) => return Outcome::halted(how, answer.request_id()),
                () = super::until(keep_at), if keep_at.is_some() => {
                    keep_at = None;
                    let (writer, id, text) = (writer.clone(), self.ask.answer.clone(), text.clone());
                    // A full disk is reported once, at the end.
                    let _ = tokio::task::spawn_blocking(move || lock(&writer).part(id.as_str(), &text)).await;
                    continue;
                }
                part = answer.next() => part,
            };
            match part {
                Ok(Some(Part::Text(piece))) => {
                    text.push_str(&piece);
                    self.tell(Said::Text(piece)).await;
                    keep_at.get_or_insert_with(|| tokio::time::Instant::now() + KEEP);
                }
                Ok(Some(Part::Thinking(_))) => {}
                Ok(Some(Part::Done(done))) => return Outcome::finished(*done, answer.request_id()),
                Ok(None) => return Outcome::open(End::Broken, stop::BROKEN, answer.request_id()),
                Err(lost) => return self.lost(&lost, text),
            }
        }
    }

    fn lost(&self, lost: &Lost, text: &str) -> Outcome {
        let request = lost.request_id();
        let facts = Facts {
            offline: matches!(&lost.why, Why::NotSent(e) | Why::Broken(e) if is_network(e)),
            ask_who: matches!(lost.refused().and_then(|r| r.known()), Some(Code::InvalidApiKey | Code::TokenInvalid)),
        };
        let words = self.shared.shelf.words();
        let outcome = match &lost.why {
            Why::NotSent(error) | Why::Refused(error) => Outcome { request, ..Outcome::free(self.why(error, words)) },
            // Nothing had been written, and the server says what it was: an error is free (20-relay 5.7).
            Why::Stopped(refused) if text.is_empty() => {
                let error = Error::Refused(refused.clone());
                let end = match self.why(&error, words) {
                    End::Refused(Refusal::Other(text)) => End::Failed(Failure::Other(text)),
                    end => end,
                };
                Outcome { request, ..Outcome::free(end) }
            }
            Why::Broken(_) | Why::Stopped(_) => Outcome::open(End::Broken, stop::BROKEN, request),
        };
        Outcome { facts, ..outcome }
    }

    /// The server's reason in the words of the app.
    fn why(&self, error: &Error, words: Words) -> End {
        let Some(refused) = error.refused() else { return self::refused(plain(error, words)) };
        let detail = &refused.detail;
        let left = |known: Option<Micros>| detail.left_idr_micro.or(known).unwrap_or_default();
        End::Refused(match refused.known() {
            Some(Code::BalanceExhausted) => {
                Refusal::Balance { balance: left(self.balance), most: detail.needed_idr_micro.unwrap_or_default() }
            }
            Some(Code::KeyCap) => Refusal::Cap { cap: self.cap.unwrap_or_default() },
            Some(Code::KeyExpired | Code::KeyBlocked | Code::KeyPaused | Code::InvalidApiKey) => Refusal::KeyStopped,
            Some(Code::ModelNotFound | Code::ModelPaused | Code::ModelUnavailable) => Refusal::ModelAway,
            Some(Code::RateLimited | Code::TooManyRunning) => Refusal::TooFast,
            Some(Code::Busy | Code::ProviderBusy | Code::ProviderTimeout | Code::ProviderUnreachable) => {
                return End::Failed(Failure::Busy);
            }
            Some(Code::Internal) => return End::Failed(Failure::Ours),
            None if refused.status >= 500 => return End::Failed(Failure::Ours),
            _ => Refusal::Other(refused.message.clone()),
        })
    }
}

fn refused(why: String) -> End {
    End::Refused(Refusal::Other(why))
}

fn millis(began: Instant) -> i64 {
    i64::try_from(began.elapsed().as_millis()).unwrap_or(i64::MAX)
}

/// The secret of a key that was made in the app is kept under the key's own number.
pub(super) fn tool_name(key: Id<Key>) -> String {
    key.to_string()
}

pub(super) const fn is_network(error: &Error) -> bool {
    matches!(error, Error::Unreachable(_) | Error::Timeout(_) | Error::Broken(_))
}

/// What went wrong on the way, without the commands of the command line.
pub(super) fn plain(error: &Error, words: Words) -> String {
    match error {
        Error::Unreachable(_) | Error::Timeout(_) | Error::Broken(_) => words
            .t(
                "The server cannot be reached. Nothing was sent.",
                "Server tidak dapat dijangkau. Tidak ada yang terkirim.",
            )
            .to_owned(),
        other => other.to_string(),
    }
}
