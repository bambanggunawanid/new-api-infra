//! The engine of the app: the shared client library behind the door to the window.
//!
//! One task, [`Engine`], owns everything that changes and takes commands and news one after the other. Whatever takes time
//! runs beside it and comes back as [`News`], or tells the window directly when the engine need not know. Each answer is a
//! task of its own: if it falls over, that answer ends and no other.

mod account;
mod reply;
mod shelf;

use std::collections::{HashMap, HashSet, VecDeque};
use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use blance_client::ask::{Cost, Models, cost_of};
use blance_client::attach::Attachment;
use blance_client::config::Config;
use blance_client::credentials::{Credential, Credentials, StoreError};
use blance_client::places::{Places, System, Vars};
use blance_client::signin::browser::{Opener, SystemBrowser};
use blance_client::{Account, Error, Http, Limits, Program, Site};
use blance_common::{Id, Key as KeyRef, Origin, Req, SharedClock, SystemClock, Zone};
use blance_money::Micros;
use blance_shapes::{Key, Live, ModelCard, RequestRow, RequestState};
use tokio::sync::{Notify, mpsc, watch};
use tokio::task::{AbortHandle, JoinSet};
use tokio::time::Instant;

use super::{Ask, Command, Event, Inside, Joiner};
use crate::model::{ConversationId, End, FileTrouble, MessageId, Place, Receipt, Session};
use account::{Fact, Known, Wanted};
use reply::{Halt, Reply, Said, is_network};
use shelf::{Settled, Shelf, lock};

/// News that may wait. A full queue slows the tasks down, never the window.
const NEWS: usize = 256;
/// The floor of tiles and what the keys have spent are read again so long after a request has ended: several often end together.
const SPENT_AFTER: Duration = Duration::from_millis(700);
/// How often the engine looks what other programs have written, and tries again what could not be written.
const LOOK_AROUND: Duration = Duration::from_secs(4);
/// The window waits two seconds for the end.
const TO_FINISH: Duration = Duration::from_millis(1_800);
/// Requests of the account that are followed while they run.
const MOST_RUNNING: usize = 500;
/// Requests that have just ended are remembered, in case a list says that they still run.
const LAST_ENDED: usize = 64;

/// What the engine needs from the computer. Tests give their own.
pub struct Setup {
    pub places: Places,
    pub vars: Vars,
    /// The address of the website.
    pub site: Origin,
    pub credentials: Credentials,
    pub clock: SharedClock,
    pub opener: Arc<dyn Opener>,
    pub limits: Limits,
    pub version: String,
    /// The note of a crash that was not shown yet.
    pub crash: Option<String>,
}

impl Setup {
    /// This computer, and the site that the program was built for.
    ///
    /// # Errors
    /// There is no home folder, or no site.
    pub fn of_this_computer() -> Result<Self, String> {
        let vars = Vars::of_this_program();
        let places = Places::find(&vars, System::this()).ok_or("There is no home folder.")?;
        let site = match Config::open(&places, &vars) {
            Ok(config) => config.site(None),
            // The engine says what is wrong with the file. The address is not in it.
            Err(_) => Config::open(&Places::nowhere(), &vars).and_then(|config| config.site(None)),
        };
        Ok(Self {
            credentials: Credentials::of_the_system(&places, Program::Desktop),
            site: site.map_err(|error| error.to_string())?,
            places,
            vars,
            clock: Arc::new(SystemClock),
            opener: Arc::new(SystemBrowser),
            limits: Limits::default(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
            crash: None,
        })
    }
}

/// What all tasks of the engine share.
struct Shared {
    places: Places,
    vars: Vars,
    site: Origin,
    http: Http,
    credentials: Credentials,
    shelf: Arc<Shelf>,
    opener: Arc<dyn Opener>,
    events: async_channel::Sender<Event>,
    news: mpsc::Sender<News>,
    /// What the next start shows first.
    known: Mutex<Known>,
    pen: Mutex<()>,
}

impl Shared {
    /// Tells the window. When it is gone the engine ends soon, by its commands.
    async fn event(&self, event: Event) {
        let _ = self.events.send(event).await;
    }

    async fn trouble(&self, text: String) {
        self.event(Event::Trouble(text)).await;
    }

    async fn news(&self, news: News) {
        let _ = self.news.send(news).await;
    }

