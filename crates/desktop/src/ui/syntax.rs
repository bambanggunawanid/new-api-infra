use gpui_kit::component::highlighter::HighlightTheme;
use gpui_kit::{Hsla, Rgba};

use super::look::Look;

/// The colours of code: ink for names, the pattern colours for everything else. Never gold, which is money.
pub fn theme(look: &Look) -> Option<HighlightTheme> {
    let (word, text, number, call) = if look.is_dark() {
        ("#9CC0FF", "#8FE0B4", "#FFB48A", "#F3B7E6")
    } else {
        ("#1F3FB8", "#08674A", "#97400A", "#8C2A77")
    };
    let hex = |c: Hsla| {
        let c = Rgba::from(c);
        let byte = |v: f32| format!("{:02X}", (v * 255.0).round() as u32);
        format!("#{}{}{}", byte(c.r), byte(c.g), byte(c.b))
    };
    let (ink, second, ground) = (hex(look.ink), hex(look.second), hex(look.code));
    let colour = |c: &str| serde_json::json!({ "color": c });
    let value = serde_json::json!({
        "name": "Tegel",
        "appearance": if look.is_dark() { "dark" } else { "light" },
        "style": {
            "editor.background": ground,
            "editor.foreground": ink,
            "syntax": {
                "keyword": colour(word),
                "boolean": colour(number),
                "constant": colour(number),
                "number": colour(number),
                "string": colour(text),
                "string.escape": colour(number),
                "function": colour(call),
                "type": colour(word),
                "attribute": colour(call),
                "tag": colour(word),
                "property": colour(&ink),
                "variable": colour(&ink),
                "comment": colour(&second),
                "comment.doc": colour(&second),
                "operator": colour(&second),
                "punctuation": colour(&second),
            }
        }
    });
    serde_json::from_value(value).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_themes_are_understood() {
        assert!(theme(&Look::new(false, 100)).is_some() && theme(&Look::new(true, 100)).is_some());
    }
}
