//! What the server says about the account: the way to it, the live events, the numbers, signing in and out, keys.

use std::sync::Arc;
use std::time::Duration;

use blance_client::credentials::{Credential, Kept, StoreError};
use blance_client::places::device_name;
use blance_client::signin::{SignInError, Wish, browser, device, sign_out};
use blance_client::{Account, Error, Fit, LiveItem, RequestQuery, Site};
use blance_common::{Id, Key as KeyRef, Zone};
use blance_money::Micros;
use blance_shapes::{
    Balance, CapPeriod, Code, Floor, Key, KeyChange, KeySwitch, Live, Me, ModelCard, NewKey, RequestRow,
};
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, mpsc};

use super::reply::{plain, tool_name};
use super::shelf::lock;
use super::{News, Shared, Who};
use crate::engine::Event;
use crate::model::{Account as Shown, SignIn, Update};

/// Between two looks for the server while it cannot be reached. The live stream alone would wait up to a minute.
const LOOK_AGAIN: Duration = Duration::from_secs(5);
/// The address, the newest version and the prices are asked for again after this time.
const A_DAY: Duration = Duration::from_secs(24 * 60 * 60);
/// So many attempts of the live stream may fail before the way to the server is looked at. The first end is usual: the
/// server closes the stream every 30 minutes and before a deploy.
const MOST_FAILURES: u32 = 2;

/// What the account was like when the app was used last, so that it can show something before the server has answered.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Known {
    pub site: String,
    pub name: String,
    pub zone: String,
    pub models: Vec<ModelCard>,
}

impl Known {
    fn file(shared: &Shared) -> std::path::PathBuf {
        shared.places.state.join("desktop-known.json")
    }

    /// Reads it, if it is about this site.
    pub fn load(shared: &Shared) -> Self {
        let raw = blance_client::files::read_at_most(&Self::file(shared), 4 * 1024 * 1024).ok().flatten();
        let known: Self = raw.and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default();
        if known.site == shared.site.to_string() { known } else { Self::default() }
    }

    /// Writes down what is known at this moment. Two that come at the same time follow each other, so the newest is last.
    pub fn save(shared: &Shared) {
        let _pen = lock(&shared.pen);
        let known = Self { site: shared.site.to_string(), ..lock(&shared.known).clone() };
        // It only saves a moment at the next start.
        if let Ok(raw) = serde_json::to_vec(&known) {
            let _ = blance_client::files::write_private(&Self::file(shared), &raw);
        }
    }
}

/// How the person is called in the window.
pub(super) fn name_of(me: &Me) -> String {
    me.email.clone().unwrap_or_else(|| me.username.clone())
}

/// A piece of the account that was read again.
#[derive(Clone, Debug)]
pub(super) enum Fact {
    Me(Box<Me>),
    Balance(Balance),
    Floor(Box<Floor>),
    Keys(Vec<Key>),
    Requests(Vec<RequestRow>),
    Models(Vec<ModelCard>),
}

/// Which pieces to read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Wanted {
    /// Balance and requests.
    pub numbers: bool,
    pub keys: bool,
    pub floor: bool,
    /// Who it is, and the models.
    pub prices: bool,
}

impl Wanted {
    pub const ALL: Self = Self { numbers: true, keys: true, floor: true, prices: true };
    pub const PAGE: Self = Self { prices: false, ..Self::ALL };
    pub const KEYS: Self = Self { numbers: false, keys: true, floor: false, prices: false };
    /// What the live events do not tell after a request: the floor, and what a key has spent (50-web.md, `key_state`).
    pub const SPENT: Self = Self { floor: true, ..Self::KEYS };

    pub const fn and(self, other: Self) -> Self {
        Self {
            numbers: self.numbers || other.numbers,
            keys: self.keys || other.keys,
            floor: self.floor || other.floor,
            prices: self.prices || other.prices,
        }
    }

    pub fn is_nothing(self) -> bool {
        self == Self::default()
    }
}

