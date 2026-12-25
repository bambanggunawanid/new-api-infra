//! E38: the app with its real engine in front of the real server. A person signs in through the browser, talks, stops,
//! makes keys, loses the connection and gets it back. What the app shows is compared with the database of the server.
//!
//! `cargo xtask desktop` builds the server and runs these tests.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a test ends where something is wrong")]

mod hard;
mod world;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use blance_client::history::{self, Meta, NewQuestion};
use blance_desktop::model::{
    Act, ConversationId, End, Export, Notice, Place, Preset, PresetId, Refusal, Said, Session, Settings, SignIn, View,
};
use blance_money::Micros;
use blance_money::text::rupiah;
use blance_shapes::{CapPeriod, KeyState};
use blance_testkit::{Answer, Gate};
use gpui_kit::TestAppContext;
use gpui_kit::http_client::FakeHttpClient;
use gpui_kit::test::TestQueryExt as _;
use world::app::App;
use world::{Computer, World};

#[gpui_kit::test]
fn e38_somebody_signs_in_in_the_browser_and_asks_and_the_cost_is_that_of_the_server(cx: &mut TestAppContext) {
    let world = World::new();
    let rina = world.customer("rina");
    let mut app = App::start(&world, cx);
    app.sign_in(&world, &rina, 25_000);
    // Name, balance and cap are those of the account.
    let (name, balance, cap) = app.state(|s| {
        let Session::SignedIn { name } = &s.account.session else { panic!("{:?}", s.account.session) };
        let key = s.account.key(s.account.own_key.unwrap()).unwrap();
        (name.clone(), s.account.balance.unwrap().balance_idr_micro, key.cap_idr_micro)
    });
    assert_eq!((name.as_str(), balance, cap), ("rina@example.com", Micros::rupiah(100_000), Micros::rupiah(25_000)));
    assert_eq!(world.computer.keychain.as_ref().unwrap().accounts().len(), 1, "the sign-in is in the keychain");

    // The most it can cost stands there before it is sent: Rp 1 for each token.
    app.write("Halo");
    assert_eq!(app.label("most").as_deref(), Some("Counting the cost\u{2026}"));
    app.pass(Duration::from_millis(700));
    app.eventually("the most it can cost", |app| app.label("most").is_some_and(|l| l.starts_with("At most Rp ")));

    // While the model writes, the text is there and money is held.
    let gate = Gate::new();
    world.stack.outside.model.next(Answer::text("satu dua tiga empat").gate_after(4, &gate));
    app.press("enter");
    let id = app.state(|s| s.open.clone()).unwrap();
    world.wait(gate.reached());
    app.eventually("the first words", |app| app.answer(&id).text().starts_with("satu"));
    app.eventually("what is held", |app| app.answer(&id).held.is_some_and(Micros::is_positive));
    assert_eq!(app.answer(&id).held, Some(world.money("SELECT held FROM wallets")));
    gate.open();
    let answer = app.paid(&id, &End::Finished);
    assert_eq!(answer.text(), "satu dua tiga empat");

    // The receipt is that of the server to the last micro-rupiah, and so is the balance afterwards.
    let receipt = answer.receipt.unwrap();
    let cost = world.money(&format!("SELECT cost FROM requests WHERE public_id = '{}'", receipt.request));
    assert!(cost.is_positive());
    assert_eq!(receipt.cost, Some(cost));
    app.until("the new balance", |s| {
        s.account
            .balance
            .is_some_and(|b| b.balance_idr_micro == Micros::rupiah(100_000) - cost && b.running_requests == 0)
    });
    app.until("what is left of the cap", |s| {
        let key = s.account.key(s.account.own_key.unwrap()).unwrap();
        key.held_idr_micro == Micros::ZERO && key.left_idr_micro == Micros::rupiah(25_000) - cost
    });
    app.until("the floor shows it", |s| s.account.floor.as_ref().is_some_and(|f| f.held_idr_micro == Micros::ZERO));
    assert_eq!(app.label(("answer-cost", 1usize)), Some(format!("Cost {}", rupiah(cost))));
    app.until("the request is on Home", |s| s.account.requests.iter().any(|r| r.id.to_string() == receipt.request));

    // The next question brings what was said before.
    world.stack.outside.model.next(Answer::text("lima"));
    app.ask("Lagi");
    app.paid(&id, &End::Finished);
    let asked = world.stack.outside.model.last().json();
    let said: Vec<&str> =
        asked["messages"].as_array().unwrap().iter().map(|m| m["content"].as_str().unwrap()).collect();
    assert_eq!(said, ["Halo", "satu dua tiga empat", "Lagi"]);
    assert!(world.stack.outside.model.refused().is_empty());
    app.act(Act::Go(View::Home));
    world.wait(world.stack.db.is_sound());
}

