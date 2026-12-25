use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use blance_client::ask::Models;
use blance_client::config::Config;
use blance_client::credentials::{Credential, Credentials, StoreError};
use blance_client::places::{Places, Vars};
use blance_client::signin::browser::Opener;
use blance_client::update::{InstalledBy, LastLook, notice};
use blance_client::{Account, Error, Fit, Http, Limits, Pause, Program, Site};
use blance_common::{Id, Key as KeyRef, Ms, Origin, Secret, SharedClock, Zone};
use blance_money::Micros;
use blance_money::text::parse_rupiah;
use blance_shapes::ModelCard;

use crate::args::Global;
use crate::fail::{Done, Failure, STOPPED};
use crate::known::Known;
use crate::screen::out::Out;
use crate::screen::when::When;
use crate::typing::Gone;
use crate::world::{Input, World};

/// What every command works with.
pub struct App {
    pub out: Out,
    pub input: Box<dyn Input>,
    pub vars: Vars,
    pub places: Places,
    pub config: Config,
    pub program: PathBuf,
    pub version: String,
    pub clock: SharedClock,
    pub opener: Arc<dyn Opener>,
    pub release_key: Option<String>,
    pub credentials: Arc<Credentials>,
    /// `--yes`
    pub yes: bool,
    pub verbose: bool,
    base_url: Option<String>,
    pause: Arc<dyn Pause>,
    limits: Limits,
    http: Option<Http>,
}

/// Who pays for model requests, and how to ask.
#[derive(Clone)]
pub struct Payer {
    pub models: Models,
    /// `None`: only a key is there. Then prices and receipts cannot be looked up.
    pub account: Option<Account>,
    pub key: Option<Id<KeyRef>>,
    pub site: Origin,
    since: Ms,
}

/// The models that can be used, and whether their prices are known.
#[derive(Clone, Debug)]
pub struct Cards {
    pub list: Vec<ModelCard>,
    pub priced: bool,
}

/// How long the look for a new version may hold up a command.
const LOOK: Duration = Duration::from_millis(1500);

impl App {
    /// Reads the settings. Nothing is asked of any server or keychain yet.
    pub fn new(world: World, all: &Global) -> Result<Self, Box<(Failure, Out)>> {
        let mut out = Out::new(world.stdout, world.stderr, &world.term, all.json, all.quiet);
        let paid = ["BLANCE_API_KEY", "BLANCE_TOKEN"].iter().any(|name| world.vars.get(name).is_some());
        let home = Places::find(&world.vars, world.system);
        let homeless = home.is_none();
        // A service on a server often has no home. With a key it can ask all the same; nothing is kept then.
        let places = home.or_else(|| paid.then(Places::nowhere)).ok_or_else(|| {
            Failure::failed("no_home", "There is no home folder.")
                .todo("Set HOME to a full path, or BLANCE_API_KEY to a key.")
        });
        let config = places.and_then(|places| Ok((Config::open(&places, &world.vars)?, places)));
        let (mut config, places) = match config {
            Ok(both) => both,
            Err(failure) => return Err(Box::new((failure, out))),
        };
        config.settings.save_history &= !homeless;
        out.wish(if all.no_color { blance_client::config::Theme::None } else { config.theme() });
        Ok(Self {
            out,
            input: world.input,
            credentials: Arc::new(Credentials::new(&places, Program::Cli, world.keychain)),
            vars: world.vars,
            places,
            config,
            program: world.program,
            version: world.version,
            clock: world.clock,
            opener: world.opener,
            release_key: world.release_key,
            yes: all.yes,
            verbose: all.verbose,
            base_url: all.base_url.clone(),
            pause: world.pause,
            limits: world.limits,
            http: None,
        })
    }

    pub fn now(&self) -> Ms {
        self.clock.now()
    }

    /// The connections. They are made when the first one is needed: reading the root certificates takes a moment.
    pub fn http(&mut self) -> Done<Http> {
        if let Some(http) = &self.http {
            return Ok(http.clone());
        }
        let http = Http::builder(Program::Cli, &self.version)
            .clock(self.clock.clone())
            .pause(self.pause.clone())
            .limits(self.limits)
            .build()?;
        self.http = Some(http.clone());
        Ok(http)
    }

    /// The address of the site that this call is for.
    pub fn origin(&self) -> Done<Origin> {
        Ok(self.config.site(self.base_url.as_deref())?)
    }

    /// Asks the site what it is.
    pub async fn site(&mut self) -> Done<Site> {
        let origin = self.origin()?;
        let http = self.http()?;
        Ok(Site::find(&http, &origin).await?)
    }

