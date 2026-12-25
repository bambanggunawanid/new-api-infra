//! What is on sale today, as a visitor without an account sees it, and what it costs.

use blance_common::{Country, Ms};
use blance_money::{Micros, Price as Rates, Usage};
use blance_shapes::{Endpoint, ModelCard, Price};
use blance_store::catalogue::{Catalogue, Model, Provider};
use blance_store::endpoints::endpoints;
use blance_store::names::{ModelState, ProviderState};
use blance_store::switches::Target;

/// A model on the price list.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Listed {
    pub card: ModelCard,
    pub price: Rates,
}

/// The models that somebody in this country can buy, in the order of the catalogue. An unknown country sees only what is
/// sold everywhere (35-security.md 2).
pub(crate) fn listed(catalogue: &Catalogue, country: Option<Country>, now: Ms) -> Vec<Listed> {
    let stopped = |target: Target| catalogue.switch(&target, now).is_some();
    let sells = |provider: &&Provider| {
        matches!(provider.state, ProviderState::On | ProviderState::Tripped)
            && provider.approval_ref.is_some()
            && provider.countries.serve(country)
    };
    let works = |provider: &Provider| provider.state == ProviderState::On && !stopped(Target::Provider(provider.id));
    let models = catalogue.models.iter().filter(|model| model.state == ModelState::On);
    let listed = models.filter_map(|model| {
        let price = model.price_at(now)?.price;
        let routes = model.routes.iter().filter(|route| route.enabled);
        let providers: Vec<&Provider> = routes.filter_map(|r| catalogue.provider(r.provider)).filter(sells).collect();
        if providers.is_empty() {
            return None;
        }
        let available =
            providers.iter().any(|p| works(p)) && !stopped(Target::All) && !stopped(Target::Model(model.id));
        let card = card(model, &price, &providers, available);
        // A model that answers nowhere is not for sale.
        (!card.endpoints.is_empty()).then_some(Listed { card, price })
    });
    listed.collect()
}

fn card(model: &Model, price: &Rates, providers: &[&Provider], available: bool) -> ModelCard {
    let input = [("text", true), ("image", model.has("vision")), ("pdf", model.has("pdf"))];
    ModelCard {
        id: model.slug.clone(),
        name: model.name.clone(),
        maker: model.maker.clone(),
        description: model.description.clone(),
        context_tokens: model.context_tokens,
        max_output_tokens: model.max_output,
        input: input.into_iter().filter(|(_, has)| *has).map(|(kind, _)| kind.to_owned()).collect(),
        features: ["tools", "json", "thinking"].into_iter().filter(|f| model.has(f)).map(str::to_owned).collect(),
        endpoints: endpoints(model.kind, providers.iter().copied()),
        price: shown(price),
        retires_at: model.retires_at,
        available,
    }
}

fn shown(price: &Rates) -> Price {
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

impl Listed {
    /// What a request with these tokens costs.
    pub fn cost(&self, tokens_in: u64, tokens_out: u64) -> Micros {
        self.price.cost(&Usage { input: tokens_in, output: tokens_out, ..Usage::default() })
    }

    fn answers(&self, endpoint: Endpoint) -> bool {
        self.card.endpoints.contains(&endpoint)
    }

    /// Chat with a price for tokens: what the examples calculate with.
    fn is_example(&self) -> bool {
        self.answers(Endpoint::Chat) && matches!(self.price, Rates::Tokens { .. })
    }
}

/// The models that the texts name.
#[derive(Clone, Debug, Default)]
pub(crate) struct Examples<'a> {
    pub claude: Option<&'a Listed>,
    pub openai: Option<&'a Listed>,
    pub embedding: Option<&'a Listed>,
    /// The cheapest one for chat.
    pub small: Option<&'a Listed>,
    /// A dear one, but not the dearest of a long list: that one is made for rare cases.
    pub large: Option<&'a Listed>,
}

/// Chooses the models for the examples: a text names only what is sold. A paused model comes only when nothing else fits,
/// because its price is still true.
pub(crate) fn examples(listed: &[Listed]) -> Examples<'_> {
    let price = |m: &&Listed| (!m.card.available, m.cost(1_000, 500), m.card.id.clone());
    let cheapest = |fits: &dyn Fn(&&Listed) -> bool| listed.iter().filter(|m| fits(m)).min_by_key(price);
    let mut chat: Vec<&Listed> = listed.iter().filter(|m| m.is_example()).collect();
    chat.sort_by_key(price);
    if chat.first().is_some_and(|m| m.card.available) {
        chat.retain(|m| m.card.available);
    }
    let large = (chat.len() * 3).div_ceil(4).saturating_sub(1);
    let is_openai = |m: &&Listed| m.card.maker.eq_ignore_ascii_case("openai") || m.card.id.starts_with("gpt-");
    Examples {
        claude: cheapest(&|m| m.is_example() && m.card.id.starts_with("claude")),
        openai: cheapest(&|m| m.is_example() && m.answers(Endpoint::Responses) && is_openai(m)),
        embedding: cheapest(&|m| m.answers(Endpoint::Embeddings)),
        small: chat.first().copied(),
        large: chat.get(large).copied(),
    }
}

