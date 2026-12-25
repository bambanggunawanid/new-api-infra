//! Which notices come here, and the language.

use blance_shapes::{GuestChange, TelegramSettings};

use super::*;
use crate::telegram::button;

const KINDS: [&str; 4] = ["low_balance", "key_near_cap", "key_at_cap", "payment_credited"];

fn wish<'a>(settings: &'a mut TelegramSettings, kind: &str) -> Option<&'a mut bool> {
    Some(match kind {
        "low_balance" => &mut settings.low_balance,
        "key_near_cap" => &mut settings.key_near_cap,
        "key_at_cap" => &mut settings.key_at_cap,
        "payment_credited" => &mut settings.payment_credited,
        _ => return None,
    })
}

impl Bot {
    pub(super) async fn settings(&self, reader: &Reader, user: &TelegramUser, message: Option<i64>) {
        let lang = reader.lang;
        let mut wishes = user.notices;
        let mut rows: Vec<_> = KINDS
            .into_iter()
            .filter_map(|kind| {
                let is_on = *wish(&mut wishes, kind)?;
                let words = format!("{}: {}", words::notice_name(lang, kind), words::on_or_off(lang, is_on));
                // The button says how it shall be, so a second press on an old message does nothing new.
                Some(vec![button(words, format!("s:{kind}:{}", if is_on { "off" } else { "on" }))])
            })
            .collect();
        let language = |one: Lang| {
            let mark = if one == lang { "✓ " } else { "" };
            button(format!("{mark}{}", words::own_name(one)), format!("s:language:{}", one.as_str()))
        };
        rows.push(vec![language(Lang::En), language(Lang::Id)]);
        self.show(reader.id, message, Text::plain(words::settings(lang)).with(rows)).await;
    }

    pub(super) async fn press_setting(
        &self,
        reader: &Reader,
        user: &TelegramUser,
        press: &str,
        message: i64,
        what: &str,
        value: &str,
    ) {
        let mut change = GuestChange::default();
        if what == "language" {
            change.language = matches!(value, "en" | "id").then(|| value.to_owned());
        } else {
            let mut notices = user.notices;
            if let Some(wish) = wish(&mut notices, what) {
                *wish = value == "on";
                change.notices = Some(notices);
            }
        }
        if change == GuestChange::default() {
            return self.telegram.answer(press, None).await;
        }
        let (id, change) = (reader.id, &change);
        match self.home.server.ask(|server| async move { server.change_user(id, change).await }).await {
            Ok(user) => {
                let lang = if user.language == "id" { Lang::Id } else { Lang::En };
                self.telegram.answer(press, Some(&words::saved(lang))).await;
                let reader = Reader { id, lang, user: None };
                self.settings(&reader, &user, Some(message)).await;
            }
            Err(error) => {
                self.telegram.answer(press, None).await;
                self.sorry(reader, &error).await;
            }
        }
    }
}