    fn account(&self, credential: &Credential) -> Option<Account> {
        Some(Account::new(&self.http, &credential.site, credential.token.clone()?))
    }
}

/// The account of one sign-in. What is heard about an earlier one must not end the present one.
#[derive(Clone)]
struct Who {
    account: Account,
    turn: u64,
}

/// What a task tells the engine.
enum News {
    /// The stored sign-in was read.
    Stored(Result<Option<Credential>, StoreError>),
    /// The server is there and has said this about itself.
    Site(Box<Site>),
    /// The server cannot be reached.
    Away(Error),
    /// The live events flow. Some may have been missed.
    Connected,
    /// They do not flow any more.
    Quiet,
    /// With the number of the sign-in that it belongs to, as the next two.
    Live(u64, Box<Live>),
    Fact(u64, Fact),
    ReadOver(u64),
    SignedIn {
        credential: Box<Credential>,
        name: String,
    },
    /// The server does not know this sign-in any more.
    SignedOut(u64),
    /// Keys whose secret is on this computer.
    Secrets(Vec<Id<KeyRef>>),
    HasSecret(Id<KeyRef>),
    /// What an answer cost, or why that could not be found out.
    Found {
        place: Asked,
        cost: Result<Cost, Error>,
    },
    /// Heads are still waiting for another program.
    HeadsWait(bool),
}

/// An answer in its conversation.
type Asked = (ConversationId, MessageId);

/// An answer that is being written.
struct Running {
    conversation: ConversationId,
    model: String,
    key: Option<Id<KeyRef>>,
    halt: watch::Sender<Halt>,
    number: watch::Sender<Option<Id<Req>>>,
}

/// Starts the engine on a thread of its own.
///
/// # Errors
/// The thread or the connections cannot be made.
pub fn spawn(setup: Setup, inside: Inside) -> io::Result<std::thread::JoinHandle<()>> {
    let builder = Http::builder(Program::Desktop, &setup.version).limits(setup.limits).clock(setup.clock.clone());
    let http = builder.build().map_err(|error| io::Error::other(error.to_string()))?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(16)
        .thread_name("engine")
        .enable_all()
        .build()?;
    std::thread::Builder::new().name("engine".to_owned()).spawn(move || {
        runtime.block_on(async move {
            let events = inside.events.clone();
            // The first thing the customer waits for.
            let read = tokio::task::spawn_blocking(move || Opening::read(setup, http, inside.events));
            if let Ok(opening) = read.await {
                Engine::begin(opening).await.run(inside.commands).await;
            }
            events.close();
        });
        // What still runs is a wait for the network or for a keychain that asks somebody.
        runtime.shutdown_background();
    })
}

/// The engine before its first event.
struct Opening {
    shared: Arc<Shared>,
    news: mpsc::Receiver<News>,
    known: Known,
    events: Vec<Event>,
}

impl Opening {
    fn read(setup: Setup, http: Http, events: async_channel::Sender<Event>) -> Self {
        let Setup { places, vars, site, credentials, clock, opener, crash, .. } = setup;
        let (shelf, mut trouble) = Shelf::open(places.clone(), vars.clone(), clock);
        let (mut start, more) = shelf.start();
        trouble.extend(more);
        start.crash = crash;
        let (tell, news) = mpsc::channel(NEWS);
        let shelf = Arc::new(shelf);
        let (known, pen) = (Mutex::default(), Mutex::default());
        let shared = Shared { places, vars, site, http, credentials, shelf, opener, events, news: tell, known, pen };
        let known = Known::load(&shared);
        *lock(&shared.known) = known.clone();
        let shared = Arc::new(shared);
        let mut events = vec![Event::Ready(Box::new(start)), Event::Site(shared.site.to_string())];
        if !known.models.is_empty() {
            events.push(Event::Models(known.models.clone()));
        }
        events.extend(trouble.into_iter().map(Event::Trouble));
        Self { shared, news, known, events }
    }
}

struct Engine {
    shared: Arc<Shared>,
    news: mpsc::Receiver<News>,
    /// Reports of the answers, apart from the other news so that a busy account cannot hold them up.
    said: mpsc::Receiver<(MessageId, Said)>,
    say: mpsc::Sender<(MessageId, Said)>,
    /// Work on the disk, which is waited for at the end.
    tasks: JoinSet<()>,
    /// Questions to the server, which are dropped at the end.
    calls: JoinSet<()>,
    /// Answers by their task, to see when one falls over.
    replies: JoinSet<MessageId>,
    reply_of: HashMap<tokio::task::Id, MessageId>,
    joiner: Joiner,
    began: Instant,
    running: HashMap<MessageId, Running>,

    known: Known,
    zone: Zone,
    credential: Option<Credential>,
    who: Option<Who>,
    /// Counts the sign-ins.
    turn: u64,
    /// The page of the site, once it was read. Kept to refuse questions when this version is too old.
    site: Option<Box<Site>>,
    online: Option<bool>,
    connection: Option<AbortHandle>,
    signing_in: Option<AbortHandle>,
    look: Arc<Notify>,
    /// The keychain was locked at the last try, and is asked again.
    locked: bool,

    /// The live events tell what changes. Without them the numbers are read after every answer.
    flows: bool,
    reading: bool,
    wanted: Wanted,
    /// When the last reading began. What the live events have said since then is newer than what it brings.
    read_at: Instant,
    balance_at: Option<Instant>,
    /// The last requests that ended.
    ended: VecDeque<RequestRow>,
    spent_at: Option<Instant>,
    keys: Vec<Key>,
    secrets: HashSet<Id<KeyRef>>,
    balance: Option<Micros>,
    /// Requests of the account that run now, with what the live events have said about them.
    requests: HashMap<Id<Req>, RequestRow>,

    counting: HashMap<Place, AbortHandle>,
    searching: Option<AbortHandle>,
    /// Costs that are being looked up, and those that wait for a connection.
    finding: HashSet<Asked>,
    unfound: HashSet<Asked>,
    /// Answers without a cost by the number of their request: the live events may tell it first.
    unpaid: HashMap<Id<Req>, Asked>,
    heads_wait: bool,
    watched: Vec<ConversationId>,
}

impl Engine {
    async fn begin(opening: Opening) -> Self {
        let Opening { shared, news, known, events } = opening;
        for event in events {
            shared.event(event).await;
        }
        let (say, said) = mpsc::channel(NEWS);
        let mut engine = Self {
            shared,
            news,
            said,
            say,
            tasks: JoinSet::new(),
            calls: JoinSet::new(),
            replies: JoinSet::new(),
            reply_of: HashMap::new(),
            joiner: Joiner::new(),
            began: Instant::now(),
            running: HashMap::new(),
            zone: account::zone_of(&known.zone),
            known,
            credential: None,
            who: None,
            turn: 0,
            site: None,
            online: None,
            connection: None,
            signing_in: None,
            look: Arc::new(Notify::new()),
            locked: false,
            flows: false,
            reading: false,
            wanted: Wanted::default(),
            read_at: Instant::now(),
            balance_at: None,
            ended: VecDeque::new(),
            spent_at: None,
            keys: Vec::new(),
            secrets: HashSet::new(),
            balance: None,
            requests: HashMap::new(),
            counting: HashMap::new(),
            searching: None,
            finding: HashSet::new(),
            unfound: HashSet::new(),
            unpaid: HashMap::new(),
            heads_wait: false,
            watched: Vec::new(),
        };
        engine.read_sign_in();
        engine
    }