#[gpui_kit::test]
fn e38_stop_ends_the_model_and_the_real_cost_comes(cx: &mut TestAppContext) {
    let world = World::new();
    let rina = world.customer("rina");
    let mut app = App::signed_in(&world, &rina, 50_000, cx);
    let gate = Gate::new();
    world.stack.outside.model.next(Answer::long(500).gate_after(12, &gate));
    let id = app.ask("Tulis panjang");
    world.wait(gate.reached());
    app.eventually("some words", |app| !app.answer(&id).text().is_empty());
    app.click("stop");
    let answer = app.paid(&id, &End::Stopped);
    // The model does not go on for nobody.
    world.wait(world.stack.outside.model.last().ended());
    let cost = world.money("SELECT cost FROM requests");
    assert!(cost.is_positive() && cost < Micros::rupiah(500), "{cost:?}");
    assert_eq!(answer.cost(), Some(cost));
    app.until("nothing is held", |s| s.account.balance.is_some_and(|b| b.held_idr_micro == Micros::ZERO));
    // The history knows the same.
    let kept = world.history().read(id.as_str()).unwrap();
    assert_eq!((kept.cost(), kept.messages[1].text.as_str()), (cost, answer.text()));
    assert!(kept.open_answers().is_empty());

    // Stopped before the first word: nothing was written, and the cost still comes.
    let gate = Gate::new();
    world.stack.outside.model.next(Answer::text("x").status_at(&gate));
    app.ask("Lagi");
    world.wait(gate.reached());
    app.eventually("the server has it", |app| app.answer(&id).held.is_some());
    app.click("stop");
    let answer = app.answered(&id);
    assert_eq!((answer.end(), answer.cost()), (Some(&End::Stopped), None), "nobody knows it yet");
    // The model's maker has the question already. The cost is known when it says how much it read.
    gate.open();
    let answer = app.paid(&id, &End::Stopped);
    let last = world.money("SELECT cost FROM requests ORDER BY id DESC LIMIT 1");
    assert_eq!((answer.text(), answer.cost()), ("", Some(last)));
}

#[gpui_kit::test]
fn e38_three_answers_at_once_stay_in_their_conversations(cx: &mut TestAppContext) {
    let world = World::new();
    let rina = world.customer("rina");
    let mut app = App::signed_in(&world, &rina, 100_000, cx);
    let gate = Gate::new();
    let held = gate.clone();
    world.stack.outside.model.when(move |ask| {
        let word = ask.body["messages"][0]["content"].as_str()?.to_owned();
        Some(Answer::text(&vec![word; 40].join(" ")).gate_after(20, &held))
    });
    let ids = ["alpha", "beta", "gamma"].map(|word| (word, app.ask_new(word)));
    world.wait(gate.reached_by(3));
    app.until("three run", |s| s.running() == 3);
    gate.open();
    for (word, id) in &ids {
        let answer = app.paid(id, &End::Finished);
        assert_eq!(answer.text(), vec![*word; 40].join(" "));
    }
    let sum: Micros = ids.iter().map(|(_, id)| app.answer(id).cost().unwrap()).sum();
    assert_eq!(sum, world.money("SELECT sum(cost) FROM requests"));
}

#[gpui_kit::test]
fn e38_a_question_that_nobody_can_pay_is_refused_with_the_numbers_and_costs_nothing(cx: &mut TestAppContext) {
    let world = World::new();
    let rina = world.wait(world.stack.customer_with_credit("rina", 20));
    let mut app = App::signed_in(&world, &rina, 50_000, cx);
    // About 25 tokens of question fit no more into Rp 20.
    let id = app.ask(&"kata ".repeat(200));
    let answer = app.answered(&id);
    let Some(End::Refused(Refusal::Balance { balance, most })) = answer.end() else { panic!("{answer:?}") };
    assert_eq!(*balance, Micros::rupiah(20));
    assert!(*most > *balance);
    assert_eq!(world.stack.outside.model.paid_calls(), 0);
    assert_eq!(world.money("SELECT balance FROM wallets"), Micros::rupiah(20));

    // With credit the same question goes out again, below the first answer.
    world.wait(world.stack.db.credit(rina.buyer.user, Micros::rupiah(50_000)));
    let refused = app_last(&mut app, &id);
    app.act(Act::Retry { conversation: id.clone(), answer: refused });
    app.paid(&id, &End::Finished);
    let kept = world.history().read(id.as_str()).unwrap();
    assert_eq!(kept.messages.iter().filter(|m| m.is_answer()).count(), 2);
}

