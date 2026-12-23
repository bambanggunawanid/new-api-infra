//! Names that somebody else has written and that stand on our pages, in mails and in the log.

/// Marks that nobody sees, and marks that turn the text around them: a name could look like another one with them, on the
/// very page that asks whether to let it in.
const fn is_steering(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'
        | '\u{e0000}'..='\u{e0fff}')
}

/// The text without such marks and without spaces at both ends.
pub(crate) fn plain(text: &str) -> String {
    let text: String = text.chars().filter(|c| !is_steering(*c)).collect();
    text.trim().to_owned()
}

/// One line of at most `most` characters: also without control characters, and cut.
pub(crate) fn one_line(text: &str, most: usize) -> String {
    let text: String = plain(text).chars().filter(|c| !c.is_control()).collect();
    let text: String = text.trim().chars().take(most).collect();
    text.trim_end().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_cannot_turn_or_hide_the_text_around_it() {
        assert_eq!(one_line("\u{202e}(idub@) .S iduB\u{2066}\u{200b}", 64), "(idub@) .S iduB");
        assert_eq!(one_line(" \u{200b} budi\n\tlaptop \u{7} ", 20), "budilaptop");
        assert_eq!((one_line("a b c", 2), one_line("\u{feff}", 5)), ("a".to_owned(), String::new()));
        assert_eq!(plain("Büro 東京\u{2069} "), "Büro 東京");
    }
}