    async fn run(mut self, commands: async_channel::Receiver<Command>) {
        let mut around = tokio::time::interval(LOOK_AROUND);
        around.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            let text_at = self.joiner.next().map(|at| self.began + at);
            tokio::select! {
                command = commands.recv() => match command {
                    Ok(Command::Quit) | Err(_) => break,
                    Ok(command) => self.command(command).await,
                },
                Some((answer, said)) = self.said.recv() => self.said(answer, said).await,
                Some(news) = self.news.recv() => self.hear(news).await,
                () = until(text_at), if text_at.is_some() => {
                    for (conversation, answer, piece) in self.joiner.due(self.began.elapsed()) {
                        self.shared.event(Event::Text { conversation, answer, piece }).await;
                    }
                }
                () = until(self.spent_at), if self.spent_at.is_some() => {
                    self.spent_at = None;
                    self.read(Wanted::SPENT);
                }
                Some(ended) = self.replies.join_next_with_id() => self.reply_over(ended).await,
                // Taken away as they end; what they had to say they have said.
                Some(_) = self.tasks.join_next() => {}
                Some(_) = self.calls.join_next() => {}
                _ = around.tick() => self.look_around(),
            }
        }
        // Nobody may be asked for a sign-in any more, and nothing new begins.
        self.calls.abort_all();
        let _ = tokio::time::timeout(TO_FINISH, self.finish()).await;
    }

    /// Lets every running answer write down what it has, and everything else that writes come to its end.
    async fn finish(&mut self) {
        for running in self.running.values() {
            running.halt.send_replace(Halt::Quit);
        }
        while !self.running.is_empty() {
            tokio::select! {
                Some((answer, said)) = self.said.recv() => self.said(answer, said).await,
                Some(ended) = self.replies.join_next_with_id() => self.reply_over(ended).await,
                Some(news) = self.news.recv() => drop(news),
                else => break,
            }
        }
        let shelf = self.shared.shelf.clone();
        self.tasks.spawn_blocking(move || {
            shelf.write_heads();
        });
        loop {
            tokio::select! {
                ended = self.tasks.join_next() => if ended.is_none() { break },
                // A task that has something to say must not wait for an ear.
                Some(news) = self.news.recv() => drop(news),
            }
        }
    }

    // --- commands ------------------------------------------------------------------------------------------------

    async fn command(&mut self, command: Command) {
        match command {
            Command::Load(id) => self.load(id),
            Command::Watch(visible) => {
                self.watched.clone_from(&visible);
                self.joiner.watch(visible);
            }
            Command::Keep(meta) => {
                self.shared.shelf.note_head(meta);
                self.write_heads();
            }
            Command::Count { place, revision, ask } => self.count(place, revision, *ask),
            Command::Send(ask) => self.send(*ask).await,
            Command::Stop { answer, .. } => {
                if let Some(running) = self.running.get(&answer) {
                    running.halt.send_if_modified(|halt| {
                        let first = *halt == Halt::No;
                        if first {
                            *halt = Halt::Stop;
                        }
                        first
                    });
                }
            }
            Command::FindCost { conversation, answer } => self.find_cost((conversation, answer)),
            Command::Search(words) => self.search(words),
            Command::KeepDraft { place, draft } => {
                self.shared.shelf.note_draft(place, draft);
                self.on_disk(|shelf| shelf.write_drafts().map_err(|error| error.to_string()));
            }
            Command::AttachPaths { place, paths } => {
                for path in paths {
                    let place = place.clone();
                    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    self.attach(place, move |shelf| shelf.attach(Attachment::read(&path), &name));
                }
            }
            Command::AttachBytes { place, name, bytes, .. } => {
                self.attach(place, move |shelf| shelf.attach(Attachment::from_bytes(&name, bytes), &name));
            }
            Command::Delete(id) => {
                self.on_disk(move |shelf| shelf.delete(&id).map_err(|error| error.to_string()));
            }
            Command::DeleteAll => self.on_disk(|shelf| match shelf.delete_all() {
                Ok(0) => Ok(()),
                Ok(_) => Err(shelf
                    .words()
                    .t(
                        "A conversation that another program is writing in was not deleted.",
                        "Percakapan yang sedang ditulis program lain tidak dihapus.",
                    )
                    .to_owned()),
                Err(error) => Err(error.to_string()),
            }),
            Command::Export { conversation, format, to } => {
                let (shared, zone) = (self.shared.clone(), self.zone.clone());
                self.tasks.spawn(async move {
                    let shelf = shared.shelf.clone();
                    let work = move || shelf.export(conversation.as_ref(), format, &zone, &to);
                    match tokio::task::spawn_blocking(work).await {
                        Ok(Ok(path)) => shared.event(Event::Exported { path }).await,
                        Ok(Err(error)) => shared.trouble(error.to_string()).await,
                        Err(_) => {}
                    }
                });
            }
            Command::KeepSettings(settings) => self.keep_settings(*settings),
            Command::KeepPresets(presets) => {
                self.shared.shelf.note_presets(presets);
                self.on_disk(|shelf| shelf.write_presets().map_err(|error| error.to_string()));
            }
            Command::SignIn { device } => {
                self.stop_signing_in();
                let old = self.credential.clone();
                let task = self.calls.spawn(account::sign_in(self.shared.clone(), device, old));
                self.signing_in = Some(task);
            }
            Command::CancelSignIn => {
                self.stop_signing_in();
                self.shared.event(Event::SigningIn(None)).await;
            }
            Command::SignOut => self.sign_out().await,
            Command::Refresh => self.read(Wanted::PAGE),
            Command::MakeKey { name, cap, period } => match self.who.clone() {
                Some(who) => {
                    self.tasks.spawn(account::make_key(self.shared.clone(), who, name, cap, period));
                }
                None => self.not_signed_in(None).await,
            },
            Command::SetCap { key, cap } => match self.who.clone() {
                Some(who) => {
                    let version = self.key(key).map_or(0, |key| key.version);
                    self.tasks.spawn(account::set_cap(self.shared.clone(), who, key, cap, version));
                }
                None => self.not_signed_in(Some(key)).await,
            },
            Command::Pause { key, paused } => match self.who.clone() {
                Some(who) => {
                    self.tasks.spawn(account::pause(self.shared.clone(), who, key, paused));
                }
                None => self.not_signed_in(Some(key)).await,
            },
            Command::Quit => {}
        }
    }