fn app_last(app: &mut App<'_>, id: &ConversationId) -> blance_desktop::model::MessageId {
    app.state(|s| s.conversations[id].last_answer().map(|m| m.id.clone())).unwrap()
}

#[gpui_kit::test]
fn e38_a_key_that_is_paused_on_the_website_is_paused_in_the_app_at_once(cx: &mut TestAppContext) {
    let world = World::new();
    let rina = world.customer("rina");
    let mut app = App::signed_in(&world, &rina, 50_000, cx);
    let own = app.state(|s| s.account.own_key).unwrap();
    let mut visitor = world.stack.visitor();
    world.wait(async {
        visitor.sign_in(&rina).await;
        visitor.get(&format!("/app/keys/{own}")).await;
        visitor.send(&format!("/app/keys/{own}/pause"), &[]).await.leads_to();
    });
    app.until("the key is paused", |s| s.account.key(own).is_some_and(|k| k.state == KeyState::Paused));
    let id = app.ask("Halo");
    let answer = app.answered(&id);
    assert_eq!(answer.end(), Some(&End::Refused(Refusal::KeyStopped)));
    assert_eq!(world.stack.outside.model.paid_calls(), 0);
}

#[gpui_kit::test]
fn e38_keys_are_made_used_capped_and_paused_within_what_was_allowed(cx: &mut TestAppContext) {
    let world = World::new();
    let rina = world.customer("rina");
    let mut app = App::signed_in(&world, &rina, 50_000, cx);
    let own = app.state(|s| s.account.own_key).unwrap();
    // The key from the sign-in takes the whole allowance. With a smaller one there is room.
    app.act(Act::SetCap { key: own, cap: Micros::rupiah(20_000) });
    app.until("the smaller cap", |s| s.account.key(own).unwrap().cap_idr_micro == Micros::rupiah(20_000));
    app.act(Act::Go(View::Keys));
    app.act(Act::MakeKey { name: "batch".into(), cap: Micros::rupiah(10_000), period: CapPeriod::Month });
    app.until("the new key", |s| s.account.usable.len() == 2);
    let (secret, made) = app.state(|s| {
        let secret = s.notice(|n| matches!(n, Notice::KeySecret { .. })).cloned();
        let Some(Notice::KeySecret { secret, .. }) = secret else { panic!("{:?}", s.notices) };
        (secret, s.account.keys.iter().find(|k| k.name == "batch").unwrap().id)
    });
    assert!(secret.expose().starts_with("sk-blc-"));

    // The app spends with it, and the server says so.
    app.act(Act::UseKey(made));
    app.act(Act::Go(View::Chat));
    let id = app.ask("Halo");
    app.paid(&id, &End::Finished);
    let payer = world.word("SELECT k.public_id FROM requests r JOIN api_keys k ON k.id = r.key_id");
    assert_eq!(payer, made.to_string());

    // A cap over the allowance is for the website, and the app knows the page.
    app.act(Act::SetCap { key: made, cap: Micros::rupiah(90_000) });
    app.until("the website is asked for", |s| s.notice(|n| matches!(n, Notice::InBrowser { .. })).is_some());
    let page = app.state(|s| match s.notice(|n| matches!(n, Notice::InBrowser { .. })) {
        Some(Notice::InBrowser { page }) => page.clone(),
        _ => String::new(),
    });
    assert!(page.starts_with(&format!("{}/app/keys/", world.stack.site)), "{page}");
    assert_eq!(world.money(&format!("SELECT cap FROM api_keys WHERE public_id = '{made}'")), Micros::rupiah(10_000));

    app.act(Act::Pause { key: made, paused: true });
    app.until("it is paused", |s| s.account.key(made).unwrap().state == KeyState::Paused);
    app.act(Act::Pause { key: made, paused: false });
    app.until("it works", |s| s.account.key(made).unwrap().state == KeyState::Working);

    // Another start of the app still has the secret; the command line does not know the key.
    app.quit();
    let mut app = App::start(&world, app.cx);
    app.until("the keys", |s| s.account.usable.len() == 2);
    assert!(world.computer.keychain.as_ref().unwrap().accounts().iter().any(|a| a.starts_with("desktop-tool-")));
}

