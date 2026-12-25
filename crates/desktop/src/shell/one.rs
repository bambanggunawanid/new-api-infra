use std::io::{BufRead as _, BufReader, Read as _, Write as _};

use async_channel::Sender;
use interprocess::local_socket::{
    GenericFilePath, GenericNamespaced, Listener, ListenerOptions, Name, NameType as _, Stream, ToFsName as _,
    ToNsName as _, traits::ListenerExt as _, traits::Stream as _,
};

use super::Signal;

const WAKE: &str = "show\n";

/// What a start finds.
pub enum First {
    /// No other copy runs. Keep this alive: it answers the next start.
    Yes(Guard),
    /// Another copy was asked to show itself, and this one should end.
    Woken,
    /// The system offers no local socket. The app runs, only a second copy is not noticed.
    Unknown,
}

/// Holds the place of the one running copy.
pub struct Guard {
    _thread: std::thread::JoinHandle<()>,
}

/// Is this the only copy for this user? `place` tells one user and one installation from another.
pub fn first_or_wake(place: &str, signals: &Sender<Signal>) -> First {
    if let Ok(mut other) = name(place).and_then(Stream::connect)
        && other.write_all(WAKE.as_bytes()).is_ok()
    {
        return First::Woken;
    }
    // Nobody answered. A socket file that a crash left behind is replaced.
    let made = name(place).and_then(|name| ListenerOptions::new().name(name).try_overwrite(true).create_sync());
    let Ok(listener) = made else { return First::Unknown };
    let signals = signals.clone();
    match std::thread::Builder::new().name("one-copy".to_owned()).spawn(move || answer(&listener, &signals)) {
        Ok(thread) => First::Yes(Guard { _thread: thread }),
        Err(_) => First::Unknown,
    }
}

fn answer(listener: &Listener, signals: &Sender<Signal>) {
    for call in listener.incoming().filter_map(Result::ok) {
        let mut line = String::new();
        // Only the word that is known, and never more than it is long: any program of this user can call.
        let mut call = BufReader::new(call.take(WAKE.len() as u64));
        if call.read_line(&mut line).is_ok() && line == WAKE && signals.send_blocking(Signal::Show).is_err() {
            return;
        }
    }
}

/// A name of the system where it has such names, and a socket file in the user's own folder elsewhere.
fn name(place: &str) -> std::io::Result<Name<'static>> {
    if GenericNamespaced::is_supported() {
        format!("{place}.sock").to_ns_name::<GenericNamespaced>()
    } else {
        std::env::temp_dir().join(format!("{place}.sock")).to_fs_name::<GenericFilePath>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_start_wakes_the_first() {
        let place = format!("blance-test-{}", std::process::id());
        let (send, signals) = async_channel::bounded(4);
        let First::Yes(_guard) = first_or_wake(&place, &send) else { panic!("nobody else runs") };
        // Noise from another program does nothing.
        Stream::connect(name(&place).unwrap()).unwrap().write_all(b"quit!").unwrap();
        assert!(matches!(first_or_wake(&place, &send), First::Woken));
        assert_eq!(signals.recv_blocking().unwrap(), Signal::Show);
        assert!(signals.is_empty());
    }
}
