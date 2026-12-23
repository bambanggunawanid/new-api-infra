use blance_money::Micros;
use blance_shapes::{ModelCard, Price};

/// The most a question can cost, before it is sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preview {
    /// The most tokens the question can have.
    pub input_tokens: u64,
    /// The maker's own count, when there was one.
    pub counted: Option<u64>,
    pub longest: u64,
    /// For the question alone.
    pub input: Micros,
    /// For the question and the longest answer.
    pub at_most: Micros,
}

impl Preview {
    pub(super) fn new(card: &ModelCard, input_tokens: u64, counted: Option<u64>, longest: u64) -> Self {
        let longest = longest.min(card.max_output_tokens);
        let (input, rate) = worst(&card.price, input_tokens);
        let at_most = input.saturating_add(Micros::of_tokens(longest, rate));
        Self { input_tokens, counted, longest, input, at_most }
    }
}

/// The dearest price for this much input, and the dearest rate for a token of the answer. Above the long-prompt limit the
/// real size may be on either side of it.
fn worst(price: &Price, input_tokens: u64) -> (Micros, i64) {
    if let Some(each) = price.per_request_idr_micro {
        return (each, 0);
    }
    let long = price.long_over_tokens.is_some_and(|over| input_tokens > over);
    let dearer = |usual: i64, long_rate: Option<i64>| if long { usual.max(long_rate.unwrap_or(0)) } else { usual };
    let input = dearer(price.input_idr_per_mtok, price.long_input_idr_per_mtok);
    let output = dearer(price.output_idr_per_mtok, price.long_output_idr_per_mtok);
    (Micros::of_tokens(input_tokens, input), output)
}

/// The longest answer that keeps the whole request under an amount: `--max-cost`. `None`: the question alone costs more.
pub fn longest_for(preview: &Preview, card: &ModelCard, most: Micros) -> Option<u64> {
    if preview.at_most <= most {
        return Some(preview.longest);
    }
    let (input, rate) = worst(&card.price, preview.input_tokens);
    let left = most.get().checked_sub(input.get()).filter(|left| *left > 0)?;
    let tokens = u64::try_from(left.checked_div(rate)?).ok()?;
    (tokens > 0).then(|| tokens.min(preview.longest))
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn card(price: Price) -> ModelCard {
        ModelCard {
            id: "m".into(),
            name: "M".into(),
            maker: "x".into(),
            description: String::new(),
            context_tokens: 200_000,
            max_output_tokens: 32_000,
            input: vec![],
            features: vec![],
            endpoints: vec![],
            price,
            retires_at: None,
            available: true,
        }
    }

    const PRICE: Price = Price {
        input_idr_per_mtok: 48_900,
        output_idr_per_mtok: 244_500,
        cache_write_5m_idr_per_mtok: 0,
        cache_write_1h_idr_per_mtok: 0,
        cache_read_idr_per_mtok: 0,
        per_request_idr_micro: None,
        long_over_tokens: Some(100_000),
        long_input_idr_per_mtok: Some(97_800),
        long_output_idr_per_mtok: Some(366_750),
        long_cache_write_5m_idr_per_mtok: None,
        long_cache_write_1h_idr_per_mtok: None,
        long_cache_read_idr_per_mtok: None,
    };

    #[test]
    fn the_most_is_the_question_and_the_longest_answer() {
        let preview = Preview::new(&card(PRICE), 1_000, Some(900), 2_000);
        assert_eq!(preview.input, Micros::new(48_900_000));
        assert_eq!(preview.at_most, Micros::new(48_900_000 + 489_000_000));
        // Over the long-prompt limit the dearer prices count, and no answer is longer than the model allows.
        let long = Preview::new(&card(PRICE), 150_000, None, 1_000_000);
        assert_eq!(long.longest, 32_000);
        assert_eq!(long.at_most, Micros::new(150_000 * 97_800 + 32_000 * 366_750));
    }

    #[test]
    fn a_price_per_request_is_the_price() {
        let price = Price { per_request_idr_micro: Some(Micros::rupiah(7)), ..Price::default() };
        let preview = Preview::new(&card(price), 9_000, None, 100);
        assert_eq!(preview.at_most, Micros::rupiah(7));
        assert_eq!(longest_for(&preview, &card(price), Micros::rupiah(7)), Some(100));
        assert_eq!(longest_for(&preview, &card(price), Micros::rupiah(6)), None);
    }

    proptest! {
        #[test]
        fn a_lowered_length_never_costs_more_than_allowed(input in 1u64..180_000, longest in 1u64..40_000, most in 0i64..20_000) {
            let card = card(PRICE);
            let preview = Preview::new(&card, input, None, longest);
            let most = Micros::rupiah(most);
            match longest_for(&preview, &card, most) {
                Some(tokens) => {
                    prop_assert!(tokens >= 1 && tokens <= preview.longest);
                    prop_assert!(Preview::new(&card, input, None, tokens).at_most <= most);
                }
                None => prop_assert!(Preview::new(&card, input, None, 1).at_most > most),
            }
        }
    }
}
