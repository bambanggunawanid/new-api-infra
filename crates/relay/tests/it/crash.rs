//! A server that is killed: every hold comes back, and nobody pays for what was lost (E07).
//!
//! The program of these tests starts itself again as the server; what the new process does is in the variable
//! `RELAY_WORKER`.

use std::io::{BufRead as _, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;

use blance_common::SystemClock;
use blance_money::Micros;
use blance_relay::listen::Limits;
use blance_relay::{Config, Relay};
use blance_store::{Options, Store, new_instance};
use blance_testkit::{Answer, Gate, TestCa, TestDb, plain_client};

use crate::world::{RP, Shop, message, streamed};

fn open(path: &Path) -> Store {
    let options = Options { masters: TestDb::masters(), clock: Arc::new(SystemClock), instance: new_instance() };
    Store::open(path, options).unwrap()
}

/// A server that prints its address and runs until it is killed.
#[tokio::test]
#[ignore = "the other tests of this file start it as a program of its own"]
async fn server() {
    let Ok(path) = std::env::var("RELAY_WORKER") else { return };
    let config = Config::default().trusting_this_machine().with_roots(TestCa::shared().roots());
    let relay = Relay::new(config, open(Path::new(&path))).unwrap();
    relay.start().await.unwrap();
    let door = crate::world::door(&relay, Limits::default()).await;
    println!("@{}", door.addr());
    std::future::pending::<()>().await;
}

struct Killed(Child);

impl Drop for Killed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start(path: &Path) -> (Killed, String) {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "crash::server", "--nocapture"])
        .env("RELAY_WORKER", path)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let lines = BufReader::new(child.stdout.take().unwrap()).lines().map_while(Result::ok);
    let child = Killed(child);
    let address = lines.filter_map(|line| line.split_once('@').map(|(_, address)| address.to_owned())).next();
    (child, address.unwrap())
}

#[tokio::test]
async fn e07_a_killed_server_gives_every_hold_back_and_costs_nobody_anything() {
    for stage in ["before the answer", "in the middle", "at the end"] {
        let shop = Shop::open().await;
        let db = &shop.world.db;
        let (server, address) = start(db.path());
        let gate = Gate::new();
        let answer = Answer::text("satu dua tiga");
        shop.maker.next(match stage {
            "before the answer" => answer.status_at(&gate),
            "in the middle" => answer.gate_after(4, &gate),
            _ => answer.gate_after(7, &gate),
        });
        let request = plain_client()
            .post(format!("http://{address}/v1/messages"))
            .bearer_auth(shop.key.secret.expose())
            .json(&streamed(message("m-1", "halo")));
        let request = tokio::spawn(async move {
            let mut answer = request.send().await?;
            while answer.chunk().await?.is_some() {}
            Ok::<_, reqwest::Error>(())
        });
        gate.reached().await;
        assert_eq!(db.one::<i64>("SELECT count(*) FROM holds").await, 1, "{stage}");
        drop(server);
        assert!(
            request.await.unwrap().is_err(),
            "{stage}: the connection breaks, nobody takes half an answer for whole"
        );
        // The next server watches the lease for 45 s; the tests of the store prove that. Without a lease it is gone at once.
        db.sql(format!("DELETE FROM leases WHERE name <> 'instance:{}'", db.store.instance())).await;
        assert_eq!(db.store.release_lost().await.unwrap(), 1, "{stage}");
        let row = "SELECT state || '|' || cost FROM requests";
        assert_eq!(db.one::<String>(row).await, "lost|0", "{stage}");
        assert_eq!(db.one::<Micros>("SELECT held FROM wallets").await, Micros::ZERO);
        assert_eq!(db.one::<Micros>("SELECT balance FROM wallets").await, RP(1_000_000));
        db.is_sound().await;
        gate.open();
    }
}
