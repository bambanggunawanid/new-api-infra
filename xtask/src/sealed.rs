//! `cargo xtask sealed <program>…`: a program for customers must not hold what only a test build knows. With it anybody who can
//! set a variable could move the clock or put another model maker in the place of the real one.

use std::path::Path;

use anyhow::Context as _;

use crate::Outcome;

/// Texts that stand in test builds and in no other. `TEST_BASE_URLS` is missing, because it is also the end of the name of a
/// real setting for the sandboxes of the payment providers.
const FORBIDDEN: &[&str] = &["TEST_CLOCK_FILE", "TEST_LOOPBACK_PROVIDERS", "TEST_PROVIDER_CA", "ready-file"];

pub fn run(programs: &[&str]) -> anyhow::Result<Outcome> {
    let mut outcome = Outcome::Fine;
    for program in programs {
        let bytes = std::fs::read(Path::new(program)).with_context(|| format!("{program} cannot be read"))?;
        for text in FORBIDDEN.iter().filter(|text| holds(&bytes, text.as_bytes())) {
            println!(
                "{program} holds the text {text}: it was built with the feature \"testing\" and must not be released."
            );
            outcome = Outcome::Found;
        }
    }
    Ok(outcome)
}

fn holds(bytes: &[u8], text: &[u8]) -> bool {
    bytes.windows(text.len()).any(|part| part == text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rule_80_5_a_test_build_is_recognised() {
        let folder = tempfile::tempdir().unwrap();
        let file = |name: &str, text: &str| {
            let path = folder.path().join(name);
            std::fs::write(&path, text).unwrap();
            path.to_str().unwrap().to_owned()
        };
        let (good, bad) = (file("good", "PAY_TEST_BASE_URLS and more"), file("bad", "\0\0TEST_CLOCK_FILE\0"));
        assert!(matches!(run(&[&good]).unwrap(), Outcome::Fine));
        assert!(matches!(run(&[&good, &bad]).unwrap(), Outcome::Found));
        assert!(run(&["/nothing"]).is_err());
    }
}
