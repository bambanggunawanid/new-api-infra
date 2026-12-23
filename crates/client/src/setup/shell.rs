//! Values inside lines that a shell reads. None of them may be more than a value there.

use std::path::Path;

use super::SetupError;
use crate::places::System;

/// Nothing in it means anything to a shell, and it is no option.
pub(super) fn is_plain(text: &str) -> bool {
    !text.is_empty()
        && !text.starts_with('-')
        && text.bytes().all(|b| b.is_ascii_alphanumeric() || b"/._-:".contains(&b))
}

/// One word for `sh`, or for PowerShell on Windows, with quotes when it needs them.
pub(super) fn word(text: &str, system: System) -> String {
    if is_plain(text) {
        text.to_owned()
    } else if system == System::Windows {
        format!("'{}'", text.replace('\'', "''"))
    } else {
        format!("'{}'", text.replace('\'', r"'\''"))
    }
}

/// The path of a program in a command that a tool gives to a shell. On Windows that is `cmd` or a `sh`, and inside double
/// quotes both leave these characters alone but not `%`, `!`, `$` and the like.
///
/// # Errors
/// [`SetupError::OddFolder`]
pub(super) fn program(path: &Path, system: System) -> Result<String, SetupError> {
    let text = path.display().to_string();
    if system != System::Windows {
        return Ok(word(&text, system));
    }
    if text.bytes().all(|b| b.is_ascii_alphanumeric() || b"/\\._-:".contains(&b)) {
        return Ok(text);
    }
    if text.contains(['"', '%', '!', '^', '$', '`']) || text.contains(char::is_control) {
        return Err(SetupError::OddFolder(crate::one_line(&text)));
    }
    Ok(format!("\"{text}\""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_is_never_more_than_a_word() {
        assert_eq!(word("openai/gpt-6.1", System::Linux), "openai/gpt-6.1");
        assert_eq!(word("a b", System::Mac), "'a b'");
        assert_eq!(word("it's $(x)", System::Linux), r"'it'\''s $(x)'");
        assert_eq!(word("it's $(x)", System::Windows), "'it''s $(x)'");
        assert_eq!((word("", System::Linux), word("-x", System::Linux)), ("''".to_owned(), "'-x'".to_owned()));
    }

    #[test]
    fn the_path_of_a_program_keeps_its_folder() {
        let at = |path: &str, system| program(Path::new(path), system);
        assert_eq!(at("/opt/blance", System::Linux).unwrap(), "/opt/blance");
        assert_eq!(at("/opt/my tools/b", System::Mac).unwrap(), "'/opt/my tools/b'");
        assert_eq!(at(r"C:\Tools\blance.exe", System::Windows).unwrap(), r"C:\Tools\blance.exe");
        assert_eq!(at(r"C:\Budi & Co\blance.exe", System::Windows).unwrap(), "\"C:\\Budi & Co\\blance.exe\"");
        for bad in ["C:\\%PATH%\\b.exe", "C:\\$(x)\\b.exe", "C:\\a!b\\b.exe"] {
            assert!(matches!(at(bad, System::Windows), Err(SetupError::OddFolder(_))), "{bad}");
        }
    }
}