    async fn not_signed_in(&self, key: Option<Id<KeyRef>>) {
        let message = self.shared.shelf.words().t("You are not signed in.", "Anda belum masuk.").to_owned();
        self.shared.event(Event::KeyRefused { key, message, page: None }).await;
    }

    /// Does something with files, and says when it did not work.
    fn on_disk(&mut self, work: impl FnOnce(&Shelf) -> Result<(), String> + Send + 'static) {
        let shared = self.shared.clone();
        self.tasks.spawn(async move {
            let shelf = shared.shelf.clone();
            if let Ok(Err(why)) = tokio::task::spawn_blocking(move || work(&shelf)).await {
                shared.trouble(why).await;
            }
        });
    }

    fn attach(
        &mut self,
        place: Place,
        work: impl FnOnce(&Shelf) -> Result<crate::model::FileRef, FileTrouble> + Send + 'static,
    ) {
        let shared = self.shared.clone();
        self.tasks.spawn(async move {
            let shelf = shared.shelf.clone();
            if let Ok(done) = tokio::task::spawn_blocking(move || work(&shelf)).await {
                shared
                    .event(match done {
                        Ok(file) => Event::Attached { place, file },
                        Err(trouble) => Event::NotAttached { place, trouble },
                    })
                    .await;
            }
        });
    }

    fn load(&mut self, id: ConversationId) {
        let shared = self.shared.clone();
        self.tasks.spawn(async move {
            let (shelf, conversation) = (shared.shelf.clone(), id.clone());
            match tokio::task::spawn_blocking(move || shelf.load(&conversation)).await {
                Ok(Ok((messages, read_only))) => {
                    shared.event(Event::Loaded { conversation: id, messages, read_only }).await;
                }
                Ok(Err(error)) => shared.trouble(error.to_string()).await,
                Err(_) => {}
            }
        });
    }

    fn write_heads(&mut self) {
        let shared = self.shared.clone();
        self.tasks.spawn(async move {
            let shelf = shared.shelf.clone();
            if let Ok(waits) = tokio::task::spawn_blocking(move || shelf.write_heads()).await {
                shared.news(News::HeadsWait(waits)).await;
            }
        });
    }

    fn keep_settings(&mut self, settings: crate::model::Settings) {
        let shared = self.shared.clone();
        let moves = shared.shelf.note_settings(settings);
        self.tasks.spawn(async move {
            let shelf = shared.shelf.clone();
            let work = move || {
                shelf.write_settings().map_err(|error| error.to_string())?;
                let Some(to) = moves else { return Ok(None) };
                shelf.move_to(&to).map(|()| Some(shelf.folder()))
            };
            match tokio::task::spawn_blocking(work).await {
                Ok(Ok(Some((folder, bytes)))) => shared.event(Event::Folder(folder, bytes)).await,
                Ok(Ok(None)) | Err(_) => {}
                Ok(Err(why)) => shared.trouble(why).await,
            }
        });
    }

    /// Tells the window what other programs did in the folder of the conversations.
    fn look_around(&mut self) {
        if self.heads_wait {
            self.write_heads();
        }
        if self.locked && self.credential.is_none() && self.signing_in.is_none() {
            self.read_sign_in();
        }
        // Only for somebody who looks.
        if self.watched.is_empty() {
            return;
        }
        let (shared, watched) = (self.shared.clone(), self.watched.clone());
        self.tasks.spawn(async move {
            let shelf = shared.shelf.clone();
            let look = move || {
                let (heads, gone) = shelf.look_around();
                let seen = watched.into_iter().filter(|id| heads.iter().any(|head| head.id == *id));
                let loaded: Vec<_> = seen.filter_map(|id| shelf.load(&id).ok().map(|loaded| (id, loaded))).collect();
                (heads, gone, loaded)
            };
            let Ok((heads, gone, loaded)) = tokio::task::spawn_blocking(look).await else { return };
            if !heads.is_empty() || !gone.is_empty() {
                shared.event(Event::Heads { heads, gone }).await;
            }
            for (conversation, (messages, read_only)) in loaded {
                shared.event(Event::Loaded { conversation, messages, read_only }).await;
            }
        });
    }