#[gpui_kit::test]
fn e38_when_the_connection_breaks_the_part_stays_and_the_cost_comes_later(cx: &mut TestAppContext) {
    let world = World::new();
    let rina = world.customer("rina");
    let mut app = App::signed_in(&world, &rina, 50_000, cx);
    let gate = Gate::new();
    world.stack.outside.model.next(Answer::long(300).gate_after(30, &gate));
    let id = app.ask("Tulis");
    world.wait(gate.reached());
    app.eventually("some words", |app| app.answer(&id).text().split_whitespace().count() > 5);
    world.cable.pull_out();
    let answer = app.answered(&id);
    assert_eq!((answer.end(), answer.cost()), (Some(&End::Broken), None));
    app.until("the app knows that it is offline", |s| !s.online);
    let part = answer.text().to_owned();
    gate.open();

    world.plug_in();
    app.until("the way is there again", |s| s.online);
    let answer = app.paid(&id, &End::Broken);
    assert_eq!(answer.text(), part);
    let (cost, count) = (world.money("SELECT cost FROM requests"), world.number("SELECT count(*) FROM requests"));
    assert_eq!((answer.cost(), count), (Some(cost), 1), "it was asked once and never sent again");
    let kept = world.history().read(id.as_str()).unwrap();
    assert_eq!((kept.cost(), kept.messages[1].text.as_str()), (cost, part.as_str()));
}

#[gpui_kit::test]
fn e38_offline_a_question_waits_in_its_field_and_is_never_sent_by_itself(cx: &mut TestAppContext) {
    let world = World::new();
    let rina = world.customer("rina");
    let mut app = App::signed_in(&world, &rina, 50_000, cx);
    let id = app.ask("Pertama");
    app.paid(&id, &End::Finished);
    world.cable.pull_out();
    app.until("it is offline", |s| !s.online);
    app.write("Kedua");
    app.press("enter");
    let place = Place::Conversation(id.clone());
    assert_eq!(app.draft(&place), "Kedua");
    // It survives the end of the app, and what was said can be read without the server.
    app.pass(Duration::from_secs(3));
    app.quit();
    let mut app = App::start(&world, app.cx);
    app.act(Act::Open(id.clone()));
    app.until("the conversation is read", |s| s.conversations[&id].loaded);
    assert_eq!((app.draft(&place).as_str(), app.answer(&id).text()), ("Kedua", "Hello from the mock model."));
    app.until("the account from the last time", |s| s.account.signed_in() && !s.account.models.is_empty() && !s.online);

    world.plug_in();
    app.until("the way is there again", |s| s.online && s.account.balance.is_some());
    app.pass(Duration::from_secs(5));
    assert_eq!((app.draft(&place).as_str(), world.stack.outside.model.paid_calls()), ("Kedua", 1));
    app.act(Act::Send(place));
    app.paid(&id, &End::Finished);
    assert_eq!(world.stack.outside.model.paid_calls(), 2);
}

#[gpui_kit::test]
fn e38_after_a_crash_the_cut_off_answer_is_there_with_its_cost(cx: &mut TestAppContext) {
    let world = World::new();
    let rina = world.customer("rina");
    let mut app = App::signed_in(&world, &rina, 50_000, cx);
    let gate = Gate::new();
    world.stack.outside.model.next(Answer::long(200).gate_after(40, &gate));
    let id = app.ask("Tulis");
    world.wait(gate.reached());
    app.eventually("the first part is on the disk", |_| {
        world.history().read(id.as_str()).is_ok_and(|all| all.messages.len() == 2 && !all.messages[1].text.is_empty())
    });
    // The disk as the power cut left it.
    let after = Computer { home: world.computer.home.with_file_name("after"), ..world.computer.clone() };
    copy(&world.computer.home, &after.home);
    world.cable.pull_out();
    app.answered(&id);
    world.plug_in();

    let mut app = App::start_with(world.setup_on(&after), app.cx);
    app.act(Act::Open(id.clone()));
    let answer = app.paid(&id, &End::CutOff);
    assert!(!answer.text().is_empty());
    assert_eq!(answer.cost(), Some(world.money("SELECT cost FROM requests")));
}

fn copy(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let (path, to) = (entry.path(), to.join(entry.file_name()));
        if path.is_dir() { copy(&path, &to) } else { assert!(std::fs::copy(&path, &to).is_ok()) }
    }
}

