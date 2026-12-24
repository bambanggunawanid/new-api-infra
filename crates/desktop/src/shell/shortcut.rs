use async_channel::Sender;
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

use super::{QUICK_KEYS, Signal};

/// The shortcut that opens the quick window from any program.
///
/// Windows, macOS and X11 register it directly (tried on X11). Wayland has no such call for programs: there the
/// desktop's portal is asked, which shows its own question to the customer (written after its documentation, not run
/// against a desktop yet).
pub struct Shortcut {
    signals: Sender<Signal>,
    /// Made once and kept: a second one could find the shortcut still taken by the first.
    manager: Option<GlobalHotKeyManager>,
    held: Held,
}

enum Held {
    Nothing,
    System(HotKey),
    #[cfg(target_os = "linux")]
    Portal {
        _portal: portal::Portal,
    },
}

impl Shortcut {
    pub fn new(signals: Sender<Signal>) -> Self {
        Self { signals, manager: None, held: Held::Nothing }
    }

    /// Switches it on or off. `false`: the system or another program does not allow it.
    pub fn set(&mut self, on: bool) -> bool {
        match (on, std::mem::replace(&mut self.held, Held::Nothing)) {
            (true, Held::Nothing) => match self.hold() {
                Some(held) => {
                    self.held = held;
                    true
                }
                None => false,
            },
            (true, held) => {
                self.held = held;
                true
            }
            (false, held) => {
                if let (Held::System(key), Some(manager)) = (held, &self.manager) {
                    manager.unregister(key).ok();
                }
                true
            }
        }
    }

    fn hold(&mut self) -> Option<Held> {
        #[cfg(target_os = "linux")]
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            return portal::Portal::new(self.signals.clone()).map(|portal| Held::Portal { _portal: portal });
        }
        let key: HotKey = QUICK_KEYS.parse().ok()?;
        if self.manager.is_none() {
            self.manager = GlobalHotKeyManager::new().ok();
            let signals = self.signals.clone();
            GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
                if event.state == HotKeyState::Pressed {
                    // Full means that the window has not even answered the last press.
                    signals.try_send(Signal::Quick).ok();
                }
            }));
        }
        self.manager.as_ref()?.register(key).ok()?;
        Some(Held::System(key))
    }
}

#[cfg(target_os = "linux")]
mod portal {
    use ashpd::desktop::global_shortcuts::{BindShortcutsOptions, GlobalShortcuts, NewShortcut};
    use async_channel::Sender;
    use futures_util::StreamExt as _;

    use super::super::Signal;

    const NAME: &str = "quick-window";

    /// The shortcut as the desktop holds it. It ends with this value: the thread notices that nobody listens.
    pub struct Portal {
        _alive: Sender<()>,
    }

    impl Portal {
        /// Asks on a thread of its own, because the customer may take a while to answer the desktop's question.
        pub fn new(signals: Sender<Signal>) -> Option<Self> {
            let (alive, ended) = async_channel::bounded::<()>(1);
            std::thread::Builder::new()
                .name("shortcut".to_owned())
                .spawn(move || {
                    let Ok(runtime) = tokio::runtime::Builder::new_current_thread().build() else { return };
                    runtime.block_on(async {
                        let listening = std::pin::pin!(listen(signals));
                        let ended = std::pin::pin!(ended.recv());
                        futures_util::future::select(listening, ended).await;
                    });
                })
                .ok()?;
            Some(Self { _alive: alive })
        }
    }

    async fn listen(signals: Sender<Signal>) -> Result<(), ashpd::Error> {
        let portal = GlobalShortcuts::new().await?;
        let session = portal.create_session(Default::default()).await?;
        let wanted = NewShortcut::new(NAME, "Ask a quick question").preferred_trigger("CTRL+SHIFT+space");
        portal.bind_shortcuts(&session, &[wanted], None, BindShortcutsOptions::default()).await?.response()?;
        let mut pressed = portal.receive_activated().await?;
        while let Some(press) = pressed.next().await {
            if press.shortcut_id() == NAME {
                signals.try_send(Signal::Quick).ok();
            }
        }
        Ok(())
    }
}
