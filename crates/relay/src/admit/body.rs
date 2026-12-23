//! The body of a request: read with a limit in size, in time and in memory, unpacked, and scanned.

use std::io::Read as _;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use blance_shapes::Code;
use blance_wire::Endpoint;
use blance_wire::scan::{Scan, scan};
use bytes::Bytes;
use http::{HeaderMap, header};
use http_body_util::BodyExt as _;
use tokio::sync::Semaphore;

use super::budget::Room;
use super::guests::Guest;
use crate::time::Timer;
use crate::words::Deny;

/// The largest body, after unpacking.
const LARGEST: usize = 32 << 20;
/// A packed body may grow to this many times its size, and a little more.
const UNPACKS_TO: usize = 20;
const UNPACKS_MORE: usize = 1 << 20;
/// A body has this long, and one more second for every [`SLOWEST`] bytes.
const TIME: Duration = Duration::from_secs(60);
const SLOWEST: usize = 256 << 10;
/// Larger bodies are worked on outside of the threads that serve everybody.
const LARGE: usize = 128 << 10;

/// A body that has arrived, and the memory it takes.
#[derive(Debug)]
pub(crate) struct Upload {
    pub bytes: Bytes,
    pub scan: Scan,
    /// Given back with the body.
    _room: Room,
    /// What we did after the last byte had arrived.
    pub worked: Duration,
}

enum Packing {
    None,
    Gzip,
}

/// Reads a body and scans it.
pub(crate) async fn read(
    endpoint: Endpoint,
    headers: &HeaderMap,
    body: Body,
    guest: &Guest,
    scanners: &Arc<Semaphore>,
    mut room: Room,
    timer: &Timer,
) -> Result<Upload, Deny> {
    let packing = match headers.get(header::CONTENT_ENCODING).map(|v| v.to_str().unwrap_or("?").trim()) {
        None => Packing::None,
        Some(kind) if kind.is_empty() || kind.eq_ignore_ascii_case("identity") => Packing::None,
        Some(kind) if kind.eq_ignore_ascii_case("gzip") || kind.eq_ignore_ascii_case("x-gzip") => Packing::Gzip,
        Some(_) => return Err(Deny::plain(Code::EncodingNotSupported)),
    };
    let announced = headers.get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()?.parse::<u64>().ok());
    if announced.is_some_and(|length| length > LARGEST as u64) {
        return Err(Deny::plain(Code::RequestTooLarge));
    }
    let bytes = receive(body, announced, &mut room, timer).await?;
    // How much there will be is only known afterwards, so a packed body counts as large earlier.
    let is_large = match packing {
        Packing::None => bytes.len() > LARGE,
        Packing::Gzip => bytes.len().saturating_mul(UNPACKS_TO) > LARGE,
    };
    let began = timer.now();
    if !is_large {
        let mut upload = open(endpoint, bytes, &packing, room)?;
        upload.worked = timer.now().saturating_duration_since(began);
        return Ok(upload);
    }
    // One large body of an account at a time, and one for every two processors.
    let _own = guest.reading.acquire().await.map_err(|error| Deny::internal(&error))?;
    let shared = scanners.clone().acquire_owned().await.map_err(|error| Deny::internal(&error))?;
    let work = tokio::task::spawn_blocking(move || {
        let _shared = shared;
        open(endpoint, bytes, &packing, room)
    });
    let mut upload = work.await.map_err(|error| Deny::internal(&error))??;
    upload.worked = timer.now().saturating_duration_since(began);
    Ok(upload)
}

fn open(endpoint: Endpoint, bytes: Bytes, packing: &Packing, mut room: Room) -> Result<Upload, Deny> {
    let bytes = match packing {
        Packing::None => bytes,
        Packing::Gzip => {
            let unpacked = unpack(&bytes, &mut room)?;
            room.shrink(bytes.len() as u64);
            unpacked
        }
    };
    let scan = scan(endpoint, &bytes)?;
    Ok(Upload { bytes, scan, _room: room, worked: Duration::ZERO })
}

