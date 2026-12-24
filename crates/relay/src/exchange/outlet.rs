//! The way to the customer. The task of a request writes here; the connection reads from it at its own speed. When the
//! customer leaves, the other end is dropped, and the task notices.

use std::pin::Pin;
use std::task::{Context, Poll, ready};

use axum::body::Body;
use bytes::Bytes;
use http::Response;
use http_body::Frame;
use tokio::sync::{mpsc, oneshot};

/// Pieces that wait for a customer who reads slowly. The provider then waits too, so memory stays small.
const WAITING: usize = 4;

/// What travels to the connection.
#[derive(Debug)]
enum Piece {
    Data(Bytes),
    /// The answer is complete. Without this the connection is broken off, so that nobody takes half an answer for whole.
    End,
}

/// Room for one more piece.
pub(super) struct Room(mpsc::OwnedPermit<Piece>);

#[derive(Debug)]
pub(super) enum Outlet {
    /// The customer has heard nothing yet.
    Waiting(oneshot::Sender<Response<Body>>),
    /// The status and the headers are out.
    Open(Open),
    /// The customer has left.
    Gone,
    /// The answer is complete, or was broken off.
    Done,
}

#[derive(Debug)]
pub(super) struct Open {
    pieces: mpsc::Sender<Piece>,
    /// A stream of events, not one JSON text.
    pub is_events: bool,
}

impl Outlet {
    /// The two ends: one for the task, one for the connection.
    pub fn new() -> (Self, oneshot::Receiver<Response<Body>>) {
        let (head, answer) = oneshot::channel();
        (Self::Waiting(head), answer)
    }

    pub const fn is_waiting(&self) -> bool {
        matches!(self, Self::Waiting(_))
    }

    pub const fn is_gone(&self) -> bool {
        matches!(self, Self::Gone)
    }

    pub const fn is_open(&self) -> bool {
        matches!(self, Self::Open(_))
    }

    /// Returns when the customer has left. Never when there is nobody any more.
    pub async fn left(&mut self) {
        match self {
            Self::Waiting(head) => head.closed().await,
            Self::Open(open) => open.pieces.closed().await,
            Self::Gone | Self::Done => std::future::pending().await,
        }
    }

    /// Sends a whole answer.
    pub fn answer(&mut self, answer: Response<Body>) {
        if let Self::Waiting(head) = std::mem::replace(self, Self::Done)
            && head.send(answer).is_err()
        {
            *self = Self::Gone;
        }
    }

    /// Sends the status and the headers. The body follows in pieces.
    pub fn open(&mut self, head: Response<()>, is_events: bool) {
        let (pieces, waiting) = mpsc::channel(WAITING);
        let body = Body::new(Stream { pieces: waiting, is_over: false });
        if let Self::Waiting(sender) = std::mem::replace(self, Self::Open(Open { pieces, is_events }))
            && sender.send(head.map(|()| body)).is_err()
        {
            *self = Self::Gone;
        }
    }

    /// Hands a piece over if there is room now. `Err`: there is none, here it is again.
    pub fn try_give(&mut self, bytes: Bytes) -> Result<(), Bytes> {
        let Self::Open(open) = self else { return Ok(()) };
        match open.pieces.try_send(Piece::Data(bytes)) {
            Ok(()) => Ok(()),
            Err(mpsc::error::TrySendError::Full(Piece::Data(bytes))) => Err(bytes),
            Err(_) => {
                *self = Self::Gone;
                Ok(())
            }
        }
    }

    /// Waits for room. `None`: there is nobody to give anything to.
    pub fn room(&self) -> Option<impl Future<Output = Option<Room>> + use<>> {
        let Self::Open(open) = self else { return None };
        let room = open.pieces.clone().reserve_owned();
        Some(async move { room.await.ok().map(Room) })
    }

    /// Says that the answer is complete. `false`: there is no room for that word now, wait for some.
    pub fn try_end(&mut self) -> bool {
        let Self::Open(open) = self else { return true };
        if let Err(mpsc::error::TrySendError::Full(_)) = open.pieces.try_send(Piece::End) {
            return false;
        }
        *self = Self::Done;
        true
    }

    /// Says the last words of an answer that is not complete, and that nothing follows. Somebody else runs the future: the
    /// customer may take his time.
    pub fn last_words(&mut self, bytes: Bytes) -> impl Future<Output = ()> + Send + use<> {
        let last = std::mem::replace(self, Self::Done);
        async move {
            let Self::Open(open) = last else { return };
            // An error means that nobody is there.
            if open.pieces.send(Piece::Data(bytes)).await.is_ok() {
                let _ = open.pieces.send(Piece::End).await;
            }
        }
    }

