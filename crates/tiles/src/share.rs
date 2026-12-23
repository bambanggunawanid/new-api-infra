use blance_money::{MICROS_PER_RUPIAH, Micros};

/// The most tiles any picture may have, whatever a caller asks for.
pub(crate) const MOST_TILES: u32 = 4_096;

/// Which round amounts one tile may stand for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Steps {
    /// 10, 20, 50, 100 … for floors.
    Coarse,
    /// 10, 20, 25, 50, 100, 200, 250 … for strips, where a finer choice uses the width better.
    Fine,
}

/// The smallest round amount per tile that keeps `total` at or below `most` tiles. Never under Rp 10.
pub fn unit(total: Micros, most: u32, steps: Steps) -> Micros {
    let most = i128::from(most.clamp(1, MOST_TILES));
    let total = i128::from(total.get().max(0));
    let steps: &[i64] = if steps == Steps::Coarse { &[10, 20, 50] } else { &[10, 20, 25, 50] };
    let mut power = MICROS_PER_RUPIAH;
    loop {
        for step in steps {
            let unit = power.saturating_mul(*step);
            if rounded(total, i128::from(unit)) <= most || unit == i64::MAX {
                return Micros::new(unit);
            }
        }
        power = power.saturating_mul(10);
    }
}

/// How many tiles an amount is: divided by the unit and rounded, but at least one tile for any money at all.
pub fn tile_count(amount: Micros, unit: Micros) -> u32 {
    if !amount.is_positive() {
        return 0;
    }
    let tiles = rounded(i128::from(amount.get()), i128::from(unit.get().max(1)));
    u32::try_from(tiles).unwrap_or(MOST_TILES).clamp(1, MOST_TILES)
}

fn rounded(amount: i128, unit: i128) -> i128 {
    (amount * 2 + unit) / (unit * 2)
}

/// Divides `tiles` among `amounts` by the largest remainder. The sum is always exact, and an amount above zero gets at
/// least one tile as long as there are enough tiles; if not, the largest amounts get one each.
pub fn share(amounts: &[Micros], tiles: u32) -> Vec<u32> {
    let amounts: Vec<i128> = amounts.iter().map(|a| i128::from(a.get().max(0))).collect();
    let total: i128 = amounts.iter().sum();
    let mut out = vec![0u32; amounts.len()];
    if total == 0 || tiles == 0 {
        return out;
    }
    let mut by_size: Vec<usize> = (0..amounts.len()).filter(|&i| amounts[i] > 0).collect();
    by_size.sort_by_key(|&i| (std::cmp::Reverse(amounts[i]), i));
    if usize::try_from(tiles).is_ok_and(|tiles| tiles <= by_size.len()) {
        for &i in by_size.iter().zip(0..tiles).map(|(i, _)| i) {
            out[i] = 1;
        }
        return out;
    }
    let whole = |i: usize| amounts[i] * i128::from(tiles) / total;
    for &i in &by_size {
        out[i] = u32::try_from(whole(i)).unwrap_or(tiles).max(1);
    }
    let mut given: u32 = out.iter().sum();
    // Those lifted to one tile already have more than their part; the rest goes to the largest remainders.
    let mut by_rest: Vec<usize> = by_size.iter().copied().filter(|&i| whole(i) > 0).collect();
    by_rest.sort_by_key(|&i| (std::cmp::Reverse(amounts[i] * i128::from(tiles) % total), i));
    for &i in by_rest.iter().cycle() {
        if given >= tiles {
            break;
        }
        out[i] += 1;
        given += 1;
    }
    while given > tiles {
        let Some(largest) = out.iter().enumerate().max_by_key(|(i, n)| (**n, std::cmp::Reverse(*i))).map(|(i, _)| i)
        else {
            break;
        };
        out[largest] -= 1;
        given -= 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn rp(amounts: &[i64]) -> Vec<Micros> {
        amounts.iter().map(|&a| Micros::rupiah(a)).collect()
    }

    #[test]
    fn units() {
        for (total, most, step) in [
            (0, 460, 10),
            (4_600, 460, 10),
            (4_604, 460, 10),
            (4_605, 460, 20),
            (100_000, 460, 500),
            (390_472, 460, 1_000),
            (390_472, 196, 2_000),
            (999_999_999, 460, 5_000_000),
        ] {
            assert_eq!(unit(Micros::rupiah(total), most, Steps::Coarse), Micros::rupiah(step), "{total}");
        }
        assert_eq!(unit(Micros::rupiah(407_500), 192, Steps::Fine), Micros::rupiah(2_500));
        assert!(unit(Micros::new(i64::MAX), 1, Steps::Fine).is_positive());
    }

    #[test]
    fn shares() {
        assert_eq!(share(&rp(&[119_920, 48_900, 15_243, 4_141, 2_880, 199_388]), 390), [120, 49, 15, 4, 3, 199]);
        assert_eq!(share(&rp(&[1, 1, 1, 99_997]), 10), [1, 1, 1, 7]);
        assert_eq!(share(&rp(&[5, 0, 9, 7]), 2), [0, 0, 1, 1]);
        assert_eq!(share(&rp(&[0, 0]), 5), [0, 0]);
        assert_eq!(share(&[], 5), [0u32; 0]);
    }

    proptest! {
        #[test]
        fn shares_are_exact_and_fair(amounts in prop::collection::vec(0i64..=1_000_000_000, 0..60), tiles in 0u32..3_000) {
            let money = rp(&amounts);
            let out = share(&money, tiles);
            let total: i128 = amounts.iter().map(|&a| i128::from(a)).sum();
            let positive = amounts.iter().filter(|&&a| a > 0).count();
            prop_assert_eq!(out.iter().sum::<u32>(), if total == 0 { 0 } else { tiles });
            let enough = usize::try_from(tiles).unwrap() >= positive;
            for (&amount, &n) in amounts.iter().zip(&out) {
                prop_assert!(amount > 0 || n == 0);
                prop_assert!(!enough || amount == 0 || n > 0);
                // Never more than one tile above the exact part, unless a small amount was lifted to one tile.
                prop_assert!(total == 0 || n <= 1 || i128::from(n - 1) * total <= i128::from(amount) * i128::from(tiles));
            }
            // With no lifted amounts this is plain largest remainder: nobody is a whole tile below the exact part.
            if amounts.iter().all(|&a| a == 0 || i128::from(a) * i128::from(tiles) >= total) {
                for (&amount, &n) in amounts.iter().zip(&out) {
                    prop_assert!(i128::from(n + 1) * total.max(1) > i128::from(amount) * i128::from(tiles) || total == 0);
                }
            }
        }

        #[test]
        fn units_keep_the_limit(total in 0i64..=i64::MAX, most in 1u32..4_096) {
            let unit = unit(Micros::new(total), most, Steps::Coarse);
            prop_assert!(tile_count(Micros::new(total), unit) <= most);
        }
    }
}
