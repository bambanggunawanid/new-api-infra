use crate::Micros;

/// What a request could cost, as far as it is known before it is sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ask {
    /// The most its input can cost, fixed charges included.
    pub input: Micros,
    /// Micro-rupiah per output token.
    pub output_rate: i64,
    /// Output tokens the client wants at most.
    pub asked: u64,
    /// The fewest output tokens worth sending the request for. Never above `asked`.
    pub floor: u64,
}

/// How much of it can be paid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grant {
    /// Send it. `output` is the limit to send; it is below `asked` when money is short.
    Yes { hold: Micros, output: u64 },
    /// Do not send it. `least` is the smallest amount that would have been enough, `most` the whole worst case,
    /// `fits` the highest output limit the money would have covered (0 when not even the input is covered).
    No { least: Micros, most: Micros, fits: u64 },
}

/// A request may take one part in this many of the output that the money left can pay for.
const SHARE: u64 = 3;
/// Limits up to this many tokens are not cut as long as they can be paid.
pub const KEEP: u64 = 8_192;

/// Decides how much to reserve from the `left` that a key and a balance still allow.
///
/// Coding tools ask for 32 000 to 128 000 output tokens and run several requests at once. Reserving everything for the
/// first one would refuse the others while there is still money. So a long limit gets at most a third of the output
/// the money could pay for. Two things soften that: up to [`KEEP`] tokens are never cut while they can be paid, and
/// a request is refused only when not even `floor` tokens can be paid.
///
/// A third lets six coding requests on the dearest model start side by side on Rp 50.000, and still leaves the first
/// of them a limit of about 44 000 tokens.
pub fn grant(left: Micros, ask: &Ask) -> Grant {
    let floor = ask.floor.min(ask.asked);
    let least = ask.input.saturating_add(Micros::of_tokens(floor, ask.output_rate));
    let affordable = tokens_for(left.minus_or_zero(ask.input), ask.output_rate, u64::MAX);

    if left < least {
        let most = ask.input.saturating_add(Micros::of_tokens(ask.asked, ask.output_rate));
        let fits = if left < ask.input { 0 } else { affordable.min(ask.asked) };
        return Grant::No { least, most, fits };
    }
    // `least` fits, so the floor is affordable. It can be above KEEP: a thinking budget has to fit completely.
    let output = if ask.output_rate <= 0 {
        ask.asked
    } else {
        ask.asked.min((affordable / SHARE).max(affordable.min(KEEP)).max(floor))
    };
    Grant::Yes { hold: ask.input + Micros::of_tokens(output, ask.output_rate), output }
}