/// Takes the bytes as they arrive. Every byte is paid for from the budget before it is kept.
async fn receive(mut body: Body, announced: Option<u64>, room: &mut Room, timer: &Timer) -> Result<Bytes, Deny> {
    let began = timer.now();
    let mut alarm = timer.alarm(began + TIME);
    let announced = announced.and_then(|length| usize::try_from(length).ok()).unwrap_or(0);
    let mut first: Option<Bytes> = None;
    let mut all: Vec<u8> = Vec::new();
    let mut length = 0;
    loop {
        let frame = tokio::select! {
            biased;
            frame = body.frame() => frame,
            () = &mut alarm => {
                let end = began + TIME + Duration::from_secs((length / SLOWEST) as u64);
                if timer.now() >= end {
                    return Err(Deny::plain(Code::RequestTimeout));
                }
                alarm.set(end);
                continue;
            }
        };
        let Some(frame) = frame else { break };
        // The customer is gone, so nobody reads this answer.
        let frame = frame.map_err(|_| Deny::plain(Code::RequestTimeout))?;
        let Ok(piece) = frame.into_data() else { continue };
        length += piece.len();
        if length > LARGEST {
            return Err(Deny::plain(Code::RequestTooLarge));
        }
        if !room.grow(piece.len() as u64) {
            return Err(Deny::plain(Code::Busy).after(1));
        }
        // Most bodies come in one piece, which is kept as it is.
        if length == piece.len() {
            first = Some(piece);
            continue;
        }
        make_room(&mut all, length, announced);
        if let Some(first) = first.take() {
            all.extend_from_slice(&first);
        }
        all.extend_from_slice(&piece);
    }
    Ok(first.unwrap_or_else(|| all.into()))
}

/// Makes room for `length` bytes: all of a small body at once, a larger one in steps that double. Never more than was
/// announced, so a large body does not take twice its size, and an announcement alone takes nothing.
fn make_room(all: &mut Vec<u8>, length: usize, announced: usize) {
    if all.capacity() < length {
        let steps = if announced <= 1 << 20 { announced } else { all.capacity().saturating_mul(2) };
        let wanted = steps.min(announced).max(length);
        all.reserve_exact(wanted.saturating_sub(all.len()));
    }
}

/// Unpacks gzip. A small body that claims to be huge ends at the limit, not in our memory.
fn unpack(packed: &[u8], room: &mut Room) -> Result<Bytes, Deny> {
    let most = LARGEST.min(packed.len().saturating_mul(UNPACKS_TO).saturating_add(UNPACKS_MORE));
    let mut reader = flate2::read::MultiGzDecoder::new(packed);
    let mut all: Vec<u8> = Vec::new();
    let mut part = vec![0u8; 64 << 10];
    loop {
        let read = reader
            .read(&mut part)
            .map_err(|_| Deny::with(Code::InvalidRequest, "The body is announced as gzip but cannot be unpacked."))?;
        if read == 0 {
            return Ok(all.into());
        }
        if all.len() + read > most {
            return Err(Deny::plain(Code::RequestTooLarge));
        }
        if !room.grow(read as u64) {
            return Err(Deny::plain(Code::Busy).after(1));
        }
        all.extend_from_slice(part.get(..read).unwrap_or_default());
    }
}

