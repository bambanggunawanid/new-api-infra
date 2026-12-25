//! E42 and E27: the machine burns down. A new, empty one gets everything from the second place and the paper with the key,
//! and a payment that is newer than the copy is found and counts once.

use std::time::Duration;

use blance_e2e::{PASSWORD, PATIENCE};
use blance_testkit::eventually;

use crate::machine::Said;
use crate::town::{KEY, SITE, Town, ask};

/// The job that asks the payment provider about an open order runs once a minute, and looks at one that is two minutes old.
const JOB: Duration = Duration::from_secs(240);

/// `blancectl restore` at a terminal: the name of the operator, the key from the paper, and the last word are typed.
fn restore(town: &Town, copy: &str, key: &str) -> Said {
    let line = format!(
        "for word in dian '{key}' restore; do sleep 1; echo \"$word\"; done | script -qec 'blancectl restore {copy}' /dev/null"
    );
    // What was typed stands on the screen, too; what is judged is what the program said.
    town.machine.run(&line)
}

/// The payment provider tells the website how a payment stands, through Cloudflare and nginx.
fn tell(town: &Town, order: &str) -> u16 {
    let (headers, body) = town.till.callback(order).message();
    let way = format!("{SITE}/api/pay/webhook/tripay");
    town.wait(town.client().post(way).headers(headers).body(body).send()).unwrap().status().as_u16()
}

/// Whole rupiah of Budi.
fn balance(town: &Town) -> String {
    town.one("SELECT balance / 1000000 FROM wallets JOIN users ON users.id = user_id WHERE username = 'budi'")
}

