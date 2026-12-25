use async_channel::Sender;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use super::{Signal, TrayFacts};
use crate::model::Lang;

/// The sign in the tray, with the balance and the few things that are wanted without the window.
///
/// Linux: over D-Bus, without GTK (tried). macOS and Windows: the same crate, not run yet.
pub struct Tray {
    icon: TrayIcon,
    balance: MenuItem,
    show: MenuItem,
    new: MenuItem,
    quit: MenuItem,
}

impl Tray {
    /// `None` when no tray answers, as on GNOME without its extension.
    pub fn new(signals: Sender<Signal>) -> Option<Self> {
        let item = |id: &str, on: bool| MenuItem::with_id(id, "", on, None);
        let (balance, show, new, quit) =
            (item("balance", false), item("show", true), item("new", true), item("quit", true));
        let menu = Menu::new();
        menu.append_items(&[
            &balance,
            &PredefinedMenuItem::separator(),
            &show,
            &new,
            &PredefinedMenuItem::separator(),
            &quit,
        ])
        .ok()?;
        let picture = Icon::from_rgba(picture(), SIDE, SIDE).ok()?;
        let icon = TrayIconBuilder::new()
            .with_tooltip("BlanceAI")
            .with_icon(picture)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()
            .ok()?;
        let chosen = signals.clone();
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event: MenuEvent| {
            let signal = match event.id().0.as_str() {
                "show" => Signal::Show,
                "new" => Signal::New,
                "quit" => Signal::Quit,
                _ => return,
            };
            chosen.try_send(signal).ok();
        })));
        TrayIconEvent::set_event_handler(Some(move |event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                signals.try_send(Signal::Show).ok();
            }
        }));
        let mut tray = Self { icon, balance, show, new, quit };
        tray.show(&TrayFacts::default());
        Some(tray)
    }

    /// Balance and running answers in words, in the language of the app.
    pub fn show(&mut self, facts: &TrayFacts) {
        let t = |en: &'static str, id: &'static str| if facts.lang == Lang::En { en } else { id };
        let balance = facts.balance.clone().unwrap_or_else(|| t("Not signed in", "Belum masuk").to_owned());
        let running = match facts.running {
            0 => String::new(),
            1 => format!(", 1 {}", t("answer is being written", "jawaban sedang ditulis")),
            n => format!(", {n} {}", t("answers are being written", "jawaban sedang ditulis")),
        };
        self.balance.set_text(&balance);
        self.show.set_text(t("Open BlanceAI", "Buka BlanceAI"));
        self.new.set_text(t("New conversation", "Percakapan baru"));
        self.quit.set_text(t("Quit", "Keluar dari aplikasi"));
        self.icon.set_tooltip(Some(format!("BlanceAI, {balance}{running}"))).ok();
    }
}

const SIDE: u32 = 32;

/// The brand mark on its ink tile, in pixels: trays want a picture and not a drawing. The grid of 16 is the one of
/// the website's small icon, so every edge falls between two pixels.
fn picture() -> Vec<u8> {
    const INK: [u8; 4] = [0x11, 0x1C, 0x3D, 0xFF];
    const PALE: [u8; 4] = [0xEA, 0xF8, 0xF2, 0xFF];
    const GOLD: [u8; 4] = [0xFF, 0xB8, 0x1C, 0xFF];
    let cell = 16.0 / f64::from(SIDE);
    let inside = |x: f64, y: f64| -> [u8; 4] {
        let plate = |l: f64, t: f64, r: f64, b: f64| x >= l && x < r && y >= t && y < b;
        // A plate whose right end is half a circle.
        let bowl = |l: f64, t: f64, r: f64, b: f64| {
            let radius = (b - t) / 2.0;
            let (cx, cy) = (r - radius, t + radius);
            plate(l, t, cx, b) || (x >= cx && (x - cx).hypot(y - cy) < radius)
        };
        if plate(3.0, 2.0, 7.0, 7.0) || plate(3.0, 8.0, 7.0, 14.0) || bowl(8.0, 2.0, 13.0, 7.0) {
            PALE
        } else if bowl(8.0, 8.0, 14.0, 14.0) {
            GOLD
        } else {
            INK
        }
    };
    let mut out = Vec::with_capacity((SIDE * SIDE * 4) as usize);
    for y in 0..SIDE {
        for x in 0..SIDE {
            // Sixteen looks into each pixel make the round ends smooth.
            let mut sum = [0u32; 4];
            for n in 0..16u32 {
                let at = |pixel: u32, part: u32| (f64::from(pixel) + (f64::from(part) + 0.5) / 4.0) * cell;
                for (sum, value) in sum.iter_mut().zip(inside(at(x, n % 4), at(y, n / 4))) {
                    *sum += u32::from(value);
                }
            }
            out.extend(sum.map(|s| u8::try_from(s / 16).unwrap_or(u8::MAX)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_picture_has_the_colours_of_the_mark() {
        let all = picture();
        assert_eq!(all.len(), 32 * 32 * 4);
        let at = |x: usize, y: usize| &all[(y * 32 + x) * 4..][..4];
        assert_eq!(at(0, 0), [0x11, 0x1C, 0x3D, 0xFF], "ink around it");
        assert_eq!(at(9, 9), [0xEA, 0xF8, 0xF2, 0xFF], "a pale tile");
        assert_eq!(at(20, 22), [0xFF, 0xB8, 0x1C, 0xFF], "the credit in gold");
    }
}
