//! Knowing who writes, and saying something back.

use super::*;

impl Bot {
    /// Looks up who writes. `None`: our server is away, and the person was told.
    pub(super) async fn reader(self: &Arc<Self>, person: &Person) -> Option<Reader> {
        let (id, in_app) = (person.id, Lang::of_app(&person.language_code));
        match self.home.server.ask(|server| async move { server.user(id).await }).await {
            Ok(user) => {
                let lang = if user.language == "id" { Lang::Id } else { Lang::En };
                self.memory().languages.put(id, lang, self.home.now());
                if user.blocked {
                    self.tell_is_back(id);
                }
                if !user.linked {
                    self.forget(id);
                }
                Some(Reader { id, lang, user: Some(user) })
            }
            Err(error) if is_unknown(&error) => {
                // Disconnected, perhaps on the website: the conversation belonged to that account.
                self.forget(id);
                Some(Reader { id, lang: in_app, user: None })
            }
            Err(error) => {
                self.sorry(&Reader { id, lang: in_app, user: None }, &error).await;
                None
            }
        }
    }

    /// The account behind a reader, if everything works. Otherwise the person hears what is missing.
    pub(super) async fn guest<'a>(&self, reader: &'a Reader) -> Option<&'a TelegramUser> {
        let words = match &reader.user {
            Some(user) if user.linked && user.active => return Some(user),
            Some(user) if user.linked => words::on_hold(reader.lang, &self.home.facts().support_email),
            Some(_) => words::now_allow(reader.lang),
            None => words::stranger(reader.lang, &self.home.facts().brand),
        };
        // Whoever is not connected gets one answer a minute, then silence.
        if reader.user.is_some() || self.count(|counters| &mut counters.strangers, reader.id) == Count::Fine {
            self.say(reader.id, words).await;
        }
        None
    }

    /// Says why our server did not do something.
    pub(super) async fn sorry(&self, reader: &Reader, error: &Error) {
        tracing::warn!(error = error.code(), "a question to our server failed");
        let facts = self.home.facts();
        let words = if error.is(Code::AccountOnHold) {
            words::on_hold(reader.lang, &facts.support_email)
        } else {
            words::unreachable(reader.lang, &facts.brand)
        };
        self.say(reader.id, words).await;
    }

    pub(super) async fn say(&self, person: i64, words: String) {
        self.send(person, &Text::plain(words)).await;
    }

    pub(super) async fn send(&self, person: i64, text: &Text) {
        if let Err(trouble) = self.telegram.send(person, text).await {
            tracing::warn!(error = %trouble, "a message was not sent");
        }
    }

    /// Changes a message under which a button was pressed.
    pub(super) async fn change(&self, person: i64, message: i64, text: Text) {
        if let Err(trouble) = self.telegram.edit(person, message, &text).await {
            tracing::warn!(error = %trouble, "a message was not changed");
        }
    }

    /// A new message, or a change of the one under which somebody pressed.
    pub(super) async fn show(&self, person: i64, message: Option<i64>, text: Text) {
        match message {
            Some(message) => self.change(person, message, text).await,
            None => self.send(person, &text).await,
        }
    }
}
