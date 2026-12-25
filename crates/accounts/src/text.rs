//! Names that somebody else has written and that stand on our pages, in mails and in the log; and waiting times in words.

use std::time::Duration;

/// Marks and letters that nobody sees, and marks that turn the text around them: a name could look like another one with them, on the
/// very page that asks whether to let it in.
const fn is_steering(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}' | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{2800}' | '\u{3164}' | '\u{feff}' | '\u{ffa0}'
        | '\u{e0000}'..='\u{e0fff}')
}

/// The text without such marks and without spaces at both ends.
pub(crate) fn plain(text: &str) -> String {
    let text: String = text.chars().filter(|c| !is_steering(*c)).collect();
    text.trim().to_owned()
}

/// One line of at most `most` characters: also without control characters and rows of spaces, and cut.
pub(crate) fn one_line(text: &str, most: usize) -> String {
    let text: String = plain(text).chars().filter(|c| !c.is_control()).collect();
    let text: String = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(most).collect();
    text.trim_end().to_owned()
}

/// `1 minute`, `12 minutes`. Never less than one.
pub(crate) fn minutes(wait: Duration) -> String {
    let count = wait.as_secs().div_ceil(60).max(1);
    blance_money::text::plural(count, "minute", "minutes")
}

/// `1 try`, `3 tries`.
pub(crate) fn tries(left: u32) -> String {
    blance_money::text::plural(u64::from(left), "try", "tries")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_waiting_time_is_said_in_whole_minutes_and_never_zero() {
        assert_eq!(minutes(Duration::from_secs(0)), "1 minute");
        assert_eq!(minutes(Duration::from_secs(61)), "2 minutes");
        assert_eq!(minutes(Duration::from_secs(720)), "12 minutes");
    }

    #[test]
    fn a_name_cannot_turn_or_hide_the_text_around_it() {
        assert_eq!(one_line("\u{202e}(idub@) .S iduB\u{2066}\u{200b}", 64), "(idub@) .S iduB");
        assert_eq!(one_line(" \u{200b} budi\n\tlaptop \u{7} ", 20), "budilaptop");
        assert_eq!((one_line("a b c", 2), one_line("\u{feff}", 5)), ("a".to_owned(), String::new()));
        assert_eq!(plain("Büro 東京\u{2069} "), "Büro 東京");
    }
}
