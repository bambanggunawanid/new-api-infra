//! The windows. The only part of the app that knows GPUI, so that another toolkit could take its place.

mod answer;
mod composer;
mod fonts;
mod home;
mod icons;
mod keys;
mod look;
mod mark;
mod notices;
mod panel;
mod parts;
mod question;
mod quick;
mod reader;
mod reading;
mod settings;
mod side;
mod store;
mod syntax;
mod talk;
#[doc(hidden)]
pub mod testing;
mod tiles;
mod welcome;
mod window;

use std::time::Duration;

use blance_common::SharedClock;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, Entity, Global, QuitMode, TitlebarOptions, Window, WindowBounds,
    WindowDecorations, WindowOptions, px, size,
};

use crate::model::{Act, ConversationId, Mint, View};
use crate::shell::{self, Shell, Signal};
use look::Look;
use quick::QuickWindow;
pub use store::Engines;
use store::Hub;
use window::{MainWindow, Quit};

/// The two windows, so that a second call finds the first one again.
#[derive(Default)]
struct Windows {
    main: Option<AnyWindowHandle>,
    quick: Option<AnyWindowHandle>,
}

impl Global for Windows {}

/// Fonts, look and shortcuts: what every window needs before it opens.
fn prepare(cx: &mut App) {
    gpui_kit::init(cx);
    if let Err(error) = fonts::load(cx) {
        // The system's own faces are used then. The app works; it only looks different.
        eprintln!("the fonts of the app could not be loaded: {error}");
    }
    Look::new(false, 100).install(cx);
    cx.set_global(Windows::default());
    window::bind_keys(cx);
}

/// Runs the app until it is closed. `make` gives the part that talks to the system; it is made after the window system
/// has started, because tray and shortcut need that. `hidden`: only the tray is shown at first, if there is one.
pub fn run(
    engines: Engines,
    clock: SharedClock,
    mint: Mint,
    signals: async_channel::Receiver<Signal>,
    hidden: bool,
    make: impl FnOnce() -> Box<dyn Shell> + 'static,
) {
    gpui_kit::application().run(move |cx| {
        prepare(cx);
        cx.set_app_identity(shell::APP_ID, "BlanceAI");
        cx.set_quit_mode(QuitMode::Explicit);
        let hub = Hub::new(engines, clock, mint, make(), cx);
        hub.0.update(cx, |store, cx| store.restyle(cx));
        let leaving = hub.clone();
        cx.on_action(move |_: &Quit, cx| quit(&leaving, cx));
        if hidden && hub.0.read(cx).has_tray() {
            hub.act(Act::Seen(false), cx);
        } else {
            show_main(&hub, cx);
        }
        answer_notices(&hub, cx);
        listen(hub, signals, cx);
    });
}

/// Somebody has pressed a notice of the system: its conversation comes to the front, or Home when it is about money.
fn answer_notices(hub: &Hub, cx: &App) {
    let hub = hub.clone();
    cx.on_system_notification_response(move |response, cx| {
        show_main(&hub, cx);
        let id = ConversationId::new(response.tag.as_ref());
        let known = hub.state(cx).conversations.contains_key(&id);
        hub.act(if known { Act::Open(id) } else { Act::Go(View::Home) }, cx);
    });
}

fn listen(hub: Hub, signals: async_channel::Receiver<Signal>, cx: &App) {
    cx.spawn(async move |cx| {
        while let Ok(signal) = signals.recv().await {
            cx.update(|cx| match signal {
                Signal::Show => show_main(&hub, cx),
                Signal::Quick => toggle_quick(&hub, cx),
                Signal::New => {
                    show_main(&hub, cx);
                    hub.act(Act::New, cx);
                }
                Signal::Quit => quit(&hub, cx),
            });
        }
    })
    .detach();
}

/// Brings the main window to the front, or opens it again after it was closed.
fn show_main(hub: &Hub, cx: &mut App) {
    if let Some(handle) = cx.global::<Windows>().main
        && handle.update(cx, |_, window, _| window.activate_window()).is_ok()
    {
        cx.activate(true);
        return;
    }
    let bounds = Bounds::centered(None, size(px(1180.0), px(860.0)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(720.0), px(520.0))),
        titlebar: Some(TitlebarOptions { title: Some("BlanceAI".into()), ..TitlebarOptions::default() }),
        app_id: Some(shell::APP_ID.to_owned()),
        window_decorations: Some(WindowDecorations::Server),
        ..WindowOptions::default()
    };
    let inside = hub.clone();
    let opening = gpui_kit::open_window(options, cx, move |window, cx| {
        let hub = inside;
        window.on_window_should_close(cx, {
            let hub = hub.clone();
            move |window, cx| {
                close_main(&hub, window, cx);
                false
            }
        });
        cx.new(|cx| MainWindow::new(hub, window, cx))
    });
    cx.spawn(async move |cx| {
        if let Ok((handle, _)) = opening.await {
            cx.update(|cx| cx.global_mut::<Windows>().main = Some(handle));
        }
    })
    .detach();
    hub.act(Act::Seen(true), cx);
}

/// Ends the app. The windows go at once; what was typed is kept first, and the engine gets a moment to finish writing.
fn quit(hub: &Hub, cx: &mut App) {
    const TRY: Duration = Duration::from_millis(40);
    const TRIES: usize = 50;
    if !hub.0.update(cx, |store, cx| store.leave(cx)) {
        return;
    }
    for window in cx.windows() {
        window.update(cx, |_, window, _| window.remove_window()).ok();
    }
    let store = hub.0.clone();
    cx.spawn(async move |cx| {
        for _ in 0..TRIES {
            if cx.update(|cx| store.read(cx).over) {
                break;
            }
            cx.background_executor().timer(TRY).await;
        }
        cx.update(|cx| cx.quit());
    })
    .detach();
}

/// Closes the main window. The app stays only when a tray can bring it back; otherwise it ends as soon as the last
/// answer is written, because the customer pays for that answer.
fn close_main(hub: &Hub, window: &mut Window, cx: &mut App) {
    cx.global_mut::<Windows>().main = None;
    window.remove_window();
    // Nobody looks any more: notices go to the system now, and nothing blinks for nobody.
    hub.act(Act::Seen(false), cx);
    let store = hub.0.read(cx);
    if store.has_tray() {
        return;
    }
    if store.state.running() == 0 {
        quit(hub, cx);
        return;
    }
    let waiting = hub.clone();
    cx.observe(&hub.0, move |store, cx| {
        if store.read(cx).state.running() == 0 && cx.global::<Windows>().main.is_none() {
            quit(&waiting, cx);
        }
    })
    .detach();
}

fn toggle_quick(hub: &Hub, cx: &mut App) {
    let windows = cx.global_mut::<Windows>();
    if let Some(handle) = windows.quick.take()
        && handle.update(cx, |_, window, _| window.remove_window()).is_ok()
    {
        hub.act(Act::QuickHidden, cx);
        return;
    }
    let (hub, options) = (hub.clone(), quick::options(cx));
    let opening = gpui_kit::open_window(options, cx, move |window, cx| -> Entity<QuickWindow> {
        window.set_window_title("BlanceAI, quick question");
        window.activate_window();
        cx.new(|cx| QuickWindow::new(hub, window, cx))
    });
    cx.spawn(async move |cx| {
        if let Ok((handle, _)) = opening.await {
            cx.update(|cx| cx.global_mut::<Windows>().quick = Some(handle));
        }
    })
    .detach();
}
