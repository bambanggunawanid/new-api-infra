//! Choosing the model that answers. Only with `BOT_CHAT=on`.

use std::cmp::Reverse;

use blance_client::{By, UsageQuery};
use blance_shapes::{Endpoint, GuestChange, ModelCard};

use super::*;
use crate::home::zone_of;
use crate::telegram::button;

const PER_PAGE: usize = 8;
/// These come first, whatever the catalogue says.
const MOST_USED: usize = 5;
/// The words of a button hold at most 64 bytes, and these stand before the model.
const LONGEST_ID: usize = 64 - "m:set:".len();

impl Bot {
    /// The models that can answer here: the five most used first, then the others in the order of the catalogue.
    async fn cards(&self, reader: &Reader, user: &TelegramUser) -> Result<Vec<ModelCard>, Error> {
        let id = reader.id;
        let month = UsageQuery::last_days(30, By::Model, &zone_of(user), self.home.now());
        let month = &month;
        let (mut cards, usage) = self
            .home
            .server
            .ask(|server| async move { tokio::try_join!(server.cards(id), server.usage(id, month)) })
            .await?;
        cards.retain(|card| {
            card.available && card.endpoints.contains(&Endpoint::Messages) && card.id.len() <= LONGEST_ID
        });
        let mut used: Vec<_> = usage.groups.iter().map(|group| (Reverse(group.usage.requests), &group.id)).collect();
        used.sort();
        let place = |card: &ModelCard| used.iter().take(MOST_USED).position(|(_, id)| **id == card.id);
        // Stable: whatever has no place keeps the order of the catalogue.
        cards.sort_by_key(|card| place(card).unwrap_or(MOST_USED));
        Ok(cards)
    }

    /// `at`: the message to change, and the page. `words` stand above the buttons instead of the usual sentence.
    pub(super) async fn models(
        &self,
        reader: &Reader,
        user: &TelegramUser,
        at: Option<(i64, usize)>,
        words: Option<String>,
    ) {
        let lang = reader.lang;
        let cards = match self.cards(reader, user).await {
            Ok(cards) => cards,
            Err(error) => return self.sorry(reader, &error).await,
        };
        let message = at.map(|(message, _)| message);
        if cards.is_empty() {
            return self.show(reader.id, message, Text::plain(words::no_models(lang))).await;
        }
        let pages = cards.len().div_ceil(PER_PAGE);
        let page = at.map_or(1, |(_, page)| page).clamp(1, pages);
        let chosen = user.model.as_deref();
        let mut rows: Vec<_> = cards[(page - 1) * PER_PAGE..cards.len().min(page * PER_PAGE)]
            .iter()
            .map(|card| {
                let mark = if chosen == Some(&*card.id) { "✓ " } else { "" };
                vec![button(format!("{mark}{}", card.name), format!("m:set:{}", card.id))]
            })
            .collect();
        let mut turn = Vec::new();
        if page > 1 {
            turn.push(button(words::previous(lang), format!("m:page:{}", page - 1)));
        }
        if page < pages {
            turn.push(button(words::next(lang), format!("m:page:{}", page + 1)));
        }
        if !turn.is_empty() {
            rows.push(turn);
        }
        let words = words.unwrap_or_else(|| {
            let current = cards.iter().find(|card| chosen == Some(&*card.id));
            current.map_or_else(|| words::choose_model(lang), |card| words::current_model(lang, &card.name))
        });
        self.show(reader.id, message, Text::plain(words).with(rows)).await;
    }

    pub(super) async fn choose(&self, reader: &Reader, message: i64, model: &str) {
        let id = reader.id;
        let change = GuestChange { model: Some(model.to_owned()), ..GuestChange::default() };
        let change = &change;
        let done = self
            .home
            .server
            .ask(|server| async move {
                let cards = server.cards(id).await?;
                let Some(card) = cards.into_iter().find(|card| Some(&card.id) == change.model.as_ref()) else {
                    return Ok(None);
                };
                server.change_user(id, change).await.map(|_| Some(card.name))
            })
            .await;
        let words = match done {
            Ok(Some(name)) => words::model_chosen(reader.lang, &name),
            Ok(None) => words::model_is_gone(reader.lang),
            Err(error) => return self.sorry(reader, &error).await,
        };
        self.change(id, message, Text::plain(words)).await;
    }
}
