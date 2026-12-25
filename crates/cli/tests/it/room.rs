//! Another key when the key of this computer has all that the customer allowed: a part of its cap is offered in one step.

use std::sync::{Arc, Mutex};

use blance_money::Micros;
use blance_shapes::{ApiError, CapPeriod, Code, ErrorDetail, Key, KeyChange, KeyCreated, MadeBy, NewKey, Page};

use crate::common::{error, facts, json, text};
use crate::house::{House, Person};
use crate::terminal::{Terminal, person};

/// What the customer allowed at sign-in, as an amount for each month.
const ALLOWED: i64 = 50_000;
/// The number of every new key: there is one at a time.
const NEW: &str = "key_2222222222222222";

/// The rule of the real server: all caps together stay within what was allowed. `broken`: how many new keys fail for
/// another reason first.
struct Sums {
    keys: Mutex<Vec<Key>>,
    broken: Mutex<u32>,
}

fn with_sums(house: &House, broken: u32) -> Arc<Sums> {
    let own = Key {
        cap_idr_micro: Micros::rupiah(ALLOWED),
        cap_period: CapPeriod::Month,
        spent_idr_micro: Micros::rupiah(4_000),
        held_idr_micro: Micros::ZERO,
        made_by: Some(MadeBy { id: "dev_1111111111111111".into(), name: Some("rina-laptop".into()) }),
        ..facts::key("rina-laptop")
    };
    let sums = Arc::new(Sums { keys: Mutex::new(vec![own]), broken: Mutex::new(broken) });
    let path = format!("/api/v1/keys/{}", facts::key_id());
    let known = sums.clone();
    house.stand.on(&format!("GET {path}"), move |_| json(200, &known.keys.lock().unwrap()[0]));
    let known = sums.clone();
    house.stand.on(&format!("PATCH {path}"), move |seen| {
        let change: KeyChange = serde_json::from_slice(&seen.body).unwrap();
        let own = &mut known.keys.lock().unwrap()[0];
        assert_eq!(change.version, own.version, "the version that was read");
        own.cap_idr_micro = change.cap_idr_micro.unwrap();
        own.version += 1;
        json(200, own)
    });
    let known = sums.clone();
    let page = house.stand.origin().at("/app/keys/new");
    house.stand.on("POST /api/v1/keys", move |seen| {
        let new: NewKey = serde_json::from_slice(&seen.body).unwrap();
        let mut keys = known.keys.lock().unwrap();
        let caps: Micros = keys.iter().map(|key| key.cap_idr_micro).sum();
        if caps + new.cap_idr_micro.unwrap() > Micros::rupiah(ALLOWED) {
            let detail = ErrorDetail { url: Some(page.clone()), ..ErrorDetail::default() };
            return error(&ApiError { detail, ..ApiError::new(Code::ConfirmInBrowser) });
        }
        let mut broken = known.broken.lock().unwrap();
        if *broken > 0 {
            *broken -= 1;
            return error(&ApiError::new(Code::TooManyKeys));
        }
        let key = Key {
            id: NEW.parse().unwrap(),
            name: new.name,
            cap_idr_micro: new.cap_idr_micro.unwrap(),
            cap_period: new.cap_period,
            ..keys[0].clone()
        };
        keys.push(key.clone());
        json(201, &KeyCreated { key, secret: "sk-blc-new".into() })
    });
    let known = sums.clone();
    house.stand.on(&format!("GET /api/v1/keys/{NEW}"), move |_| json(200, &known.keys.lock().unwrap()[1]));
    let known = sums.clone();
    house.stand.on("GET /api/v1/keys", move |_| json(200, &Page::whole(known.keys.lock().unwrap().clone())));
    let (known, page) = (sums.clone(), house.stand.origin().at("/app/keys"));
    house.stand.on(&format!("PATCH /api/v1/keys/{NEW}"), move |seen| {
        let change: KeyChange = serde_json::from_slice(&seen.body).unwrap();
        let mut keys = known.keys.lock().unwrap();
        if keys[0].cap_idr_micro + change.cap_idr_micro.unwrap() > Micros::rupiah(ALLOWED) {
            let detail = ErrorDetail { url: Some(page.clone()), ..ErrorDetail::default() };
            return error(&ApiError { detail, ..ApiError::new(Code::ConfirmInBrowser) });
        }
        keys[1].cap_idr_micro = change.cap_idr_micro.unwrap();
        keys[1].version += 1;
        json(200, &keys[1])
    });
    let known = sums.clone();
    house.stand.on(&format!("DELETE /api/v1/keys/{NEW}"), move |_| {
        known.keys.lock().unwrap().truncate(1);
        text(204, "application/json", "")
    });
    sums
}

