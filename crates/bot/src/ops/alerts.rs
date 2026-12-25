//! Which alerts go out now, which wait to become one message, and which are muted.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use blance_common::Ms;
use blance_shapes::{NoticeKind, Outgoing};
use tokio::time::Instant;

/// How long a press on "Mute" counts.
pub const MUTED_FOR: Duration = Duration::from_secs(4 * 3_600);

/// Kinds that somebody has muted, and how many of each were left out. Only in memory: a restarted bot is loud again.
#[derive(Clone, Default)]
pub struct Mutes(Arc<Mutex<HashMap<NoticeKind, (Ms, u32)>>>);

impl Mutes {
    fn lock(&self) -> MutexGuard<'_, HashMap<NoticeKind, (Ms, u32)>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Says until when.
    pub fn mute(&self, kind: NoticeKind, now: Ms) -> Ms {
        let until = now.plus(MUTED_FOR);
        self.lock().entry(kind).or_insert((until, 0)).0 = until;
        until
    }

    /// Ends it, and says how many were left out.
    pub fn unmute(&self, kind: NoticeKind) -> u32 {
        self.lock().remove(&kind).map_or(0, |(_, missed)| missed)
    }

    /// Counts an alert that is left out. `false`: it is not muted.
    pub fn takes(&self, kind: NoticeKind, now: Ms) -> bool {
        match self.lock().get_mut(&kind) {
            Some((until, missed)) if *until > now => {
                *missed += 1;
                true
            }
            _ => false,
        }
    }

    /// Mutes whose time is over, with what they left out.
    pub fn ended(&self, now: Ms) -> Vec<(NoticeKind, u32)> {
        let mut all = self.lock();
        let over: Vec<_> = all.iter().filter(|(_, (until, _))| *until <= now).map(|(kind, _)| *kind).collect();
        over.into_iter().filter_map(|kind| all.remove(&kind).map(|(_, missed)| (kind, missed))).collect()
    }
}

/// The first alert of a kind goes out at once. More of the same kind that come soon after it wait, and go out as one.
pub struct Merger {
    within: Duration,
    /// Until when alerts of a kind wait, and those that do.
    open: HashMap<NoticeKind, (Instant, Vec<Outgoing>)>,
}

impl Merger {
    pub fn new(within: Duration) -> Self {
        Self { within, open: HashMap::new() }
    }

    /// Takes new alerts and gives those that go out now, by kind.
    pub fn take(&mut self, new: Vec<Outgoing>, now: Instant) -> Vec<Vec<Outgoing>> {
        // A slow Telegram can hold everything up until the loan of a waiting alert has ended, and the server lends it again.
        let waits = |open: &Self, id| open.open.values().any(|(_, alerts)| alerts.iter().any(|alert| alert.id == id));
        let new: Vec<_> = new.into_iter().filter(|alert| !waits(self, alert.id)).collect();
        let mut out = self.due(now);
        for alert in new {
            let kind = alert.notice.kind();
            match self.open.get_mut(&kind) {
                Some((_, waiting)) => waiting.push(alert),
                None => {
                    self.open.insert(kind, (now + self.within, Vec::new()));
                    // Several that came in the same moment are one message already.
                    match out.iter_mut().find(|group: &&mut Vec<Outgoing>| group[0].notice.kind() == kind) {
                        Some(group) => group.push(alert),
                        None => out.push(vec![alert]),
                    }
                }
            }
        }
        out
    }

    /// Those whose time is over.
    fn due(&mut self, now: Instant) -> Vec<Vec<Outgoing>> {
        let over: Vec<_> = self.open.iter().filter(|(_, (until, _))| *until <= now).map(|(kind, _)| *kind).collect();
        let mut out = Vec::new();
        for kind in over {
            if let Some((_, waiting)) = self.open.remove(&kind)
                && !waiting.is_empty()
            {
                self.open.insert(kind, (now + self.within, Vec::new()));
                out.push(waiting);
            }
        }
        out
    }

    /// How long until the next of them must go out. `None`: nothing waits.
    pub fn wait(&self, now: Instant) -> Option<Duration> {
        let waiting = self.open.values().filter(|(_, alerts)| !alerts.is_empty());
        waiting.map(|(until, _)| until.saturating_duration_since(now)).min()
    }
}

#[cfg(test)]
mod tests {
    use blance_common::Id;
    use blance_shapes::Notice;

    use super::*;

    fn alert(notice: Notice) -> Outgoing {
        let at = Ms::new(1);
        Outgoing { id: Id::random(), telegram_user_id: None, language: "en".into(), notice, silent: false, at }
    }

    fn odd() -> Outgoing {
        alert(Notice::Oddity { what: "x".into() })
    }

    #[test]
    fn the_first_goes_out_at_once_and_the_next_ones_together() {
        let (mut merger, now) = (Merger::new(Duration::from_secs(40)), Instant::now());
        assert_eq!(merger.take(vec![odd()], now).len(), 1);
        assert!(merger.wait(now).is_none());
        let other = alert(Notice::TestMail { by: "ana".into() });
        let out = merger.take(vec![odd(), other, odd()], now + Duration::from_secs(10));
        assert_eq!((out.len(), out[0][0].notice.kind()), (1, NoticeKind::TestMail));
        assert_eq!(merger.wait(now + Duration::from_secs(10)), Some(Duration::from_secs(30)));
        let out = merger.take(vec![odd()], now + Duration::from_secs(40));
        assert_eq!((out.len(), out[0].len()), (1, 2), "the third one waits for the next message");
        assert_eq!(merger.take(Vec::new(), now + Duration::from_secs(80))[0].len(), 1);
        assert!(merger.take(Vec::new(), now + Duration::from_secs(120)).is_empty());
        assert_eq!(merger.take(vec![odd()], now + Duration::from_secs(121)).len(), 1);
        // Lent a second time while it waits.
        let waiting = odd();
        assert!(merger.take(vec![waiting.clone()], now + Duration::from_secs(122)).is_empty());
        let out = merger.take(vec![waiting], now + Duration::from_secs(190));
        assert_eq!((out.len(), out[0].len()), (1, 1), "counted once");
    }

    #[test]
    fn a_muted_kind_is_counted_and_comes_back() {
        let (mutes, now) = (Mutes::default(), Ms::new(1_000));
        let kind = NoticeKind::ProviderFailing;
        assert!(!mutes.takes(kind, now));
        assert_eq!(mutes.mute(kind, now), now.plus(MUTED_FOR));
        assert!(mutes.takes(kind, now) && mutes.takes(kind, now) && !mutes.takes(NoticeKind::Oddity, now));
        assert!(mutes.ended(now).is_empty());
        assert_eq!(mutes.ended(now.plus(MUTED_FOR)), [(kind, 2)]);
        mutes.mute(kind, now);
        assert!(mutes.takes(kind, now));
        assert_eq!((mutes.unmute(kind), mutes.unmute(kind)), (1, 0));
    }
}
