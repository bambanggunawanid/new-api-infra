//! What a page did not want to read. A page that says no at once, because nobody is signed in or because it does not exist,
//! leaves the body of the request in the connection. The connection is closed then, and the kernel throws away what was
//! written last: our answer. The proxy would tell the visitor that the service is broken. So the rest is read first.

use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use axum::body::{Body, Bytes, HttpBody};
use axum::extract::Request;
use http::header;
use http_body_util::BodyExt as _;
use hyper::body::{Frame, SizeHint};

/// The proxy lets through less (deploy/compose/edge/web.conf). The model API reads its bodies itself.
const MOST: usize = 4 << 20;
/// The proxy has the whole body before it asks us, so this is only for somebody who is not the proxy.
const PATIENCE: Duration = Duration::from_secs(5);

/// The body as the handler sees it. Its end is seen by [`Rest`] too.
struct Lent(Arc<Mutex<Body>>);

/// The same body, after the handler has answered.
pub(super) struct Rest(Option<Arc<Mutex<Body>>>);

pub(super) fn lend(request: Request) -> (Request, Rest) {
    // Whoever waits for our word before sending has nothing on the way, and reading would ask for it.
    if request.body().is_end_stream() || request.headers().contains_key(header::EXPECT) {
        return (request, Rest(None));
    }
    let mut body = None;
    let request = request.map(|own| {
        let shared = Arc::new(Mutex::new(own));
        body = Some(Arc::clone(&shared));
        Body::new(Lent(shared))
    });
    (request, Rest(body))
}

impl Rest {
    /// Reads what is left, unless somebody still works with it.
    pub async fn throw_away(self) {
        let Some(body) = self.0.and_then(Arc::into_inner) else { return };
        let mut body = body.into_inner().unwrap_or_else(PoisonError::into_inner);
        let read = async {
            let mut read = 0;
            while let Some(Ok(frame)) = body.frame().await {
                read += frame.data_ref().map_or(0, Bytes::len);
                if read > MOST {
                    break;
                }
            }
        };
        // Then the connection ends as it is.
        let _ = tokio::time::timeout(PATIENCE, read).await;
    }
}

impl HttpBody for Lent {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, axum::Error>>> {
        let mut body = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        Pin::new(&mut *body).poll_frame(cx)
    }

    fn is_end_stream(&self) -> bool {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).size_hint()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use futures_util::StreamExt as _;

    use super::*;

    /// A request with so many pieces of 1 MB, and how many of them were taken.
    fn heavy(pieces: usize) -> (Request, Arc<AtomicUsize>) {
        let taken = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&taken);
        let stream = futures_util::stream::iter(0..pieces).map(move |_| {
            count.fetch_add(1, Ordering::SeqCst);
            Ok::<_, std::io::Error>(Bytes::from(vec![b' '; 1 << 20]))
        });
        (Request::new(Body::from_stream(stream)), taken)
    }

    #[tokio::test]
    async fn what_a_page_did_not_read_is_read_afterwards_and_not_for_ever() {
        for (pieces, wanted) in [(2, 2), (100, 5)] {
            let (request, taken) = heavy(pieces);
            let (request, rest) = lend(request);
            drop(request);
            rest.throw_away().await;
            assert_eq!(taken.load(Ordering::SeqCst), wanted);
        }
    }

    #[tokio::test]
    async fn a_page_reads_its_body_as_before_and_nobody_takes_it_away() {
        let (request, rest) = lend(Request::new(Body::from("halo")));
        assert_eq!(request.body().size_hint().exact(), Some(4));
        let body = request.into_body();
        rest.throw_away().await;
        assert_eq!(axum::body::to_bytes(body, 10).await.unwrap(), "halo");
        let waits = Request::builder().header("expect", "100-continue").body(Body::from("halo")).unwrap();
        assert!(lend(waits).1.0.is_none());
    }
}
