use super::{Scope, run};
use crate::deploy::perform_tests::after;
use crate::sim::Sim;

/// Answers of a good nginx, as `curl` sees them from inside.
fn good_doors(sim: &Sim) {
    let mut world = sim.world.borrow_mut();
    let refusal = r#"{"error":{"message":"No API key."}}"#.to_owned();
    world.pages.insert("80/v1/models".to_owned(), (401, refusal));
    for path in ["/", "/login", "/signup", "/docs/"] {
        world.pages.insert(format!("8080{path}"), (200, "<html>".to_owned()));
    }
    world.pages.insert("8080/docs".to_owned(), (308, "/docs/".to_owned()));
    world.pages.insert("8080/v1/models".to_owned(), (404, "Use https://api.shop.test".to_owned()));
}

fn lines(sim: &Sim, scope: Scope) -> (i32, Vec<String>) {
    let ctl = sim.ctl();
    let before = sim.say.text().lines().count();
    let code = run(&ctl, scope).unwrap();
    (code, sim.say.text().lines().skip(before).map(str::to_owned).collect())
}

fn line<'l>(lines: &'l [String], id: &str) -> &'l str {
    lines.iter().find(|l| l.get(6..8) == Some(id)).unwrap_or_else(|| panic!("{id} in {lines:#?}"))
}

/// PAR-325
#[test]
fn each_check_finds_its_fault() {
    let sim = after(&[1]);
    good_doors(&sim);
    // As the server answers Tripay, which takes nothing but 200 for an answer.
    let tripay = |body: &str| {
        let page = (200, body.to_owned());
        sim.world.borrow_mut().pages.insert("8080/api/pay/webhook/tripay".to_owned(), page);
    };
    tripay(r#"{"success":false,"message":"Invalid signature"}"#);
    let (_, all) = lines(&sim, Scope::Local);
    for id in ["01", "02", "07", "11", "12", "15", "16", "19", "20", "24", "25"] {
        assert!(line(&all, id).starts_with("PASS"), "{}", line(&all, id));
    }
    assert!(line(&all, "14").starts_with("WARN"), "payments are off");

    tripay(r#"{"success":true}"#);
    {
        let mut world = sim.world.borrow_mut();
        world.pages.insert("8080/customers".to_owned(), (200, "secret".to_owned()));
        world.pages.insert("8080/api/pay/webhook/duitku".to_owned(), (200, "SUCCESS".to_owned()));
        world.pages.insert("80/v1/models".to_owned(), (200, "{}".to_owned()));
        world.containers.get_mut("cloudflared").unwrap().status = "exited".to_owned();
        world.containers.get_mut("ops-proxy").unwrap().image = "nginx:latest".to_owned();
        world.containers.get_mut("edge-proxy").unwrap().published = vec!["0.0.0.0:80".to_owned()];
        world.facts = world.facts.replace("\"cap_required\":true", "\"cap_required\":false").replace("ACTIVE", "green");
    }
    let (code, all) = lines(&sim, Scope::Local);
    assert_eq!(code, 1);
    for (id, word) in [
        ("02", "/v1/models answers 200 instead of 401"),
        ("07", "cloudflared is exited"),
        ("11", "ops-proxy runs nginx:latest"),
        ("12", "/customers answers 200 instead of 404"),
        ("15", "tripay ACCEPTED a forged callback (200); duitku ACCEPTED"),
        ("16", "without a cap would be accepted"),
        ("19", "jobs run in green, customers are in blue"),
    ] {
        let found = line(&all, id);
        assert!(found.starts_with("FAIL") && found.contains(word), "{found}");
    }
    // Every fault says what to do.
    let faults = all.iter().filter(|l| l.starts_with("FAIL")).count();
    assert!(all.iter().filter(|l| l.trim_start().starts_with("do: ")).count() >= faults);
}

#[test]
fn the_owners_list_has_its_own_exit_code() {
    let sim = after(&[1]);
    let (code, all) = lines(&sim, Scope::Owner);
    assert_eq!((code, all.len()), (2, 8), "{all:#?}");
    assert!(line(&all, "31").contains("no copy can be opened"));

    let mut state = sim.ctl().state().unwrap();
    state.paper_backup_key = Some(sim.ctl().settings().unwrap().host.backup_key);
    sim.ctl().save(&state).unwrap();
    {
        let mut world = sim.world.borrow_mut();
        world.facts = world
            .facts
            .replace("\"master_key_confirmed\":false", "\"master_key_confirmed\":true")
            .replace("\"approved_providers\":0", "\"approved_providers\":1");
    }
    assert_eq!(lines(&sim, Scope::Owner).0, 0);
}

#[test]
fn a_server_without_facts_is_a_warning_and_not_a_guess() {
    let sim = after(&[1]);
    sim.world.borrow_mut().facts = "{}".to_owned();
    let (_, all) = lines(&sim, Scope::Local);
    assert!(line(&all, "16").starts_with("WARN"), "{}", line(&all, "16"));
    assert!(line(&all, "20").starts_with("WARN"));
}

/// The new release failed everybody and went back by itself a minute ago. The one before is live and good, and whoever
/// follows an advice to go back goes one release too far.
#[test]
fn errors_of_a_release_that_went_back_are_over() {
    use crate::accesslog::tests::line;
    use crate::deploy::perform_tests::{order, write_log};
    use crate::time::Time as _;
    use std::time::Duration;
    let sim = after(&[1]);
    sim.clock.advance(Duration::from_hours(1));
    let now = sim.clock.now();
    let at = |n: u64, status, address| line(now.plus(Duration::from_secs(n)), status, address);
    write_log(
        &sim,
        &(0..100)
            .map(|n| at(n, if n < 10 { 500 } else { 200 }, if n < 10 { "172.30.2.12" } else { "172.30.2.11" }))
            .collect::<String>(),
    );
    crate::deploy::drive::deploy(&sim.ctl(), order(2)).unwrap_err();
    assert_eq!(sim.ctl().state().unwrap().live, Some(crate::layout::Slot::Blue));
    sim.clock.advance(Duration::from_secs(90));
    let (_, all) = lines(&sim, Scope::Local);
    let found = all.iter().position(|l| l.contains("requests")).unwrap();
    assert!(all[found].starts_with("PASS"), "{:?}", &all[found..=found + 1]);
}

/// Nobody gets a word. There is no status that says so.
#[test]
fn a_server_that_lets_everybody_wait_is_not_good() {
    use crate::accesslog::tests::asked;
    use crate::deploy::perform_tests::write_log;
    use crate::time::Time as _;
    use std::time::Duration;
    let sim = after(&[1]);
    sim.clock.advance(Duration::from_hours(1));
    let now = sim.clock.now();
    let log = (0..60).map(|n| {
        asked(now.minus(Duration::from_secs(200 - n)), "/v1/messages", 499, 60, "172.30.2.11")
            .replace("203.0.113.9", &format!("203.0.113.{}", n % 7))
    });
    write_log(&sim, &log.collect::<String>());
    let (_, all) = lines(&sim, Scope::Local);
    let found = all.iter().find(|l| l.contains("requests")).unwrap();
    assert!(!found.starts_with("PASS"), "{found}");
}
