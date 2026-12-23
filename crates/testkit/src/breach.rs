use std::collections::HashMap;
use std::fmt;
use std::ops::Deref;
use std::sync::{Arc, Mutex};

use data_encoding::HEXUPPER;
use sha1::{Digest as _, Sha1};

use crate::net::{Call, Fault, Faults, Options, Plain, Server, lock, text_answer};

/// Lines that an answer with padding has at least.
const PADDED: usize = 800;

#[derive(Default)]
struct State {
    /// By the first five characters: the other 35 and how often the password was found.
    leaked: Mutex<HashMap<String, Vec<(String, u64)>>>,
    faults: Faults<()>,
}

/// The list of leaked passwords (`GET /range/{first five characters of the SHA-1}`). It is told only those five
/// characters; [`Server::seen`] proves it.
pub struct MockBreachList {
    server: Server,
    state: Arc<State>,
}

impl Deref for MockBreachList {
    type Target = Server;

    fn deref(&self) -> &Server {
        &self.server
    }
}

impl fmt::Debug for MockBreachList {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MockBreachList({})", self.server.url())
    }
}

impl MockBreachList {
    /// A list in which only "password" and "correct horse battery staple" are known.
    pub async fn start() -> Self {
        let state = Arc::new(State::default());
        let own = Arc::clone(&state);
        let server = Server::start(Options { most_body: 1_024, ..Options::default() }, move |call| {
            let state = Arc::clone(&own);
            async move { state.faults.run((), || state.answer(&call)).await }
        })
        .await;
        let list = Self { server, state };
        list.leak("password", 52_256_179);
        list.leak("correct horse battery staple", 413);
        list
    }

    /// Adds a password that was found this many times.
    pub fn leak(&self, password: &str, times: u64) {
        let hash = HEXUPPER.encode(&Sha1::digest(password));
        let (start, rest) = hash.split_at(5);
        lock(&self.state.leaked).entry(start.to_owned()).or_default().push((rest.to_owned(), times));
    }

    /// The next question goes wrong.
    pub fn fault(&self, fault: Fault) {
        self.state.faults.once((), fault);
    }

    /// Every question goes wrong until [`MockBreachList::heal`].
    pub fn always(&self, fault: Fault) {
        self.state.faults.always((), fault);
    }

    /// Forgets all faults.
    pub fn heal(&self) {
        self.state.faults.clear();
    }
}

impl State {
    fn answer(&self, call: &Call) -> Plain {
        let start = call.path.strip_prefix("/range/").unwrap_or_default().to_ascii_uppercase();
        if start.len() != 5 || !start.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return text_answer(400, "text/plain", "The hash prefix was not in a valid format");
        }
        let mut lines: Vec<String> = lock(&self.leaked)
            .get(&start)
            .into_iter()
            .flatten()
            .map(|(rest, times)| format!("{rest}:{times}"))
            .collect();
        // Neighbours that somebody else's password has, and lines with 0 that only hide the length.
        let padding = if call.header("add-padding").as_deref() == Some("true") { PADDED } else { 0 };
        for number in 0..padding.max(3) {
            let rest = &HEXUPPER.encode(&Sha1::digest(format!("{start} {number}")))[..35];
            lines.push(format!("{rest}:{}", if number < 3 { number + 1 } else { 0 }));
        }
        lines.sort_unstable();
        text_answer(200, "text/plain", lines.join("\r\n"))
    }
}
