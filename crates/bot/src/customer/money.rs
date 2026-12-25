//! Balance and usage: only what the server says, nothing added up here.

use blance_client::floor::Drawn;
use blance_client::{By, UsageQuery};
use blance_common::Zone;
use blance_shapes::Floor;
use blance_tiles::Theme;

use super::*;
use crate::home::zone_of;
use crate::telegram::{Trouble, button};

/// The picture of the account. Its words are drawn, so the sentence under it says the numbers once more.
fn draw(floor: &Floor, zone: &Zone, lang: Lang) -> Option<Vec<u8>> {
    let drawn = Drawn::new(floor, zone);
    let name = |key| drawn.name(key).unwrap_or_default().to_owned();
    let picture = blance_tiles::png::balance(&drawn.account, name, Theme::Light, lang.of_tiles());
    picture.inspect_err(|error| tracing::error!(%error, "the picture of a balance could not be drawn")).ok()
}

impl Bot {
    /// `/balance`, or Refresh under an earlier picture.
    pub(super) async fn balance(&self, reader: &Reader, user: &TelegramUser, message: Option<i64>) {
        let id = reader.id;
        let answers =
            self.home.server.ask(|server| async move { tokio::try_join!(server.balance(id), server.floor(id)) });
        let (balance, floor) = match answers.await {
            Ok(facts) => facts,
            Err(error) => return self.sorry(reader, &error).await,
        };
        let refresh = vec![vec![button(words::refresh(reader.lang), "b")]];
        let sentence = Text::plain(words::balance(reader.lang, &balance, user)).with(refresh);
        let picture = {
            // Drawing takes a processor for some milliseconds. Nobody may take all of them.
            let _pencil = self.pencils.acquire().await;
            let (zone, lang) = (zone_of(user), reader.lang);
            tokio::task::spawn_blocking(move || draw(&floor, &zone, lang)).await.ok().flatten()
        };
        let sent = match (&picture, message) {
            (Some(picture), Some(message)) => self.telegram.edit_picture(id, message, picture, &sentence).await,
            (Some(picture), None) => self.telegram.send_picture(id, picture, &sentence).await.map(|_| ()),
            // The numbers count, not the picture.
            (None, _) => self.telegram.send(id, &sentence).await.map(|_| ()),
        };
        match sent {
            Ok(()) => {}
            // Nothing comes through at the moment, and the sentence would be refused as well.
            Err(trouble @ (Trouble::TooMany(_) | Trouble::Closed | Trouble::NotSent)) => {
                tracing::warn!(error = %trouble, "a picture was not sent");
            }
            Err(trouble) => {
                tracing::warn!(error = %trouble, "a picture was refused, sending the words");
                self.send(id, &sentence).await;
            }
        }
    }

    pub(super) async fn usage(&self, reader: &Reader, user: &TelegramUser) {
        let (id, zone, now) = (reader.id, zone_of(user), self.home.now());
        let today = UsageQuery::last_days(1, By::Model, &zone, now);
        let week = UsageQuery::last_days(7, By::Model, &zone, now);
        let month = UsageQuery::this_month(By::Model, &zone, now);
        let (today, week, month) = (&today, &week, &month);
        let answers = self.home.server.ask(|server| async move {
            tokio::try_join!(server.usage(id, today), server.usage(id, week), server.usage(id, month))
        });
        match answers.await {
            Ok((today, week, month)) => self.send(id, &words::usage(reader.lang, &today, &week, &month)).await,
            Err(error) => self.sorry(reader, &error).await,
        }
    }
}
