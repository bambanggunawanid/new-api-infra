//! E38 in worse moments: a cap that is too small, a server that falls over, a connection that says nothing, a fault in one
//! answer, another customer on the same computer.

use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::{Duration, Instant};

use blance_client::Limits;
use blance_common::{Clock, Ms, SharedClock};
use blance_desktop::engine::real::Setup;
use blance_desktop::model::{Act, Blocked, End, Failure, Refusal, Session, SignIn};
use blance_e2e::Slot;
use blance_money::Micros;
use blance_shapes::CapPeriod;
use blance_testkit::{Answer, Gate};
use gpui_kit::TestAppContext;

use crate::world::World;
use crate::world::app::App;

#[gpui_kit::test]
fn e38_a_question_above_the_cap_is_refused_and_nothing_is_spent(cx: &mut TestAppContext) {
    let world = World::new();
    let rina = world.customer("rina");
    let mut app = App::signed_in(&world, &rina, 50_000, cx);
    let own = app.state(|s| s.account.own_key).unwrap();
    app.act(Act::SetCap { key: own, cap: Micros::rupiah(20) });
    app.until("the small cap", |s| s.account.key(own).unwrap().cap_idr_micro == Micros::rupiah(20));
    let id = app.ask(&"kata ".repeat(200));
    let answer = app.answered(&id);
    assert_eq!(answer.end(), Some(&End::Refused(Refusal::Cap { cap: Micros::rupiah(20) })));
    assert_eq!((answer.cost(), world.stack.outside.model.paid_calls()), (None, 0));
    assert_eq!(world.money("SELECT balance FROM wallets"), Micros::rupiah(100_000));
    assert_eq!(world.number("SELECT count(*) FROM requests WHERE cost > 0"), 0);
}

/// The key that was chosen in Settings belongs to the sign-in and ends with it.
#[gpui_kit::test]
fn e38_after_signing_out_the_next_customer_pays_with_the_key_of_this_sign_in(cx: &mut TestAppContext) {
    let world = World::new();
    let rina = world.customer("rina");
    let mut app = App::signed_in(&world, &rina, 50_000, cx);
    let own = app.state(|s| s.account.own_key).unwrap();
    app.act(Act::SetCap { key: own, cap: Micros::rupiah(20_000) });
    app.until("the smaller cap", |s| s.account.key(own).unwrap().cap_idr_micro == Micros::rupiah(20_000));
    app.act(Act::MakeKey { name: "batch".into(), cap: Micros::rupiah(10_000), period: CapPeriod::Month });
    app.until("the new key", |s| s.account.usable.len() == 2);
    let made = app.state(|s| s.account.keys.iter().find(|k| k.name == "batch").unwrap().id);
    app.act(Act::UseKey(made));
    let id = app.ask("Halo");
    app.paid(&id, &End::Finished);
    app.act(Act::SignOut);
    app.eventually("the server knows", |_| world.number("SELECT count(*) FROM devices WHERE ended_at IS NULL") == 0);

    let budi = world.customer("budi");
    app.sign_in(&world, &budi, 10_000);
    app.ask("Lagi");
    app.paid(&id, &End::Finished);
    let own = app.state(|s| s.account.own_key).unwrap();
    let payer =
        world.word("SELECT k.public_id FROM requests r JOIN api_keys k ON k.id = r.key_id ORDER BY r.id DESC LIMIT 1");
    assert_eq!(payer, own.to_string());
}

