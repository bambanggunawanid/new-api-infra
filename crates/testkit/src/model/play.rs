use std::collections::VecDeque;
use std::time::Duration;

use axum::body::Body;
use bytes::Bytes;
use futures_util::stream;

use super::ApiError;
use crate::net::{Chunks, Gate, Lost, Slicer, leave_first};

/// Something that happens before an event.
#[derive(Clone, Debug)]
pub(crate) enum Act {
    Pause(Duration),
    Gate(Gate),
    Hang,
    Cut,
    End,
    Error(Box<ApiError>),
}

/// How an answer arrives.
#[derive(Clone, Debug, Default)]
pub(crate) struct Play {
    pub(crate) status_after: Duration,
    pub(crate) status_gate: Option<Gate>,
    pub(crate) gap: Duration,
    pub(crate) chunks: Chunks,
    pub(crate) crlf: bool,
    pub(crate) acts: Vec<(usize, Act)>,
    pub(crate) cut_at_byte: Option<usize>,
}

/// Events as text, made one by one.
pub(crate) type Events = Box<dyn Iterator<Item = String> + Send>;

/// Writes an error as the event with this number.
pub(crate) type ErrorEvent = Box<dyn Fn(&ApiError, usize) -> String + Send>;

struct Player {
    events: Events,
    play: Play,
    error_event: ErrorEvent,
    slicer: Slicer,
    /// The number of the next event.
    at: usize,
    /// What still has to happen before the next event, once it was looked up.
    acts: Option<VecDeque<Act>>,
    sent: usize,
    over: bool,
}

impl Play {
    /// Whether the answer goes out as one piece without anything happening on the way.
    pub(crate) fn is_plain(&self) -> bool {
        self.acts.is_empty() && self.cut_at_byte.is_none() && self.gap.is_zero() && self.chunks == Chunks::Events
    }

    /// Waits as long as the status has to wait.
    pub(crate) async fn before_status(&self) {
        if let Some(gate) = &self.status_gate {
            gate.pass().await;
        }
        if !self.status_after.is_zero() {
            tokio::time::sleep(self.status_after).await;
        }
    }

    /// The body that plays these events.
    pub(crate) fn body(self, events: Events, error_event: ErrorEvent) -> Body {
        let slicer = Slicer::new(self.chunks);
        let player = Player { events, play: self, error_event, slicer, at: 0, acts: None, sent: 0, over: false };
        Body::from_stream(stream::unfold(player, |mut player| async move {
            let chunk = player.chunk().await?;
            Some((chunk, player))
        }))
    }
}

impl Player {
    /// The next chunk, the break of the connection, or the end.
    async fn chunk(&mut self) -> Option<Result<Bytes, Lost>> {
        loop {
            if self.play.cut_at_byte.is_some_and(|end| self.sent >= end) {
                leave_first().await;
                return Some(Err(Lost));
            }
            // Something happens before the next event: what is ready goes out first.
            let rest = self.over || self.happens_next();
            if let Some(mut chunk) = self.slicer.next(rest) {
                if let Some(end) = self.play.cut_at_byte {
                    chunk.truncate(end - self.sent);
                }
                self.sent += chunk.len();
                return Some(Ok(chunk));
            }
            if self.over {
                return None;
            }
            if let Err(broken) = self.act().await {
                return Some(Err(broken));
            }
            if self.over {
                continue;
            }
            match self.events.next() {
                Some(event) => self.push(&event),
                None => self.over = true,
            }
            self.at += 1;
            self.acts = None;
        }
    }

    fn push(&mut self, event: &str) {
        if self.play.crlf {
            self.slicer.push(event.replace('\n', "\r\n").as_bytes());
        } else {
            self.slicer.push(event.as_bytes());
        }
    }

    fn acts(&mut self) -> &mut VecDeque<Act> {
        let (at, play) = (self.at, &self.play);
        self.acts.get_or_insert_with(|| {
            let mut acts: VecDeque<Act> =
                play.acts.iter().filter(|(before, _)| *before == at).map(|(_, act)| act.clone()).collect();
            if !play.gap.is_zero() {
                acts.push_front(Act::Pause(play.gap));
            }
            acts
        })
    }

    fn happens_next(&mut self) -> bool {
        !self.acts().is_empty()
    }

    async fn act(&mut self) -> Result<(), Lost> {
        while let Some(act) = self.acts().pop_front() {
            match act {
                Act::Pause(time) => tokio::time::sleep(time).await,
                Act::Gate(gate) => gate.pass().await,
                Act::Hang => std::future::pending().await,
                Act::Cut => {
                    leave_first().await;
                    return Err(Lost);
                }
                Act::End => {
                    self.over = true;
                    return Ok(());
                }
                Act::Error(error) => {
                    let event = (self.error_event)(&error, self.at);
                    self.push(&event);
                    self.over = true;
                    return Ok(());
                }
            }
        }
        Ok(())
    }
}
