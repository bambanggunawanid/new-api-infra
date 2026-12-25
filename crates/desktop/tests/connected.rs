//! Pictures of the app in front of the real server, at twice the size. They go to the folder in `PICTURES`, or to a
//! temporary one, as `connected-<name>.png`.
//!
//! One story: somebody signs in, asks, stops, reaches what a balance allows, makes a key, loses the connection, and is
//! removed on the website. Every number in the pictures comes from the server.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "it ends where something is wrong")]

mod world;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use blance_desktop::model::{Act, ConversationId, Notice, Place, Session, State, View};
use blance_desktop::ui::testing::Bench;
use blance_money::Micros;
use blance_shapes::CapPeriod;
use blance_testkit::{Answer, Gate};
use gpui_kit::{
    AnyWindowHandle, AssetSource, Bounds, HeadlessAppContext, Result, SharedString, WindowBounds, WindowOptions, px,
    size, test::TestWindowExt as _,
};
use world::{LONG, World};

struct NoAssets;

impl AssetSource for NoAssets {
    fn load(&self, _: &str) -> Result<Option<std::borrow::Cow<'static, [u8]>>> {
        Ok(None)
    }
    fn list(&self, _: &str) -> Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}

const ANSWER: &str = "An index is a second, sorted copy of a few columns. The database finds a row there in a few steps instead of reading the whole table.\n\n## When it helps\n\n- **Filters** on a column with many different values\n- **Joins** on that column\n- **Sorting**, because the index is sorted already\n\n```sql\nCREATE INDEX payments_customer ON payments (customer_id, created_at);\n```\n\n| Query | Without | With |\n|---|---:|---:|\n| One customer | 412 ms | 0,3 ms |\n| Whole table | 380 ms | 380 ms |\n\nEvery index costs a little when you write, so make only those that a query needs.";

struct Camera {
    cx: HeadlessAppContext,
    window: AnyWindowHandle,
    bench: Bench,
    folder: PathBuf,
}