#[gpui_kit::test]
fn e38_quitting_during_an_answer_keeps_what_is_there(cx: &mut TestAppContext) {
    let world = World::new();
    let rina = world.customer("rina");
    let mut app = App::signed_in(&world, &rina, 50_000, cx);
    let gate = Gate::new();
    world.stack.outside.model.next(Answer::long(200).gate_after(20, &gate));
    let id = app.ask("Tulis");
    world.wait(gate.reached());
    app.eventually("some words", |app| !app.answer(&id).text().is_empty());
    app.write("belum selesai");
    let began = std::time::Instant::now();
    app.quit();
    assert!(began.elapsed() < Duration::from_secs(2), "{:?}", began.elapsed());
    let kept = world.history().read(id.as_str()).unwrap();
    assert!(!kept.messages[1].text.is_empty() && !kept.open_answers()[0].unfinished);

    let mut app = App::start(&world, app.cx);
    app.act(Act::Open(id.clone()));
    app.paid(&id, &End::CutOff);
    assert_eq!(app.draft(&Place::Conversation(id)), "belum selesai");
}

#[gpui_kit::test]
fn e38_a_computer_that_was_removed_on_the_website_is_signed_out_and_keeps_its_conversations(cx: &mut TestAppContext) {
    let world = World::new();
    let rina = world.customer("rina");
    let mut app = App::signed_in(&world, &rina, 50_000, cx);
    let id = app.ask("Halo");
    app.paid(&id, &End::Finished);
    let device = world.word("SELECT public_id FROM devices");
    let mut visitor = world.stack.visitor();
    world.wait(async {
        visitor.sign_in(&rina).await;
        visitor.get(&format!("/app/account/devices/{device}/remove")).await;
        visitor.send(&format!("/app/account/devices/{device}/remove"), &[]).await.leads_to();
    });
    app.until("the app is signed out", |s| s.account.session == Session::Ended);
    app.until("nothing of the account is left", |s| s.account.balance.is_none() && s.account.keys.is_empty());
    assert_eq!(app.answer(&id).text(), "Hello from the mock model.");
    app.eventually("the keychain is empty", |_| world.computer.keychain.as_ref().unwrap().accounts().is_empty());

    // Somebody else signs in on the same computer: the conversations are those of the computer.
    let budi = world.customer("budi");
    app.click("unblock");
    app.eventually("the browser opens", |_| world.has_tab());
    // The conversation is still in view, so how far it is stands above the field.
    app.eventually("the app says so", |app| {
        app.label("blocked").is_some_and(|l| l.starts_with("Your browser is open"))
    });
    app.click("sign-in-device");
    app.eventually("a code to type", |app| app.label("blocked").is_some_and(|l| l.contains("type this code: ")));
    app.click("cancel-sign-in");
    app.eventually("it was given up", |app| app.label("blocked").is_some_and(|l| l.starts_with("This computer was")));
    world.close_tabs();
    app.click("unblock");
    app.eventually("the browser opens again", |_| world.has_tab());
    world.allow(&budi, 10_000);
    app.until("the other account", |s| s.account.session == Session::SignedIn { name: "budi@example.com".into() });
    assert!(app.state(|s| s.conversations.contains_key(&id)));
    app.until("its key", |s| s.account.own_key.is_some_and(|k| s.account.key(k).is_some()));
    app.act(Act::SignOut);
    app.until("signed out", |s| s.account.session == Session::SignedOut);
    app.eventually("the server knows", |_| world.number("SELECT count(*) FROM devices WHERE ended_at IS NULL") == 0);
}

#[gpui_kit::test]
fn e38_signing_in_with_a_code_works_and_can_be_given_up_or_refused(cx: &mut TestAppContext) {
    let world = World::new();
    let rina = world.customer("rina");
    let computer = Computer { keychain: None, ..world.computer.clone() };
    let mut app = App::start_with(world.setup_on(&computer), cx);
    app.until("nobody is signed in", |s| s.account.session == Session::SignedOut);
    let code = |s: &blance_desktop::model::State| match &s.account.sign_in {
        Some(SignIn::Code { code, page, .. }) => Some((code.clone(), page.clone())),
        _ => None,
    };
    app.act(Act::SignIn { device: true });
    app.until("a code", |s| code(s).is_some());
    app.act(Act::CancelSignIn);
    app.until("it was given up", |s| s.account.sign_in.is_none());
    app.act(Act::SignIn { device: true });
    app.until("another code", |s| code(s).is_some());
    let (typed, page) = app.state(code).unwrap();
    assert_eq!(page, format!("{}/device", world.stack.site));
    world.allow_code(&rina, &typed, 15_000);
    app.until("signed in", |s| s.account.signed_in() && s.account.balance.is_some());
    // This computer has no keychain, and the app says so.
    assert!(app.state(|s| s.notice(|n| *n == Notice::NoKeychain).is_some()));
    let id = app.ask("Halo");
    app.paid(&id, &End::Finished);
}

