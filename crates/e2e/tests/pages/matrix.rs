//! The matrix of 50-web.md 0.11 and what every page of it must keep.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use blance_e2e::PATIENCE;
use blance_testkit::{Look, Page, eventually};

pub const WIDTHS: [u32; 4] = [320, 360, 768, 1_360];
pub const KEYS: [usize; 5] = [0, 1, 6, 50, 1_000];
pub const CREDIT: [i64; 2] = [0, 999_999_999];

/// One way to look at a page, and how much of everything the account has.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Way {
    pub width: u32,
    pub dark: bool,
    pub scripts: bool,
    pub keys: usize,
    pub credit: i64,
}

/// `E33_FULL=1` looks at every page in all 160 ways: the profile `e33-full` in `.config/nextest.toml` gives it the time.
/// Without it a few ways are chosen for each page.
fn is_full() -> bool {
    std::env::var_os("E33_FULL").is_some()
}

/// Chooses the ways: every page meets every single value, and all pages together every pair of values.
#[derive(Default)]
pub struct Chooser {
    seen: BTreeSet<(usize, i64, usize, i64)>,
    pages: usize,
}

impl Way {
    fn all() -> Vec<Self> {
        let mut all = Vec::new();
        for width in WIDTHS {
            for dark in [false, true] {
                for scripts in [true, false] {
                    for keys in KEYS {
                        all.extend(CREDIT.map(|credit| Self { width, dark, scripts, keys, credit }));
                    }
                }
            }
        }
        all
    }

    fn look(self) -> Look {
        Look { dark: self.dark, scripts: self.scripts, phone: self.width < 700, ..Look::size(self.width, 860) }
    }

    fn values(self) -> [i64; 5] {
        let number = |n: usize| i64::try_from(n).unwrap();
        [i64::from(self.width), i64::from(self.dark), i64::from(self.scripts), number(self.keys), self.credit]
    }

    fn pairs(self) -> impl Iterator<Item = (usize, i64, usize, i64)> {
        let values = self.values();
        (0..5).flat_map(move |a| (a + 1..5).map(move |b| (a, values[a], b, values[b])))
    }
}

impl Chooser {
    /// The ways for the next page. `with_data`: whether the page shows anything of the account.
    pub fn next(&mut self, with_data: bool) -> Vec<Way> {
        let fits = |way: &Way| with_data || (way.keys, way.credit) == (KEYS[0], CREDIT[0]);
        let mut all: Vec<Way> = Way::all().into_iter().filter(fits).collect();
        // Where several ways are as good, each page begins somewhere else. Otherwise every phone would be a dark one.
        let turn = self.pages * 7 % all.len();
        all.rotate_left(turn);
        self.pages += 1;
        if is_full() {
            self.seen.extend(all.iter().flat_map(|way| way.pairs()));
            return all;
        }
        let (mut chosen, mut met) = (Vec::<Way>::new(), BTreeSet::new());
        let wanted: BTreeSet<(usize, i64)> = all.iter().flat_map(|way| way.values().into_iter().enumerate()).collect();
        while met != wanted {
            let new = |way: &Way| way.values().into_iter().enumerate().filter(|value| !met.contains(value)).count();
            let new_pairs = |way: &Way| way.pairs().filter(|pair| !self.seen.contains(pair)).count();
            let way = *all.iter().max_by_key(|way| (new(way), new_pairs(way))).unwrap();
            met.extend(way.values().into_iter().enumerate());
            self.seen.extend(way.pairs());
            chosen.push(way);
        }
        chosen
    }

    /// Ends the test unless all pages together have met every pair of values.
    pub fn has_met_every_pair(&self) {
        let all: BTreeSet<_> = Way::all().into_iter().flat_map(Way::pairs).collect();
        let missing: Vec<_> = all.difference(&self.seen).collect();
        assert!(missing.is_empty(), "{missing:?}");
    }
}

