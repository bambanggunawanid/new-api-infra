use blance_shapes::{KeyState, RequestState};
use blance_tiles::cells::Depth;
use blance_tiles::colour::{self, Rgb, Theme, nearest_256, tone};
use blance_tiles::{Fill, Slot, Tone};

/// How a piece of text looks. Without colours only the text is left, so it must say everything by itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Ink {
    #[default]
    Usual,
    Strong,
    /// Less important, still readable.
    Quiet,
    /// Money that is left: ink on gold.
    Gold,
    /// It needs somebody.
    Stop,
    Near,
    /// A command or an address to copy.
    Copy,
    /// A new line in a file.
    Added,
    Link,
}

/// Turns inks into the codes of a terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Paint {
    pub depth: Depth,
    pub theme: Theme,
}

/// The two colours of an ink that has any.
pub fn colours(ink: Ink, theme: Theme) -> (Option<Rgb>, Option<Rgb>) {
    let dark = theme == Theme::Dark;
    let pick = |light: u32, night: u32| Some(Rgb::hex(if dark { night } else { light }));
    match ink {
        Ink::Usual | Ink::Strong | Ink::Quiet => (None, None),
        Ink::Gold => (Some(colour::ON_GOLD), Some(colour::GOLD)),
        Ink::Stop => (pick(0xA1_1B17, 0xFF_7A66), None),
        Ink::Near => (pick(0x8A_5C00, 0xFF_B81C), None),
        Ink::Copy | Ink::Link => (pick(0x24_47C8, 0x8F_B0FF), None),
        Ink::Added => (pick(0x0B_7A54, 0x4F_D8A4), None),
    }
}

impl Paint {
    pub const fn has_colours(self) -> bool {
        !matches!(self.depth, Depth::Plain)
    }

    pub fn ink(self, ink: Ink, text: &str) -> String {
        if !self.has_colours() || ink == Ink::Usual || text.is_empty() {
            return text.to_owned();
        }
        let mut codes: Vec<String> = Vec::new();
        match ink {
            Ink::Strong | Ink::Gold | Ink::Stop => codes.push("1".to_owned()),
            Ink::Quiet => codes.push("2".to_owned()),
            Ink::Link => codes.push("4".to_owned()),
            Ink::Usual | Ink::Near | Ink::Copy | Ink::Added => {}
        }
        let (fore, back) = colours(ink, self.theme);
        codes.extend(fore.map(|c| self.code("38", c)));
        codes.extend(back.map(|c| self.code("48", c)));
        format!("\u{1b}[{}m{text}\u{1b}[0m", codes.join(";"))
    }

    fn code(self, place: &str, colour: Rgb) -> String {
        let Rgb(r, g, b) = colour;
        match self.depth {
            Depth::True => format!("{place};2;{r};{g};{b}"),
            _ => format!("{place};5;{}", nearest_256(colour)),
        }
    }

    /// The letter of a key on its colour, or the letter alone.
    pub fn sign(self, slot: Slot) -> String {
        if !self.has_colours() {
            return slot.letter().to_string();
        }
        let fill = Fill::Key(slot);
        let cell = blance_tiles::cells::sign(fill, blance_tiles::cells::Look::Letters, self.theme);
        let fore = cell.fore.unwrap_or(Rgb::hex(0xFF_FFFF));
        let back = cell.back.unwrap_or(tone(Tone::Body, fill.colour(), self.theme));
        format!("\u{1b}[1;{};{}m {} \u{1b}[0m", self.code("38", fore), self.code("48", back), cell.glyph)
    }
}

/// A state: a shape, a word and an ink. The words are those of the website.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Said {
    pub shape: char,
    pub word: &'static str,
    pub ink: Ink,
}

