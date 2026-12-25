use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;

use blance_common::{Env, FromEnv, Problem};

/// What Compose sets, and three folders that tests put somewhere else.
pub(super) const NAMES: &[&str] = &[
    "BLANCE_SLOT",
    "BLANCE_PUBLIC_BIND",
    "BLANCE_OPS_BIND",
    "BLANCE_INTERNAL_BIND",
    "BLANCE_TRUSTED_PROXY",
    "BLANCE_OPS_PROXY",
    "BLANCE_SETTINGS",
    "BLANCE_DATA",
    "BLANCE_JOURNAL",
];

/// Where the files are.
#[derive(Clone, Debug)]
pub struct Folders {
    /// `BLANCE_SETTINGS`, usually `/run/secrets/core.env`
    pub settings: PathBuf,
    /// `BLANCE_DATA`, usually `/data`
    pub data: PathBuf,
    /// `BLANCE_JOURNAL`, usually `/journal`. No restore ever changes it.
    pub journal: PathBuf,
}

impl Folders {
    pub fn from_environment() -> Self {
        let folder = |name: &str, usual: &str| std::env::var_os(name).map_or_else(|| usual.into(), PathBuf::from);
        Self {
            settings: folder("BLANCE_SETTINGS", "/run/secrets/core.env"),
            data: folder("BLANCE_DATA", "/data"),
            journal: folder("BLANCE_JOURNAL", "/journal"),
        }
    }

    pub fn database(&self) -> PathBuf {
        self.data.join("blance.db")
    }

    /// What must stay closed also after a restore (35-security.md 10).
    pub fn closed(&self) -> PathBuf {
        self.journal.join("closed.jsonl")
    }
}

/// Which of the two containers this is. A deploy starts the other one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slot(pub String);

impl FromEnv for Slot {
    fn from_env(text: &str) -> Result<Self, String> {
        let is_name = (1..=20).contains(&text.len()) && text.chars().all(|c| c.is_ascii_lowercase());
        if is_name { Ok(Self(text.to_owned())) } else { Err("write blue or green".to_owned()) }
    }
}

/// Where the doors are, and who may knock.
#[derive(Clone, Debug)]
pub struct Binds {
    pub slot: Slot,
    pub public: SocketAddr,
    pub ops: SocketAddr,
    pub internal: SocketAddr,
    /// The proxy of the customers' doors.
    pub proxy: IpAddr,
    /// The proxy of the operators' door.
    pub ops_proxy: IpAddr,
}

impl Binds {
    pub fn read(env: &Env) -> Result<Self, Vec<Problem>> {
        let mut read = env.reader();
        let slot = read.need("BLANCE_SLOT");
        let public = read.need::<SocketAddr>("BLANCE_PUBLIC_BIND");
        let ops = read.need::<SocketAddr>("BLANCE_OPS_BIND");
        let internal = read.need::<SocketAddr>("BLANCE_INTERNAL_BIND");
        let (proxy, ops_proxy) = (read.need("BLANCE_TRUSTED_PROXY"), read.need("BLANCE_OPS_PROXY"));
        // The listeners must stay apart: the address of a door is one of its locks.
        for (name, bind) in
            [("BLANCE_PUBLIC_BIND", public), ("BLANCE_OPS_BIND", ops), ("BLANCE_INTERNAL_BIND", internal)]
        {
            if bind.is_some_and(|bind| bind.ip().is_unspecified()) {
                read.problem(name, "write one address of this machine, not 0.0.0.0");
            }
        }
        read.build(|| {
            Some(Self {
                slot: slot?,
                public: public?,
                ops: ops?,
                internal: internal?,
                proxy: proxy?,
                ops_proxy: ops_proxy?,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_door_is_bound_to_one_address_and_every_problem_is_said() {
        let good = [
            ("BLANCE_SLOT", "blue"),
            ("BLANCE_PUBLIC_BIND", "172.30.2.11:8080"),
            ("BLANCE_OPS_BIND", "172.30.3.11:9090"),
            ("BLANCE_INTERNAL_BIND", "172.30.7.11:9091"),
            ("BLANCE_TRUSTED_PROXY", "172.30.2.20"),
            ("BLANCE_OPS_PROXY", "172.30.3.60"),
        ];
        assert_eq!(Binds::read(&Env::from_pairs(good)).unwrap().public.port(), 8080);
        let bad = Env::from_pairs(good).and([("BLANCE_OPS_BIND", "0.0.0.0:9090"), ("BLANCE_SLOT", "A b")]);
        let names: Vec<String> = Binds::read(&bad).unwrap_err().into_iter().map(|problem| problem.name).collect();
        assert_eq!(names, ["BLANCE_SLOT", "BLANCE_OPS_BIND"]);
        assert_eq!(Binds::read(&Env::from_pairs([("A", "b")])).unwrap_err().len(), 6);
    }
}
