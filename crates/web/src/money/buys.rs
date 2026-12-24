//! What an amount buys, in answers that people can picture.

use blance_money::Micros;
use blance_shapes::{Endpoint, ModelCard};
use serde::Serialize;

use crate::base::Console;

/// The size of one answer in "about 220 answers": a page of code, as on the page Prices.
pub(crate) const ANSWER: (u64, u64) = (2_705, 1_313);

/// An amount on the page without online payment.
#[derive(Serialize)]
pub(super) struct Pack {
    idr: i64,
    note: String,
}

/// What amounts buy, in answers of the first model that answers now (PAR-094).
#[derive(Default)]
pub(super) struct Bought {
    pub model: Option<String>,
    answers: Vec<(i64, u64)>,
}

impl Bought {
    /// "about 660 answers", or nothing when no model is on sale.
    pub fn words(&self, idr: i64) -> String {
        match self.answers.iter().find(|(amount, _)| *amount == idr) {
            Some((_, answers)) if *answers > 0 => {
                format!("about {}", blance_money::text::plural(*answers, "answer", "answers"))
            }
            _ => String::new(),
        }
    }

    pub fn packs<'a>(&self, amounts: impl Iterator<Item = &'a i64>) -> Vec<Pack> {
        amounts.map(|idr| Pack { idr: *idr, note: self.words(*idr) }).collect()
    }
}

/// `amounts` in whole rupiah.
pub(super) async fn buy(who: &Console, amounts: Vec<i64>) -> Bought {
    let (customer, country) = (who.customer().clone(), who.network().country);
    let read = who.web().store.read(move |c| {
        let models = blance_views::models(c, &customer, country)?;
        let talks = |model: &&ModelCard| model.endpoints != [Endpoint::Embeddings];
        let model = models.iter().filter(talks).find(|model| model.available).or(models.iter().find(talks));
        let Some(model) = model.map(|model| model.id.clone()) else { return Ok(Bought::default()) };
        let answers = |idr: i64| Ok((idr, blance_views::answers(c, &model, Micros::rupiah(idr), ANSWER.0, ANSWER.1)?));
        let answers = amounts.into_iter().map(answers).collect::<Result<Vec<_>, blance_store::StoreError>>()?;
        Ok::<_, blance_store::StoreError>(Bought { model: Some(model), answers })
    });
    read.await.unwrap_or_else(|error| {
        tracing::error!(%error, "what the amounts buy could not be read");
        Bought::default()
    })
}