/// axe-core is not in this repository: `BLANCE_AXE` names the file. In CI it has to be there; elsewhere
/// `e33_what_is_wrong_with_a_page_is_seen` fails without it.
pub fn axe() -> Option<&'static str> {
    static AXE: OnceLock<Option<String>> = OnceLock::new();
    let read = || {
        let file = std::env::var_os("BLANCE_AXE");
        assert!(file.is_some() || std::env::var_os("CI").is_none(), "E33 needs axe-core: set BLANCE_AXE to axe.min.js");
        file.map(|file| std::fs::read_to_string(file).unwrap() + "; 1")
    };
    AXE.get_or_init(read).as_deref()
}

/// Opens an address in this way and collects what is wrong with it.
pub async fn look_at(page: &Page, url: &str, status: u16, way: Way, wrong: &mut Vec<String>) {
    page.look(&way.look()).await;
    page.take_problems().await;
    let got = page.goto(url).await;
    // A page that sends somebody away answers 200 as well: the sign-in would be looked at again and again.
    let at = page.run("location.pathname").await;
    let wanted = url::Url::parse(url).unwrap();
    if at.as_str() != Some(wanted.path()) {
        wrong.push(format!("{url} {way:?}: leads to {at}"));
    }
    check(page, url, (got, status), way, wrong).await;
}

/// The same for the page that is open.
pub async fn check(page: &Page, name: &str, (got, wanted): (u16, u16), way: Way, wrong: &mut Vec<String>) {
    let mut say = |what: String| wrong.push(format!("{name} {way:?}: {what}"));
    if got != wanted {
        say(format!("status {got}, not {wanted}"));
    }
    // After a click the next page may only just begin to stand there.
    let stands = "document.readyState === 'complete' && !!document.documentElement && !!document.body";
    eventually(PATIENCE, || async { page.run(stands).await == true }).await;
    let seen = page.run("Math.max(innerWidth, document.documentElement.scrollWidth)").await.as_u64().unwrap();
    if seen > u64::from(way.width) || page.scrolls_sideways().await {
        let what = "[...document.querySelectorAll('body *')].filter(e => e.getBoundingClientRect().right > \
                    document.documentElement.clientWidth + 1 && !e.closest('pre')).slice(0, 4).map(e => e.tagName + '.' + \
                    e.className).join(' ; ')";
        say(format!("scrolls sideways, {seen} px: {}", page.run(what).await));
    }
    if let Some(axe) = axe() {
        // axe-core waits for timers, which stand still without scripts. Those of the page were never loaded, so it stays as it
        // is while axe reads it.
        if !way.scripts {
            page.look(&Look { scripts: true, ..way.look() }).await;
        }
        page.run(axe).await;
        let run = "axe.run(document, { resultTypes: ['violations'] }).then(r => r.violations.map(v => \
                   v.id + ': ' + v.nodes.slice(0, 3).map(n => n.target.join(' ')).join(' | ')))";
        for found in page.run(run).await.as_array().unwrap() {
            say(format!("axe {found}"));
        }
        if !way.scripts {
            page.look(&way.look()).await;
        }
    }
    for problem in page.take_problems().await {
        let text = problem.to_string();
        // The browser repeats a status that is no 200 as an error.
        if wanted == 200 || !text.contains(&wanted.to_string()) {
            say(text);
        }
    }
}

/// Ends the test when anything was found.
#[track_caller]
pub fn nothing_in(wrong: &[String]) {
    assert!(wrong.is_empty(), "{} problems:\n{}", wrong.len(), wrong[..wrong.len().min(60)].join("\n"));
}

#[test]
fn e33_the_chosen_ways_meet_every_value_for_every_page() {
    let mut chooser = Chooser::default();
    for number in 0..40 {
        let ways = chooser.next(true);
        assert!(is_full() || ways.len() <= 6, "page {number} is looked at {} times", ways.len());
        for width in WIDTHS {
            assert!(ways.iter().any(|way| way.width == width));
        }
        assert!(KEYS.iter().all(|keys| ways.iter().any(|way| way.keys == *keys)));
        assert!(ways.iter().any(|way| way.dark) && ways.iter().any(|way| !way.dark));
        assert!(ways.iter().any(|way| way.scripts) && ways.iter().any(|way| !way.scripts));
        assert!(CREDIT.iter().all(|credit| ways.iter().any(|way| way.credit == *credit)));
    }
    chooser.has_met_every_pair();
}