/// The key that was chosen is deleted on the website while the app is closed.
#[gpui_kit::test]
fn e38_a_chosen_key_that_is_gone_at_the_next_start_is_not_in_the_way(cx: &mut TestAppContext) {
    let world = World::new();
    let rina = world.customer("rina");
    let mut app = App::signed_in(&world, &rina, 50_000, cx);
    let own = app.state(|s| s.account.own_key).unwrap();
    app.act(Act::SetCap { key: own, cap: Micros::rupiah(20_000) });
    app.until("the smaller cap", |s| s.account.key(own).unwrap().cap_idr_micro == Micros::rupiah(20_000));
    app.act(Act::MakeKey { name: "batch".into(), cap: Micros::rupiah(10_000), period: CapPeriod::Month });
    app.until("the new key", |s| s.account.usable.len() == 2);
    let made = app.state(|s| s.account.keys.iter().find(|k| k.name == "batch").unwrap().id);
    app.act(Act::UseKey(made));
    app.pass(Duration::from_secs(3));
    app.quit();
    let mut visitor = world.stack.visitor();
    world.wait(async {
        visitor.sign_in(&rina).await;
        visitor.get(&format!("/app/keys/{made}/delete")).await;
        visitor.send(&format!("/app/keys/{made}/delete"), &[]).await.leads_to();
    });
    let mut app = App::start(&world, app.cx);
    app.until("the keys", |s| s.account.key(own).is_some() && s.account.key(made).is_none());
    let id = app.ask("Halo");
    app.paid(&id, &End::Finished);
}

#[gpui_kit::test]
fn e38_signing_out_holds_also_when_the_server_does_not_answer_and_the_app_is_closed_at_once(cx: &mut TestAppContext) {
    let world = World::new();
    let rina = world.customer("rina");
    let mut app = App::signed_in(&world, &rina, 50_000, cx);
    world.cable.fall_silent();
    app.act(Act::SignOut);
    app.quit();
    assert!(world.computer.keychain.as_ref().unwrap().accounts().is_empty(), "the sign-in is still on this computer");
    world.plug_in();
    let mut app = App::start(&world, app.cx);
    app.until("nobody is signed in", |s| s.account.session == Session::SignedOut);
}

#[gpui_kit::test]
fn e38_a_connection_that_says_nothing_ends_the_answer_and_the_app_finds_back(cx: &mut TestAppContext) {
    let world = World::new();
    let rina = world.customer("rina");
    let short = Limits {
        connect: Duration::from_secs(5),
        answer: Duration::from_secs(4),
        silence: Duration::from_secs(4),
        // The server says something every 15 seconds.
        live_silence: Duration::from_secs(18),
        ..Limits::default()
    };
    let setup = world.setup();
    let mut app = App::start_with(move || Setup { limits: short, ..setup() }, cx);
    app.sign_in(&world, &rina, 50_000);
    let gate = Gate::new();
    world.stack.outside.model.next(Answer::long(300).gate_after(30, &gate));
    let id = app.ask("Tulis");
    world.wait(gate.reached());
    app.eventually("some words", |app| app.answer(&id).text().split_whitespace().count() > 5);
    world.cable.fall_silent();
    let answer = app.answered(&id);
    assert_eq!((answer.end(), answer.cost()), (Some(&End::Broken), None));
    app.until("the app knows that it is offline", |s| !s.online && s.blocked() == Some(Blocked::Offline));
    gate.open();
    world.plug_in();
    app.until("the way is there again", |s| s.online);
    let paid = app.paid(&id, &End::Broken);
    assert_eq!((paid.text(), paid.cost()), (answer.text(), Some(world.money("SELECT cost FROM requests"))));
    app.ask("Lagi");
    app.paid(&id, &End::Finished);
}

