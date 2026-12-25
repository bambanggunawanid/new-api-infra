//! What a question on the command line and a chat share: which model, the conversation on this computer, the answer while it
//! arrives, and what it cost at the end.

use std::path::Path;
use std::time::Duration;

use blance_client::ask::{Answer, Cost, Finished, Lost, Part, Question, Turn, Why, cost_of, usual_longest};
use blance_client::attach::{Attachment, FileKind, read_all};
use blance_client::history::{End, stop};
use blance_common::{Id, Key, Ms, Req};
use blance_money::Micros;
use blance_shapes::{Endpoint, ModelCard, StreamReceipt};

use crate::app::{App, Cards, Payer};
use crate::fail::{Done, Failure, STOPPED};
use crate::record::Record;
use crate::screen::markdown::Printer;
use crate::screen::text::{meant, plural, rp_exact, words};

/// How long to wait for the cost of an answer that did not end normally.
const PATIENCE: Duration = Duration::from_secs(20);

/// The model for a question.
#[derive(Clone, Debug)]
pub struct Choice {
    pub card: ModelCard,
    pub priced: bool,
    /// Nobody named it, so the customer should see which one it was.
    pub by_itself: bool,
}

/// Takes the model that was asked for, else the one of the conversation, else the usual one, else the first of the list. A
/// name that does not exist costs nothing: no question leaves.
pub async fn choose(app: &mut App, payer: &Payer, asked: Option<&str>, before: Option<&str>) -> Done<Choice> {
    let wish = asked.map(str::to_owned).or_else(|| before.map(str::to_owned)).or_else(|| app.config.model(None));
    let mut cards = app.cards(payer, false).await?;
    if let Some(wish) = &wish
        && !cards.list.iter().any(|card| card.id == *wish)
    {
        cards = app.cards(payer, true).await?;
    }
    pick(&cards, wish.as_deref())
}

/// Whether a model answers questions. When only a key is there, nobody knows, and the server decides.
pub fn talks(card: &ModelCard) -> bool {
    card.endpoints.is_empty() || card.endpoints.contains(&Endpoint::Messages)
}

/// [`choose`] without asking anybody.
pub fn pick(cards: &Cards, wish: Option<&str>) -> Done<Choice> {
    let found = match wish {
        Some(wish) => cards.list.iter().find(|card| card.id == wish),
        None => cards.list.iter().filter(|card| talks(card)).find(|card| card.available),
    };
    if let Some(card) = found {
        return Ok(Choice { card: card.clone(), priced: cards.priced, by_itself: wish.is_none() });
    }
    let Some(wish) = wish else {
        return Err(Failure::failed("no_model", "No model is offered to you at the moment."));
    };
    let near = meant(wish, cards.list.iter().map(|card| card.id.as_str()));
    let wish = blance_client::one_line(wish);
    Err(Failure::failed("model_not_found", format!("There is no model \"{wish}\".")).todo(match near {
        Some(near) => format!("Did you mean {near}?"),
        None => "See them all: blance models".to_owned(),
    }))
}

/// Reads the files, and refuses kinds that the model cannot take before anything is sent.
pub fn files<P: AsRef<Path>>(paths: &[P], choice: &Choice) -> Done<Vec<Attachment>> {
    let files = read_all(paths)?;
    check_files(&files, choice)?;
    Ok(files)
}

pub fn check_files(files: &[Attachment], choice: &Choice) -> Done {
    for file in files {
        let (kind, words) = match file.kind {
            FileKind::Image => ("image", "pictures"),
            FileKind::Pdf => ("pdf", "PDF files"),
            FileKind::Text => continue,
        };
        // Without a sign-in nobody knows. The server decides then.
        if choice.priced && !choice.card.input.iter().any(|input| input == kind) {
            let what = format!("{} cannot read {words}, so {} was not sent.", choice.card.id, file.name);
            return Err(Failure::new(blance_client::Kind::Usage, "file", what)
                .todo(format!("See which models can: blance models --input {kind}")));
        }
    }
    Ok(())
}

/// An answer and how it ended.
#[derive(Clone, Debug, Default)]
pub struct Told {
    pub text: String,
    pub model: String,
    /// One of the names in [`stop`], or the model's own reason.
    pub stop: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// `None`: not known yet.
    pub cost: Option<Micros>,
    pub receipt: Option<StreamReceipt>,
    pub request: Option<Id<Req>>,
    pub millis: Option<i64>,
    /// The server allowed a shorter answer than asked for.
    pub lowered_to: Option<u64>,
    pub failure: Option<Failure>,
    /// Where the cost can be found when only a person can find it.
    pub page: Option<String>,
}

