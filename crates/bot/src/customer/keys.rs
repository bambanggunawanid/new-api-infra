//! The list of keys, and pausing one. The bot can take back only its own pause, for ten minutes; it never makes, shows or
//! changes a key.

use blance_shapes::{Key, KeyState};

use super::*;
use crate::telegram::button;

const PER_PAGE: usize = 8;

/// As long as the server lets the bot take back a pause.
pub(super) const UNDO: Duration = Duration::from_secs(600);
/// Pauses of one person that are remembered, and buttons for them above the list.
const MOST_UNDOS: usize = 8;

impl Bot {
    /// The page of keys as a new message, or in the place of `message`. `news` stands above it: what just happened to a key.
    pub(super) async fn keys(&self, reader: &Reader, message: Option<i64>, page: usize, news: Option<String>) {
        let id = reader.id;
        let keys = match self.home.server.ask(|server| async move { server.keys(id).await }).await {
            Ok(keys) => keys,
            Err(error) => return self.sorry(reader, &error).await,
        };
        if keys.is_empty() {
            return self.show(id, message, Text::plain(words::no_keys(reader.lang))).await;
        }
        let pages = keys.len().div_ceil(PER_PAGE);
        let page = page.clamp(1, pages);
        let shown = &keys[(page - 1) * PER_PAGE..keys.len().min(page * PER_PAGE)];
        let support = self.home.facts().support_email;
        let text = words::keys(reader.lang, shown, (page, pages), news.as_deref(), &support);
        let undos = self.undos(id);
        let undos: Vec<&Key> = undos.iter().filter_map(|undo| keys.iter().find(|key| key.id == *undo)).collect();
        self.show(id, message, text.with(buttons(reader.lang, shown, (page, pages), &undos))).await;
    }

    /// Keys whose pause this person can take back, the newest first.
    fn undos(&self, person: i64) -> Vec<Id<KeyRef>> {
        let now = self.home.now();
        let mut memory = self.memory();
        let pauses = memory.pauses.get(person, now).into_iter().flatten();
        pauses.filter(|(_, until)| *until > now).map(|(key, _)| *key).collect()
    }

    /// Remembers a pause of the bot, or forgets one that is over.
    fn remember_pause(&self, person: i64, key: Id<KeyRef>, is_paused: bool) {
        let now = self.home.now();
        let mut memory = self.memory();
        let mut pauses = memory.pauses.remove(person).unwrap_or_default();
        pauses.retain(|(old, until)| *old != key && *until > now);
        if is_paused {
            pauses.insert(0, (key, now.plus(UNDO)));
            pauses.truncate(MOST_UNDOS);
        }
        if !pauses.is_empty() {
            memory.pauses.put(person, pauses, now);
        }
    }

    pub(super) async fn press_key(&self, reader: &Reader, message: i64, what: &str, page: usize, key: &str) {
        let Ok(key) = key.parse::<Id<KeyRef>>() else { return };
        let news = match if what == "pause" { self.pause(reader, key).await } else { self.undo(reader, key).await } {
            Ok(news) => news,
            Err(error) if is_unknown(&error) => {
                self.remember_pause(reader.id, key, false);
                words::key_is_gone(reader.lang)
            }
            Err(error) => return self.sorry(reader, &error).await,
        };
        self.keys(reader, Some(message), page, Some(news)).await;
    }

    async fn pause(&self, reader: &Reader, key: Id<KeyRef>) -> Result<String, Error> {
        let (person, lang) = (reader.id, reader.lang);
        let paused = self.home.server.ask(|server| async move { server.pause_key(person, key).await }).await?;
        self.remember_pause(person, key, paused.can_undo);
        let name = &paused.key.name;
        Ok(match paused.key.state {
            _ if paused.can_undo => words::paused(lang, name),
            KeyState::Paused => words::already_paused(lang, name),
            _ => words::did_not_work(lang, name),
        })
    }

    async fn undo(&self, reader: &Reader, key: Id<KeyRef>) -> Result<String, Error> {
        let (person, lang) = (reader.id, reader.lang);
        let done = self.home.server.ask(|server| async move { server.resume_key(person, key).await }).await;
        let words = match done {
            Ok(key) => words::resumed(lang, &key.name),
            Err(error) if error.is(Code::ConfirmInBrowser) => words::only_on_the_website(lang),
            Err(error) => return Err(error),
        };
        self.remember_pause(person, key, false);
        Ok(words)
    }
}

/// `undos`: keys of any page, so that nobody has to look for the one that was paused by mistake.
fn buttons(
    lang: Lang,
    shown: &[Key],
    (page, pages): (usize, usize),
    undos: &[&Key],
) -> Vec<Vec<crate::telegram::Button>> {
    let undos = undos.iter().filter(|key| key.state == KeyState::Paused);
    // On top, where the finger still is.
    let mut rows: Vec<_> =
        undos.map(|key| vec![button(words::undo(lang, &key.name), format!("k:undo:{page}:{}", key.id))]).collect();
    let working = |key: &&Key| !matches!(key.state, KeyState::Paused | KeyState::Blocked | KeyState::Expired);
    let pauses = shown.iter().filter(working);
    rows.extend(pauses.map(|key| vec![button(words::pause(lang, &key.name), format!("k:pause:{page}:{}", key.id))]));
    let mut turn = Vec::new();
    if page > 1 {
        turn.push(button(words::previous(lang), format!("k:{}", page - 1)));
    }
    if page < pages {
        turn.push(button(words::next(lang), format!("k:{}", page + 1)));
    }
    if !turn.is_empty() {
        rows.push(turn);
    }
    rows
}