    fn search(&mut self, words: String) {
        if let Some(older) = self.searching.take() {
            older.abort();
        }
        let shared = self.shared.clone();
        self.searching = Some(self.calls.spawn(async move {
            let (shelf, looked_for) = (shared.shelf.clone(), words.clone());
            match tokio::task::spawn_blocking(move || shelf.search(&looked_for)).await {
                Ok(Ok(hits)) => shared.event(Event::Found { words, hits }).await,
                Ok(Err(error)) => shared.trouble(error.to_string()).await,
                Err(_) => {}
            }
        }));
    }

    // --- asking --------------------------------------------------------------------------------------------------

    fn card(&self, model: &str) -> Option<&ModelCard> {
        self.known.models.iter().find(|card| card.id == model)
    }

    fn key(&self, id: Id<KeyRef>) -> Option<&Key> {
        self.keys.iter().find(|key| key.id == id)
    }

    fn own_key(&self) -> Option<Id<KeyRef>> {
        self.credential.as_ref().and_then(|credential| credential.key_id)
    }

    /// Says what a question can cost at most, before it is sent.
    fn count(&mut self, place: Place, revision: u64, ask: Ask) {
        if let Some(older) = self.counting.remove(&place) {
            older.abort();
        }
        let (Some(credential), Some(card)) = (self.credential.clone(), self.card(&ask.meta.model).cloned()) else {
            return;
        };
        let (shared, at) = (self.shared.clone(), place.clone());
        let task = self.calls.spawn(async move {
            let (shelf, for_card) = (shared.shelf.clone(), card.clone());
            let Ok(Ok(question)) = tokio::task::spawn_blocking(move || shelf.question(&ask, Some(&for_card))).await
            else {
                return;
            };
            let models = Models::new(&shared.http, &credential.site, &credential.api, credential.key);
            let preview = match models.preview(&question, &card).await {
                Ok(preview) => Ok(preview),
                // An estimate that is too high is better than none.
                Err(_) => Models::preview_offline(&question, &card),
            };
            if let Ok(preview) = preview {
                shared.event(Event::Counted { place: at, revision, most: preview.at_most }).await;
            }
        });
        self.counting.insert(place, task);
        self.counting.retain(|_, task| !task.is_finished());
    }

    async fn send(&mut self, ask: Ask) {
        let (answer, conversation) = (ask.answer.clone(), ask.meta.conversation.clone());
        if self.running.contains_key(&answer) {
            return;
        }
        let key = ask.key.or_else(|| self.own_key());
        let (halt, halted) = watch::channel(Halt::No);
        let (number, told) = watch::channel(None);
        let running = Running { conversation, model: ask.meta.model.clone(), key, halt, number };
        let reply = Reply {
            shared: self.shared.clone(),
            card: self.card(&ask.meta.model).cloned(),
            cap: key.and_then(|key| self.key(key)).map(|key| key.cap_idr_micro),
            balance: self.balance,
            credential: self.credential.clone(),
            // The window does not let a version that is too old send. This holds also when it did not know yet.
            too_old: self.site.as_ref().and_then(|site| site.need_current().err()).map(|error| error.to_string()),
            halt: halted,
            number: told,
            tell: self.say.clone(),
            ask,
        };
        self.running.insert(answer.clone(), running);
        self.shared.shelf.forget_head(&reply.ask.meta.conversation);
        let id = answer.clone();
        let task = self.replies.spawn(async move {
            reply.run().await;
            id
        });
        self.reply_of.insert(task.id(), answer);
    }

    async fn said(&mut self, answer: MessageId, said: Said) {
        let Some(running) = self.running.get(&answer) else { return };
        let conversation = running.conversation.clone();
        match said {
            Said::Number(request) => {
                running.number.send_replace(Some(request));
                // The live event that told how much is held came before anybody knew whose it was.
                if let Some(row) = self.requests.get(&request) {
                    let amount = row.held_idr_micro;
                    self.shared.event(Event::Held { conversation, answer, amount }).await;
                }
            }
            Said::Text(piece) => self.joiner.push(&conversation, &answer, &piece),
            Said::Ended { end, receipt, facts } => {
                self.ended(&answer, end, receipt).await;
                if facts.offline {
                    self.look.notify_one();
                }
                if facts.ask_who {
                    self.read(Wanted::ALL);
                }
            }
        }
    }

    /// Tells the window that an answer is over, exactly once.
    async fn ended(&mut self, answer: &MessageId, end: End, receipt: Option<Receipt>) {
        let Some(running) = self.running.remove(answer) else { return };
        let conversation = running.conversation;
        if let Some((conversation, piece)) = self.joiner.finish(answer) {
            self.shared.event(Event::Text { conversation, answer: answer.clone(), piece }).await;
        }
        let number = receipt.as_ref().filter(|r| r.cost.is_none()).and_then(|r| r.request.parse::<Id<Req>>().ok());
        let whole = matches!(end, End::Finished | End::Length);
        let ended = Event::Ended { conversation: conversation.clone(), answer: answer.clone(), end, receipt };
        self.shared.event(ended).await;
        if let Some(number) = number {
            let asked = (conversation, answer.clone());
            self.unpaid.insert(number, asked.clone());
            // The window asks for the cost of answers that broke off. A whole one that lost only its receipt has none too.
            if whole {
                self.find_cost(asked);
            }
        }
        if !self.flows {
            self.read(Wanted::PAGE);
        }
    }