pub const fn key_state(state: KeyState) -> Said {
    let (shape, word, ink) = match state {
        KeyState::Blocked => ('⊟', "Stopped by us", Ink::Stop),
        KeyState::Paused => ('‖', "Paused", Ink::Quiet),
        KeyState::Expired => ('×', "Expired", Ink::Stop),
        KeyState::AtCap => ('▼', "Stopped at its cap", Ink::Stop),
        KeyState::NearCap => ('◆', "Near its cap", Ink::Near),
        KeyState::Unused => ('□', "Not used yet", Ink::Quiet),
        KeyState::Working => ('■', "Working", Ink::Usual),
    };
    Said { shape, word, ink }
}

pub const fn request_state(state: RequestState) -> Said {
    let (shape, word, ink) = match state {
        RequestState::Running => ('▣', "Running", Ink::Near),
        RequestState::Ok => ('■', "Finished", Ink::Usual),
        RequestState::Cut => ('◆', "Cut off by the model's maker", Ink::Near),
        RequestState::Left => ('‖', "You disconnected", Ink::Usual),
        RequestState::Stopped => ('‖', "Stopped", Ink::Usual),
        RequestState::Failed => ('▼', "Failed", Ink::Stop),
        RequestState::Lost => ('×', "Lost by us, not charged", Ink::Stop),
    };
    Said { shape, word, ink }
}

/// Why a request failed, in the words of the website.
pub fn cause(code: &str) -> &'static str {
    match code {
        "api_key_spend_limit_exceeded" => "Cap reached",
        "credit_balance_exhausted" => "Not enough credit",
        "credit_reserved" => "Other requests held the credit",
        "input_larger_than_reserved" => "More input than the credit covers",
        "model_not_allowed" => "This key may not use that model",
        "model_not_found" => "Model ID does not exist",
        "ip_not_allowed" => "Address not allowed",
        "country_not_supported" => "Not offered in that country",
        "key_paused" => "Key was paused",
        "key_expired" => "Key has expired",
        "key_blocked" => "Key was stopped by us",
        "account_on_hold" => "Account is on hold",
        "rate_limited" => "Too many requests in a minute",
        "too_many_running" => "Too many requests at once",
        "provider_busy" => "The model's maker was overloaded",
        "provider_timeout" => "The model did not answer in time",
        "provider_unreachable" => "The model could not be reached",
        "provider_refused" => "The model's maker refused it",
        "model_unavailable" => "The model was not answering",
        "model_paused" => "The model was paused",
        "service_paused" => "Requests were paused",
        "invalid_request" => "Not in the expected form",
        "feature_not_offered" => "Uses something that is not offered",
        "internal_error" => "Our own fault",
        _ => "Failed",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_colours_only_the_text_is_left() {
        let plain = Paint { depth: Depth::Plain, theme: Theme::Dark };
        assert_eq!(plain.ink(Ink::Gold, "Rp 5"), "Rp 5");
        assert_eq!(plain.sign(Slot(2)), "C");
        let many = Paint { depth: Depth::True, theme: Theme::Dark };
        assert_eq!(many.ink(Ink::Gold, "Rp 5"), "\u{1b}[1;38;2;17;28;61;48;2;255;184;28mRp 5\u{1b}[0m");
        assert!(many.sign(Slot(2)).contains(" C "));
        let few = Paint { depth: Depth::Fixed256, theme: Theme::Light };
        assert!(few.ink(Ink::Stop, "x").starts_with("\u{1b}[1;38;5;"));
    }

    #[test]
    fn inks_can_be_read_on_their_ground() {
        for (theme, ground) in [(Theme::Dark, 0x00_0000), (Theme::Dark, 0x1E_1E1E), (Theme::Light, 0xFF_FFFF)] {
            for ink in [Ink::Stop, Ink::Near, Ink::Copy, Ink::Added, Ink::Link] {
                let (fore, _) = colours(ink, theme);
                assert!(colour::contrast(fore.unwrap(), Rgb::hex(ground)) >= 4.5, "{ink:?} {theme:?}");
            }
        }
    }
}