fn tokens_for(money: Micros, rate: i64, at_most: u64) -> u64 {
    if rate <= 0 {
        return at_most;
    }
    u64::try_from(money.get() / rate).unwrap_or(0).min(at_most)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const OPUS_OUT: i64 = 368_000; // 20 dollars per 1M at 18 400

    fn ask(asked: u64) -> Ask {
        Ask { input: Micros::rupiah(1_000), output_rate: OPUS_OUT, asked, floor: 4_096 }
    }

    #[test]
    fn enough_money_gets_the_full_limit() {
        // 32 000 tokens cost Rp 11.776 at most; a third of Rp 99.000 is plenty.
        let got = grant(Micros::rupiah(100_000), &ask(32_000));
        assert_eq!(got, Grant::Yes { hold: Micros::rupiah(12_776), output: 32_000 });
    }

    #[test]
    fn little_money_lowers_the_limit_to_a_third_of_the_room() {
        // Rp 50.000 left, a coding tool asks for 128 000 tokens (Rp 47.104). It gets a third of Rp 49.000.
        let Grant::Yes { hold, output } = grant(Micros::rupiah(50_000), &ask(128_000)) else { panic!("refused") };
        assert_eq!(output, 44_384);
        assert!(hold <= Micros::rupiah(17_334));
    }

    #[test]
    fn six_parallel_requests_all_start_on_a_small_balance() {
        let mut left = Micros::rupiah(50_000);
        for n in 0..6 {
            let Grant::Yes { hold, output } = grant(left, &ask(128_000)) else { panic!("request {n} was refused") };
            assert!(output >= 4_096);
            left -= hold;
        }
        assert!(!left.is_negative());
    }

    #[test]
    fn an_ordinary_limit_that_can_be_paid_is_never_cut() {
        // Rp 4.000 pay for 8 152 tokens after the input. A limit of 8 000 is kept although it takes nearly all of it.
        assert!(matches!(grant(Micros::rupiah(4_000), &ask(8_000)), Grant::Yes { output: 8_000, .. }));
        assert!(matches!(grant(Micros::rupiah(4_000), &ask(32_000)), Grant::Yes { output: 8_152, .. }));
    }

    #[test]
    fn the_last_money_still_pays_for_the_floor() {
        // Room for exactly the floor: a third would be too little, the floor still fits.
        let floor_cost = Micros::of_tokens(4_096, OPUS_OUT);
        let left = Micros::rupiah(1_000) + floor_cost;
        assert_eq!(grant(left, &ask(32_000)), Grant::Yes { hold: left, output: 4_096 });
    }

    #[test]
    fn one_micro_too_little_is_refused_with_the_numbers_a_person_needs() {
        let floor_cost = Micros::of_tokens(4_096, OPUS_OUT);
        let left = Micros::rupiah(1_000) + floor_cost - Micros::new(1);
        let Grant::No { least, most, fits } = grant(left, &ask(32_000)) else { panic!("accepted") };
        assert_eq!(least, Micros::rupiah(1_000) + floor_cost);
        assert_eq!(most, Micros::rupiah(12_776));
        assert_eq!(fits, 4_095);
        assert!(matches!(grant(Micros::rupiah(999), &ask(32_000)), Grant::No { fits: 0, .. }));
    }

    #[test]
    fn a_large_thinking_budget_is_paid_completely_or_refused() {
        let thinking = Ask { floor: 20_001, ..ask(64_000) };
        // Rp 10.000 pay for 24 456 tokens: a third would be below the budget.
        assert!(matches!(grant(Micros::rupiah(10_000), &thinking), Grant::Yes { output: 20_001, .. }));
        assert!(matches!(grant(Micros::rupiah(8_000), &thinking), Grant::No { fits: 19_021, .. }));
    }

    /// The table in the build contract, 10-money.md 3.2: 10 000 input tokens, Opus-like prices.
    #[test]
    fn golden_limits() {
        let input = Micros::of_tokens(10_000, 92_130);
        for (left, asked, limit) in [
            (100_000, 8_000, Some(8_000)),
            (4_000, 8_000, Some(8_000)),
            (3_000, 8_000, Some(5_640)),
            (2_000, 8_000, None),
            (48_091, 128_000, Some(42_665)),
            (60_000, 128_000, Some(53_437)),
            (150_000, 128_000, Some(128_000)),
        ] {
            let ask = Ask { input, output_rate: 368_520, asked, floor: 4_096 };
            let got = match grant(Micros::rupiah(left), &ask) {
                Grant::Yes { output, .. } => Some(output),
                Grant::No { .. } => None,
            };
            assert_eq!(got, limit, "Rp {left} left, {asked} asked");
        }
    }

    #[test]
    fn a_small_limit_from_the_client_is_kept() {
        assert!(matches!(grant(Micros::rupiah(5_000), &ask(10)), Grant::Yes { output: 10, .. }));
    }

    #[test]
    fn requests_without_output_need_only_their_input() {
        let embed = Ask { input: Micros::rupiah(3), output_rate: 0, asked: 0, floor: 0 };
        assert_eq!(grant(Micros::rupiah(3), &embed), Grant::Yes { hold: Micros::rupiah(3), output: 0 });
        assert!(matches!(grant(Micros::rupiah(2), &embed), Grant::No { .. }));
    }

    proptest! {
        #[test]
        fn never_reserves_more_than_is_left(
            left in 0i64..2_000_000_000_000, input in 0i64..500_000_000_000, rate in 0i64..9_000_000,
            asked in 0u64..200_000, floor in 0u64..10_000,
        ) {
            let ask = Ask { input: Micros::new(input), output_rate: rate, asked, floor };
            match grant(Micros::new(left), &ask) {
                Grant::Yes { hold, output } => {
                    prop_assert!(hold.get() <= left);
                    prop_assert!(output <= asked);
                    prop_assert!(output >= floor.min(asked));
                    prop_assert_eq!(hold, ask.input + Micros::of_tokens(output, rate));
                }
                Grant::No { least, most, fits } => {
                    prop_assert!(least.get() > left);
                    prop_assert!(most >= least);
                    prop_assert!(fits < floor.min(asked) || Micros::new(left) < ask.input);
                }
            }
        }

        /// More money never gives a smaller answer.
        #[test]
        fn more_money_never_lowers_the_limit(
            a in 0i64..200_000_000_000, b in 0i64..200_000_000_000, input in 0i64..50_000_000_000,
            rate in 1i64..9_000_000, asked in 1u64..200_000,
        ) {
            let ask = Ask { input: Micros::new(input), output_rate: rate, asked, floor: 4_096 };
            let out = |left: i64| match grant(Micros::new(left), &ask) { Grant::Yes { output, .. } => output, Grant::No { .. } => 0 };
            prop_assert!(out(a.min(b)) <= out(a.max(b)));
        }
    }
}