    /// Breaks the connection off, because the status has already promised a good answer.
    pub fn abort(&mut self) {
        *self = Self::Done;
    }
}

impl Room {
    pub fn give(self, bytes: Bytes) {
        self.0.send(Piece::Data(bytes));
    }

    /// The answer is complete.
    pub fn end(self) {
        self.0.send(Piece::End);
    }
}

/// The body that the connection reads.
struct Stream {
    pieces: mpsc::Receiver<Piece>,
    is_over: bool,
}

/// The answer was broken off.
#[derive(Clone, Copy, Debug, thiserror::Error)]
#[error("the answer was broken off")]
struct BrokenOff;

impl http_body::Body for Stream {
    type Data = Bytes;
    type Error = BrokenOff;

    fn poll_frame(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, BrokenOff>>> {
        if self.is_over {
            return Poll::Ready(None);
        }
        Poll::Ready(match ready!(self.pieces.poll_recv(cx)) {
            Some(Piece::Data(bytes)) => Some(Ok(Frame::data(bytes))),
            Some(Piece::End) => {
                self.is_over = true;
                None
            }
            None => {
                self.is_over = true;
                Some(Err(BrokenOff))
            }
        })
    }

    fn is_end_stream(&self) -> bool {
        self.is_over
    }
}

#[cfg(test)]
mod tests {
    use std::pin::pin;

    use futures_util::poll;
    use http_body_util::BodyExt as _;

    use super::*;

    #[tokio::test]
    async fn an_answer_is_whole_only_when_its_end_was_sent() {
        for is_ended in [true, false] {
            let (mut outlet, answer) = Outlet::new();
            assert!(outlet.is_waiting());
            outlet.open(Response::new(()), true);
            assert_eq!(outlet.try_give("a".into()), Ok(()));
            if is_ended {
                assert!(outlet.try_end());
            } else {
                outlet.abort();
            }
            let body = answer.await.unwrap().into_body().collect().await;
            assert_eq!(body.is_ok(), is_ended);
        }
    }

    #[tokio::test]
    async fn a_slow_customer_holds_the_provider_back() {
        let (mut outlet, answer) = Outlet::new();
        outlet.open(Response::new(()), true);
        for _ in 0..WAITING {
            assert_eq!(outlet.try_give("a".into()), Ok(()));
        }
        assert_eq!(outlet.try_give("b".into()), Err("b".into()));
        let mut body = answer.await.unwrap().into_body();
        body.frame().await.unwrap().unwrap();
        outlet.room().unwrap().await.unwrap().give("b".into());
        assert!(!outlet.try_end(), "the last word needs room too");
        body.frame().await.unwrap().unwrap();
        outlet.room().unwrap().await.unwrap().end();
        assert_eq!(body.collect().await.unwrap().to_bytes(), "aab");
    }

    #[tokio::test]
    async fn the_last_words_come_after_everything_that_was_said_before() {
        let (mut outlet, answer) = Outlet::new();
        outlet.open(Response::new(()), true);
        for _ in 0..WAITING {
            assert_eq!(outlet.try_give("a".into()), Ok(()));
        }
        // A piece that waits for its place already keeps its place before them.
        let mut before = pin!(outlet.room().unwrap());
        assert!(poll!(before.as_mut()).is_pending());
        let mut last = pin!(outlet.last_words("c".into()));
        assert!(poll!(last.as_mut()).is_pending());
        assert!(!outlet.is_open() && outlet.try_end(), "nothing else can follow");
        let read = async { answer.await.unwrap().into_body().collect().await.unwrap().to_bytes() };
        let (text, (), ()) = tokio::join!(read, async { before.await.unwrap().give("b".into()) }, last);
        assert_eq!(text, "aaaabc");
    }

    #[tokio::test]
    async fn a_customer_who_leaves_is_noticed_before_and_after_the_head() {
        let (mut outlet, answer) = Outlet::new();
        drop(answer);
        outlet.left().await;
        outlet.open(Response::new(()), true);
        assert!(outlet.is_gone() && outlet.room().is_none());
        let (mut outlet, answer) = Outlet::new();
        outlet.open(Response::new(()), false);
        drop(answer.await.unwrap());
        outlet.left().await;
        assert_eq!(outlet.try_give("a".into()), Ok(()));
        assert!(outlet.is_gone());
    }
}