/// Reads the rest of a body that nobody wants and throws it away, so that the customer can read our answer: a connection
/// that is closed with unread bytes in it loses what was written last.
pub(crate) async fn discard(mut body: Body, timer: Timer) {
    let read = async {
        let mut length = 0;
        while let Some(Ok(frame)) = body.frame().await {
            length += frame.data_ref().map_or(0, Bytes::len);
            if length > LARGEST {
                return;
            }
        }
    };
    timer.within(Duration::from_secs(10), read).await;
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use flate2::Compression;
    use flate2::write::GzEncoder;

    use super::super::budget::Used;
    use super::*;

    const HELLO: &str = r#"{"model":"m","max_tokens":5,"messages":[{"role":"user","content":"hello"}]}"#;

    fn gzip(text: &[u8]) -> Vec<u8> {
        let mut packer = GzEncoder::new(Vec::new(), Compression::best());
        packer.write_all(text).unwrap();
        packer.finish().unwrap()
    }

    async fn try_read(headers: &[(&'static str, &str)], body: Body, budget: u64) -> Result<Upload, Deny> {
        let headers = headers.iter().map(|(n, v)| (n.parse().unwrap(), v.parse().unwrap())).collect();
        let room = Room::new(Arc::new(Used::default()), Arc::new(Used::default()), budget);
        let scanners = Arc::new(Semaphore::new(1));
        read(Endpoint::Messages, &headers, body, &Guest::default(), &scanners, room, &Timer::default()).await
    }

    fn code(result: Result<Upload, Deny>) -> &'static str {
        result.map(|_| ()).unwrap_err().error.code.as_str()
    }

    #[tokio::test]
    async fn relay_5_3_plain_and_gzip_bodies_are_the_same() {
        let plain = try_read(&[], Body::from(HELLO), 1 << 30).await.unwrap();
        for kind in ["gzip", "x-gzip", "GZIP"] {
            let packed = try_read(&[("content-encoding", kind)], Body::from(gzip(HELLO.as_bytes())), 1 << 30).await;
            let packed = packed.unwrap();
            assert_eq!((&packed.bytes, &packed.scan), (&plain.bytes, &plain.scan));
        }
        assert!(try_read(&[("content-encoding", "identity")], Body::from(HELLO), 1 << 30).await.is_ok());
        for kind in ["br", "zstd", "gzip, br", "deflate"] {
            let result = try_read(&[("content-encoding", kind)], Body::from(HELLO), 1 << 30).await;
            assert_eq!(code(result), "encoding_not_supported", "{kind}");
        }
        assert_eq!(
            code(try_read(&[("content-encoding", "gzip")], Body::from(HELLO), 1 << 30).await),
            "invalid_request"
        );
    }

    #[tokio::test]
    async fn security_3_a_gzip_bomb_ends_at_its_limit() {
        // 20 MB of zeros packed to about 20 KB may grow to 1,4 MB.
        let bomb = gzip(&vec![b'0'; 20 << 20]);
        assert!(bomb.len() < 25_000);
        let result = try_read(&[("content-encoding", "gzip")], Body::from(bomb), 1 << 30).await;
        assert_eq!(code(result), "request_too_large");
    }

    #[tokio::test]
    async fn security_3_the_size_is_checked_before_and_while_reading() {
        let headers = [("content-length", "33554433")];
        assert_eq!(code(try_read(&headers, Body::from("x"), 1 << 40).await), "request_too_large");
        let endless = futures_util::stream::repeat_with(|| Ok::<_, std::io::Error>(Bytes::from(vec![b' '; 1 << 20])));
        assert_eq!(code(try_read(&[], Body::from_stream(endless), 1 << 40).await), "request_too_large");
    }

    #[tokio::test]
    async fn security_3_without_memory_the_answer_is_busy_and_nobody_waits() {
        let pieces =
            futures_util::stream::iter((0..10).map(|_| Ok::<_, std::io::Error>(Bytes::from(vec![b' '; 1000]))));
        let deny = try_read(&[], Body::from_stream(pieces), 5_000).await.unwrap_err();
        assert_eq!((deny.error.code.as_str(), deny.error.after), ("busy", Some(1)));
        let result = try_read(&[("content-encoding", "gzip")], Body::from(gzip(&[b' '; 90_000])), 50_000).await;
        assert_eq!(code(result), "busy");
    }

    #[tokio::test]
    async fn a_large_body_in_many_pieces_arrives_whole() {
        let text = format!(r#"{{"model":"m","max_tokens":5,"system":"{}","messages":[]}}"#, "x".repeat(3 << 20));
        let bytes = Bytes::from(text);
        let pieces: Vec<_> = (0..bytes.len())
            .step_by(70_001)
            .map(|at| Ok::<_, std::io::Error>(bytes.slice(at..(at + 70_001).min(bytes.len()))))
            .collect();
        let length = bytes.len().to_string();
        for headers in [vec![], vec![("content-length", length.as_str())]] {
            let body = Body::from_stream(futures_util::stream::iter(
                pieces.iter().map(|p| Ok::<_, std::io::Error>(p.as_ref().unwrap().clone())).collect::<Vec<_>>(),
            ));
            let read = try_read(&headers, body, 1 << 30).await.unwrap();
            assert_eq!(read.bytes, bytes);
        }
    }

    #[tokio::test]
    async fn security_3_a_body_that_drips_is_given_up() {
        let moved = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let hands = moved.clone();
        let timer =
            Timer::new(Some(Arc::new(move || Duration::from_secs(hands.load(std::sync::atomic::Ordering::SeqCst)))));
        let room = Room::new(Arc::new(Used::default()), Arc::new(Used::default()), 1 << 30);
        let (scanners, guest) = (Arc::new(Semaphore::new(1)), Guest::default());
        let headers = HeaderMap::new();
        let body = Body::from_stream(futures_util::stream::pending::<Result<Bytes, std::io::Error>>());
        let reading = read(Endpoint::Messages, &headers, body, &guest, &scanners, room, &timer);
        let mover = async {
            tokio::task::yield_now().await;
            moved.store(61, std::sync::atomic::Ordering::SeqCst);
        };
        let (result, ()) = tokio::join!(tokio::time::timeout(Duration::from_secs(5), reading), mover);
        assert_eq!(code(result.unwrap()), "request_timeout");
    }
}
