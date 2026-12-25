//! One HTTP/2 connection to a provider: how much may wait on it, the first word of the other side, and one request.

use std::task::Poll;
use std::time::Duration;

use blance_common::Stop;
use futures_util::poll;
use http::{Request, Response};
use hyper::body::Incoming;
use hyper::client::conn::http2::{Builder, Connection, SendRequest};
use hyper_util::rt::{TokioIo, TokioTimer};
use tokio::time::{sleep, timeout};

use super::dial::{CONNECT, DialError, Socket};
use super::pieces::Pieces;
use super::{SendError, Tasks};

/// The most requests on one connection. Providers allow 100 or more.
pub(super) const FULL: usize = 80;
/// Stands for the number of requests that a provider allows until it has said one.
const UNSAID: usize = 0;

/// What can wait here for a customer who has stopped reading. A longer window would not make a model faster, and every
/// small event in it takes three times its size in memory. The last event of `/v1/responses`, which repeats the whole
/// answer, still arrives in one go.
const STREAM_WINDOW: u32 = 128 * 1024;
/// Much larger than all windows of its streams together, so a few customers who stop reading stop nobody else
/// (35-security.md 3). Their sum would not be enough: the HTTP library also counts the pieces that nobody has read yet.
/// Each costs 256 bytes less its own length, and when they cost more than half of this window, the library ends the whole
/// connection with all requests on it. So there is room for full streams of the smallest pieces that a provider sends.
/// The number alone takes no memory: what can wait is limited by the streams.
#[expect(clippy::cast_possible_truncation, reason = "a small number")]
const CONNECTION_WINDOW: u32 = 2 * FULL as u32 * (STREAM_WINDOW / SMALLEST_PIECE) * (256 - SMALLEST_PIECE);
const SMALLEST_PIECE: u32 = 16;

/// Takes requests. Copies of it share the connection.
pub(crate) type Sender = SendRequest<Pieces>;
/// Has to run as long as the connection is used.
pub(super) type Driver = Connection<TokioIo<Socket>, Pieces, Tasks>;

/// Agrees on HTTP/2 over a socket. When this returns, the provider has said how many requests it allows at once.
pub(super) async fn agree(socket: Socket, stop: Stop) -> Result<(Sender, Driver), DialError> {
    let (sender, mut driver) = Builder::new(Tasks(stop))
        .timer(TokioTimer::new())
        .initial_stream_window_size(STREAM_WINDOW)
        .initial_connection_window_size(CONNECTION_WINDOW)
        .initial_max_send_streams(UNSAID)
        .max_concurrent_reset_streams(1024)
        .keep_alive_interval(Duration::from_secs(30))
        .keep_alive_timeout(Duration::from_secs(10))
        .keep_alive_while_idle(true)
        .handshake(TokioIo::new(socket))
        .await
        .map_err(|error| DialError::Http(error.to_string()))?;
    timeout(CONNECT, first_word(&mut driver)).await.map_err(|_| DialError::TooSlow)??;
    Ok((sender, driver))
}

/// Waits until the provider has said how many requests it allows at the same time, which is the first thing it says. The
/// library hears that in a task of its own and tells nobody, so we have to look.
async fn first_word(driver: &mut Driver) -> Result<(), DialError> {
    while driver.current_max_send_streams() == UNSAID {
        if let Poll::Ready(end) = poll!(&mut *driver) {
            let why = end.err().map_or_else(|| "it closed before it said a word".to_owned(), |error| error.to_string());
            return Err(DialError::Http(why));
        }
        sleep(Duration::from_millis(1)).await;
    }
    Ok(())
}

/// How many requests we put on a connection now: what the provider allows, but no more than [`FULL`].
pub(super) fn room(driver: &Driver) -> usize {
    driver.current_max_send_streams().clamp(1, FULL)
}

/// Sends a request on a connection that was chosen for it. The request comes back when it certainly never left.
pub(super) async fn send(
    mut sender: Sender,
    request: Request<Pieces>,
) -> Result<Response<Incoming>, (SendError, Option<Request<Pieces>>)> {
    match sender.try_send_request(request).await {
        Ok(response) => Ok(response),
        Err(mut error) => {
            let back = error.take_message();
            Err((SendError::Broken(error.into_error().to_string()), back))
        }
    }
}