/// Reads pieces of the account at the same time and tells each as soon as it is there.
pub(super) async fn read(Who { account, turn }: Who, wanted: Wanted, news: mpsc::Sender<News>) {
    let tell = async |fact: Result<Fact, Error>| {
        let item = match fact {
            Ok(fact) => News::Fact(turn, fact),
            Err(error) if error.signed_out() => News::SignedOut(turn),
            // The live stream and the next look at the way to the server say when it is gone.
            Err(_) => return,
        };
        let _ = news.send(item).await;
    };
    let query = RequestQuery { limit: Some(u16::try_from(Shown::REQUESTS).unwrap_or(30)), ..RequestQuery::default() };
    let balance = async {
        if wanted.numbers {
            tell(account.balance().await.map(Fact::Balance)).await;
        }
    };
    let keys = async {
        if wanted.keys {
            tell(account.keys().await.map(|page| Fact::Keys(page.keys))).await;
        }
    };
    let requests = async {
        if wanted.numbers {
            tell(account.requests(&query).await.map(|page| Fact::Requests(page.data))).await;
        }
    };
    let floor = async {
        if wanted.floor {
            tell(account.floor(None).await.map(|floor| Fact::Floor(Box::new(floor)))).await;
        }
    };
    let me = async {
        if wanted.prices {
            tell(account.me().await.map(|me| Fact::Me(Box::new(me)))).await;
        }
    };
    let models = async {
        if wanted.prices {
            tell(account.models().await.map(Fact::Models)).await;
        }
    };
    tokio::join!(balance, keys, requests, floor, me, models);
    let _ = news.send(News::ReadOver(turn)).await;
}

/// Keeps the way to the server open as long as this sign-in lasts. `look` asks to test it now.
pub(super) async fn stay_connected(shared: Arc<Shared>, credential: Option<Credential>, turn: u64, look: Arc<Notify>) {
    loop {
        let site = match Site::find(&shared.http, &shared.site).await {
            Ok(site) => site,
            Err(error) => {
                shared.news(News::Away(error)).await;
                let _ = tokio::time::timeout(LOOK_AGAIN, look.notified()).await;
                continue;
            }
        };
        shared.news(News::Site(Box::new(site.clone()))).await;
        let Some(credential) = &credential else {
            let _ = tokio::time::timeout(A_DAY, look.notified()).await;
            continue;
        };
        if let Err(moved) = credential.check(&site) {
            shared.trouble(moved.to_string()).await;
            return shared.news(News::SignedOut(turn)).await;
        }
        let Some(account) = shared.account(credential) else { return };
        let began = tokio::time::Instant::now();
        let how = listen(&shared, &account, turn, &look).await;
        shared.news(News::Quiet).await;
        match how {
            Listened::SignedOut => return shared.news(News::SignedOut(turn)).await,
            Listened::Asked => {}
            Listened::Lost if began.elapsed() > LOOK_AGAIN => {}
            // A server that closes every stream at once must not be asked again and again without a pause.
            Listened::Lost | Listened::Refused => {
                let _ = tokio::time::timeout(LOOK_AGAIN, look.notified()).await;
            }
        }
    }
}

enum Listened {
    /// The way to the server has to be looked at again.
    Lost,
    /// Somebody asked for that.
    Asked,
    /// The server is there and does not give events now.
    Refused,
    SignedOut,
}

async fn listen(shared: &Shared, account: &Account, turn: u64, look: &Notify) -> Listened {
    let mut live = account.live();
    let mut failures = 0;
    let day = tokio::time::sleep(A_DAY);
    tokio::pin!(day);
    loop {
        let item = tokio::select! {
            item = live.next() => item,
            () = look.notified() => return Listened::Asked,
            () = &mut day => return Listened::Lost,
        };
        match item {
            Ok(LiveItem::Connected) => shared.news(News::Connected).await,
            Ok(LiveItem::Event(event)) => {
                failures = 0;
                shared.news(News::Live(turn, event)).await;
            }
            Ok(LiveItem::Waiting(_)) => {
                failures += 1;
                if failures >= MOST_FAILURES {
                    return Listened::Lost;
                }
            }
            Err(error) if error.signed_out() => return Listened::SignedOut,
            Err(_) => return Listened::Refused,
        }
    }
}

/// What the site says about the version of this app.
pub(super) fn update(site: &Site) -> Option<Update> {
    // The page lists the files for each system and says how a copy from a store or a package is updated.
    let page = site.page("/apps");
    match &site.fit {
        Fit::Current => None,
        Fit::Newer(latest) => Some(Update { latest: latest.clone(), needed: false, page }),
        Fit::TooOld { latest, .. } => Some(Update { latest: latest.clone(), needed: true, page }),
    }
}

