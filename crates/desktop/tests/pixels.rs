//! Pictures of the app without a display, at twice the size. They go to the folder in `PICTURES`, or to a temporary one;
//! `PICTURES_ONLY=chat` draws only those whose name begins so.
//!
//! The test part checks what a person would see at once: a picture of the right size that is not empty, with gold in it
//! where money is shown. Twelve of them are also compared with small pictures that somebody has looked at and approved,
//! in `tests/approved`. After a change that is meant, look at the large ones and run it again with `APPROVE=1`.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use blance_desktop::engine::Event;
use blance_desktop::engine::demo::{Demo, sample};
use blance_desktop::model::{Act, ConversationId, Overlay, Place, View};
use blance_desktop::ui::testing::Bench;
use gpui_kit::{
    AnyWindowHandle, App, AssetSource, Bounds, HeadlessAppContext, Result, SharedString, WindowBounds, WindowOptions,
    px, size, test::TestWindowExt as _,
};

struct NoAssets;

impl AssetSource for NoAssets {
    fn load(&self, _: &str) -> Result<Option<std::borrow::Cow<'static, [u8]>>> {
        Ok(None)
    }
    fn list(&self, _: &str) -> Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}

/// What happens before a picture is taken: something to do, then time that passes.
type Step = (Doing, u64);

