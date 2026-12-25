//! E40: releases change under load, and nobody notices.

use blance_e2e::PATIENCE;
use blance_testkit::eventually;

use crate::life::Life;
use crate::machine::{Change, no_loss};
use crate::town::{SITE, Town, ask};

/// How long a streamed answer lasts, in seconds.
const ANSWER: u32 = 40;
/// A size in the style sheet of every page. The next release has another one.
const SIZE: (&str, &str) = ("--text-7: 64px;", "--text-7: 65px;");

#[test]
fn e40_releases_change_under_load_and_nobody_notices() {
    let Some(_runtime) = crate::ready() else { return };
    let town = Town::new("e40", 20);
    let machine = &town.machine;
    machine.first_deploy();
    machine.whole_real();
    town.open_the_street();
    town.wait(ask(&town.client(), &town.budi.key)).unwrap();
    let browser = town.browser();
    let page = town.wait(town.window(&browser));
    let files = "[...document.querySelectorAll('link[rel=stylesheet]')].map(l => l.getAttribute('href'))
        .concat([...document.querySelectorAll('script[src]')].map(s => s.getAttribute('src')))";
    let of =
        |page: &blance_testkit::Page| -> Vec<String> { serde_json::from_value(town.wait(page.run(files))).unwrap() };
    let old = of(&page);
    assert!(old.iter().any(|file| file.starts_with("/assets/ui.") && file.ends_with(".css")), "{old:?}");

    let life = Life::begin(&town, &page);
    let customers = machine.customers_with(30, 20, ANSWER);
    let releases = [machine.release(&Change { words: Some(SIZE), ..Change::default() }), machine.good_release()];
    for (number, release) in releases.iter().enumerate() {
        let said = machine.ctl(&format!("deploy {release} --watch 10")).good();
        eprintln!("   deploy {number} took {:.1} s", said.took.as_secs_f32());
        machine.whole_real();
        if number == 0 {
            old_page_keeps_its_styles(&town, &page, &old);
        }
    }
    // Somebody who goes back at once is in a hurry: then the server before the last one gets only 30 s for its last answers.
    // The connection of an answer that ends may bring one more to the old server, so that is two answers. Only once a minute
    // the machine looks whether the server may go, and once more whether it is gone.
    machine.until("the end of the last drain", 240, || machine.state()["draining"].is_null());
    let said = machine.ctl("rollback --watch 10").good();
    eprintln!("   rollback took {:.1} s", said.took.as_secs_f32());
    machine.whole_real();
    assert_eq!(machine.live().1, releases[0]);

    let count = customers.stop();
    no_loss(&count);
    assert!(count["streams_whole"].as_u64() > Some(40), "{count:#}");
    let told = life.end(&town, &page);
    eprintln!("   {told:?}");
    assert!(told.requests > 60 && told.mails > 30 && told.replies > 30, "{told:?}");
    // A page whose live updates were refused twice stands still for 15 to 20 s. What a busy computer takes longer for
    // everything shows in the slowest answer to a customer.
    let slowest = count["slowest_ms"].as_i64().unwrap();
    assert!(
        told.slowest_row_ms < 10_000 + slowest,
        "a request was seen too late: {told:?}, and an answer took {slowest} ms"
    );
    assert!(told.slowest_reply_ms < 45_000, "the bot was silent for too long: {told:?}");

    // The books are closed: every request is paid or free, none hangs, and all sums agree.
    town.wait(eventually(PATIENCE, || async {
        town.one("SELECT count(*) FROM requests WHERE state = 'running'") == "0"
    }));
    assert_eq!(town.one("SELECT count(*) FROM holds"), "0");
    eprintln!("   booked: {}", town.one("SELECT state, count(*) FROM requests GROUP BY state").replace('\n', ", "));
    let doctor = machine.ctl("server doctor");
    assert_eq!(doctor.code, 0, "{}", doctor.text);
    machine.no_faults();
}

/// The page of the release before asks the new server for its files.
fn old_page_keeps_its_styles(town: &Town, page: &blance_testkit::Page, old: &[String]) {
    let client = town.client();
    for file in old {
        let answer = town.wait(client.get(format!("{SITE}{file}")).send()).unwrap();
        let header = |name: &str| answer.headers().get(name).map_or("", |value| value.to_str().unwrap()).to_owned();
        let kind = if file.contains(".css") { "text/css" } else { "javascript" };
        assert!(answer.status().is_success() && header("content-type").contains(kind), "{file}: {answer:?}");
        // Under the old name stands the new file, so nobody may keep it.
        if file.starts_with("/assets/ui.") && file.contains(".css") {
            assert!(header("cache-control").contains("no-store"), "{file}: {answer:?}");
            let text = town.wait(answer.text()).unwrap();
            assert!(
                text.contains("--text-7:65px") && !text.contains("--text-7:64px"),
                "{file} is not from the new release"
            );
        }
    }
    // As when a browser loads them again for the open page.
    let again = "(async () => {
        const link = document.querySelector('link[rel=stylesheet]'), copy = link.cloneNode();
        copy.href = link.getAttribute('href') + '?again';
        await new Promise((good, bad) => { copy.onload = good; copy.onerror = bad; link.after(copy); });
        link.remove();
        return getComputedStyle(document.documentElement).getPropertyValue('--text-7').trim();
    })()";
    assert_eq!(town.wait(page.run(again)), "65px");
}
