//! The body of a request on its way to a provider, and that of its answer on the way back.

use std::convert::Infallible;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};

use blance_wire::splice;
use bytes::Bytes;
use http_body::{Body, Frame, SizeHint};
use http_body_util::BodyExt as _;
use hyper::body::Incoming;

use super::warm::Lease;

/// A request body in pieces, most of them parts of what the customer sent. Sending it copies nothing.
#[derive(Clone, Debug, Default)]
pub(crate) struct Pieces {
    list: std::vec::IntoIter<Bytes>,
    left: u64,
    /// Raised when the connection takes the first piece: from then on the provider may work.
    is_leaving: Option<Arc<AtomicBool>>,
}

impl Pieces {
    /// The value of `content-length`.
    pub const fn len(&self) -> u64 {
        self.left
    }

    /// Raises the flag when the first byte leaves.
    #[must_use]
    pub fn telling(mut self, flag: Arc<AtomicBool>) -> Self {
        self.is_leaving = Some(flag);
        self
    }
}

impl From<splice::Body> for Pieces {
    fn from(body: splice::Body) -> Self {
        let left = body.len() as u64;
        Self { list: body.into_pieces().into_iter(), left, is_leaving: None }
    }
}

impl From<String> for Pieces {
    fn from(text: String) -> Self {
        splice::Body::from(Bytes::from(text)).into()
    }
}

impl Body for Pieces {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        if let Some(flag) = self.is_leaving.take() {
            flag.store(true, Ordering::Relaxed);
        }
        let next = self.list.next();
        self.left -= next.as_ref().map_or(0, |piece| piece.len() as u64);
        Poll::Ready(next.map(|piece| Ok(Frame::data(piece))))
    }

    fn is_end_stream(&self) -> bool {
        self.left == 0
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(self.left)
    }
}

/// The connection broke while the answer was arriving.
#[derive(Clone, Debug, thiserror::Error)]
#[error("{0}")]
pub(crate) struct BrokenBody(pub String);

/// The body of an answer as it arrives.
#[derive(Debug)]
pub(crate) struct Arriving {
    body: Incoming,
    /// Its place on an HTTP/2 connection.
    _lease: Option<Lease>,
}

impl Arriving {
    pub const fn new(body: Incoming, lease: Option<Lease>) -> Self {
        Self { body, _lease: lease }
    }

    /// The next bytes. `None`: the end. Dropping the future loses nothing.
    pub async fn next(&mut self) -> Option<Result<Bytes, BrokenBody>> {
        loop {
            match self.body.frame().await? {
                Ok(frame) => match frame.into_data() {
                    Ok(data) if data.is_empty() => {}
                    Ok(data) => return Some(Ok(data)),
                    // Trailers: nobody sends any that matter here.
                    Err(_) => {}
                },
                Err(error) => return Some(Err(BrokenBody(error.to_string()))),
            }
        }
    }

    /// Reads all of it. An error when it is longer than `most` or breaks.
    pub async fn all(&mut self, most: usize) -> Result<Bytes, BrokenBody> {
        let mut all: Vec<u8> = Vec::new();
        while let Some(piece) = self.next().await {
            let piece = piece?;
            if all.len() + piece.len() > most {
                return Err(BrokenBody("the answer is too large".to_owned()));
            }
            all.extend_from_slice(&piece);
        }
        Ok(all.into())
    }
}