enum Doing {
    App(Box<dyn Fn(&Bench, &mut App)>),
    /// Real key presses into the field that has the focus.
    Type(&'static str),
}

struct Scene {
    name: &'static str,
    dark: bool,
    text: u16,
    size: (f32, f32),
    first_start: bool,
    quick: bool,
    steps: Vec<Step>,
}

fn act(act: Act) -> Step {
    (Doing::App(Box::new(move |bench, cx| bench.act(act.clone(), cx))), 400)
}

fn wait(step: Step, millis: u64) -> Step {
    (step.0, millis)
}

fn open(id: &str) -> Step {
    act(Act::Open(ConversationId::new(id)))
}

fn typed(text: &'static str) -> Step {
    (Doing::Type(text), 900)
}

fn say(text: &str) -> [Step; 2] {
    let text = text.to_owned();
    [act(Act::Type { place: Place::New, text }), act(Act::Send(Place::New))]
}

fn scene(name: &'static str, dark: bool, steps: Vec<Step>) -> Scene {
    Scene { name, dark, text: 100, size: (1180.0, 860.0), first_start: false, quick: false, steps }
}

fn scenes() -> Vec<Scene> {
    let go = |view| vec![act(Act::Go(view))];
    let large = |scene: Scene| Scene { text: 150, ..scene };
    let ask = |text: &str, after: u64| {
        let [typed, sent] = say(text);
        vec![typed, wait(sent, after)]
    };
    let mut all = vec![
        scene("chat-light", false, vec![open("retry")]),
        scene("chat-dark", true, vec![open("retry")]),
        large(scene("chat-light-150", false, vec![open("retry")])),
        large(scene("chat-dark-150", true, vec![open("retry")])),
        scene("home-light", false, go(View::Home)),
        scene("home-dark", true, go(View::Home)),
        large(scene("home-light-150", false, go(View::Home))),
        scene("keys-light", false, go(View::Keys)),
        scene("keys-dark", true, go(View::Keys)),
        large(scene("keys-light-150", false, go(View::Keys))),
        scene("settings-light", false, go(View::Settings)),
        scene("settings-dark", true, go(View::Settings)),
    ];
    all.extend([
        scene("empty-light", false, vec![act(Act::New)]),
        scene("empty-dark", true, vec![act(Act::New), typed("How do I size a queue for payment events?")]),
        scene("writing-light", false, ask("How does an index help in SQL?", 2_600)),
        scene("writing-dark", true, ask("How does an index help in SQL?", 2_600)),
        scene("hard-balance-light", false, ask("demo balance", 900)),
        scene("hard-cap-dark", true, ask("demo cap", 900)),
        scene("hard-broken-light", false, ask("demo broken webhook", 7_000)),
        scene("hard-busy-light", false, ask("demo busy", 900)),
        scene("hard-cut-dark", true, vec![open("tax")]),
        scene(
            "hard-offline-light",
            false,
            vec![open("cohort"), hear(Event::Online(false)), typed("And for weekly cohorts?")],
        ),
        scene(
            "hard-signed-out-dark",
            true,
            vec![open("lease"), hear(Event::Session(blance_desktop::model::Session::Ended))],
        ),
        scene(
            "notices-light",
            false,
            vec![
                open("lease"),
                hear(Event::KeyMade {
                    key: Box::new(sample::keys(sample::moment()).remove(0)),
                    secret: "sk-blc-9Xw4demoOnlyNotARealKeyQe7T".into(),
                }),
                act(Act::Delete(ConversationId::new("invoice"))),
            ],
        ),
        scene("search-light", false, vec![act(Act::Show(Overlay::Palette))]),
        scene("search-dark", true, vec![open("retry"), act(Act::Show(Overlay::Palette)), typed("idempotent")]),
        scene(
            "models-light",
            false,
            vec![open("retry"), act(Act::Show(Overlay::Models(Place::Conversation(ConversationId::new("retry")))))],
        ),
        scene("shortcuts-dark", true, vec![act(Act::Show(Overlay::Shortcuts))]),
        scene("new-key-light", false, vec![act(Act::Go(View::Keys)), act(Act::Show(Overlay::NewKey))]),
        scene("preset-dark", true, vec![act(Act::Show(Overlay::Preset(sample::presets().remove(0))))]),
        scene(
            "key-open-light",
            false,
            vec![act(Act::Go(View::Keys)), act(Act::OpenKey(Some(sample::keys(sample::moment())[2].id)))],
        ),
        scene("key-open-dark", true, vec![act(Act::Go(View::Keys)), act(Act::OpenKey(Some(sample::own_key())))]),
        scene("find-light", false, vec![open("retry"), act(Act::Find(Some(String::new()))), typed("event")]),
        scene(
            "edit-light",
            false,
            vec![open("cohort"), act(Act::EditLast(Place::Conversation(ConversationId::new("cohort"))))],
        ),
        Scene { size: (820.0, 700.0), ..scene("narrow-light", false, vec![open("retry")]) },
        Scene { size: (1720.0, 1000.0), ..scene("wide-home-light", false, go(View::Home)) },
        Scene { size: (1720.0, 1000.0), ..scene("wide-keys-dark", true, go(View::Keys)) },
        Scene { first_start: true, ..scene("welcome-light", false, vec![]) },
        Scene { first_start: true, ..scene("welcome-dark", true, vec![act(Act::SignIn { device: true })]) },
        Scene {
            quick: true,
            size: (680.0, 172.0),
            ..scene("quick-light", false, vec![typed("Retry policy for webhooks?")])
        },
        Scene {
            quick: true,
            size: (680.0, 480.0),
            ..scene(
                "quick-answer-dark",
                true,
                vec![
                    act(Act::Type { place: Place::Quick, text: "Should the cap be on the key?".into() }),
                    wait(act(Act::Send(Place::Quick)), 5_000),
                ],
            )
        },
        scene(
            "indonesian-light",
            false,
            vec![
                (
                    Doing::App(Box::new(|bench, cx| {
                        let mut settings = bench.state(cx).settings.clone();
                        settings.language = blance_desktop::model::Lang::Id;
                        bench.act(Act::Set(settings), cx);
                    })),
                    100,
                ),
                act(Act::Go(View::Home)),
            ],
        ),
    ]);
    all.extend(more_scenes());
    all
}

/// The moments that a first round of pictures did not show: a new customer, large amounts, long words, small windows.
fn more_scenes() -> Vec<Scene> {
    let large = |scene: Scene| Scene { text: 150, ..scene };
    let ask = |text: &str, after: u64| {
        let [typed, sent] = say(text);
        vec![typed, wait(sent, after)]
    };
    let home = |mut steps: Vec<Step>| {
        steps.insert(0, act(Act::Go(View::Home)));
        steps
    };
    let tall = |scene: Scene| Scene { size: (1180.0, 1360.0), ..scene };
    let menu = Overlay::Actions(ConversationId::new("retry"));
    vec![
        scene("home-empty-light", false, home(nothing())),
        scene("home-empty-dark", true, home(nothing())),
        scene("home-rich-light", false, home(rich())),
        Scene { size: (1720.0, 1000.0), ..scene("wide-home-dark", true, vec![act(Act::Go(View::Home))]) },
        Scene { size: (820.0, 700.0), ..scene("narrow-home-dark", true, vec![act(Act::Go(View::Home))]) },
        scene("keys-rich-dark", true, {
            let mut steps = rich();
            steps.insert(0, act(Act::Go(View::Keys)));
            steps
        }),
        scene("short-light", false, {
            let mut steps = nothing();
            steps.insert(0, act(Act::New));
            steps.push(typed("Can you help me with a letter?"));
            steps
        }),
        tall(scene(
            "read-light",
            false,
            vec![talk("lease", "How do we split the orders table?", READING), open("lease")],
        )),
        tall(scene(
            "read-dark",
            true,
            vec![talk("lease", "How do we split the orders table?", READING), open("lease")],
        )),
        large(scene("read-light-150", false, vec![talk("lease", "Why?", READING), open("lease")])),
        scene("question-light", false, vec![talk("lease", PASTED, "Because of the zone."), open("lease")]),
        scene("question-dark", true, vec![talk("lease", PASTED, "Because of the zone."), open("lease")]),
        scene("settle-1-light", false, ask("Should the cap be on the key?", 1_500)),
        scene("settle-2-light", false, ask("Should the cap be on the key?", 1_700)),
        scene("settle-3-light", false, ask("Should the cap be on the key?", 1_900)),
        scene("menu-dark", true, vec![open("retry"), act(Act::Show(menu))]),
        large(Scene { size: (720.0, 520.0), ..scene("small-light-150", false, vec![open("retry")]) }),
        large(Scene { size: (720.0, 520.0), ..scene("small-new-dark-150", true, vec![act(Act::New)]) }),
        Scene { size: (720.0, 520.0), ..scene("small-light", false, vec![open("retry")]) },
        large(Scene { size: (720.0, 520.0), first_start: true, ..scene("small-welcome-light-150", false, vec![]) }),
        Scene {
            first_start: true,
            ..scene("first-light", false, vec![wait(act(Act::SignIn { device: false }), 4_000)])
        },
        Scene {
            quick: true,
            size: (680.0, 480.0),
            ..scene(
                "quick-models-light",
                false,
                vec![
                    act(Act::Type { place: Place::Quick, text: "Should the cap be on the key?".into() }),
                    act(Act::Show(Overlay::Models(Place::Quick))),
                ],
            )
        },
        scene("move-light", false, vec![act(Act::Go(View::Settings)), act(Act::Show(Overlay::MoveHistory))]),
    ]
}

/// An answer with everything Markdown has, for the eye.
const READING: &str = r#"# Split the orders table by month

Yes, split it, and do it **by month**. A table of 40 million rows is not large for Postgres, but your nightly report reads all of it, and that is the real cost. See the [documentation on partitioning](https://www.postgresql.org/docs/current/ddl-partitioning.html) for every detail; `ATTACH PARTITION` and `pg_partman` are the names to remember.

## What changes

1. New rows go to the partition of their month.
   - The key of the table must hold `created_at`.
   - A unique index on `order_id` alone is no longer possible.
2. Old months can be taken away in one step.

### A wide comparison

| Way | Rows read each night | Time to delete a month | Locks taken while it runs | Extra disk while it is copied |
|:--|--:|--:|:--|--:|
| One table, as now | 40.112.904 | 38 min | row locks, the table stays usable | 0 GB |
| Partitions by month | 1.204.311 | 0,2 s | a short exclusive lock at the switch, then none | 61 GB |

```sql
CREATE TABLE orders_new (LIKE orders INCLUDING DEFAULTS INCLUDING CONSTRAINTS) PARTITION BY RANGE (created_at);
INSERT INTO orders_new SELECT * FROM orders WHERE created_at >= date_trunc('month', now());
```

```
postgres=# \d+ orders
```

> **Careful.** Take a backup first, and test it on a copy.

See ![a chart](https://pictures.example/chart.png) for the sizes. One last thing: do it on Monday morning.
"#;

/// What people really paste.
const PASTED: &str = "Please check this function and tell me why the result is wrong for customers who pay twice on the \
same day:\n\nfn total(rows: &[Row]) -> i64 {\n    let mut sum = 0;\n    for r in rows {\n        if r.paid { sum += r.amount; }\n    }\n    sum\n}\n\nWe use \
Postgres 17 and the table has about 40 million rows. Every night a report reads all of it, and in the morning the numbers of the report are not those of the dashboard. What should we change first?\n\nThe report runs at 00:10, the dashboard shows the day in Jakarta, and the server lives in UTC.";

/// One question with its answer in a conversation of the sample.
fn talk(id: &str, question: &str, answer: &str) -> Step {
    use blance_desktop::model::{Answer, End, Message, MessageId, Receipt, Said};
    let (first, second) = (MessageId::new(format!("{id}-seen-question")), MessageId::new(format!("{id}-seen-answer")));
    let (cost, at) = (Some(blance_money::Micros::rupiah(12_480)), sample::moment());
    let receipt = Receipt { request: "req_Seen0001".into(), cost, input: 181_000, output: 4_120, millis: 64_000 };
    let said = Answer::from_history("claude-sonnet-5-6", answer, End::Finished, Some(receipt));
    let messages = vec![
        Message {
            id: first.clone(),
            parent: None,
            at,
            said: Said::Question { text: question.into(), files: Vec::new() },
        },
        Message { id: second, parent: Some(first), at, said: Said::Answer(said) },
    ];
    hear(Event::Loaded { conversation: ConversationId::new(id), messages, read_only: false })
}

/// An account without any money.
fn nothing() -> Vec<Step> {
    use blance_money::Micros;
    let mut floor = sample::floor();
    (floor.held_idr_micro, floor.free_idr_micro) = (Micros::ZERO, Micros::ZERO);
    (floor.before_idr_micro, floor.opening_idr_micro) = (Micros::ZERO, Micros::ZERO);
    floor.days.clear();
    vec![
        hear(Event::Floor(Box::new(floor))),
        hear(Event::Balance(blance_shapes::Balance::default())),
        hear(Event::Requests(Vec::new())),
    ]
}

/// The largest amounts and the longest names there can be.
fn rich() -> Vec<Step> {
    use blance_money::Micros;
    let (most, free) = (Micros::rupiah(999_999_999), Micros::rupiah(999_913_999));
    let mut floor = sample::floor();
    (floor.held_idr_micro, floor.free_idr_micro) = (Micros::rupiah(86_000), free);
    floor.lasts_until = Some(floor.now.plus(Duration::from_secs(86_400 * 300)));
    let mut keys = sample::keys(sample::moment());
    for (n, key) in keys.iter_mut().enumerate().take(3) {
        key.name = format!("nightly-translation-of-all-product-descriptions-v{n}");
        (key.cap_idr_micro, key.left_idr_micro) = (most, Micros::rupiah(876_543_210));
        key.spent_idr_micro = Micros::rupiah(123_456_789);
    }
    for (floor, key) in floor.keys.iter_mut().zip(&keys) {
        floor.name.clone_from(&key.name);
    }
    let balance = blance_shapes::Balance {
        balance_idr_micro: most,
        held_idr_micro: Micros::rupiah(86_000),
        free_idr_micro: free,
        running_requests: 2,
    };
    let own = Some(sample::own_key());
    vec![
        hear(Event::Floor(Box::new(floor))),
        hear(Event::Balance(balance)),
        hear(Event::Keys { keys, own, usable: vec![sample::own_key()] }),
    ]
}

/// Something the engine says that the demo has no words for.
fn hear(event: Event) -> Step {
    (Doing::App(Box::new(move |bench, cx| bench.hear(event.clone(), cx))), 200)
}

fn main() {
    let folder =
        std::env::var_os("PICTURES").map_or_else(|| std::env::temp_dir().join("blance-pictures"), PathBuf::from);
    std::fs::create_dir_all(&folder).expect("a folder for the pictures");
    let only = std::env::var("PICTURES_ONLY").unwrap_or_default();
    let mut changed = Vec::new();
    let wanted: Vec<&str> = only.split(',').filter(|w| !w.is_empty()).collect();
    for scene in scenes().into_iter().filter(|s| wanted.is_empty() || wanted.iter().any(|w| s.name.starts_with(w))) {
        let image = draw(&scene);
        let (wide, high) = (image.width(), image.height());
        assert_eq!((wide as f32, high as f32), (scene.size.0 * 2.0, scene.size.1 * 2.0), "{}", scene.name);
        let gold = image.pixels().filter(|p| p.0[..3] == [0xFF, 0xB8, 0x1C]).count();
        // A panel lays a veil over the gold; everywhere else money is in sight.
        let shows_money = ["chat", "home", "keys", "settings"].iter().any(|n| scene.name.starts_with(n));
        assert!(gold > 1_000 || !shows_money, "{}: {gold} pixels of gold", scene.name);
        image.save(folder.join(format!("{}.png", scene.name))).expect("the picture is written");
        let off = if APPROVED.contains(&scene.name) { compare(&image, scene.name) } else { 0.0 };
        println!("{}: {wide} x {high}, {off:.2} % changed", scene.name);
        if off > MOST_CHANGED {
            changed.push(scene.name);
        }
    }
    assert!(changed.is_empty(), "these look different from what was approved: {changed:?}, see {}", folder.display());
}

const APPROVED: [&str; 12] = [
    "chat-light",
    "chat-dark",
    "chat-light-150",
    "chat-dark-150",
    "home-light",
    "home-dark",
    "home-light-150",
    "keys-light",
    "keys-dark",
    "keys-light-150",
    "settings-light",
    "settings-dark",
];
/// One pixel of an approved picture is the mean of so many on each side. The edges of letters, which every graphics
/// driver draws a little differently, disappear in it.
const SMALLER: u32 = 8;
/// How far a colour may be away in such a pixel, of 255.
const SAME: u8 = 24;
/// So many of a hundred small pixels may differ. A line of text that is not there is about 0.3.
const MOST_CHANGED: f64 = 0.1;

/// How many of a hundred small pixels look different from the approved picture.
fn compare(image: &image::RgbaImage, name: &str) -> f64 {
    let (wide, high) = (image.width() / SMALLER, image.height() / SMALLER);
    let small = image::RgbImage::from_fn(wide, high, |x, y| {
        let mut sum = [0u32; 3];
        for at in 0..SMALLER * SMALLER {
            let pixel = image.get_pixel(x * SMALLER + at % SMALLER, y * SMALLER + at / SMALLER);
            sum.iter_mut().zip(pixel.0).for_each(|(sum, value)| *sum += u32::from(value));
        }
        image::Rgb(sum.map(|sum| u8::try_from(sum / (SMALLER * SMALLER)).expect("a mean of colours")))
    });
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/approved").join(format!("{name}.png"));
    if std::env::var_os("APPROVE").is_some() {
        small.save(&path).expect("the approved picture is written");
        return 0.0;
    }
    let approved = image::open(&path).expect("somebody has approved it").to_rgb8();
    if approved.dimensions() != small.dimensions() {
        return 100.0;
    }
    let differs = |(a, b): (&image::Rgb<u8>, &image::Rgb<u8>)| a.0.iter().zip(b.0).any(|(a, b)| a.abs_diff(b) > SAME);
    let count = approved.pixels().zip(small.pixels()).filter(|pair| differs(*pair)).count();
    100.0 * count as f64 / f64::from(wide * high)
}

fn draw(scene: &Scene) -> image::RgbaImage {
    let mut cx = HeadlessAppContext::with_platform(
        gpui_kit::platform::current_platform(true).text_system(),
        Arc::new(NoAssets),
        gpui_kit::platform::current_headless_renderer,
    );
    let demo = if scene.first_start { Demo::first_start(sample::moment()) } else { Demo::new(sample::moment()) };
    let bench = cx.update(|cx| Bench::new(demo, cx));
    cx.run_until_parked();
    cx.update(|cx| bench.dress(scene.dark, scene.text, cx));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin: gpui_kit::Point::default(),
            size: size(px(scene.size.0), px(scene.size.1)),
        })),
        focus: true,
        show: false,
        ..WindowOptions::default()
    };
    let opened = cx.update(|cx| {
        let bench = bench.clone();
        if scene.quick {
            let task = gpui_kit::open_window(options, cx, move |window, cx| bench.quick(window, cx));
            cx.spawn(async move |_| task.await.expect("the window opens").0)
        } else {
            let task = gpui_kit::open_window(options, cx, move |window, cx| bench.main(window, cx));
            cx.spawn(async move |_| task.await.expect("the window opens").0)
        }
    });
    cx.run_until_parked();
    let window = ready(opened);
    let frame = |cx: &mut HeadlessAppContext| {
        cx.update_window(window, |_, window, cx| window.render_frame(cx)).expect("the window draws");
        cx.run_until_parked();
    };
    frame(&mut cx);
    for (step, millis) in &scene.steps {
        match step {
            Doing::App(step) => cx.update(|cx| step(&bench, cx)),
            Doing::Type(text) => cx.update_window(window, |_, window, cx| window.input(text, cx)).expect("it is typed"),
        }
        cx.run_until_parked();
        for _ in 0..millis / 50 {
            cx.advance_clock(Duration::from_millis(50));
            cx.run_until_parked();
        }
        frame(&mut cx);
    }
    // Hints of the toolkit and the caret settle in the last frames.
    for _ in 0..3 {
        cx.advance_clock(Duration::from_millis(20));
        frame(&mut cx);
    }
    cx.capture_screenshot(window).expect("the renderer without a display works")
}

fn ready(task: gpui_kit::Task<AnyWindowHandle>) -> AnyWindowHandle {
    let mut task = std::pin::pin!(task);
    match task.as_mut().poll(&mut std::task::Context::from_waker(std::task::Waker::noop())) {
        std::task::Poll::Ready(handle) => handle,
        std::task::Poll::Pending => panic!("the window has not opened"),
    }
}