/// Signs in with the browser, or with a code that is typed on another device.
pub(super) async fn sign_in(shared: Arc<Shared>, with_code: bool, old: Option<Credential>) {
    match try_to_sign_in(&shared, with_code).await {
        Ok((credential, me)) => {
            let kept = {
                let (shared, credential) = (shared.clone(), credential.clone());
                tokio::task::spawn_blocking(move || shared.credentials.save(&credential)).await
            };
            match kept {
                Ok(Ok(Kept::Keychain)) => {}
                Ok(Ok(Kept::File(_))) => shared.event(Event::NoKeychain).await,
                Ok(Err(error)) => shared.trouble(stored(&shared, &error)).await,
                Err(_) => {}
            }
            let name = me.as_ref().map_or_else(|| shared.site.authority(), name_of);
            shared.news(News::SignedIn { credential: Box::new(credential), name }).await;
            // The key of the old sign-in would otherwise go on without anybody using it.
            if let Some(old) = old
                && let Ok(site) = Site::find(&shared.http, &shared.site).await
            {
                let _ = sign_out(&shared.http, &site, &old).await;
            }
        }
        Err(why) => shared.event(Event::SigningIn(Some(SignIn::Failed(why)))).await,
    }
}

async fn try_to_sign_in(shared: &Shared, with_code: bool) -> Result<(Credential, Option<Me>), String> {
    let words = shared.shelf.words();
    let in_words = |error: SignInError| match error {
        SignInError::Client(error) => plain(&error, words),
        SignInError::Denied => {
            words.t("The sign-in was refused on the website.", "Permintaan masuk ditolak di situs web.").to_owned()
        }
        SignInError::Expired => {
            words.t("The sign-in took too long. Try again.", "Waktu masuk habis. Coba lagi.").to_owned()
        }
        SignInError::Spoiled => words
            .t("The sign-in could not be completed. Try again.", "Proses masuk tidak selesai. Coba lagi.")
            .to_owned(),
        error @ SignInError::NoListener(_) => error.to_string(),
    };
    let site = Site::find(&shared.http, &shared.site).await.map_err(|error| plain(&error, words))?;
    shared.news(News::Site(Box::new(site.clone()))).await;
    let wish = Wish::everything(&device_name(&shared.vars));
    let in_browser = if with_code {
        None
    } else {
        match browser::begin(&shared.http, &site, &wish).await {
            Ok(pending) => {
                let opener = shared.opener.clone();
                let opened = tokio::task::spawn_blocking(move || {
                    let opened = pending.open(&*opener);
                    (pending, opened)
                });
                // Without a browser here the code is the way that is left.
                opened.await.ok().filter(|(_, opened)| *opened).map(|(pending, _)| pending)
            }
            Err(SignInError::NoListener(_)) => None,
            Err(error) => return Err(in_words(error)),
        }
    };
    let credential = match in_browser {
        Some(pending) => {
            shared.event(Event::SigningIn(Some(SignIn::Browser))).await;
            pending.finish().await
        }
        None => {
            let pending = device::begin(&shared.http, &site, &wish).await.map_err(in_words)?;
            let code = SignIn::Code { code: pending.code.clone(), page: pending.page.clone(), until: pending.until };
            shared.event(Event::SigningIn(Some(code))).await;
            pending.finish().await
        }
    };
    let credential = credential.map_err(in_words)?;
    let me = match shared.account(&credential) {
        Some(account) => account.me().await.ok(),
        None => None,
    };
    Ok((credential, me))
}

/// Ends the device on the server and forgets the sign-in here. The conversations stay.
pub(super) async fn leave(shared: Arc<Shared>, credential: Option<Credential>) {
    let words = shared.shelf.words();
    // First here: the app can be closed while the server does not answer, and must not be signed in at the next start.
    if let Err(error) = forget(&shared).await {
        shared.trouble(stored(&shared, &error)).await;
    }
    let told = match &credential {
        Some(credential) => match Site::find(&shared.http, &shared.site).await {
            Ok(site) => sign_out(&shared.http, &site, credential).await,
            Err(error) => Err(error),
        },
        None => Ok(()),
    };
    if told.is_err() {
        shared
            .trouble(
                words
                    .t(
                        "You are signed out here, but the website could not be told. Remove this computer there under Devices.",
                        "Anda sudah keluar di sini, tetapi situs web belum tahu. Hapus komputer ini di sana di halaman Perangkat.",
                    )
                    .to_owned(),
            )
            .await;
    }
}