    async fn reply_over(&mut self, ended: Result<(tokio::task::Id, MessageId), tokio::task::JoinError>) {
        let task = match &ended {
            Ok((task, _)) => *task,
            Err(error) => error.id(),
        };
        let Some(answer) = self.reply_of.remove(&task) else { return };
        if ended.is_err() {
            // It fell over. What it had written is on the disk; what it cost is asked for.
            let request = self.running.get(&answer).and_then(|running| *running.number.borrow());
            let receipt = Receipt {
                request: request.map(|id| id.to_string()).unwrap_or_default(),
                cost: None,
                input: 0,
                output: 0,
                millis: 0,
            };
            self.ended(&answer, End::Broken, Some(receipt)).await;
        }
    }

    // --- costs ---------------------------------------------------------------------------------------------------

    /// Asks the server what an answer cost that did not come with a receipt.
    fn find_cost(&mut self, asked: Asked) {
        let Some(Who { account, .. }) = self.who.clone() else {
            self.unfound.insert(asked);
            return;
        };
        if !self.finding.insert(asked.clone()) {
            return;
        }
        let shared = self.shared.clone();
        self.calls.spawn(async move {
            let (shelf, (conversation, answer)) = (shared.shelf.clone(), asked.clone());
            let open = tokio::task::spawn_blocking(move || shelf.open_answer(&conversation, &answer)).await;
            let cost = match open.ok().flatten() {
                Some(open) => cost_of(&account, &open.lost()).await,
                // Known by now, or gone.
                None => return shared.news(News::Found { place: asked, cost: Ok(Cost::StillRunning) }).await,
            };
            shared.news(News::Found { place: asked, cost }).await;
        });
    }

    /// Writes a cost down and tells the window.
    async fn settle(&mut self, asked: Asked, number: Option<Id<Req>>, cost: Option<Settled>) {
        self.unpaid.retain(|_, other| *other != asked);
        self.unfound.remove(&asked);
        let (conversation, answer) = asked.clone();
        self.on_disk(move |shelf| shelf.settle(&conversation, &answer, cost).map_err(|error| error.to_string()));
        let receipt = Receipt {
            request: number.map(|id| id.to_string()).unwrap_or_default(),
            cost: cost.map(|cost| cost.cost),
            input: cost.map_or(0, |cost| cost.input),
            output: cost.map_or(0, |cost| cost.output),
            millis: cost.and_then(|cost| cost.millis).unwrap_or(0),
        };
        let (conversation, answer) = asked;
        self.shared.event(Event::Cost { conversation, answer, receipt }).await;
    }

    async fn found(&mut self, asked: Asked, cost: Result<Cost, Error>) {
        self.finding.remove(&asked);
        match cost {
            Ok(Cost::Known(receipt)) => {
                let row = &receipt.request;
                self.settle(asked, Some(row.id), Some(settled(row))).await;
            }
            Ok(Cost::Nothing) => {
                let nothing = Settled { cost: Micros::ZERO, input: 0, output: 0, millis: None };
                self.settle(asked, None, Some(nothing)).await;
            }
            Ok(Cost::Unknown) => self.settle(asked, None, None).await,
            // The live events tell it, or the next start asks again.
            Ok(Cost::StillRunning) => {}
            Err(error) if is_network(&error) => {
                self.unfound.insert(asked);
                self.look.notify_one();
            }
            Err(_) => {
                self.unfound.insert(asked);
            }
        }
    }

    // --- news ----------------------------------------------------------------------------------------------------

    async fn hear(&mut self, news: News) {
        match news {
            News::Stored(stored) => self.stored(stored).await,
            News::Site(site) => {
                self.online(true).await;
                self.shared.event(Event::Update(account::update(&site))).await;
                self.site = Some(site);
            }
            News::Away(error) => {
                // A site that answers something else is as far away as one that does not answer.
                drop(error);
                self.online(false).await;
            }
            News::Quiet => self.flows = false,
            News::Connected => {
                self.flows = true;
                self.online(true).await;
                self.requests.clear();
                self.read(Wanted::ALL);
                for asked in std::mem::take(&mut self.unfound) {
                    self.find_cost(asked);
                }
            }
            // What was on its way when somebody else signed in.
            News::Live(turn, _) | News::Fact(turn, _) | News::ReadOver(turn) if turn != self.turn => {}
            News::Live(_, live) => self.live(*live).await,
            News::Fact(_, fact) => self.fact(fact).await,
            News::ReadOver(_) => {
                self.reading = false;
                self.read(Wanted::default());
            }
            News::SignedIn { credential, name } => {
                self.signing_in = None;
                self.locked = false;
                self.sign_in(*credential, name).await;
            }
            News::SignedOut(turn) => {
                if self.credential.is_some() && turn == self.turn {
                    self.forget_account();
                    let shared = self.shared.clone();
                    self.tasks.spawn(async move { drop(account::forget(&shared).await) });
                    self.shared.event(Event::Session(Session::Ended)).await;
                    self.connect();
                }
            }
            News::Secrets(secrets) => {
                self.secrets = secrets.into_iter().collect();
                if !self.keys.is_empty() {
                    self.show_keys().await;
                }
            }
            News::HasSecret(id) => {
                self.secrets.insert(id);
                self.read(Wanted::KEYS);
            }
            News::Found { place, cost } => self.found(place, cost).await,
            News::HeadsWait(waits) => self.heads_wait = waits,
        }
    }