impl Camera {
    fn new(world: &World, folder: PathBuf) -> Self {
        let mut cx = HeadlessAppContext::with_platform(
            gpui_kit::platform::current_platform(true).text_system(),
            Arc::new(NoAssets),
            gpui_kit::platform::current_headless_renderer,
        );
        cx.allow_parking();
        let setup = world.setup();
        let bench = cx.update(|cx| Bench::real(setup, cx));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds {
                origin: gpui_kit::Point::default(),
                size: size(px(1180.0), px(860.0)),
            })),
            focus: true,
            show: false,
            ..WindowOptions::default()
        };
        let inside = bench.clone();
        let opened = cx.update(|cx| {
            let task = gpui_kit::open_window(options, cx, move |window, cx| inside.main(window, cx));
            cx.spawn(async move |_| task.await.expect("the window opens").0)
        });
        cx.run_until_parked();
        let mut opened = std::pin::pin!(opened);
        let std::task::Poll::Ready(window) =
            opened.as_mut().poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
        else {
            panic!("the window has not opened")
        };
        Self { cx, window, bench, folder }
    }

    fn frame(&mut self) {
        self.cx.run_until_parked();
        self.cx.update_window(self.window, |_, window, cx| window.render_frame(cx)).expect("the window draws");
        self.cx.run_until_parked();
    }

    fn state<R>(&mut self, read: impl FnOnce(&State) -> R) -> R {
        let bench = self.bench.clone();
        self.cx.update(|cx| read(bench.state(cx)))
    }

    #[track_caller]
    fn until(&mut self, what: &str, is: impl Fn(&State) -> bool) {
        let end = Instant::now() + LONG;
        loop {
            self.frame();
            if self.state(&is) {
                return;
            }
            assert!(Instant::now() < end, "this did not happen: {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn act(&mut self, act: Act) {
        let bench = self.bench.clone();
        self.cx.update(|cx| bench.act(act, cx));
        self.frame();
    }

    fn pass(&mut self, millis: u64) {
        for _ in 0..millis / 50 {
            self.cx.advance_clock(Duration::from_millis(50));
            self.cx.run_until_parked();
        }
        self.frame();
    }

    fn dress(&mut self, dark: bool) {
        let bench = self.bench.clone();
        self.cx.update(|cx| bench.dress(dark, 100, cx));
    }

    fn take(&mut self, name: &str) {
        for _ in 0..3 {
            self.cx.advance_clock(Duration::from_millis(20));
            self.frame();
        }
        let image = self.cx.capture_screenshot(self.window).expect("the renderer without a display works");
        assert_eq!((image.width(), image.height()), (2360, 1720));
        image.save(self.folder.join(format!("connected-{name}.png"))).expect("the picture is written");
        println!("connected-{name}");
    }

    fn ask(&mut self, question: &str) -> ConversationId {
        self.act(Act::New);
        self.act(Act::Type { place: Place::New, text: question.into() });
        self.act(Act::Send(Place::New));
        self.state(|s| s.open.clone()).expect("the question was sent")
    }

    fn paid(&mut self, id: &ConversationId) {
        self.until("the answer with its cost", |s| {
            s.conversations[id].last_answer().and_then(|m| m.answer()).is_some_and(|a| a.cost().is_some())
        });
    }
}

fn main() {
    let folder =
        std::env::var_os("PICTURES").map_or_else(|| std::env::temp_dir().join("blance-pictures"), PathBuf::from);
    std::fs::create_dir_all(&folder).expect("a folder for the pictures");
    let world = World::new();
    let rina = world.customer("rina");
    let model = &world.stack.outside.model;
    let mut camera = Camera::new(&world, folder);
    camera.until("nobody is signed in", |s| s.account.session == Session::SignedOut);
    camera.take("welcome");
    camera.act(Act::SignIn { device: true });
    camera.until("a code", |s| s.account.sign_in.is_some());
    camera.take("code");
    camera.act(Act::CancelSignIn);
    camera.act(Act::SignIn { device: false });
    let end = Instant::now() + LONG;
    while !world.has_tab() {
        assert!(Instant::now() < end, "the browser did not open");
        camera.frame();
    }
    camera.until("it waits", |s| s.account.sign_in.is_some());
    camera.take("browser");
    world.allow(&rina, 60_000);
    camera.until("signed in", |s| {
        s.account.floor.is_some() && s.account.balance.is_some() && !s.account.models.is_empty()
    });
    camera.take("signed-in");

    model.next(Answer::text(ANSWER));
    let first = camera.ask("How does an index help in SQL?");
    camera.paid(&first);
    camera.pass(6_000);
    camera.take("chat");
    camera.dress(true);
    camera.take("chat-dark");
    camera.dress(false);
    for question in ["Translate this sentence into Indonesian", "Name three books about databases"] {
        model.next(Answer::long(3_000));
        let id = camera.ask(question);
        camera.paid(&id);
    }

    let gate = Gate::new();
    model.next(Answer::text(ANSWER).gate_after(60, &gate));
    let id = camera.ask("Explain a covering index");
    world.wait(gate.reached());
    camera.until("words", |s| {
        s.conversations[&id]
            .last_answer()
            .and_then(|m| m.answer())
            .is_some_and(|a| !a.text().is_empty() && a.held.is_some())
    });
    camera.pass(100);
    camera.take("writing");
    camera.act(Act::Stop(id.clone()));
    camera.paid(&id);
    camera.pass(5_000);
    camera.take("stopped");
    gate.open();

    let own = camera.state(|s| s.account.own_key).expect("the key of the app");
    camera.act(Act::SetCap { key: own, cap: Micros::rupiah(40_000) });
    camera.until("the smaller cap", |s| s.account.key(own).is_some_and(|k| k.cap_idr_micro == Micros::rupiah(40_000)));
    camera.act(Act::Go(View::Keys));
    camera.act(Act::MakeKey { name: "nightly".into(), cap: Micros::rupiah(15_000), period: CapPeriod::Month });
    camera.until("the new key", |s| s.account.usable.len() == 2);
    camera.take("new-key");
    let secret = camera.state(|s| s.notice(|n| matches!(n, Notice::KeySecret { .. })).cloned()).expect("the secret");
    camera.act(Act::Dismiss(secret));
    camera.pass(1_000);
    camera.act(Act::Go(View::Home));
    camera.until("the requests", |s| s.account.requests.len() >= 4);
    camera.pass(1_000);
    camera.take("home");
    camera.dress(true);
    camera.take("home-dark");
    camera.dress(false);

    camera.act(Act::Open(first.clone()));
    world.cable.pull_out();
    camera.until("it is offline", |s| !s.online);
    camera
        .cx
        .update_window(camera.window, |_, window, cx| window.input("And for two columns?", cx))
        .expect("it is typed");
    camera.take("offline");
    world.plug_in();
    camera.until("it is online", |s| s.online);
    let device = world.word("SELECT public_id FROM devices WHERE ended_at IS NULL");
    let mut visitor = world.stack.visitor();
    world.wait(async {
        visitor.sign_in(&rina).await;
        visitor.get(&format!("/app/account/devices/{device}/remove")).await;
        visitor.send(&format!("/app/account/devices/{device}/remove"), &[]).await.leads_to();
    });
    camera.until("it is signed out", |s| s.account.session == Session::Ended);
    camera.take("signed-out");
    assert!(model.refused().is_empty(), "{:?}", model.refused());
}
