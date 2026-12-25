use std::io::IsTerminal;

use blance_client::places::Vars;
use blance_tiles::cells::Depth;
use blance_tiles::colour::Theme;

/// What the terminal around the program can do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Term {
    /// Somebody can type an answer.
    pub input: bool,
    pub output: bool,
    pub error: bool,
    pub width: usize,
    pub height: usize,
    /// The colours it can show. What the customer wants comes later.
    pub depth: Depth,
    /// Light or dark ground, as far as it can be known.
    pub theme: Theme,
    /// Signs beyond ASCII are shown.
    pub signs: bool,
    /// `TERM=dumb`: no cursor, no pictures.
    pub dumb: bool,
}

/// The width that lists are made for when nobody sees them.
const USUAL: (usize, usize) = (80, 24);

/// Looks at the streams and the environment of this program.
pub fn look_at_terminal(vars: &Vars) -> Term {
    let (output, error) = (std::io::stdout().is_terminal(), std::io::stderr().is_terminal());
    let size = if output || error { crossterm::terminal::size().ok() } else { None };
    let (width, height) = size.map_or(USUAL, |(w, h)| (usize::from(w), usize::from(h)));
    let mut term = judge(vars, cfg!(windows), cfg!(target_os = "macos"));
    #[cfg(windows)]
    if (output || error) && !crossterm::ansi_support::supports_ansi() {
        term.depth = Depth::Plain;
        term.dumb = true;
    }
    (term.input, term.output, term.error) = (std::io::stdin().is_terminal(), output, error);
    // Some terminals say 0 when they do not know.
    term.width = if width == 0 { USUAL.0 } else { width };
    term.height = if height == 0 { USUAL.1 } else { height };
    term
}

/// What the environment says about the terminal.
fn judge(vars: &Vars, windows: bool, mac: bool) -> Term {
    let kind = vars.get("TERM").unwrap_or_default();
    let dumb = kind == "dumb" || (kind.is_empty() && !windows);
    let many = vars.get("COLORTERM").is_some_and(|c| c == "truecolor" || c == "24bit")
        || vars.get("WT_SESSION").is_some()
        || ["direct", "kitty", "ghostty", "alacritty", "wezterm"].iter().any(|name| kind.contains(name));
    let depth = match () {
        () if dumb => Depth::Plain,
        () if many => Depth::True,
        () => Depth::Fixed256,
    };
    // The first one that is set decides.
    let language = ["LC_ALL", "LC_CTYPE", "LANG"].into_iter().find_map(|name| vars.get(name));
    let utf8 = |text: &str| {
        let text = text.to_ascii_lowercase();
        text.contains("utf-8") || text.contains("utf8")
    };
    // "15;0" is light on black. The last number is the ground.
    let ground = vars.get("COLORFGBG").and_then(|c| c.rsplit(';').next()?.parse::<u8>().ok());
    Term {
        input: false,
        output: false,
        error: false,
        width: USUAL.0,
        height: USUAL.1,
        depth,
        theme: if matches!(ground, Some(7 | 15)) { Theme::Light } else { Theme::Dark },
        signs: windows || language.map_or(mac, utf8),
        dumb,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(pairs: &[(&str, &str)]) -> Term {
        judge(&Vars::from_pairs(pairs.iter().copied()), false, false)
    }

    #[test]
    fn colours_follow_the_terminal() {
        assert_eq!(with(&[]).depth, Depth::Plain, "started by a service");
        assert_eq!(with(&[("TERM", "dumb")]).depth, Depth::Plain);
        assert_eq!(with(&[("TERM", "xterm-256color")]).depth, Depth::Fixed256);
        assert_eq!(with(&[("TERM", "xterm-256color"), ("COLORTERM", "truecolor")]).depth, Depth::True);
        assert_eq!(with(&[("TERM", "xterm-kitty")]).depth, Depth::True);
        assert_eq!(judge(&Vars::default(), true, false).depth, Depth::Fixed256);
        assert!(!judge(&Vars::default(), true, false).dumb, "Windows sets no TERM");
    }

    #[test]
    fn signs_need_a_language_with_them() {
        assert!(with(&[("LANG", "id_ID.UTF-8")]).signs);
        assert!(!with(&[("LC_ALL", "C"), ("LANG", "id_ID.UTF-8")]).signs, "the first one decides");
        assert!(!with(&[]).signs);
        assert!(judge(&Vars::default(), false, true).signs, "a Mac shows them always");
    }

    #[test]
    fn the_ground_is_dark_unless_the_terminal_says_otherwise() {
        assert_eq!(with(&[]).theme, Theme::Dark);
        assert_eq!(with(&[("COLORFGBG", "0;15")]).theme, Theme::Light);
        assert_eq!(with(&[("COLORFGBG", "15;default;0")]).theme, Theme::Dark);
    }
}