/// How often an amount pays for something, from a hundred on rounded down to tens.
pub(crate) fn times(amount: Micros, each: Micros) -> u64 {
    if !each.is_positive() || !amount.is_positive() {
        return 0;
    }
    let count = u64::try_from(amount.get() / each.get()).unwrap_or(0);
    if count < 100 { count } else { count / 10 * 10 }
}

/// Models whose id, name or maker holds every word that was typed.
pub(crate) fn search<'a>(listed: &'a [Listed], typed: &str) -> Vec<&'a Listed> {
    let words: Vec<String> = typed.split_whitespace().map(str::to_lowercase).collect();
    let fits = |m: &&Listed| {
        let text = format!("{} {} {}", m.card.id, m.card.name, m.card.maker).to_lowercase();
        words.iter().all(|word| text.contains(word.as_str()))
    };
    listed.iter().filter(fits).collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use blance_money::Rates as Numbers;

    use super::*;

    pub(crate) fn listed_as(id: &str, maker: &str, input: i64, output: i64, endpoints: &[Endpoint]) -> Listed {
        let price = Rates::Tokens { base: Numbers { input, output, ..Numbers::default() }, long: None };
        let card = ModelCard {
            id: id.to_owned(),
            name: id.to_owned(),
            maker: maker.to_owned(),
            description: String::new(),
            context_tokens: 200_000,
            max_output_tokens: 64_000,
            input: vec!["text".to_owned()],
            features: vec![],
            endpoints: endpoints.to_vec(),
            price: shown(&price),
            retires_at: None,
            available: true,
        };
        Listed { card, price }
    }

    #[test]
    fn par_172_examples_name_only_what_is_sold() {
        let chat = [Endpoint::Messages, Endpoint::Chat];
        let all = [Endpoint::Messages, Endpoint::Chat, Endpoint::Responses];
        let list = [
            listed_as("claude-large", "Anthropic", 80_000, 400_000, &chat),
            listed_as("claude-small", "Anthropic", 16_000, 80_000, &chat),
            listed_as("gemini-small", "Google", 1_000, 2_000, &all),
            listed_as("gpt-small", "OpenAI", 2_000, 9_000, &all),
            listed_as("words", "OpenAI", 300, 0, &[Endpoint::Embeddings]),
        ];
        let found = examples(&list);
        let id = |m: Option<&Listed>| m.map(|m| m.card.id.clone()).unwrap_or_default();
        assert_eq!((id(found.claude), id(found.openai)), ("claude-small".to_owned(), "gpt-small".to_owned()));
        assert_eq!((id(found.embedding), id(found.small)), ("words".to_owned(), "gemini-small".to_owned()));
        assert_eq!(id(found.large), "claude-small", "not the dearest one of a list");
        assert_eq!(id(examples(&list[..1]).large), "claude-large");
        assert!(examples(&[]).small.is_none());
        let mut paused = list.to_vec();
        paused[2].card.available = false;
        assert_eq!(id(examples(&paused).small), "gpt-small", "a paused one is not the first choice");
        paused[0].card.available = false;
        paused[1].card.available = false;
        assert_eq!(id(examples(&paused).large), "gpt-small", "and neither is it the large one");
        paused.iter_mut().for_each(|m| m.card.available = false);
        assert_eq!(id(examples(&paused).small), "gemini-small", "but its price is still true");
    }

    #[test]
    fn counts_are_not_more_exact_than_they_are() {
        let hundred = Micros::rupiah(100_000);
        assert_eq!(times(hundred, Micros::rupiah(1_300)), 76);
        assert_eq!(times(hundred, Micros::rupiah(453)), 220);
        assert_eq!((times(hundred, Micros::ZERO), times(Micros::ZERO, hundred)), (0, 0));
    }

    #[test]
    fn a_search_needs_every_word() {
        let list = [listed_as("claude-small", "Anthropic", 1, 1, &[]), listed_as("gpt-small", "OpenAI", 1, 1, &[])];
        assert_eq!(search(&list, "SMALL anth").len(), 1);
        assert_eq!((search(&list, " ").len(), search(&list, "none").len()), (2, 0));
    }
}