#[gpui_kit::test]
fn e38_files_presets_search_and_export_work_with_the_folder_of_the_command_line(cx: &mut TestAppContext) {
    let world = World::new();
    let rina = world.customer("rina");
    // The command line was here first.
    let mut writer = world.history().create(None, &Meta { title: "Dari terminal".into(), ..Meta::default() }).unwrap();
    let old = ConversationId::new(writer.conversation().id.as_str());
    let new = NewQuestion { text: "Apa itu idempotent?".into(), ..NewQuestion::default() };
    let (_, answer) = writer.begin(history::Ask::Question(new), None, "small-1").unwrap();
    writer.done(&answer, "Aman diulang.", &ended()).unwrap();
    drop(writer);
    let mut app = App::signed_in(&world, &rina, 50_000, cx);
    app.act(Act::Open(old.clone()));
    app.until("its messages", |s| s.conversations[&old].loaded);
    assert_eq!(app.answer(&old).text(), "Aman diulang.");
    app.ask("Lagi");
    app.paid(&old, &End::Finished);
    assert_eq!(world.history().read(old.as_str()).unwrap().messages.len(), 4);

    // A preset with instructions and a file, and a file with the question.
    let file = world.computer.home.join("notes.txt");
    std::fs::write(&file, "isi catatan").unwrap();
    app.act(Act::AttachPaths { place: Place::Preset, paths: vec![file.clone()] });
    app.until("the file of the preset", |s| s.draft(&Place::Preset).is_some_and(|d| d.files.len() == 1));
    let files = app.state(|s| s.draft(&Place::Preset).unwrap().files.clone());
    let preset = Preset {
        id: PresetId::new("p1"),
        name: "Ringkas".into(),
        model: Some("small-1".into()),
        instructions: "Jawab singkat.".into(),
        longest: Some(77),
        files,
    };
    app.act(Act::SavePreset(preset.clone()));
    app.act(Act::New);
    app.act(Act::PickPreset { place: Place::New, preset: Some(preset.id.clone()) });
    let picture = b"\x89PNG\r\n\x1a\nxxxx".to_vec();
    app.act(Act::AttachBytes { place: Place::New, name: "a.png".into(), mime: "image/png".into(), bytes: picture });
    app.until("the picture", |s| s.draft(&Place::New).is_some_and(|d| d.files.len() == 1));
    std::fs::write(world.computer.home.join("a.bin"), b"\0\x01\xff").unwrap();
    app.act(Act::AttachPaths { place: Place::New, paths: vec![world.computer.home.join("a.bin")] });
    app.until("a file that is none", |s| s.notice(|n| matches!(n, Notice::File(_))).is_some());
    std::fs::remove_file(&file).unwrap();
    let id = app.ask("Apa ini?");
    app.paid(&id, &End::Finished);
    let asked = world.stack.outside.model.last().json();
    assert_eq!((asked["system"].to_string().contains("Jawab singkat."), &asked["max_tokens"]), (true, &77.into()));
    let content = asked["messages"][0]["content"].as_array().unwrap();
    assert!(content[0]["text"].as_str().unwrap().ends_with("isi catatan"));
    assert_eq!((&content[1]["type"], &content[2]["text"]), (&"image".into(), &"Apa ini?".into()));

    // Search looks into the texts of all of them.
    app.press("mod-k");
    app.write("IDEMPOTENT");
    app.until("the hit", |s| s.found.iter().any(|f| f.conversation == old && f.snippet.contains("idempotent")));
    app.press("escape");

    // Exports, and another folder for both programs.
    let to = world.computer.home.join("out.md");
    app.act(Act::Export { conversation: Some(id.clone()), as_: Export::Markdown, to: to.clone() });
    app.until("the file is there", |s| s.notice(|n| matches!(n, Notice::Saved { .. })).is_some());
    assert!(std::fs::read_to_string(&to).unwrap().contains("Apa ini?"));
    let zip = world.computer.home.join("all.zip");
    app.act(Act::Export { conversation: None, as_: Export::Zip, to: zip.clone() });
    app.eventually("the archive", |_| std::fs::read(&zip).is_ok_and(|raw| raw.starts_with(b"PK")));
    let documents = world.computer.home.join("Documents");
    std::fs::create_dir_all(documents.join("mine")).unwrap();
    let settings = app.state(|s| s.settings.clone());
    app.act(Act::Set(Settings { history: Some(documents.clone()), text_size: 120, ..settings }));
    app.until("the new folder", |s| s.folder.as_ref().is_some_and(|f| f.0 == "~/Documents/BlanceAI"));
    assert_eq!(world.history().folder(), documents.join("BlanceAI"));
    app.ask("Sesudah pindah");
    app.paid(&id, &End::Finished);

    // Everything is there again at the next start.
    app.quit();
    let mut app = App::start(&world, app.cx);
    let (size, presets, count) = app.state(|s| (s.settings.text_size, s.presets.clone(), s.conversations.len()));
    assert_eq!((size, presets, count), (120, vec![preset.clone()], 2));
    app.act(Act::Open(id.clone()));
    app.until("the conversation is read", |s| s.conversations[&id].loaded);
    app.state(|s| {
        let c = &s.conversations[&id];
        assert_eq!((c.preset.as_ref(), c.messages().len()), (Some(&preset.id), 4));
        assert!(matches!(&c.messages()[0].said, Said::Question { files, .. } if files.len() == 1));
    });

    // Deleted ones are gone from the disk after the time for Undo.
    app.act(Act::Delete(id.clone()));
    app.pass(Duration::from_secs(11));
    app.eventually("it is deleted", |_| world.history().read(id.as_str()).is_err());
    app.act(Act::DeleteAll);
    app.eventually("all are deleted", |_| world.history().list().unwrap().is_empty());
    assert!(std::fs::read_to_string(world.history().folder().join("presets.json")).unwrap().contains("Ringkas"));
}

