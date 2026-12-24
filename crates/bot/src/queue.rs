//! Things of one chat are done one after the other; different chats do not wait for each other.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::telegram::Update;

/// Chats with work at the same moment. Each has one task.
const MOST_CHATS: usize = 1_000;
/// What one chat may have waiting. Whoever sends more than this at once is not read.
const MOST_WAITING: usize = 20;

#[derive(Clone, Default)]
pub struct Queues(Arc<Mutex<HashMap<i64, VecDeque<Update>>>>);

/// The right to work for one chat. When it goes, also after a mistake in the program, the chat can get a new one.
pub struct Worker {
    queues: Queues,
    chat: i64,
    is_done: bool,
}

impl Queues {
    /// Adds an update. The first one of a chat gives a [`Worker`], which the caller must run.
    pub fn put(&self, update: Update) -> Option<Worker> {
        let (mut all, chat) = (self.lock(), update.chat());
        if let Some(waiting) = all.get_mut(&chat) {
            if waiting.len() < MOST_WAITING {
                waiting.push_back(update);
            } else {
                tracing::debug!("a chat has too much waiting");
            }
            return None;
        }
        if all.len() >= MOST_CHATS {
            tracing::warn!("too many chats at once: an update is left out");
            return None;
        }
        all.insert(chat, VecDeque::from([update]));
        Some(Worker { queues: self.clone(), chat, is_done: false })
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<i64, VecDeque<Update>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Worker {
    /// The next update, if it is there already and fits. Otherwise it stays where it is.
    pub fn next_if(&mut self, fits: impl FnOnce(&Update) -> bool) -> Option<Update> {
        let mut all = self.queues.lock();
        let waiting = all.get_mut(&self.chat)?;
        if waiting.front().is_some_and(fits) { waiting.pop_front() } else { None }
    }

    /// The next update of the chat. `None`: there is nothing more, and the chat is free for a new worker.
    pub fn next(&mut self) -> Option<Update> {
        let mut all = self.queues.lock();
        let next = all.get_mut(&self.chat).and_then(VecDeque::pop_front);
        if next.is_none() {
            all.remove(&self.chat);
            self.is_done = true;
        }
        next
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if !self.is_done {
            self.queues.lock().remove(&self.chat);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::telegram::{Chat, Incoming};

    use super::*;

    fn update(chat: i64, number: i64) -> Update {
        let chat = Chat { id: chat, kind: "private".to_owned() };
        Update { update_id: number, message: Some(Incoming { chat, ..Incoming::default() }), ..Update::default() }
    }

    #[test]
    fn a_chat_has_one_worker_and_keeps_its_order() {
        let queues = Queues::default();
        let mut worker = queues.put(update(7, 1)).unwrap();
        assert!(queues.put(update(7, 2)).is_none() && queues.put(update(8, 3)).is_some());
        assert!(worker.next_if(|update| update.update_id == 2).is_none());
        let seen: Vec<_> = std::iter::from_fn(|| worker.next()).map(|u| u.update_id).collect();
        assert_eq!(seen, [1, 2]);
        let second = queues.put(update(7, 4)).expect("the chat is free again");
        drop(worker);
        assert!(queues.put(update(7, 5)).is_none(), "a finished worker frees nothing twice");
        drop(second);
        assert!(queues.put(update(7, 6)).is_some(), "a worker that broke frees its chat");
    }

    #[test]
    fn a_flood_is_not_kept() {
        let queues = Queues::default();
        let mut worker = queues.put(update(7, 0)).unwrap();
        for number in 1..100 {
            queues.put(update(7, number));
        }
        assert_eq!(std::iter::from_fn(|| worker.next()).count(), MOST_WAITING);
        let workers: Vec<_> = (0..2_000).filter_map(|chat| queues.put(update(chat, 1))).collect();
        assert_eq!(workers.len(), MOST_CHATS);
    }
}
