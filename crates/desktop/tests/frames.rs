//! How long one frame takes while three answers are written at once, and how memory behaves over many answers. Not a
//! test that can fail on a busy machine: it prints numbers. Run it optimised:
//!
//! `cargo test --release --test frames -- [answers]`
//!
//! Measured is the work of the processor: taking the events, laying out and painting. Drawing the pixels is the work of
//! the graphics card, and here there may be none.

use std::sync::Arc;
use std::time::{Duration, Instant};

use blance_desktop::engine::Event;
use blance_desktop::engine::demo::{Demo, sample};
use blance_desktop::model::{Act, Place};
use blance_desktop::ui::testing::Bench;
use gpui_kit::{
    AnyWindowHandle, Bounds, HeadlessAppContext, WindowBounds, WindowOptions, px, size, test::TestWindowExt as _,
};

fn main() {
    let answers: usize = std::env::args().nth(1).and_then(|n| n.parse().ok()).unwrap_or(0);
    let mut cx = HeadlessAppContext::with_platform(
        gpui_kit::platform::current_platform(true).text_system(),
        Arc::new(()),
        gpui_kit::platform::current_headless_renderer,
    );
    let bench = cx.update(|cx| Bench::new(Demo::crowded(sample::moment(), 5_000), cx));
    let inside = bench.clone();
    let opened = cx.update(|cx| {
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds {
                origin: gpui_kit::Point::default(),
                size: size(px(1180.0), px(860.0)),
            })),
            show: false,
            ..WindowOptions::default()
        };
        let task = gpui_kit::open_window(options, cx, move |window, cx| inside.main(window, cx));
        cx.spawn(async move |_| task.await.expect("the window opens").0)
    });
    let start = Instant::now();
    cx.run_until_parked();
    let window = ready(opened);
    frame(&mut cx, window);
    println!("5.000 conversations read and the first frame made in {:.1?}", start.elapsed());

    for _ in 0..3 {
        ask(&bench, &mut cx, "How does an index help in SQL? demo long");
    }
    let mut times = Vec::new();
    while running(&bench, &mut cx) > 0 {
        cx.advance_clock(Duration::from_millis(33));
        let start = Instant::now();
        cx.run_until_parked();
        frame(&mut cx, window);
        times.push(start.elapsed());
    }
    times.sort_unstable();
    let at = |part: usize| times.get(times.len() * part / 100).copied().unwrap_or_default();
    println!(
        "{} frames with three answers: half under {:.1?}, 95 % under {:.1?}, the longest {:.1?}",
        times.len(),
        at(50),
        at(95),
        times.last().copied().unwrap_or_default()
    );
    println!("memory after three answers: {} MB", memory());
    long_answer(&bench, &mut cx, window);

    for n in 1..=answers {
        ask(&bench, &mut cx, "Should the cap be on the key?");
        while running(&bench, &mut cx) > 0 {
            cx.advance_clock(Duration::from_millis(200));
            cx.run_until_parked();
        }
        frame(&mut cx, window);
        if n.is_multiple_of(100) {
            println!("memory after {n} more answers: {} MB", memory());
        }
    }
}

/// The end of an answer of 100 KB must arrive as quickly as the end of a short one.
fn long_answer(bench: &Bench, cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    ask(bench, cx, "Should the cap be on the key?");
    let (conversation, answer) = cx.update(|cx| {
        let c = bench.state(cx).current().expect("it is open");
        (c.id.clone(), c.last_answer().expect("it was asked").id.clone())
    });
    let write = |piece: String, cx: &mut HeadlessAppContext| {
        let start = Instant::now();
        let event = Event::Text { conversation: conversation.clone(), answer: answer.clone(), piece };
        cx.update(|cx| bench.hear(event, cx));
        cx.run_until_parked();
        frame(cx, window);
        start.elapsed()
    };
    let part = "Some **bold** words, `code` and a [link](https://a.example/x) in a paragraph.\n\n- one\n- two\n\n";
    write(part.repeat(1_100), cx);
    let mut times: Vec<Duration> = (0..200).map(|_| write("a few more words ".into(), cx)).collect();
    times.sort_unstable();
    println!("one piece at the end of 100 KB: half under {:.1?}, 95 % under {:.1?}", times[100], times[190]);
}

fn ask(bench: &Bench, cx: &mut HeadlessAppContext, text: &str) {
    cx.update(|cx| {
        bench.act(Act::New, cx);
        bench.act(Act::Type { place: Place::New, text: text.to_owned() }, cx);
        bench.act(Act::Send(Place::New), cx);
    });
    cx.run_until_parked();
}

fn running(bench: &Bench, cx: &mut HeadlessAppContext) -> usize {
    cx.update(|cx| bench.state(cx).running())
}

fn frame(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    cx.update_window(window, |_, window, cx| window.render_frame(cx)).expect("the window draws");
}

fn memory() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let line = status.lines().find(|l| l.starts_with("VmRSS")).unwrap_or_default();
    line.split_whitespace().nth(1).and_then(|n| n.parse::<u64>().ok()).unwrap_or(0) / 1024
}

fn ready(task: gpui_kit::Task<AnyWindowHandle>) -> AnyWindowHandle {
    let mut task = std::pin::pin!(task);
    match task.as_mut().poll(&mut std::task::Context::from_waker(std::task::Waker::noop())) {
        std::task::Poll::Ready(handle) => handle,
        std::task::Poll::Pending => panic!("the window has not opened"),
    }
}