fn ended() -> history::End {
    history::End {
        stop: "end_turn".into(),
        input_tokens: 5,
        output_tokens: 3,
        cost: Some(Micros::rupiah(8)),
        millis: Some(900),
    }
}

#[gpui_kit::test]
fn e38_what_the_command_line_writes_appears_in_the_open_app(cx: &mut TestAppContext) {
    let world = World::new();
    let rina = world.customer("rina");
    let mut app = App::signed_in(&world, &rina, 50_000, cx);
    let id = app.ask("Halo");
    app.paid(&id, &End::Finished);
    let (history, last) = (world.history(), app_last(&mut app, &id));
    // It writes in the open conversation, and the app cannot meanwhile.
    let mut writer = history.write(id.as_str()).unwrap();
    app.act(Act::Rename { conversation: id.clone(), title: "Nama baru".into() });
    let new =
        NewQuestion { text: "Dari terminal".into(), parent: Some(last.as_str().into()), ..NewQuestion::default() };
    let (_, answer) = writer.begin(history::Ask::Question(new), None, "small-1").unwrap();
    writer.done(&answer, "Jawaban di terminal", &ended()).unwrap();
    app.eventually("the answer of the other program", |app| app.answer(&id).text() == "Jawaban di terminal");
    drop(writer);
    app.eventually("the new name", |_| history.read(id.as_str()).unwrap().meta.title == "Nama baru");
    // One more conversation, and one less.
    let mut writer = history.create(None, &Meta { title: "Lain".into(), ..Meta::default() }).unwrap();
    let new = NewQuestion { text: "x".into(), ..NewQuestion::default() };
    writer.begin(history::Ask::Question(new), None, "small-1").unwrap();
    let other = ConversationId::new(writer.conversation().id.as_str());
    drop(writer);
    app.until("the other conversation", |s| s.conversations.contains_key(&other));
    history.delete(other.as_str()).unwrap();
    app.until("it is gone", |s| !s.conversations.contains_key(&other) && s.conversations.contains_key(&id));
}

