//! What a customer can buy, for how much, and what it will cost (PAR-095 to 097).

use blance_accounts::Customer;
use blance_common::{Country, Ms};
use blance_money::{MAX_AMOUNT, Micros, Price as Rates, Usage as Tokens};
use blance_shapes::{ModelCard, Price};
use blance_store::catalogue::{Countries, Model, Provider};
use blance_store::endpoints::endpoints;
use blance_store::names::{ModelState, ProviderState};
use blance_store::switches::Target;
use blance_store::{Conn, StoreError};
use serde::Serialize;

/// The models this customer may use, in the order of the catalogue. `visitor` is the country the page is asked from: a
/// provider with a list of countries serves only when that and the account's country are on it (35-security.md 2). While
/// an account has nothing but the welcome gift, only models that it pays for are listed (10-money.md 3.4).
pub fn models(c: &Conn, who: &Customer, visitor: Option<Country>) -> Result<Vec<ModelCard>, StoreError> {
    let (restricted, only_gift): (Option<bool>, bool) = c
        .prepare_cached(
            "SELECT u.restricted_owner, w.paid = 0 AND w.balance > 0
             FROM users u JOIN wallets w ON w.user_id = u.id WHERE u.id = ?1",
        )?
        .query_row([who.user], |r| Ok((r.get(0)?, r.get(1)?)))?;
    let buyer =
        Buyer { internal: who.internal, home: who.country, visitor, may_have_countries: restricted == Some(false) };
    let catalogue = c.catalogue();
    let now = c.now();
    let stopped = |target: Target| catalogue.switch(&target, now).is_some();
    let mut cards = Vec::new();
    let is_offered = |model: &&Model| model.state == ModelState::On && (!only_gift || model.has("gift"));
    for model in catalogue.models.iter().filter(is_offered) {
        let Some(price) = model.price_at(now) else { continue };
        let providers: Vec<&Provider> = model
            .routes
            .iter()
            .filter(|route| route.enabled)
            .filter_map(|route| catalogue.provider(route.provider))
            .filter(|provider| buyer.is_served_by(provider))
            .collect();
        if providers.is_empty() {
            continue;
        }
        let works = |provider: &&Provider| {
            provider.state == ProviderState::On
                && !stopped(Target::Provider(provider.id))
                && !stopped(Target::CustomerProvider(who.id, provider.id))
        };
        let available = providers.iter().any(works) && !stopped(Target::All) && !stopped(Target::Model(model.id));
        let card = card(model, &price.price, &providers, available);
        // A model that answers nowhere is not for sale.
        if !card.endpoints.is_empty() {
            cards.push(card);
        }
    }
    Ok(cards)
}

/// How many models the answers of a customer leave open.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Choice {
    pub open: usize,
    pub all: usize,
}

/// What somebody could use who lives in `country`, of everything that is offered: said before they pay.
pub fn choice(c: &Conn, country: Option<Country>, restricted_owner: bool) -> Choice {
    let catalogue = c.catalogue();
    let now = c.now();
    let buyer = Buyer { internal: false, home: country, visitor: country, may_have_countries: !restricted_owner };
    let (mut open, mut all) = (0, 0);
    for model in catalogue.models.iter().filter(|m| m.state == ModelState::On && m.price_at(now).is_some()) {
        let routes = model.routes.iter().filter(|route| route.enabled);
        let providers: Vec<&Provider> = routes.filter_map(|route| catalogue.provider(route.provider)).collect();
        all += usize::from(providers.iter().any(|provider| buyer.is_offered_by(provider)));
        open += usize::from(providers.iter().any(|provider| buyer.is_served_by(provider)));
    }
    Choice { open, all }
}

struct Buyer {
    internal: bool,
    home: Option<Country>,
    visitor: Option<Country>,
    /// The owner said that they are not in a restricted country. Without an answer it is not known.
    may_have_countries: bool,
}

