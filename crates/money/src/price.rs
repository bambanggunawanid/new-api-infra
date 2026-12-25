use serde::{Deserialize, Serialize};

use crate::Micros;

/// Token prices in rupiah per 1 000 000 tokens (= micro-rupiah per token).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rates {
    pub input: i64,
    pub output: i64,
    /// Writing to the 5-minute prompt cache.
    pub write_5m: i64,
    /// Writing to the 1-hour prompt cache.
    pub write_1h: i64,
    /// Reading from the prompt cache.
    pub read: i64,
}

/// Prices that replace the normal ones for the whole request when its total input is above `over` tokens.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LongRates {
    pub over: u64,
    pub rates: Rates,
}

/// What a model costs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Price {
    Tokens { base: Rates, long: Option<LongRates> },
    Request { each: Micros },
}

/// What a request used. The four input parts never overlap; `thinking` is part of `output`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Usage {
    pub input: u64,
    pub write_5m: u64,
    pub write_1h: u64,
    pub read: u64,
    pub output: u64,
    pub thinking: u64,
}

impl Usage {
    pub fn total_input(&self) -> u64 {
        self.input.saturating_add(self.write_5m).saturating_add(self.write_1h).saturating_add(self.read)
    }
}

/// Which prompt cache a request may write to. It decides the dearest price its input can have.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum CacheAsk {
    #[default]
    None,
    Minutes5,
    Hour1,
}

impl Rates {
    fn dearest_input(&self, ask: CacheAsk) -> i64 {
        let plain = self.input.max(self.read);
        match ask {
            CacheAsk::None => plain,
            CacheAsk::Minutes5 => plain.max(self.write_5m),
            CacheAsk::Hour1 => plain.max(self.write_5m).max(self.write_1h),
        }
    }

    fn cost(&self, usage: &Usage) -> Micros {
        [
            (usage.input, self.input),
            (usage.write_5m, self.write_5m),
            (usage.write_1h, self.write_1h),
            (usage.read, self.read),
            (usage.output, self.output),
        ]
        .into_iter()
        .map(|(tokens, rate)| Micros::of_tokens(tokens, rate))
        .fold(Micros::ZERO, Micros::saturating_add)
    }
}

impl Price {
    /// The rates for a request with this much input in total, and whether they are the long-prompt ones.
    pub fn rates_for(&self, total_input: u64) -> Option<(Rates, bool)> {
        match self {
            Self::Tokens { long: Some(long), .. } if total_input > long.over => Some((long.rates, true)),
            Self::Tokens { base, .. } => Some((*base, false)),
            Self::Request { .. } => None,
        }
    }

    /// The exact cost of what was used.
    pub fn cost(&self, usage: &Usage) -> Micros {
        match (self, self.rates_for(usage.total_input())) {
            (Self::Request { each }, _) => *each,
            (_, Some((rates, _))) => rates.cost(usage),
            (_, None) => Micros::ZERO,
        }
    }

    /// The most that input of at most `bound` tokens can cost.
    ///
    /// When the bound is above the long-prompt limit, the real size may be on either side of it, so the dearer of
    /// the two prices counts.
    pub fn worst_input(&self, bound: u64, ask: CacheAsk) -> Micros {
        match self {
            Self::Request { each } => *each,
            Self::Tokens { base, long } => {
                let mut rate = base.dearest_input(ask);
                if let Some(long) = long.filter(|l| bound > l.over) {
                    rate = rate.max(long.rates.dearest_input(ask));
                }
                Micros::of_tokens(bound, rate)
            }
        }
    }