#[gpui_kit::test]
fn e38_a_question_that_could_not_be_written_down_is_not_sent_and_can_be_asked_again(cx: &mut TestAppContext) {
    let world = World::new();
    let rina = world.customer("rina");
    let mut app = App::signed_in(&world, &rina, 50_000, cx);
    let id = app.ask("Pertama");
    app.paid(&id, &End::Finished);
    // The command line is writing in this conversation.
    let writer = world.history().write(id.as_str()).unwrap();
    app.ask("Kedua");
    let answer = app.answered(&id);
    assert!(matches!(answer.end(), Some(End::Refused(Refusal::Other(why))) if why.contains("in use")), "{answer:?}");
    assert_eq!(world.stack.outside.model.paid_calls(), 1, "what is not on the disk is not sent");
    drop(writer);
    let refused = app_last(&mut app, &id);
    app.act(Act::Retry { conversation: id.clone(), answer: refused });
    app.paid(&id, &End::Finished);
    app.ask("Ketiga");
    app.paid(&id, &End::Finished);
    let kept = world.history().read(id.as_str()).unwrap();
    let texts: Vec<&str> = kept.branch(None).iter().filter(|m| !m.is_answer()).map(|m| m.text.as_str()).collect();
    assert_eq!(texts, ["Pertama", "Kedua", "Ketiga"]);

    // The same without asking again: the next question still follows the last answer that is on the disk.
    let writer = world.history().write(id.as_str()).unwrap();
    app.ask("Keempat");
    app.answered(&id);
    drop(writer);
    app.ask("Kelima");
    app.paid(&id, &End::Finished);
    let kept = world.history().read(id.as_str()).unwrap();
    let texts: Vec<&str> = kept.branch(None).iter().filter(|m| !m.is_answer()).map(|m| m.text.as_str()).collect();
    assert_eq!(texts, ["Pertama", "Kedua", "Ketiga", "Kelima"]);
}

#[gpui_kit::test]
fn e38_an_old_version_says_so_and_one_that_is_too_old_does_not_send(cx: &mut TestAppContext) {
    let world = World::new();
    for (latest, minimum, needed) in [("0.2.0", "0.1.0", false), ("9.0.0", "1.0.0", true)] {
        let site = world::says_only(&format!(
            r#"{{"api_base":"http://127.0.0.1:1","site":"http://localhost","name":"BlanceAI","oauth":{{"authorize":"/authorize","token":"/oauth/token","device_code":"/oauth/device/code","revoke":"/oauth/revoke"}},"clients":{{"cli":null,"desktop":{{"latest":"{latest}","minimum":"{minimum}"}}}}}}"#
        ));
        let setup = world.setup();
        let site_of = site.clone();
        let setup = move || {
            let setup = setup();
            blance_desktop::engine::real::Setup { site: blance_common::Origin::parse(&site_of).unwrap(), ..setup }
        };
        let mut app = App::start_with(setup, &mut *cx);
        app.until("the newer version", |s| s.account.update.is_some());
        let update = app.state(|s| s.account.update.clone()).unwrap();
        assert_eq!((update.latest.as_str(), update.needed, update.page), (latest, needed, format!("{site}/apps")));
        assert_eq!(app.state(|s| s.blocked()) == Some(blance_desktop::model::Blocked::TooOld), needed);
    }
}

#[gpui_kit::test]
fn e38_nothing_in_an_answer_reaches_out_by_itself(cx: &mut TestAppContext) {
    let world = World::new();
    let rina = world.customer("rina");
    let trap = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    trap.set_nonblocking(true).unwrap();
    let port = trap.local_addr().unwrap().port();
    // The windows of a test have no network of their own: what they ask for is written down instead.
    let asked = Arc::new(Mutex::new(Vec::new()));
    let log = asked.clone();
    cx.update(|cx| {
        cx.set_http_client(FakeHttpClient::create(move |request| {
            log.lock().unwrap().push(request.uri().to_string());
            async { Err(std::io::Error::other("no network").into()) }
        }));
    });
    let mut app = App::signed_in(&world, &rina, 50_000, cx);
    let picture = format!("![x](http://127.0.0.1:{port}/a.png?q=secret)");
    let text = format!(
        "Lihat {picture} dan [ini](file:///etc/passwd)\n\n{picture}\n\n<img src=\"http://127.0.0.1:{port}/b.png\">"
    );
    world.stack.outside.model.next(Answer::text(&text));
    let id = app.ask("Halo");
    app.paid(&id, &End::Finished);
    app.pass(Duration::from_secs(2));
    assert_eq!(*asked.lock().unwrap(), Vec::<String>::new(), "a window has loaded the picture");
    assert!(trap.accept().is_err(), "the engine has loaded the picture");
    // Both pictures have become a word with their host.
    let places = app.draw(|window, _| {
        window.elements().iter().filter(|e| e.label().is_some_and(|l| l.contains("127.0.0.1"))).count()
    });
    assert!(places >= 2, "{places}");
    assert!(!world.has_tab() && app.cx.opened_url().is_none());
}