impl Told {
    pub fn end(&self) -> End {
        End {
            stop: self.stop.clone(),
            input_tokens: self.input_tokens,
            output_tokens: self.output_tokens,
            cost: self.cost,
            millis: self.millis,
        }
    }

    pub fn finished(text: String, finished: Finished) -> Self {
        Self {
            text,
            stop: finished.stop.as_str().to_owned(),
            model: finished.model,
            input_tokens: finished.input_tokens,
            output_tokens: finished.output_tokens,
            cost: finished.receipt.as_ref().map(|receipt| receipt.cost_idr_micro),
            receipt: finished.receipt,
            ..Self::default()
        }
    }

    /// `key` pays: a failure can name it.
    pub fn lost(text: String, lost: &Lost, key: Option<Id<Key>>) -> Self {
        let (stop, cost) = match &lost.why {
            Why::NotSent(_) | Why::Refused(_) => (stop::REFUSED, Some(Micros::ZERO)),
            Why::Broken(_) => (stop::BROKEN, None),
            Why::Stopped(_) => (stop::FAILED, None),
        };
        Self {
            text,
            stop: stop.to_owned(),
            model: lost.model.clone(),
            cost,
            request: lost.request_id(),
            failure: Some(Failure::from(lost).about_key(key)),
            ..Self::default()
        }
    }

    pub fn stopped(text: String, model: &str, request: Option<Id<Req>>) -> Self {
        Self {
            text,
            stop: stop::STOPPED.to_owned(),
            model: model.to_owned(),
            request,
            failure: Some(Failure::silent(STOPPED)),
            ..Self::default()
        }
    }

    /// Whether the cost has to be asked for.
    pub const fn is_open(&self) -> bool {
        self.cost.is_none()
    }

    /// Takes the numbers of the server.
    pub fn take(&mut self, cost: Cost) {
        match cost {
            Cost::Known(receipt) => {
                self.input_tokens = receipt.request.input_tokens;
                self.output_tokens = receipt.request.output_tokens;
                self.cost = Some(receipt.request.cost_idr_micro);
                self.request = Some(receipt.request.id);
            }
            Cost::Nothing => self.cost = Some(Micros::ZERO),
            Cost::StillRunning | Cost::Unknown => {}
        }
    }

    /// "You paid Rp 8,40 for them."
    pub fn paid(&self) -> String {
        match (self.cost, self.request) {
            (Some(cost), _) if cost.is_zero() => "You were not charged.".to_owned(),
            (Some(cost), _) if self.text.is_empty() => format!("You paid {}.", rp_exact(cost)),
            (Some(cost), _) => format!("You paid {} for them.", rp_exact(cost)),
            (None, _) if self.page.is_some() => self.unknown(),
            (None, Some(request)) => format!("What it cost is not known yet. Look later: blance request {request}"),
            (None, None) => "What it cost is not known. Look at: blance requests".to_owned(),
        }
    }

    /// For a cost that is missing.
    pub fn unknown(&self) -> String {
        match &self.page {
            Some(page) => format!("What it cost is not known here. The page Requests shows it: {page}"),
            None => "What it cost is not known yet".to_owned(),
        }
    }

    /// "after 212 words"
    pub fn after(&self) -> String {
        match words(&self.text) {
            0 => "before the first word".to_owned(),
            number => format!("after {}", plural(number, "word", "words")),
        }
    }
}

/// Asks the server what an answer cost whose end did not come. It gives up after a while.
pub async fn find_cost(payer: &Payer, told: &mut Told, sent_at: Ms) {
    let page = || Some(payer.site.at("/app/requests"));
    let Some(account) = &payer.account else {
        told.page = page();
        return;
    };
    let lost = Lost::remembered(told.model.clone(), sent_at, told.request);
    if let Ok(Ok(cost)) = tokio::time::timeout(PATIENCE, cost_of(account, &lost)).await {
        // The connection broke before the number of the request came, so only a person can find it.
        told.page = (cost == Cost::Unknown).then(page).flatten();
        told.take(cost);
    }
}

/// Where the words of an answer go.
pub enum Show {
    /// Laid out on a terminal.
    Laid(Box<Printer>),
    /// As the model writes them.
    Raw,
    /// Nowhere: the whole answer is printed at the end.
    Later,
}

impl Show {
    pub fn on_terminal(app: &App) -> Self {
        let term = &app.out.term;
        if term.output && !term.dumb {
            Self::Laid(Box::new(Printer::new(app.out.paint, term.width, term.height)))
        } else {
            Self::Raw
        }
    }