#[gpui_kit::test]
fn e38_a_server_that_falls_over_and_starts_again_ends_one_answer_and_nothing_else(cx: &mut TestAppContext) {
    let world = World::new();
    let rina = world.customer("rina");
    let mut app = App::signed_in(&world, &rina, 50_000, cx);
    let gate = Gate::new();
    world.stack.outside.model.next(Answer::long(300).gate_after(30, &gate));
    let id = app.ask("Tulis");
    world.wait(gate.reached());
    app.eventually("some words", |app| !app.answer(&id).text().is_empty());
    world.wait(world.stack.kill9(Slot::Blue));
    let answer = app.answered(&id);
    assert_eq!(answer.end(), Some(&End::Broken));
    app.until("the app knows that it is offline", |s| !s.online);
    gate.open();
    world.wait(async {
        world.stack.start_in(Slot::Blue).await;
        world.stack.switch_to(Slot::Blue).await;
    });
    app.until("the way is there again", |s| s.online);
    // Another server is taken for dead after 45 seconds, and what it held comes back within the next ten.
    app.patience = Duration::from_secs(100);
    let began = Instant::now();
    let paid = app.paid(&id, &End::Broken);
    println!("the cost was known {:?} after the start", began.elapsed());
    assert_eq!((paid.text(), paid.cost()), (answer.text(), Some(Micros::ZERO)), "a fault of ours costs nothing");
    app.until("nothing is held", |s| s.account.balance.is_some_and(|b| b.held_idr_micro == Micros::ZERO));
    app.ask("Lagi");
    app.paid(&id, &End::Finished);
}

/// A new version of the server is started beside the old one, as in every deploy.
#[gpui_kit::test]
fn e38_a_deploy_during_an_answer_is_not_noticed(cx: &mut TestAppContext) {
    let world = World::new();
    let rina = world.customer("rina");
    let mut app = App::signed_in(&world, &rina, 50_000, cx);
    let gate = Gate::new();
    world.stack.outside.model.next(Answer::text("satu dua tiga empat").gate_after(4, &gate));
    let id = app.ask("Halo");
    world.wait(gate.reached());
    world.wait(async {
        let new = world.stack.second_instance().await;
        world.stack.switch_to(new).await;
        world.stack.ask_to_stop(Slot::Blue);
    });
    app.pass(Duration::from_millis(500));
    gate.open();
    assert_eq!(app.paid(&id, &End::Finished).text(), "satu dua tiga empat");
    world.wait(world.stack.wait_for_the_end(Slot::Blue));
    // The live events come from the new one: a pause on the website is heard at once.
    app.ask("Lagi");
    app.paid(&id, &End::Finished);
    let costs = world.money("SELECT sum(cost) FROM requests");
    app.until("the balance after both", |s| {
        s.account.balance.is_some_and(|b| b.balance_idr_micro == Micros::rupiah(100_000) - costs)
    });
    assert!(app.state(|s| s.online && s.notices.is_empty()), "{:?}", app.state(|s| s.notices.clone()));
}

/// The clock of the engine, which can be made to fall over once at the n-th look from now on.
struct Fuse {
    clock: SharedClock,
    left: Arc<AtomicI32>,
}

impl Clock for Fuse {
    fn now(&self) -> Ms {
        // The window has the same clock and must not be hurt.
        let engine = std::thread::current().name() == Some("engine");
        if engine && self.left.load(Ordering::SeqCst) > 0 && self.left.fetch_sub(1, Ordering::SeqCst) == 1 {
            panic!("the fuse has blown, as this test wants it");
        }
        self.clock.now()
    }
}

#[gpui_kit::test]
fn e38_a_fault_inside_one_answer_ends_that_answer_and_no_other(cx: &mut TestAppContext) {
    let world = World::new();
    let rina = world.customer("rina");
    let left = Arc::new(AtomicI32::new(0));
    let (setup, fuse) = (world.setup(), left.clone());
    let with_fuse = move || {
        let setup = setup();
        let clock = Arc::new(Fuse { clock: setup.clock.clone(), left: fuse.clone() });
        Setup { clock, ..setup }
    };
    let mut app = App::start_with(with_fuse, cx);
    app.sign_in(&world, &rina, 50_000);
    let gate = Gate::new();
    world.stack.outside.model.next(Answer::text("satu dua tiga empat").gate_after(4, &gate));
    let calm = app.ask("Tenang");
    world.wait(gate.reached());
    let mut hurt = 0;
    for step in 1..=6 {
        left.store(step, Ordering::SeqCst);
        let id = app.ask_new("Rusak");
        let answer = app.answered(&id);
        let blown = left.swap(0, Ordering::SeqCst) <= 0;
        match answer.end() {
            Some(End::Failed(Failure::Ours) | End::Broken) if blown => hurt += 1,
            Some(End::Finished) => {}
            other => panic!("step {step}: {other:?}"),
        }
        assert!(app.state(|s| s.blocked().is_none()), "step {step}: the engine has ended");
        // The same conversation goes on.
        app.ask("Lagi");
        app.paid(&id, &End::Finished);
    }
    assert!(hurt >= 2, "the fuse has hurt only {hurt} answers");
    gate.open();
    assert_eq!(app.paid(&calm, &End::Finished).text(), "satu dua tiga empat");
    assert_eq!(world.number("SELECT count(*) FROM requests WHERE state = 'running'"), 0);
}