    async fn online(&mut self, online: bool) {
        if self.online != Some(online) {
            self.online = Some(online);
            self.shared.event(Event::Online(online)).await;
        }
    }

    /// What just happened in the account.
    async fn live(&mut self, live: Live) {
        match live {
            Live::Admitted { request } => {
                self.follow(request.clone()).await;
                self.shared.event(Event::Request(Box::new(request))).await;
            }
            Live::FirstByte { request_id, held_idr_micro, input_tokens, .. } => {
                if let Some(row) = self.requests.get_mut(&request_id) {
                    row.held_idr_micro = held_idr_micro;
                    row.input_tokens = input_tokens.unwrap_or(row.input_tokens);
                    let row = row.clone();
                    self.follow(row.clone()).await;
                    self.shared.event(Event::Request(Box::new(row))).await;
                }
            }
            Live::Progress { request_id, output_tokens, cost_idr_micro } => {
                if let Some((conversation, answer)) = self.whose(request_id) {
                    self.shared.event(Event::SoFar { conversation, answer, cost: cost_idr_micro }).await;
                }
                if let Some(row) = self.requests.get_mut(&request_id) {
                    row.output_tokens = output_tokens;
                }
            }
            Live::Settled { request } => {
                self.requests.remove(&request.id);
                if request.state != RequestState::Running
                    && let Some(asked) = self.unpaid.get(&request.id).cloned()
                {
                    self.settle(asked, Some(request.id), Some(settled(&request))).await;
                }
                self.ended.truncate(LAST_ENDED - 1);
                self.ended.push_front(request.clone());
                self.shared.event(Event::Request(Box::new(request))).await;
                self.spent_soon();
            }
            Live::KeyState { key } => {
                match self.keys.iter_mut().find(|known| known.id == key.id) {
                    Some(known) if known.version > key.version => {}
                    Some(known) => *known = key.clone(),
                    None => self.keys.push(key.clone()),
                }
                self.shared.event(Event::Key(Box::new(key))).await;
                self.spent_soon();
            }
            Live::KeyDeleted { key_id } => {
                self.keys.retain(|key| key.id != key_id);
                if self.secrets.remove(&key_id) {
                    let shared = self.shared.clone();
                    self.tasks.spawn_blocking(move || {
                        // What is left of it opens nothing.
                        let _ = shared.credentials.forget_tool(&shared.site, &reply::tool_name(key_id));
                    });
                }
                self.shared.event(Event::KeyGone(key_id)).await;
                self.spent_soon();
            }
            Live::Balance { balance } => {
                self.balance_at = Some(Instant::now());
                self.balance = Some(balance.balance_idr_micro);
                self.shared.event(Event::Balance(balance)).await;
            }
            // The floor grows by a payment.
            Live::PaymentState { .. } => self.spent_soon(),
            // Not charged, and in no list here.
            Live::Refused { .. } => {}
            Live::Resync => self.read(Wanted::ALL),
        }
    }

    fn whose(&self, request: Id<Req>) -> Option<Asked> {
        let mut running = self.running.iter();
        let (answer, running) = running.find(|(_, running)| *running.number.borrow() == Some(request))?;
        Some((running.conversation.clone(), answer.clone()))
    }

    /// Notes a request that runs, and shows on its answer what is held for it.
    async fn follow(&mut self, row: RequestRow) {
        if self.whose(row.id).is_none() && Some(row.key_id) == self.own_key() {
            // Only this app has the key from its sign-in. If just one answer waits for its number, this is it.
            let mut waiting = self.running.values().filter(|running| {
                running.number.borrow().is_none() && running.key == Some(row.key_id) && running.model == row.model
            });
            if let (Some(only), None) = (waiting.next(), waiting.next()) {
                only.number.send_replace(Some(row.id));
            }
        }
        if let Some((conversation, answer)) = self.whose(row.id) {
            self.shared.event(Event::Held { conversation, answer, amount: row.held_idr_micro }).await;
        }
        if self.requests.len() < MOST_RUNNING || self.requests.contains_key(&row.id) {
            self.requests.insert(row.id, row);
        }
    }

    fn spent_soon(&mut self) {
        self.spent_at.get_or_insert(Instant::now() + SPENT_AFTER);
    }

    /// Reads pieces of the account again. While that is going on, further wishes wait and are read once together.
    fn read(&mut self, wanted: Wanted) {
        self.wanted = self.wanted.and(wanted);
        if self.reading || self.wanted.is_nothing() {
            return;
        }
        let Some(who) = self.who.clone() else {
            self.wanted = Wanted::default();
            return;
        };
        self.reading = true;
        self.read_at = Instant::now();
        self.calls.spawn(account::read(who, std::mem::take(&mut self.wanted), self.shared.news.clone()));
    }

