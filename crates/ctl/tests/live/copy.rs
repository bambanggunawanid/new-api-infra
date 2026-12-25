//! The continuous copy, with the real Litestream: a machine is lost, and the next one brings back what the bucket holds.

use crate::images::{LITESTREAM, Server};
use crate::machine::{Change, Machine, sh};

/// A machine whose Litestream reaches the bucket on this computer. The settings are as the owner writes them; only the file
/// of the release names the address, because a bucket of a test has no certificate.
fn first_deploy(machine: &Machine, port: u16) {
    machine.load_image(LITESTREAM);
    for (name, value) in [
        ("LITESTREAM_ACCESS_KEY_ID", "id"),
        ("LITESTREAM_SECRET_ACCESS_KEY", "secret"),
        ("R2_ENDPOINT", "https://account.example.com"),
        ("R2_BUCKET", "live"),
        ("LITESTREAM_PIN", &machine.pin(LITESTREAM)),
    ] {
        machine.set(name, value);
    }
    let gateway =
        sh("docker", &["network", "inspect", "--format", "{{(index .IPAM.Config 0).Gateway}}", &machine.name]);
    let address = format!("http://{gateway}:{port}");
    let digest = machine
        .release(&Change { kit: &[("compose/litestream.yml", "${R2_ENDPOINT}", &address)], ..Change::default() });
    machine.ctl("init").good();
    let said = machine.ctl(&format!("deploy {digest} --watch 5")).good();
    eprintln!("{}", said.text);
    machine.names();
    machine.no_timers();
}

fn runs(machine: &Machine) -> bool {
    machine.run("docker ps --filter name=blance-litestream-1 --format '{{.Names}}'").text == "blance-litestream-1"
}

fn has(machine: &Machine, name: &str) -> bool {
    machine.ctl(&format!("server key look {name}")).code == 0
}

/// Waits until the bucket has a state that is newer than this call.
fn copied(machine: &Machine) {
    std::thread::sleep(std::time::Duration::from_secs(12));
    let text = machine.run("docker logs blance-litestream-1 2>&1").text;
    assert!(!text.contains("level=ERROR"), "{text}");
}

#[test]
fn a_lost_machine_comes_back_from_the_continuous_copy() {
    let port = crate::bucket::open();
    let Some(lost) = crate::machine("copy", 17, Server::Stand) else { return };
    let mut before = String::new();
    lost.round("the first machine copies all the time", || {
        first_deploy(&lost, port);
        assert!(runs(&lost), "an empty bucket takes the first database");
        lost.ctl("server key add one").good();
        copied(&lost);
        // Litestream names whole seconds, and this program whole minutes.
        lost.run("sleep $((61 - $(date +%-S)))").good();
        before.push_str(&lost.run("TZ=Asia/Jakarta date '+%F %H:%M'").good().text);
        lost.ctl("server key add two").good();
        copied(&lost);
        lost.ctl("backup").good();
        let said = lost.ctl("drill").good();
        assert!(
            said.text.contains("The continuous copy opens") && said.text.contains("The drill passed"),
            "{}",
            said.text
        );
        let list = lost.ctl("restore").good().text;
        assert!(list.contains("WIB  continuous"), "{list}");
    });
    lost.round("the same machine goes on: another release, down and up, a new start", || {
        lost.ctl("deploy --same --watch 5").good();
        lost.ctl("deploy --same --infra --watch 5").good();
        lost.ctl("down").good();
        lost.ctl("up").good();
        lost.reboot();
        lost.until("Litestream", 60, || runs(&lost));
        lost.ctl("up").good();
        assert!(!lost.ctl("verify --local").text.contains("waits"));
    });
    lost.no_faults();
    drop(lost);

    let machine = crate::machine("copy-new", 18, Server::Stand).unwrap();
    machine.round("the next machine starts empty and leaves the bucket alone", || {
        first_deploy(&machine, port);
        machine.ctl("server key add stranger").good();
        let said = machine.ctl("deploy --same --infra --watch 5").good();
        assert!(said.text.contains("ATTENTION: The continuous copy waits"), "{}", said.text);
        // The time of the last change, and not one of a later piece.
        assert!(said.text.contains(&format!("up to {}", &before[..10])), "{}", said.text);
        machine.ctl("restart litestream").bad("copy of another database");
        assert!(!runs(&machine));
        let verify = machine.ctl("verify --local").text;
        assert!(verify.contains("WARN  07"), "{verify}");
        assert!(machine.ctl("watch").text.contains("The continuous copy waits"));
    });
    machine.round("killed while it brings the copy back", || {
        for wait in ["1", "3", "5", "7"] {
            machine.run(&format!(
                "blancectl restore continuous --operator sari --yes > /tmp/r.log 2>&1 & sleep {wait}; kill -9 $!; wait"
            ));
            machine.ctl("up").good();
            machine.whole();
            assert!(has(&machine, "two") || has(&machine, "stranger") && !runs(&machine), "after {wait} s");
        }
    });
    machine.round("everything comes back, and the copy goes on", || {
        let said = machine.ctl("restore continuous --operator sari --yes").good();
        eprintln!("   {:.1} s\n{}", said.took.as_secs_f32(), said.text);
        machine.whole();
        assert!(has(&machine, "one") && has(&machine, "two") && !has(&machine, "stranger"));
        assert!(runs(&machine));
        machine.ctl("server key add three").good();
        copied(&machine);
        machine.ctl("backup").good();
        assert!(machine.ctl("drill").good().text.contains("The continuous copy opens"));
    });
    machine.round("a moment of the lost machine, and forward again", || {
        machine.ctl("server key add four").good();
        copied(&machine);
        let said = machine.ctl(&format!("restore continuous --at '{before}' --operator sari --yes")).good();
        eprintln!("{}", said.text);
        machine.whole();
        assert!(has(&machine, "one") && !has(&machine, "two"));
        copied(&machine);
        machine.ctl("restore continuous --operator sari --yes").good();
        assert!(has(&machine, "one") && !has(&machine, "two"), "the newest state is the one of this machine");
    });
    machine.round("the owner moves the copy to another bucket, and back", || {
        // After five minutes Litestream deletes its own first pieces. From then on it cannot begin a copy without them.
        std::thread::sleep(std::time::Duration::from_secs(330));
        for (bucket, name) in [("fresh", "five"), ("live", "six")] {
            machine.set("R2_BUCKET", bucket);
            assert!(machine.ctl("verify --local").text.contains("still goes to the bucket of before"));
            machine.ctl("up").good();
            machine.ctl(&format!("server key add {name}")).good();
            copied(&machine);
            machine.ctl(&format!("server key add not-{name}")).good();
            machine.ctl("restore continuous --operator sari --yes").good();
            assert!(has(&machine, "one") && has(&machine, "five") && has(&machine, name), "{bucket}");
        }
    });
    machine.end();
}