#[test]
fn e42_a_new_machine_from_the_second_place_and_the_paper_and_e27_a_newer_payment_counts_once() {
    let Some(_runtime) = crate::ready() else { return };
    let town = Town::new("e42", 22);
    let machine = &town.machine;
    machine.first_deploy();
    town.open_the_street();
    machine.ctl("server operator invite dian").good();
    machine.ctl("server operator invite rini").good();
    let mut budi = town.visitor("198.51.100.40");
    town.wait(budi.sign_in(&town.budi.person));
    let client = town.client();
    town.wait(ask(&client, &town.budi.key)).unwrap();
    let mut order = || {
        town.wait(async {
            budi.get("/app/money").await;
            let sent = budi.send("/app/money", &[("amount", "100000"), ("method", "QRIS")]).await;
            sent.leads_to().rsplit('/').next().unwrap().to_owned()
        })
    };

    // One order stands in the copy as open, the other one is made after it. Both are paid after it.
    let known = order();
    machine.ctl("backup").good();
    let copy = machine.run("ls /opt/far/blance/*/blance-*.age | tail -1 | xargs basename").good().text;
    let newer = order();
    for order in [&known, &newer] {
        town.till.pay(order);
        assert_eq!(tell(&town, order), 200);
        assert_eq!(town.one(&format!("SELECT state FROM orders WHERE id = '{order}'")), "credited");
    }
    let spent = 1_200_000 - balance(&town).parse::<i64>().unwrap();
    assert!((0..100).contains(&spent), "{spent}");
    // Afterwards a key is deleted, a country is closed, and somebody is let in. The journal goes to the second place with the
    // next copy.
    let (spare, number) = &town.budi.spare;
    town.wait(ask(&client, spare)).unwrap();
    let delete = format!("/app/keys/{number}/delete");
    let deleted = town.wait(async {
        budi.get(&delete).await;
        budi.send(&delete, &[]).await
    });
    assert_eq!(deleted.leads_to(), "/app/keys", "{deleted:?}");
    assert!(town.wait(ask(&client, spare)).unwrap_err().starts_with("401"));
    machine.ctl("server switch set country SG --reason test").good();
    machine.ctl("server operator invite mallory").good();
    std::thread::sleep(Duration::from_secs(1));
    machine.ctl("backup").good();
    any_tool_opens_the_copy(&town, &copy);

    // Only the second place and the paper are left.
    let town = Town::beside(town, "e42-new", 23);
    let machine = &town.machine;
    assert_eq!(machine.run("ls /opt/blance/data /opt/blance/backup 2>/dev/null | grep -c .").text, "0");
    let paper = machine.run(&format!("cat {KEY}; rm {KEY}")).good().text;
    let right = machine.run("sed -n 's/^CORE_MASTER_KEYS=//p' /opt/blance/.env").good().text;
    machine.set("CORE_MASTER_KEYS", &format!("1:{}", data_encoding::BASE64.encode(&[9; 32])));
    // The settings come from the password manager, so they name a test key that this empty database does not know.
    machine.set("VERIFY_API_KEY", &machine.key);
    machine.set("VERIFY_MODEL", "small-1");
    machine.first_deploy();
    machine.no_timers();

    machine.round("a wrong master key, and a wrong backup key", || {
        let stands = || {
            machine.run("cd /opt/blance && cat state.json secrets/core.env journal/closed.jsonl 2>/dev/null; ls data backup; sqlite3 'file:data/blance.db?mode=ro' 'SELECT id, hex(wrapped) FROM data_keys; SELECT count(*) FROM users' 2>&1; docker ps -q --no-trunc").text
        };
        let before = stands();
        let said = restore(&town, &copy, &paper);
        eprintln!("{}", said.text);
        assert!(said.code == 1 && said.text.contains("master key") && said.text.contains("Nothing was changed"), "{said:?}");
        let other = blance_ctl::backup::key::new_pair().0;
        let said = restore(&town, &copy, other.expose());
        eprintln!("{}", said.text);
        assert!(said.code == 1 && said.text.contains("Nothing was changed"), "{said:?}");
        assert_eq!(stands(), before);
        machine.whole_real();
    });

    // The mistake is seen, and the right master key is typed. Nothing else has to be known or done.
    machine.set("CORE_MASTER_KEYS", &right);
    let said = restore(&town, &copy, &paper).good();
    eprintln!("   restore took {:.1} s\n{}", said.took.as_secs_f32(), said.text);
    machine.whole_real();
    town.open_the_street();

    machine.round("everything is there, everybody is signed out, and nothing is sold", || {
        let users = "SELECT count(*) FROM users";
        assert_eq!(town.one(users), (crate::seed::FORGETFUL + 2).to_string());
        // The cookie of before the fire leads to the sign-in page.
        let mut old = town.visitor("198.51.100.40");
        old.cookies.clone_from(&budi.cookies);
        assert!(!old.cookies.is_empty());
        let got = town.wait(old.get("/app"));
        assert!(got.leads_to().starts_with("/login"), "{got:?}");
        let mut again = town.visitor("198.51.100.40");
        town.wait(again.sign_in(&town.budi.person));
        assert_eq!(town.wait(again.get("/app")).status, 200, "{PASSWORD}");
        let refused = town.wait(ask(&town.client(), &town.budi.key)).unwrap_err();
        assert!(refused.contains("503"), "{refused}");
        let operators = machine.ctl("server operator list").good().text;
        // Rini stands in the copy, Mallory came after it.
        let state =
            |name: &str| operators.lines().find(|line| line.starts_with(name)).map(|line| line.contains(" off "));
        assert_eq!(["dian", "rini", "mallory"].map(state), [Some(false), Some(true), None], "{operators}");
        let switches = machine.ctl("server switch list").good().text;
        assert!(switches.contains("SG") && switches.contains("all"), "what was closed is open again: {switches}");
    });

    machine.round("e27: the payments after the copy", || {
        let today = machine.run("date -u -d yesterday +%F").text;
        let reconcile = format!("server payments reconcile --since {today}");
        // The one that the copy knows is asked about by the job, as always.
        let count = |sql: &str| town.one(sql).parse::<i64>().unwrap();
        town.wait(eventually(JOB, || async {
            town.one(&format!("SELECT state FROM orders WHERE id = '{known}'")) == "credited"
        }));
        let credited =
            || [&known, &newer].map(|order| count(&format!("SELECT count(*) FROM ledger WHERE ref LIKE '%{order}%'")));
        assert_eq!(credited(), [1, 0]);
        let said = machine.ctl(&reconcile).good().text;
        eprintln!("{said}");
        assert!(said.contains(&newer), "nobody hears of the payment that the copy does not know: {said}");
        machine.ctl(&reconcile).good();
        for order in [&known, &newer] {
            assert!(tell(&town, order) < 500);
        }
        assert_eq!(count("SELECT count(*) FROM outbox WHERE kind = 'unknown_payment'"), 1);
        assert_eq!((credited(), balance(&town)), ([1, 0], (1_100_000 - spent).to_string()));
    });

    machine.round("open again, and green", || {
        machine.ctl("server switch lift all --reason done").good();
        town.wait(eventually(PATIENCE, || async { ask(&town.client(), &town.budi.key).await.is_ok() }));
        let deleted = town.wait(ask(&town.client(), &town.budi.spare.0)).unwrap_err();
        assert!(deleted.starts_with("401"), "a key that was deleted after the copy works again: {deleted}");
        machine.ctl("backup").good();
        machine.write(KEY, paper.as_bytes());
        machine.ctl(&format!("drill --key-file {KEY}")).good();
        machine.run("systemctl start blance-watch.timer blance-backup.timer blance-drill.timer").good();
        town.close_the_street();
        let said = machine.ctl("verify --local");
        eprintln!("{}", said.text);
        assert_eq!(said.code, 0, "{}", said.text);
        machine.ctl(&format!("deploy {} --watch 5", machine.good_release())).good();
        machine.whole_real();
        // And with the look from outside: what is red then waits for the owner, not for the machine.
        machine.ctl("deploy --same --watch 5").good();
        let said = machine.ctl("verify");
        eprintln!("{}", said.text);
        assert_eq!(said.code, 2, "{}", said.text);
    });
    machine.no_faults();
}

/// The tool that everybody can install opens it, without anything of ours, and there is a whole database in it.
fn any_tool_opens_the_copy(town: &Town, copy: &str) {
    let machine = &town.machine;
    machine.run(&format!("age --decrypt -i {KEY} -o /opt/plain.zst /opt/far/blance/*/{copy}")).good();
    assert_eq!(machine.run("head -c 4 /opt/plain.zst | od -An -tx1").text.trim(), "28 b5 2f fd");
    // Neither the settings nor any secret of the machine are among what left it.
    let names = machine.run("find /opt/far -type f -printf '%f\\n'").good().text;
    assert!(names.lines().all(|name| ["blance-", "journal-"].iter().any(|start| name.starts_with(start))), "{names}");
    let leaks = machine.run("grep -rlE 'CORE_MASTER_KEYS|SITE_URL|budi' /opt/far; grep -c . /opt/plain.zst > /dev/null; rm /opt/plain.zst").text;
    assert_eq!(leaks, "", "readable in the second place");
}
