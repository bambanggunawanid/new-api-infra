use std::fs::File;
use std::net::{Ipv4Addr, SocketAddr, TcpListener};

/// Below the range from which the system takes ports for outgoing connections and for port 0, so nobody gets this
/// number by accident between asking for it and using it.
const FROM: u16 = 18_000;
const TO: u16 = 31_999;

/// A free port of 127.0.0.1, kept for this test as long as the value lives. Nobody listens on it: it also serves as an
/// address that refuses connections.
#[derive(Debug)]
pub struct Port {
    number: u16,
    /// Other test processes skip a port whose file is locked. The lock ends with the process.
    _claim: File,
}

impl Port {
    /// The number.
    pub fn number(&self) -> u16 {
        self.number
    }

    /// `127.0.0.1:<port>`
    pub fn addr(&self) -> SocketAddr {
        SocketAddr::from((Ipv4Addr::LOCALHOST, self.number))
    }
}

/// Finds a free port for a program that wants a number. Prefer port 0 wherever the program can say what it got.
pub fn free_port() -> Port {
    let folder = std::env::temp_dir().join("blance-testkit-ports");
    std::fs::create_dir_all(&folder).expect("the folder for port claims can be made");
    for _ in 0..2_000 {
        let number = rand::random_range(FROM..=TO);
        let file = File::options().create(true).truncate(false).write(true).open(folder.join(number.to_string()));
        let Ok(claim) = file else { continue };
        if claim.try_lock().is_ok() && TcpListener::bind((Ipv4Addr::LOCALHOST, number)).is_ok() {
            return Port { number, _claim: claim };
        }
    }
    panic!("no free port between {FROM} and {TO}");
}