impl Buyer {
    /// Whether this provider serves customers in some country.
    fn is_offered_by(&self, provider: &Provider) -> bool {
        let connected = matches!(provider.state, ProviderState::On | ProviderState::Tripped);
        connected && (self.internal || provider.approval_ref.is_some())
    }

    /// Whether this provider would serve them when everything works.
    fn is_served_by(&self, provider: &Provider) -> bool {
        let country = provider.countries == Countries::Everywhere
            || (self.may_have_countries
                && provider.countries.serve(self.home)
                && provider.countries.serve(self.visitor));
        self.is_offered_by(provider) && country
    }
}

fn card(model: &Model, price: &Rates, providers: &[&Provider], available: bool) -> ModelCard {
    let input = [("text", true), ("image", model.has("vision")), ("pdf", model.has("pdf"))];
    let shown = ["tools", "json", "thinking"];
    ModelCard {
        id: model.slug.clone(),
        name: model.name.clone(),
        maker: model.maker.clone(),
        description: model.description.clone(),
        context_tokens: model.context_tokens,
        max_output_tokens: model.max_output,
        input: input.into_iter().filter(|(_, has)| *has).map(|(kind, _)| kind.to_owned()).collect(),
        features: shown.into_iter().filter(|f| model.has(f)).map(str::to_owned).collect(),
        endpoints: endpoints(model.kind, providers.iter().copied()),
        price: shown_price(price),
        retires_at: model.retires_at,
        available,
    }
}

/// A price in the form that clients see.
pub fn shown_price(price: &Rates) -> Price {
    match price {
        Rates::Request { each } => Price { per_request_idr_micro: Some(*each), ..Price::default() },
        Rates::Tokens { base, long } => Price {
            input_idr_per_mtok: base.input,
            output_idr_per_mtok: base.output,
            cache_write_5m_idr_per_mtok: base.write_5m,
            cache_write_1h_idr_per_mtok: base.write_1h,
            cache_read_idr_per_mtok: base.read,
            per_request_idr_micro: None,
            long_over_tokens: long.map(|l| l.over),
            long_input_idr_per_mtok: long.map(|l| l.rates.input),
            long_output_idr_per_mtok: long.map(|l| l.rates.output),
            long_cache_write_5m_idr_per_mtok: long.map(|l| l.rates.write_5m),
            long_cache_write_1h_idr_per_mtok: long.map(|l| l.rates.write_1h),
            long_cache_read_idr_per_mtok: long.map(|l| l.rates.read),
        },
    }
}

/// What the estimator says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Estimate {
    pub each_idr_micro: Micros,
    pub day_idr_micro: Micros,
    /// Thirty days.
    pub month_idr_micro: Micros,
    /// Whole rupiah: the thirty days rounded up to two figures, for "Create a key with this cap".
    pub cap_idr: i64,
}

/// What so many requests a day will cost with a model at today's price (PAR-096).
pub fn estimate(
    c: &Conn,
    model: &str,
    requests_a_day: u64,
    tokens_in: u64,
    tokens_out: u64,
) -> Result<Estimate, StoreError> {
    let price = price_now(c, model, c.now())?;
    Ok(estimate_with(&price, requests_a_day, tokens_in, tokens_out))
}

/// How many answers of a size an amount buys, from a hundred on rounded down to tens: "about 220 answers".
pub fn answers(c: &Conn, model: &str, amount: Micros, tokens_in: u64, tokens_out: u64) -> Result<u64, StoreError> {
    let price = price_now(c, model, c.now())?;
    Ok(answers_with(&price, amount, tokens_in, tokens_out))
}

fn price_now(c: &Conn, model: &str, now: Ms) -> Result<Rates, StoreError> {
    let catalogue = c.catalogue();
    let price = catalogue.model(model).and_then(|model| model.price_at(now)).map(|row| row.price);
    price.ok_or(StoreError::NotFound("the model"))
}