    fn piece(&mut self, app: &mut App, text: &str) -> Done {
        match self {
            Self::Laid(printer) => {
                printer.push(text);
                let drawn = printer.draw();
                app.out.raw(&drawn)
            }
            Self::Raw => app.out.raw(text),
            Self::Later => Ok(()),
        }
    }

    fn end(self, app: &mut App, text: &str) -> Done {
        match self {
            Self::Laid(printer) => app.out.raw(&printer.finish()),
            Self::Raw if !text.is_empty() && !text.ends_with('\n') => app.out.raw("\n"),
            Self::Raw | Self::Later => Ok(()),
        }
    }
}

/// Builds the question. `longest` is what the customer allowed.
pub fn question(choice: &Choice, system: Option<&str>, turns: Vec<Turn>, longest: Option<u64>) -> Question {
    let most = choice.card.max_output_tokens;
    let usual = if most == 0 { 4096 } else { usual_longest(most) };
    Question {
        model: choice.card.id.clone(),
        system: system.unwrap_or_default().to_owned(),
        turns,
        longest: longest.map_or(usual, |n| if most == 0 { n } else { n.min(most) }),
    }
}

/// Sends a question that was written down, shows the answer while it arrives and writes down how it ended. Ctrl+C stops the
/// model; the cost of what it had written is looked up in every case.
pub async fn answer(
    app: &mut App,
    payer: &Payer,
    record: &mut Record,
    question: &Question,
    mut show: Show,
) -> Done<Told> {
    let begun = app.now();
    let stop = tokio::signal::ctrl_c();
    tokio::pin!(stop);
    let mut text = String::new();
    app.out.passing("Waiting for the first word. Ctrl+C stops.")?;
    let opened = tokio::select! {
        opened = payer.models.ask(question) => Some(opened),
        _ = &mut stop => None,
    };
    let mut reader = Ok(());
    let mut told = match opened {
        None => Told::stopped(String::new(), &question.model, None),
        Some(Err(lost)) => Told::lost(String::new(), &lost, payer.key),
        Some(Ok(answer)) => {
            record.number(answer.request_id());
            let (request, lowered_to) = (answer.request_id(), answer.lowered_to());
            let mut told = tokio::select! {
                told = read(app, payer, record, answer, &mut text, &mut show, &mut reader) => told,
                _ = &mut stop => Told::stopped(String::new(), &question.model, None),
            };
            told.text = std::mem::take(&mut text);
            told.request = told.request.or(request);
            told.lowered_to = lowered_to;
            told
        }
    };
    // The end of the last line first: what passes must not come onto it and take it away again.
    if reader.is_ok() {
        reader = show.end(app, &told.text);
    }
    app.out.passing("")?;
    told.millis = Some(i64::try_from(app.now().since(begun).as_millis()).unwrap_or(i64::MAX));
    if told.model.is_empty() {
        told.model.clone_from(&question.model);
    }
    if told.is_open() && reader.is_ok() {
        record.done(&told.text, &told.end());
        // Behind a pipe the last words may still be on their way to the same screen.
        if told.text.is_empty() || app.out.term.output {
            app.out.passing("Asking what it cost …")?;
        }
        tokio::select! {
            () = find_cost(payer, &mut told, begun) => {}
            _ = tokio::signal::ctrl_c() => {}
        }
        app.out.passing("")?;
        record.settle(&told.end());
    } else {
        record.done(&told.text, &told.end());
    }
    record.rest();
    // Whoever read our output has gone. The answer was stopped and is written down.
    reader?;
    Ok(told)
}

async fn read(
    app: &mut App,
    payer: &Payer,
    record: &mut Record,
    mut answer: Answer,
    text: &mut String,
    show: &mut Show,
    reader: &mut Done,
) -> Told {
    let mut thinking = false;
    loop {
        match answer.next().await {
            Ok(Some(Part::Text(piece))) => {
                if text.is_empty() {
                    let _ = app.out.passing("");
                }
                text.push_str(&piece);
                record.part(text);
                *reader = show.piece(app, &piece);
                if reader.is_err() {
                    return Told::stopped(String::new(), "", None);
                }
            }
            Ok(Some(Part::Thinking(_))) => {
                if text.is_empty() && !std::mem::replace(&mut thinking, true) {
                    let _ = app.out.passing("The model is thinking. Ctrl+C stops.");
                }
            }
            Ok(Some(Part::Done(finished))) => return Told::finished(String::new(), *finished),
            Ok(None) => return Told::finished(String::new(), nothing()),
            Err(lost) => return Told::lost(String::new(), &lost, payer.key),
        }
    }
}

const fn nothing() -> Finished {
    Finished {
        stop: blance_client::ask::Stop::End,
        model: String::new(),
        input_tokens: 0,
        output_tokens: 0,
        receipt: None,
    }
}