/// Signed in with an older version of the app, and today the site asks for a newer one.
#[gpui_kit::test]
fn e38_a_version_that_is_too_old_reads_but_does_not_send(cx: &mut TestAppContext) {
    let world = World::new();
    let rina = world.customer("rina");
    let mut app = App::signed_in(&world, &rina, 50_000, cx);
    let id = app.ask("Halo");
    app.paid(&id, &End::Finished);
    app.quit();
    let site = crate::world::says_only(&format!(
        r#"{{"api_base":"{}","site":"{}","name":"BlanceAI","oauth":{{"authorize":"/authorize","token":"/oauth/token","device_code":"/oauth/device/code","revoke":"/oauth/revoke"}},"clients":{{"cli":null,"desktop":{{"latest":"9.0.0","minimum":"1.0.0"}}}}}}"#,
        world.stack.api, world.stack.site
    ));
    world.cable.lead_to(site.rsplit(':').next().unwrap().parse().unwrap());
    world.plug_in();
    let mut app = App::start(&world, app.cx);
    app.until("the site asks for a newer one", |s| s.blocked() == Some(Blocked::TooOld));
    app.act(Act::Open(id.clone()));
    app.until("the conversation is read", |s| s.conversations[&id].loaded);
    app.write("Lagi");
    app.press("enter");
    app.pass(Duration::from_secs(1));
    assert_eq!(app.state(|s| s.conversations[&id].messages().len()), 2);
    let began = Instant::now();
    while began.elapsed() < Duration::from_millis(300) {
        app.settle();
    }
    assert_eq!(world.stack.outside.model.paid_calls(), 1);
}

/// Who has given up and then allows it in the browser all the same is not signed in behind their own back.
#[gpui_kit::test]
fn e38_a_sign_in_that_was_given_up_cannot_be_finished_any_more(cx: &mut TestAppContext) {
    let world = World::new();
    let rina = world.customer("rina");
    let mut app = App::start(&world, cx);
    app.until("nobody is signed in", |s| s.account.session == Session::SignedOut);
    app.click("sign-in");
    app.eventually("the browser opens", |_| world.has_tab());
    app.until("it waits", |s| s.account.sign_in.is_some());
    let link = world.tab();
    app.click("cancel");
    app.eventually("nobody listens for the browser", |_| {
        std::net::TcpStream::connect(crate::world::host(&link)).is_err()
    });
    // The same with a code that somebody types too late.
    app.act(Act::SignIn { device: true });
    app.until("a code", |s| matches!(s.account.sign_in, Some(SignIn::Code { .. })));
    let Some(SignIn::Code { code, .. }) = app.state(|s| s.account.sign_in.clone()) else { panic!("no code") };
    app.act(Act::CancelSignIn);
    world.allow_code(&rina, &code, 15_000);
    let began = Instant::now();
    // The app would ask every five seconds.
    app.patience = Duration::from_secs(20);
    app.eventually("the time for another question to the server is over", |app| {
        assert_eq!(app.state(|s| s.account.session.clone()), Session::SignedOut);
        began.elapsed() > Duration::from_secs(8)
    });
    assert_eq!(world.number("SELECT count(*) FROM devices"), 0);
    assert!(world.computer.keychain.as_ref().unwrap().accounts().is_empty());
}
