//! What the bot remembers about people is small, ends by itself and never grows beyond a fixed number of them.

use std::collections::HashMap;
use std::time::Duration;

use blance_common::{Ms, Zone};

/// Things by chat or person that are forgotten after a while. When it is full, the one that ends first goes.
pub struct Recent<V> {
    most: usize,
    life: Duration,
    items: HashMap<i64, (V, Ms)>,
}

impl<V> Recent<V> {
    pub fn new(most: usize, life: Duration) -> Self {
        Self { most: most.max(1), life, items: HashMap::new() }
    }

    pub fn get(&mut self, who: i64, now: Ms) -> Option<&mut V> {
        if self.items.get(&who).is_some_and(|(_, until)| *until <= now) {
            self.items.remove(&who);
        }
        self.items.get_mut(&who).map(|(value, _)| value)
    }

    /// Keeps a value from now on. Gives back what had to go for it.
    pub fn put(&mut self, who: i64, value: V, now: Ms) {
        if !self.items.contains_key(&who) && self.items.len() >= self.most {
            self.items.retain(|_, (_, until)| *until > now);
            if self.items.len() >= self.most {
                self.remove_oldest();
            }
        }
        self.items.insert(who, (value, now.plus(self.life)));
    }

    pub fn remove(&mut self, who: i64) -> Option<V> {
        self.items.remove(&who).map(|(value, _)| value)
    }

    /// Removes the one that ends first, and says whether there was one.
    pub fn remove_oldest(&mut self) -> bool {
        let oldest = self.items.iter().min_by_key(|(_, (_, until))| *until).map(|(who, _)| *who);
        oldest.is_some_and(|who| self.items.remove(&who).is_some())
    }

    pub fn values(&self) -> impl Iterator<Item = &V> {
        self.items.values().map(|(value, _)| value)
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.items.len()
    }
}

/// What a counter says about one more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Count {
    Fine,
    /// The first one too many: say so once.
    Full,
    /// Said already: be silent.
    Over,
}

/// Counts how often somebody does something. The time begins with the first one and is not made longer by the others.
pub struct Counter {
    most: u32,
    seen: Recent<u32>,
}

impl Counter {
    pub fn new(most: u32, within: Duration) -> Self {
        Self { most, seen: Recent::new(10_000, within) }
    }

    pub fn add(&mut self, who: i64, now: Ms) -> Count {
        let Some(count) = self.seen.get(who, now) else {
            self.seen.put(who, 1, now);
            return if self.most == 0 { Count::Full } else { Count::Fine };
        };
        *count = count.saturating_add(1);
        match (*count).cmp(&(self.most + 1)) {
            std::cmp::Ordering::Less => Count::Fine,
            std::cmp::Ordering::Equal => Count::Full,
            std::cmp::Ordering::Greater => Count::Over,
        }
    }

    /// Whether the next one would be too many.
    pub fn is_full(&mut self, who: i64, now: Ms) -> bool {
        let most = self.most;
        self.seen.get(who, now).is_some_and(|count| *count >= most)
    }
}

/// Counts how often somebody does something on one day of their calendar.
pub struct PerDay {
    most: u32,
    seen: Recent<((i16, i8, i8), u32)>,
}

impl PerDay {
    pub fn new(most: u32) -> Self {
        // Longer than any day, so that nothing is forgotten before midnight.
        Self { most, seen: Recent::new(10_000, Duration::from_secs(48 * 3_600)) }
    }

    fn today(&mut self, who: i64, zone: &Zone, now: Ms) -> ((i16, i8, i8), u32) {
        let civil = zone.civil(now);
        let day = (civil.year, civil.month, civil.day);
        let count = self.seen.get(who, now).filter(|(seen, _)| *seen == day).map_or(0, |(_, count)| *count);
        (day, count)
    }

    /// Whether the next one would be too many today.
    pub fn is_full(&mut self, who: i64, zone: &Zone, now: Ms) -> bool {
        self.today(who, zone, now).1 >= self.most
    }

    pub fn add(&mut self, who: i64, zone: &Zone, now: Ms) {
        let (day, count) = self.today(who, zone, now);
        self.seen.put(who, (day, count.saturating_add(1)), now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: Duration = Duration::from_secs(3_600);

    #[test]
    fn a_counter_tells_once_and_then_is_silent_until_the_time_is_over() {
        let (mut counter, now) = (Counter::new(2, HOUR), Ms::new(1_000));
        assert!(!counter.is_full(7, now));
        let seen: Vec<_> = (0..5).map(|_| counter.add(7, now)).collect();
        assert_eq!(seen, [Count::Fine, Count::Fine, Count::Full, Count::Over, Count::Over]);
        assert!(counter.is_full(7, now) && !counter.is_full(8, now));
        assert_eq!(counter.add(8, now), Count::Fine);
        assert_eq!(counter.add(7, now.plus(HOUR)), Count::Fine);
    }

    #[test]
    fn a_day_ends_at_midnight_of_the_reader() {
        let (mut days, at) = (PerDay::new(2), |text: &str| Ms::parse(text).unwrap());
        let (jakarta, jayapura) = (Zone::jakarta(), Zone::parse("Asia/Jayapura").unwrap());
        let evening = at("2026-12-23T21:30:00+07:00");
        for _ in 0..2 {
            assert!(!days.is_full(7, &jakarta, evening));
            days.add(7, &jakarta, evening);
        }
        days.add(8, &jayapura, evening);
        assert!(days.is_full(7, &jakarta, at("2026-12-23T23:59:59+07:00")) && !days.is_full(8, &jakarta, evening));
        assert!(!days.is_full(7, &jakarta, at("2026-12-24T00:00:00+07:00")));
        days.add(8, &jayapura, evening);
        assert!(days.is_full(8, &jayapura, evening) && !days.is_full(8, &jayapura, at("2026-12-23T22:00:00+07:00")));
    }

    #[test]
    fn memory_has_a_largest_size_and_an_end() {
        let (mut recent, now) = (Recent::new(3, HOUR), Ms::new(1_000));
        for who in 0..100 {
            recent.put(who, who, now.plus(Duration::from_secs(who.unsigned_abs())));
        }
        assert_eq!(recent.len(), 3);
        let late = now.plus(Duration::from_secs(99));
        assert_eq!((recent.get(99, late).copied(), recent.get(96, late).copied()), (Some(99), None));
        assert_eq!(recent.get(99, late.plus(HOUR)), None);
        assert!(recent.remove_oldest() && recent.len() == 1 && recent.values().count() == 1);
        assert_eq!(recent.remove(98), Some(98));
        assert!(!recent.remove_oldest());
    }
}