impl Sums {
    /// The caps of all keys, that of this computer first.
    fn caps(&self) -> Vec<i64> {
        self.keys.lock().unwrap().iter().map(|key| key.cap_idr_micro.whole_rupiah()).collect()
    }
}

#[tokio::test]
async fn a_tool_gets_its_part_of_the_cap_in_one_step() {
    let house = House::new().await;
    let sums = with_sums(&house, 0);
    let person = Person::signed_in(&house);
    let ran = person.run("setup codex --cap 30.000 --yes").await;
    assert!(ran.err.contains("The key of this computer now has a cap of Rp 20.000 per month.\n"), "{ran:?}");
    ran.good();
    assert_eq!(sums.caps(), [20_000, 30_000]);
    assert_eq!(person.run("token codex").await.good(), "sk-blc-new\n");
}

#[tokio::test]
async fn a_higher_cap_takes_only_the_difference() {
    let house = House::new().await;
    let sums = with_sums(&house, 0);
    let person = Person::signed_in(&house);
    person.run("setup codex --cap 20.000 --yes").await.good();
    assert_eq!(sums.caps(), [30_000, 20_000]);
    person.run("setup codex --cap 25.000 --yes").await.good();
    assert_eq!(sums.caps(), [25_000, 25_000]);
    // The same by hand.
    let name = sums.keys.lock().unwrap()[1].name.clone();
    let ran = person.run_words(&["keys", "cap", &name, "40.000", "--yes"]).await;
    assert!(ran.err.contains("The key of this computer now has a cap of Rp 10.000 per month.\n"), "{ran:?}");
    ran.good();
    assert_eq!(sums.caps(), [10_000, 40_000]);
}

#[tokio::test]
async fn a_script_that_did_not_say_yes_changes_nothing() {
    let house = House::new().await;
    let sums = with_sums(&house, 0);
    let ran = Person::signed_in(&house).run("keys create ci --cap 30.000 --period month").await;
    let how = "Or stay here. The key of this computer counts with its whole cap of Rp 50.000 per month.\n\
               Lower it first: blance keys cap rina-laptop AMOUNT\n";
    assert!(ran.code == 1 && ran.err.contains(how) && ran.err.contains("Confirm it here: "), "{ran:?}");
    assert_eq!(sums.caps(), [50_000]);
}

#[tokio::test]
async fn nothing_is_offered_that_would_stop_this_computer() {
    let house = House::new().await;
    let sums = with_sums(&house, 0);
    let person = Person::signed_in(&house);
    // It has spent Rp 4.000 this month, and a cap that never begins again cannot come out of one that does.
    for words in ["--cap 46.000 --period month", "--cap 900.000 --period month", "--cap 10.000"] {
        let ran = person.run(&format!("keys create ci {words} --yes")).await;
        assert!(ran.code == 1 && ran.err.contains("Lower it first"), "{words}: {ran:?}");
    }
    assert_eq!(sums.caps(), [50_000]);
}

#[tokio::test]
async fn the_cap_comes_back_when_it_was_for_nothing() {
    let house = House::new().await;
    let sums = with_sums(&house, 1);
    let person = Person::signed_in(&house);
    let ran = person.run("keys create ci --cap 30.000 --period month --yes").await;
    assert!(ran.code != 0 && !ran.err.contains("lower cap"), "{ran:?}");
    assert_eq!(sums.caps(), [50_000], "no key was made, so this computer has its cap again");
    // The key is made, but the settings of the tool cannot be written: its folder is a file.
    std::fs::write(person.home(".codex"), "").unwrap();
    let ran = person.run("setup codex --cap 30.000 --yes").await;
    assert!(ran.code != 0 && ran.err.contains("The new key was deleted again."), "{ran:?}");
    assert_eq!(sums.caps(), [50_000]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn somebody_at_the_terminal_is_asked_and_may_say_no() {
    let house = House::new().await;
    let sums = with_sums(&house, 0);
    let person = person(&house);
    let words = ["keys", "create", "ci", "--cap", "30.000", "--period", "month"];
    for (answer, end, caps) in [("n\r", 1, vec![50_000]), ("y\r", 0, vec![20_000, 30_000])] {
        let mut run = Terminal::start(&person, &words, 100, 24);
        run.sees("may spend Rp 50.000 per month, and that is all you allowed here.").await;
        run.sees("Take Rp 30.000 of it for \"ci\"? Rp 20.000 stay with this computer. [y/N]").await;
        run.keys(answer);
        assert_eq!(run.ended().await, end, "{}", run.text());
        assert_eq!(sums.caps(), caps, "{}", run.text());
    }
}