/// Forgets the stored sign-in.
pub(super) async fn forget(shared: &Arc<Shared>) -> Result<(), StoreError> {
    let shared = shared.clone();
    let forgotten = tokio::task::spawn_blocking(move || shared.credentials.forget(&shared.site));
    forgotten.await.unwrap_or(Err(StoreError::Damaged))
}

/// The sentences of the store name a command of the command line.
pub(super) fn stored(shared: &Shared, error: &StoreError) -> String {
    match error {
        StoreError::Damaged => shared
            .shelf
            .words()
            .t("The stored sign-in is damaged. Sign in again.", "Data masuk yang tersimpan rusak. Masuk lagi.")
            .to_owned(),
        other => other.to_string(),
    }
}

// --- keys --------------------------------------------------------------------------------------------------------

/// Makes a key and keeps its secret, so that the app can spend with it.
pub(super) async fn make_key(shared: Arc<Shared>, who: Who, name: String, cap: Micros, period: CapPeriod) {
    let new =
        NewKey { name, cap_idr_micro: Some(cap), cap_period: period, models: None, addresses: None, expires_at: None };
    let made = match who.account.create_key(&new).await {
        Ok(made) => made,
        Err(error) => return refuse(&shared, who.turn, None, &error).await,
    };
    let kept = {
        let tool = blance_client::credentials::ToolKey {
            key: blance_common::Secret::new(made.secret.clone()),
            key_id: Some(made.key.id),
        };
        let (shared, name) = (shared.clone(), tool_name(made.key.id));
        tokio::task::spawn_blocking(move || shared.credentials.save_tool(&shared.site, &name, &tool)).await
    };
    let id = made.key.id;
    // Shown first: the secret is seen only this once, whatever happened to the copy.
    shared.event(Event::KeyMade { key: Box::new(made.key), secret: made.secret.into() }).await;
    match kept {
        Ok(Ok(_)) => shared.news(News::HasSecret(id)).await,
        Ok(Err(error)) => shared.trouble(stored(&shared, &error)).await,
        Err(_) => {}
    }
}

/// Changes the cap. `version` is that of the key as the customer sees it.
pub(super) async fn set_cap(shared: Arc<Shared>, who: Who, id: Id<KeyRef>, cap: Micros, version: i64) {
    let Who { account, turn } = who;
    let change = |version| KeyChange { version, cap_idr_micro: Some(cap), ..KeyChange::default() };
    let changed = match account.change_key(id, &change(version)).await {
        // The spending of the key also moves its version. The cap that is wished for stays the same.
        Err(error) if error.is(Code::VersionConflict) => match account.key(id).await {
            Ok(key) => account.change_key(id, &change(key.version)).await,
            Err(error) => Err(error),
        },
        other => other,
    };
    changed_key(&shared, turn, id, changed).await;
}

/// Pauses a key, or lets it run again.
pub(super) async fn pause(shared: Arc<Shared>, Who { account, turn }: Who, id: Id<KeyRef>, paused: bool) {
    let switch = if paused { KeySwitch::Paused } else { KeySwitch::Working };
    let changed = account.switch_key(id, switch).await;
    changed_key(&shared, turn, id, changed).await;
}

async fn changed_key(shared: &Shared, turn: u64, id: Id<KeyRef>, changed: Result<Key, Error>) {
    match changed {
        Ok(key) => shared.news(News::Live(turn, Box::new(Live::KeyState { key }))).await,
        Err(error) => refuse(shared, turn, Some(id), &error).await,
    }
}

async fn refuse(shared: &Shared, turn: u64, key: Option<Id<KeyRef>>, error: &Error) {
    if error.signed_out() {
        return shared.news(News::SignedOut(turn)).await;
    }
    let page = error.refused().filter(|r| r.known() == Some(Code::ConfirmInBrowser)).and_then(|r| r.detail.url.clone());
    let message = plain(error, shared.shelf.words());
    shared.event(Event::KeyRefused { key, message, page }).await;
}

/// The zone of an account. A name that this app does not know is not a reason to show no times.
pub(super) fn zone_of(name: &str) -> Zone {
    Zone::parse(name).unwrap_or_else(|_| Zone::jakarta())
}