fn cost(price: &Rates, tokens_in: u64, tokens_out: u64) -> Micros {
    price.cost(&Tokens { input: tokens_in, output: tokens_out, ..Tokens::default() })
}

/// [`estimate`] for a price that is already known, for example that of a [`ModelCard`] on the public page.
pub fn estimate_with(price: &Rates, requests_a_day: u64, tokens_in: u64, tokens_out: u64) -> Estimate {
    // Somebody may type any number: the answer stops at the largest amount there is.
    let most = i128::from(MAX_AMOUNT.get());
    let each = cost(price, tokens_in, tokens_out);
    let requests_a_day = requests_a_day.min(1_000_000_000);
    let times = |n: i128| Micros::new(i64::try_from((i128::from(each.get()) * n).min(most)).unwrap_or(i64::MAX));
    let month = times(i128::from(requests_a_day) * 30);
    let rupiah = (month.get() + 999_999) / 1_000_000;
    Estimate {
        each_idr_micro: each,
        day_idr_micro: times(i128::from(requests_a_day)),
        month_idr_micro: month,
        cap_idr: two_figures(rupiah).min(MAX_AMOUNT.whole_rupiah()),
    }
}

/// [`answers`] for a price that is already known.
pub fn answers_with(price: &Rates, amount: Micros, tokens_in: u64, tokens_out: u64) -> u64 {
    let each = cost(price, tokens_in, tokens_out);
    if !each.is_positive() || !amount.is_positive() {
        return 0;
    }
    let count = u64::try_from(amount.get() / each.get()).unwrap_or(0);
    if count < 100 { count } else { count / 10 * 10 }
}

/// Keeps the first two figures of a number, rounded up.
fn two_figures(number: i64) -> i64 {
    let mut unit = 1;
    while number / unit >= 100 {
        unit *= 10;
    }
    let down = number / unit * unit;
    if down < number { down + unit } else { down }
}

#[cfg(test)]
mod tests {
    use blance_money::Rates as Numbers;

    use super::*;

    fn tokens(input: i64, output: i64) -> Rates {
        Rates::Tokens { base: Numbers { input, output, ..Numbers::default() }, long: None }
    }

    #[test]
    fn par_096_the_example_of_the_designs() {
        let estimate = estimate_with(&tokens(48_900, 244_500), 100, 2_000, 600);
        assert_eq!(estimate.each_idr_micro, Micros::new(244_500_000));
        assert_eq!(estimate.day_idr_micro, Micros::rupiah(24_450));
        assert_eq!((estimate.month_idr_micro, estimate.cap_idr), (Micros::rupiah(733_500), 740_000));
    }

    #[test]
    fn par_096_any_number_gives_an_answer() {
        let huge = estimate_with(&tokens(48_900, 244_500), u64::MAX, u64::MAX, u64::MAX);
        assert_eq!((huge.month_idr_micro, huge.cap_idr), (MAX_AMOUNT, 1_000_000_000));
        let none = estimate_with(&tokens(1, 1), 0, 0, 0);
        assert_eq!((none.month_idr_micro, none.cap_idr), (Micros::ZERO, 0));
        let each = Rates::Request { each: Micros::rupiah(150) };
        assert_eq!(estimate_with(&each, 10, 0, 0).cap_idr, 45_000);
    }

    #[test]
    fn answers_are_rounded_down_to_tens() {
        let count = |input, output| answers_with(&tokens(input, output), Micros::rupiah(100_000), 2_705, 1_313);
        assert_eq!((count(48_900, 244_500), count(16_300, 81_500), count(81_500, 407_500)), (220, 660, 130));
        assert_eq!((count(2_445, 9_780), count(0, 0)), (5_140, 0));
        assert_eq!([7, 99, 100, 101, 999].map(two_figures), [7, 99, 100, 110, 1_000]);
        assert_eq!(answers_with(&tokens(48_900, 244_500), Micros::rupiah(20_000), 2_705, 1_313), 44);
    }
}
