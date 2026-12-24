use std::collections::{HashMap, HashSet};
use std::time::Duration;

use crate::model::{ConversationId, MessageId};

/// A conversation that can be seen gets at most 30 pieces a second.
pub const VISIBLE_PAUSE: Duration = Duration::from_nanos(1_000_000_000 / 30);
/// A hidden one gets one a second.
pub const HIDDEN_PAUSE: Duration = Duration::from_secs(1);

/// Joins the many small pieces of running answers into few larger ones, so that drawing costs the same however fast a
/// model writes. No clock of its own: `now` is any time that only goes forward.
#[derive(Debug, Default)]
pub struct Joiner {
    visible: HashSet<ConversationId>,
    waiting: HashMap<MessageId, Waiting>,
}

#[derive(Debug)]
struct Waiting {
    conversation: ConversationId,
    text: String,
    /// When the last piece went out.
    last: Option<Duration>,
}

impl Joiner {
    /// Nothing waits, nothing is visible.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets which conversations can be seen now.
    pub fn watch(&mut self, visible: impl IntoIterator<Item = ConversationId>) {
        self.visible = visible.into_iter().collect();
    }

    /// Takes text as it arrives.
    pub fn push(&mut self, conversation: &ConversationId, answer: &MessageId, piece: &str) {
        let waiting = self.waiting.entry(answer.clone()).or_insert_with(|| Waiting {
            conversation: conversation.clone(),
            text: String::new(),
            last: None,
        });
        waiting.text.push_str(piece);
    }

    /// The pieces that may go out now.
    pub fn due(&mut self, now: Duration) -> Vec<(ConversationId, MessageId, String)> {
        let mut out = Vec::new();
        for (answer, waiting) in &mut self.waiting {
            let pause = pause(&self.visible, &waiting.conversation);
            if !waiting.text.is_empty() && waiting.last.is_none_or(|last| now >= last + pause) {
                waiting.last = Some(now);
                out.push((waiting.conversation.clone(), answer.clone(), std::mem::take(&mut waiting.text)));
            }
        }
        out
    }

    /// When [`Joiner::due`] should be asked again. `None`: nothing waits.
    pub fn next(&self) -> Option<Duration> {
        self.waiting
            .values()
            .filter(|w| !w.text.is_empty())
            .map(|w| w.last.map_or(Duration::ZERO, |last| last + pause(&self.visible, &w.conversation)))
            .min()
    }

    /// The rest of an answer that ended, without waiting. Call it before `Ended` is sent.
    pub fn finish(&mut self, answer: &MessageId) -> Option<(ConversationId, String)> {
        self.waiting.remove(answer).filter(|w| !w.text.is_empty()).map(|w| (w.conversation, w.text))
    }
}

fn pause(visible: &HashSet<ConversationId>, conversation: &ConversationId) -> Duration {
    if visible.contains(conversation) { VISIBLE_PAUSE } else { HIDDEN_PAUSE }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    proptest! {
        /// However a text is cut and whenever it arrives: it comes out whole, in order, and never too often.
        #[test]
        fn text_comes_out_whole_and_not_too_often(
            pieces in prop::collection::vec(("[a-z ]{1,6}", 0u64..40), 1..200),
            visible in any::<bool>(),
        ) {
            let (conversation, answer) = (ConversationId::new("c"), MessageId::new("m"));
            let mut joiner = Joiner::new();
            joiner.watch(visible.then(|| conversation.clone()));
            let (mut now, mut out, mut times) = (Duration::ZERO, String::new(), Vec::new());
            for (piece, wait) in &pieces {
                now += Duration::from_millis(*wait);
                joiner.push(&conversation, &answer, piece);
                for (_, _, text) in joiner.due(now) {
                    out.push_str(&text);
                    times.push(now);
                }
            }
            if let Some((_, rest)) = joiner.finish(&answer) {
                out.push_str(&rest);
            }
            prop_assert_eq!(out, pieces.iter().map(|p| p.0.as_str()).collect::<String>());
            let least = if visible { VISIBLE_PAUSE } else { HIDDEN_PAUSE };
            prop_assert!(times.windows(2).all(|w| w[1] - w[0] >= least));
            prop_assert_eq!(joiner.next(), None);
        }
    }

    #[test]
    fn the_first_piece_does_not_wait() {
        let mut joiner = Joiner::new();
        joiner.push(&ConversationId::new("c"), &MessageId::new("m"), "a");
        assert_eq!(joiner.next(), Some(Duration::ZERO));
        assert_eq!(joiner.due(Duration::ZERO).len(), 1);
        joiner.push(&ConversationId::new("c"), &MessageId::new("m"), "b");
        assert_eq!(joiner.next(), Some(HIDDEN_PAUSE));
        assert!(joiner.due(Duration::from_millis(999)).is_empty());
    }
}