    async fn fact(&mut self, fact: Fact) {
        // It was asked for by a sign-in that has ended meanwhile.
        if self.who.is_none() {
            return;
        }
        match fact {
            Fact::Me(me) => {
                self.zone = account::zone_of(&me.time_zone);
                self.shared.event(Event::Zone(self.zone.clone())).await;
                let name = account::name_of(&me);
                self.remember(|known| (known.zone, known.name) = (me.time_zone.clone(), name.clone()));
                self.shared.event(Event::Session(Session::SignedIn { name })).await;
            }
            Fact::Balance(_) if self.balance_at.is_some_and(|at| at >= self.read_at) => {}
            Fact::Balance(balance) => {
                self.balance = Some(balance.balance_idr_micro);
                self.shared.event(Event::Balance(balance)).await;
            }
            Fact::Floor(floor) => self.shared.event(Event::Floor(floor)).await,
            Fact::Keys(mut keys) => {
                for key in &mut keys {
                    if let Some(newer) = self.key(key.id).filter(|known| known.version > key.version) {
                        *key = newer.clone();
                    }
                }
                self.keys = keys;
                self.show_keys().await;
            }
            Fact::Requests(mut rows) => {
                for row in rows.iter_mut().filter(|row| row.state == RequestState::Running) {
                    if let Some(ended) = self.ended.iter().find(|ended| ended.id == row.id) {
                        *row = ended.clone();
                    }
                }
                self.requests = rows
                    .iter()
                    .filter(|row| row.state == RequestState::Running)
                    .map(|row| (row.id, row.clone()))
                    .collect();
                self.shared.event(Event::Requests(rows)).await;
            }
            Fact::Models(models) => {
                self.remember(|known| known.models.clone_from(&models));
                self.shared.event(Event::Models(models)).await;
            }
        }
    }

    async fn show_keys(&self) {
        let own = self.own_key();
        let usable = |key: &Key| Some(key.id) == own || self.secrets.contains(&key.id);
        let usable = self.keys.iter().filter(|key| usable(key)).map(|key| key.id).collect();
        self.shared.event(Event::Keys { keys: self.keys.clone(), own, usable }).await;
    }

    /// Changes what the next start shows first.
    fn remember(&mut self, change: impl FnOnce(&mut Known)) {
        change(&mut self.known);
        lock(&self.shared.known).clone_from(&self.known);
        let shared = self.shared.clone();
        self.tasks.spawn_blocking(move || Known::save(&shared));
    }

    // --- signing in and out --------------------------------------------------------------------------------------

    fn read_sign_in(&mut self) {
        let shared = self.shared.clone();
        self.tasks.spawn(async move {
            let store = shared.clone();
            let read = tokio::task::spawn_blocking(move || store.credentials.load(&store.site)).await;
            shared.news(News::Stored(read.unwrap_or(Err(StoreError::Damaged)))).await;
        });
    }

    async fn stored(&mut self, stored: Result<Option<Credential>, StoreError>) {
        // Somebody was faster and has signed in.
        if self.credential.is_some() {
            return;
        }
        let first = !std::mem::replace(&mut self.locked, matches!(stored, Err(StoreError::Locked)));
        match stored {
            Ok(Some(credential)) => {
                let name = self.known.name.clone();
                return self.sign_in(credential, name).await;
            }
            Ok(None) => {}
            Err(error) if first => self.shared.trouble(account::stored(&self.shared, &error)).await,
            Err(_) => return,
        }
        if self.signing_in.is_none() {
            self.shared.event(Event::Session(Session::SignedOut)).await;
        }
        self.connect();
    }

    async fn sign_in(&mut self, credential: Credential, name: String) {
        self.forget_account();
        self.turn += 1;
        self.who = self.shared.account(&credential).map(|account| Who { account, turn: self.turn });
        self.credential = Some(credential);
        let name = if name.is_empty() { self.shared.site.authority() } else { name };
        self.remember(|known| known.name.clone_from(&name));
        self.shared.event(Event::Zone(self.zone.clone())).await;
        self.shared.event(Event::Session(Session::SignedIn { name })).await;
        let shared = self.shared.clone();
        self.tasks.spawn(async move {
            let store = shared.clone();
            let read = move || store.credentials.tools(&store.site).unwrap_or_default();
            let names = tokio::task::spawn_blocking(read).await.unwrap_or_default();
            shared.news(News::Secrets(names.iter().filter_map(|name| name.parse().ok()).collect())).await;
        });
        self.connect();
    }

    /// Begins to stay connected, as whoever is signed in now.
    fn connect(&mut self) {
        if let Some(older) = self.connection.take() {
            older.abort();
        }
        let stay = account::stay_connected(self.shared.clone(), self.credential.clone(), self.turn, self.look.clone());
        self.connection = Some(self.calls.spawn(stay));
    }

    /// Nothing of the account stays in memory.
    fn forget_account(&mut self) {
        self.credential = None;
        self.who = None;
        self.flows = false;
        self.reading = false;
        self.keys.clear();
        self.secrets.clear();
        self.balance = None;
        self.requests.clear();
        self.balance_at = None;
        self.ended.clear();
        self.spent_at = None;
        self.wanted = Wanted::default();
    }

    fn stop_signing_in(&mut self) {
        if let Some(older) = self.signing_in.take() {
            older.abort();
        }
    }

    async fn sign_out(&mut self) {
        self.stop_signing_in();
        let credential = self.credential.clone();
        self.forget_account();
        self.shared.event(Event::Session(Session::SignedOut)).await;
        self.connect();
        self.remember(|known| known.name.clear());
        // Its key ends with the sign-in, so nothing could be written with it any more.
        for running in self.running.values() {
            running.halt.send_replace(Halt::Stop);
        }
        self.tasks.spawn(account::leave(self.shared.clone(), credential));
    }
}

async fn until(at: Option<Instant>) {
    if let Some(at) = at {
        tokio::time::sleep_until(at).await;
    }
}

fn settled(row: &RequestRow) -> Settled {
    Settled { cost: row.cost_idr_micro, input: row.input_tokens, output: row.output_tokens, millis: row.total_ms }
}