    /// Does something with the keychain or the file, away from the thread that waits for the network.
    pub async fn stored<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Credentials) -> Result<T, StoreError> + Send + 'static,
    ) -> Done<T> {
        let credentials = self.credentials.clone();
        let done = tokio::task::spawn_blocking(move || work(&credentials)).await;
        Ok(done.map_err(|_| Failure::failed("credentials", "The stored sign-in cannot be read."))??)
    }

    /// The sign-in for this site, if there is one.
    pub async fn credential(&self) -> Done<Option<Credential>> {
        let origin = self.origin()?;
        self.stored(move |c| c.load(&origin)).await
    }

    /// The account: `BLANCE_TOKEN` for servers, else the sign-in on this computer.
    pub async fn account(&mut self) -> Done<Account> {
        let origin = self.origin()?;
        if let Some(token) = self.token_of_environment()? {
            return Ok(Account::new(&self.http()?, &origin, token));
        }
        match self.credential().await? {
            Some(Credential { token: Some(token), .. }) => Ok(Account::new(&self.http()?, &origin, token)),
            Some(_) => Err(Failure::new(
                blance_client::Kind::SignIn,
                "not_signed_in",
                "Only a key is stored here. It can ask models, but it cannot read the account.",
            )
            .todo("Run: blance login")),
            None => Err(Error::NotSignedIn.into()),
        }
    }

    fn token_of_environment(&self) -> Done<Option<Secret<String>>> {
        let Some(token) = self.vars.get("BLANCE_TOKEN") else { return Ok(None) };
        if token.starts_with("blc_") && token.bytes().all(|b| b.is_ascii_graphic()) {
            Ok(Some(Secret::new(token.to_owned())))
        } else {
            Err(Failure::usage("BLANCE_TOKEN does not hold a token of this service."))
        }
    }

    /// Who pays for a question: `BLANCE_API_KEY`, else the key of the sign-in.
    pub async fn payer(&mut self) -> Done<Payer> {
        let origin = self.origin()?;
        let key = self.config.api_key();
        let stored = match self.credential().await {
            // A key of the environment pays, whatever the keychain says.
            Err(_) if key.is_some() => None,
            stored => stored?,
        };
        if let Some(key) = key {
            let api = match stored {
                Some(credential) => credential.api,
                None => self.site().await?.api,
            };
            let models = Models::new(&self.http()?, &origin, &api, key);
            return Ok(Payer { models, account: None, key: None, site: origin, since: Ms::default() });
        }
        if self.vars.get("BLANCE_API_KEY").is_some() {
            return Err(Failure::usage("BLANCE_API_KEY does not hold a key."));
        }
        let Some(credential) = stored else { return Err(Error::NotSignedIn.into()) };
        let http = self.http()?;
        Ok(Payer {
            models: Models::new(&http, &origin, &credential.api, credential.key),
            account: credential.token.map(|token| Account::new(&http, &origin, token)),
            key: credential.key_id,
            site: origin,
            since: credential.since,
        })
    }

    async fn since(&self) -> Ms {
        self.credential().await.ok().flatten().map_or_else(Ms::default, |c| c.since)
    }

    /// The models for a payer. A list from the last day is good enough when `fresh` is not asked for.
    pub async fn cards(&mut self, payer: &Payer, fresh: bool) -> Done<Cards> {
        let mut known = Known::of(&self.places, &payer.site, payer.since);
        let now = self.now();
        if !fresh && known.models_are_fresh(now) && known.priced == payer.account.is_some() {
            return Ok(Cards { list: known.models, priced: known.priced });
        }
        let list = match &payer.account {
            Some(account) => account.models().await?,
            None => payer.models.list().await?.into_iter().map(card_without_price).collect(),
        };
        known.set_models(&list, payer.account.is_some(), now);
        known.save(&self.places);
        Ok(Cards { list, priced: known.priced })
    }

    /// Remembers something about the account for the next call and for the shell.
    pub async fn remember(&self, change: impl FnOnce(&mut Known)) {
        let Ok(origin) = self.origin() else { return };
        let mut known = Known::of(&self.places, &origin, self.since().await);
        change(&mut known);
        known.save(&self.places);
    }

    /// The zone of the account and the present. The zone is asked for once.
    pub async fn when(&mut self, account: &Account) -> Done<When> {
        let origin = self.origin()?;
        let known = Known::of(&self.places, &origin, self.since().await);
        let zone = match known.zone.as_deref().and_then(|name| Zone::parse(name).ok()) {
            Some(zone) => zone,
            None => {
                let me = account.me().await?;
                self.remember(|known| known.zone = Some(me.time_zone.clone())).await;
                Zone::parse(&me.time_zone).unwrap_or_else(|_| Zone::jakarta())
            }
        };
        Ok(When { zone, now: self.now() })
    }

    /// The stored key may go only to the address that the site named at sign-in (35-security.md 12).
    pub async fn same_address(&self, site: &Site) -> Done {
        match self.credential().await? {
            Some(credential) => Ok(credential.check(site)?),
            None => Ok(()),
        }
    }

    /// The zone without asking anybody.
    pub fn local_when(&self) -> When {
        let zone = Known::any(&self.places).zone.and_then(|name| Zone::parse(&name).ok());
        When { zone: zone.unwrap_or_else(Zone::jakarta), now: self.now() }
    }

    /// The models, for lists of prices. A token of the environment may read them, too.
    pub async fn offered(&mut self) -> Done<Cards> {
        if self.vars.get("BLANCE_TOKEN").is_none() {
            let payer = self.payer().await?;
            return self.cards(&payer, true).await;
        }
        let list = self.account().await?.models().await?;
        let now = self.now();
        self.remember(|known| known.set_models(&list, true, now)).await;
        Ok(Cards { list, priced: true })
    }

    /// One question of a plain chat. Ctrl+C ends it with the exit code for that: after the first answer the system leaves
    /// this to us, so somebody has to listen while the keyboard is read.
    pub async fn typed(&mut self) -> Done<Option<String>> {
        let seen = self.out.term.input && !self.out.term.dumb;
        let _marks = if seen { self.input.mark_pasted() } else { None };
        let mut input = std::mem::replace(&mut self.input, Box::new(Gone));
        let reading = tokio::task::spawn_blocking(move || {
            let read = input.question();
            (input, read)
        });
        tokio::select! {
            done = reading => {
                let (input, read) = done.map_err(|_| no_input())?;
                self.input = input;
                Ok(read?)
            }
            _ = tokio::signal::ctrl_c() => Err(Failure::silent(STOPPED)),
        }
    }

    /// Everything on standard input. When it takes long, somebody at a terminal hears what the program waits for.
    pub async fn piped(&mut self, most: u64) -> Done<Vec<u8>> {
        let mut input = std::mem::replace(&mut self.input, Box::new(Gone));
        let mut reading = tokio::task::spawn_blocking(move || {
            let read = input.all(most);
            (input, read)
        });
        let done = match tokio::time::timeout(Duration::from_secs(1), &mut reading).await {
            Ok(done) => done,
            Err(_) => {
                self.out.passing("Waiting for the end of standard input. Ctrl+C stops.")?;
                let done = reading.await;
                self.out.passing("")?;
                done
            }
        };
        let (input, read) = done.map_err(|_| no_input())?;
        self.input = input;
        Ok(read?)
    }

    /// Asks for a yes. Without a terminal only `--yes` counts, so that a script never waits and never destroys by accident.
    pub fn confirm(&mut self, question: &str) -> Done<bool> {
        if self.yes {
            return Ok(true);
        }
        if !self.out.term.input || self.out.json {
            return Err(
                Failure::usage(format!("{question} Nobody can answer here.")).todo("Add --yes if you are sure.")
            );
        }
        self.out.prompt(&format!("{question} [y/N] "))?;
        let answer = self.input.line()?.unwrap_or_default().trim().to_ascii_lowercase();
        Ok(matches!(answer.as_str(), "y" | "yes" | "ya"))
    }

    /// Asks for an amount until one is typed.
    pub fn ask_amount(&mut self, question: &str) -> Done<Option<Micros>> {
        for _ in 0..3 {
            self.out.prompt(&format!("{question} "))?;
            let Some(text) = self.input.line()? else { return Ok(None) };
            match parse_rupiah(&text) {
                Ok(amount) if amount.is_positive() => return Ok(Some(amount)),
                _ => self.out.warn("Write an amount in rupiah, for example 50.000.")?,
            }
        }
        Ok(None)
    }

    /// Opens a page of the site, or says where it is.
    pub fn open(&mut self, address: &str) -> Done<bool> {
        let far = self.vars.get("SSH_CONNECTION").is_some();
        let opened = !far && self.opener.open(address);
        Ok(opened)
    }

    /// Once a day, after a command whose words a person reads: is there a newer version? A failure is not worth a word.
    pub async fn look_for_update(&mut self) {
        let wanted = self.out.term.error && !self.out.quiet && !self.out.json && self.config.may_look_for_updates();
        if !wanted || !LastLook::new(&self.places, Program::Cli).is_due(&*self.clock) {
            return;
        }
        let Ok(Ok(site)) = tokio::time::timeout(LOOK, self.site()).await else { return };
        if let Err(moved) = self.same_address(&site).await {
            let todo = moved.todo.unwrap_or_default();
            let _ = self.out.warn(&format!("\n{} {todo}", moved.what));
        }
        let latest = match &site.fit {
            Fit::Current => return,
            Fit::Newer(latest) | Fit::TooOld { latest, .. } => latest.clone(),
        };
        let line = notice(&latest, &self.version, InstalledBy::of(&self.program));
        let _ = self.out.say_in(crate::screen::paint::Ink::Quiet, &format!("\n{line}"));
    }
}

fn no_input() -> Failure {
    Failure::failed("streams", "Standard input cannot be read.")
}

/// An ordinary key sees names and sizes only. What nobody told us stays empty.
fn card_without_price(model: blance_client::ask::ModelName) -> ModelCard {
    ModelCard {
        name: if model.display_name.is_empty() { model.id.clone() } else { model.display_name },
        id: model.id,
        maker: model.owned_by,
        description: String::new(),
        context_tokens: model.context_tokens,
        max_output_tokens: model.max_output_tokens,
        input: Vec::new(),
        features: Vec::new(),
        endpoints: Vec::new(),
        price: blance_shapes::Price::default(),
        retires_at: None,
        available: true,
    }
}
