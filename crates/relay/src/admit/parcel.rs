//! The body of a request on its way to us: as slow as its sender, and sometimes refused in the middle.

use std::time::Duration;

use axum::body::Body;
use bytes::Bytes;
use http::{HeaderMap, header};
use http_body_util::BodyExt as _;
use tokio::time::Instant;

use crate::time::{Alarm, Timer};

/// More than this is not read of a body that nobody wants. Then the connection is cut.
const MOST_UNWANTED: usize = 64 << 20;
/// Before the speed of an unwanted body counts.
const UNWANTED: Duration = Duration::from_secs(10);
/// Every so many bytes give a body one more second.
const SLOWEST: usize = 256 << 10;

/// A body, as long as it has not arrived completely.
pub(crate) struct Parcel {
    body: Body,
    /// Something is on its way. A client that waits for our word before it sends has nothing on the way.
    is_coming: bool,
}

/// Why no more bytes come.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stuck {
    /// They come too slowly.
    TooSlow,
    /// The customer is gone.
    Gone,
}

/// The time a body has: a grace, and one more second for every [`SLOWEST`] bytes that have arrived.
pub(super) struct Pace {
    timer: Timer,
    began: Instant,
    grace: Duration,
    /// Bytes that have arrived.
    pub arrived: usize,
    alarm: Alarm,
}

impl Pace {
    pub fn new(timer: &Timer, grace: Duration) -> Self {
        let began = timer.now();
        Self { timer: timer.clone(), began, grace, arrived: 0, alarm: timer.alarm(began + grace) }
    }

    fn end(&self) -> Instant {
        self.began + self.grace + Duration::from_secs((self.arrived / SLOWEST) as u64)
    }
}

impl Parcel {
    pub fn new(body: Body, headers: &HeaderMap) -> Self {
        Self { body, is_coming: !headers.contains_key(header::EXPECT) }
    }

    /// Whether its sender is at work, so that the rest has to be read before he can hear us.
    pub const fn is_coming(&self) -> bool {
        self.is_coming
    }

    /// The next bytes. `None`: that was all.
    pub(super) async fn next(&mut self, pace: &mut Pace) -> Result<Option<Bytes>, Stuck> {
        // Asking for the first byte is the word that some clients wait for.
        self.is_coming = true;
        loop {
            tokio::select! {
                biased;
                frame = self.body.frame() => match frame {
                    None => {
                        self.is_coming = false;
                        return Ok(None);
                    }
                    Some(Err(_)) => return Err(Stuck::Gone),
                    Some(Ok(frame)) => {
                        let Ok(piece) = frame.into_data() else { continue };
                        pace.arrived += piece.len();
                        return Ok(Some(piece));
                    }
                },
                () = &mut pace.alarm => {
                    let end = pace.end();
                    if pace.timer.now() >= end {
                        return Err(Stuck::TooSlow);
                    }
                    pace.alarm.set(end);
                }
            }
        }
    }

    /// Reads what is left and throws it away. A connection that is closed with unread bytes in it loses what was written
    /// last, and that is our answer: the client would only see a broken connection, and send everything again.
    pub async fn discard(mut self, timer: Timer) {
        let mut pace = Pace::new(&timer, UNWANTED);
        while pace.arrived <= MOST_UNWANTED && matches!(self.next(&mut pace).await, Ok(Some(_))) {}
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

    use futures_util::StreamExt as _;

    use super::*;

    /// A body of so many pieces of 1 MB, and how many of them were taken.
    fn heavy(pieces: usize) -> (Body, Arc<AtomicUsize>) {
        let taken = Arc::new(AtomicUsize::new(0));
        let count = taken.clone();
        let stream = futures_util::stream::iter(0..pieces).map(move |_| {
            count.fetch_add(1, Ordering::SeqCst);
            Ok::<_, std::io::Error>(Bytes::from(vec![b' '; 1 << 20]))
        });
        (Body::from_stream(stream), taken)
    }

    #[tokio::test]
    async fn relay_5_8_an_unwanted_body_is_read_to_its_end_but_not_for_ever() {
        for (pieces, wanted) in [(40, 40), (500, 65)] {
            let (body, taken) = heavy(pieces);
            Parcel::new(body, &HeaderMap::new()).discard(Timer::default()).await;
            assert_eq!(taken.load(Ordering::SeqCst), wanted);
        }
    }

    #[tokio::test]
    async fn security_3_an_unwanted_body_that_drips_is_cut_after_ten_seconds() {
        let moved = Arc::new(AtomicU64::new(0));
        let hands = moved.clone();
        let timer = Timer::new(Some(Arc::new(move || Duration::from_secs(hands.load(Ordering::SeqCst)))));
        let body = Body::from_stream(futures_util::stream::pending::<Result<Bytes, std::io::Error>>());
        let reading = tokio::spawn(Parcel::new(body, &HeaderMap::new()).discard(timer));
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(!reading.is_finished());
        moved.store(11, Ordering::SeqCst);
        tokio::time::timeout(Duration::from_secs(5), reading).await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn a_client_that_waits_for_our_word_has_nothing_on_the_way_until_we_ask() {
        let headers = HeaderMap::from_iter([(header::EXPECT, "100-continue".parse().unwrap())]);
        let mut parcel = Parcel::new(Body::from("halo"), &headers);
        assert!(!parcel.is_coming());
        let mut pace = Pace::new(&Timer::default(), UNWANTED);
        assert_eq!(parcel.next(&mut pace).await, Ok(Some("halo".into())));
        assert!(parcel.is_coming());
        assert_eq!(parcel.next(&mut pace).await, Ok(None));
        assert!(!parcel.is_coming(), "everything is here");
    }
}