    /// The dearest price one output token of such a request can have.
    pub fn worst_output_rate(&self, input_bound: u64) -> i64 {
        match self {
            Self::Request { .. } => 0,
            Self::Tokens { base, long } => {
                long.filter(|l| input_bound > l.over).map_or(base.output, |l| base.output.max(l.rates.output))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    /// Sonnet-like prices at 3 / 15 dollars and 16 300 rupiah per dollar, as on today's price list.
    const SONNET: Price = Price::Tokens {
        base: Rates { input: 48_900, output: 244_500, write_5m: 61_125, write_1h: 97_800, read: 4_890 },
        long: None,
    };
    /// Haiku-like prices with a step above 100 000 tokens of input.
    const STEP: Price = Price::Tokens {
        base: Rates { input: 1_840, output: 9_200, write_5m: 2_300, write_1h: 3_680, read: 184 },
        long: Some(LongRates {
            over: 100_000,
            rates: Rates { input: 9_200, output: 46_000, write_5m: 11_500, write_1h: 18_400, read: 920 },
        }),
    };

    #[test]
    fn the_receipt_from_the_design_adds_up_exactly() {
        // 2.705 in × Rp 48.900 per 1M = Rp 132,2745; 1.313 out × Rp 244.500 per 1M = Rp 321,0285.
        let used = Usage { input: 2_705, output: 1_313, ..Usage::default() };
        assert_eq!(SONNET.cost(&used), Micros::new(132_274_500 + 321_028_500));
    }

    #[test]
    fn each_kind_of_input_has_its_own_price() {
        let used = Usage { input: 400, write_5m: 100, write_1h: 10, read: 500, output: 200, thinking: 150 };
        let expected = 400 * 48_900 + 100 * 61_125 + 10 * 97_800 + 500 * 4_890 + 200 * 244_500;
        assert_eq!(SONNET.cost(&used), Micros::new(expected));
    }

    #[test]
    fn a_long_prompt_moves_the_whole_request_to_the_long_price() {
        let at = Usage { read: 100_000, output: 10, ..Usage::default() };
        let above = Usage { read: 100_000, input: 1, output: 10, ..Usage::default() };
        assert_eq!(STEP.cost(&at), Micros::new(100_000 * 184 + 10 * 9_200));
        assert_eq!(STEP.cost(&above), Micros::new(100_000 * 920 + 9_200 + 10 * 46_000));
        assert_eq!(STEP.rates_for(100_000).map(|r| r.1), Some(false));
        assert_eq!(STEP.rates_for(100_001).map(|r| r.1), Some(true));
    }

    #[test]
    fn a_price_per_request_ignores_tokens() {
        let price = Price::Request { each: Micros::rupiah(652) };
        let used = Usage { input: 9_999, output: 9_999, ..Usage::default() };
        assert_eq!(price.cost(&used), Micros::rupiah(652));
        assert_eq!(price.worst_input(1_000_000, CacheAsk::Hour1), Micros::rupiah(652));
        assert_eq!(price.worst_output_rate(1_000_000), 0);
    }

    prop_compose! {
        fn rates()(input in 0i64..2_000_000, output in 0i64..9_000_000, write_5m in 0i64..3_000_000,
                   write_1h in 0i64..5_000_000, read in 0i64..500_000) -> Rates {
            Rates { input, output, write_5m, write_1h, read }
        }
    }

    prop_compose! {
        fn price()(base in rates(), other in rates(), over in 1u64..400_000, stepped in any::<bool>()) -> Price {
            Price::Tokens { base, long: stepped.then_some(LongRates { over, rates: other }) }
        }
    }

    proptest! {
        /// PAR-290: whatever a request really uses within its limits, it never costs more than was reserved.
        #[test]
        fn the_real_cost_is_never_above_the_worst_case(
            price in price(),
            input in 0u64..300_000, write in 0u64..300_000, read in 0u64..300_000,
            hour in any::<bool>(), slack in 0u64..200_000, output in 0u64..128_000, room in 0u64..10_000,
        ) {
            let used = if hour {
                Usage { input, write_1h: write, read, output, ..Usage::default() }
            } else {
                Usage { input, write_5m: write, read, output, ..Usage::default() }
            };
            let bound = used.total_input() + slack;
            let ask = if hour { CacheAsk::Hour1 } else { CacheAsk::Minutes5 };
            let worst = price.worst_input(bound, ask) + Micros::of_tokens(output + room, price.worst_output_rate(bound));
            prop_assert!(price.cost(&used) <= worst, "{:?} > {:?}", price.cost(&used), worst);
        }

        /// Without cache control nothing can be written to a cache, so the plain price is enough.
        #[test]
        fn plain_input_never_needs_the_write_price(price in price(), input in 0u64..300_000, read in 0u64..300_000) {
            let used = Usage { input, read, ..Usage::default() };
            prop_assert!(price.cost(&used) <= price.worst_input(used.total_input(), CacheAsk::None));
        }

        #[test]
        fn a_larger_bound_never_costs_less(price in price(), a in 0u64..400_000, b in 0u64..400_000) {
            let (small, large) = (a.min(b), a.max(b));
            for ask in [CacheAsk::None, CacheAsk::Minutes5, CacheAsk::Hour1] {
                prop_assert!(price.worst_input(small, ask) <= price.worst_input(large, ask));
            }
            prop_assert!(price.worst_output_rate(small) <= price.worst_output_rate(large));
        }
    }
}
