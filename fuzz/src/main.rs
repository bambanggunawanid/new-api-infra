//! One text after another for the parser that `FUZZ` names. Each has a rule that must hold for every text; that no text
//! ends the program or keeps it busy holds for all.
#![no_main]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a broken rule has to stop the search")]

#[allow(dead_code, unused_imports, reason = "the usual test has more in it")]
#[path = "../../crates/wire/tests/fuzz.rs"]
mod scanner;
mod talk;
mod words;

use std::sync::OnceLock;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    static WHAT: OnceLock<fn(&[u8])> = OnceLock::new();
    let what = WHAT.get_or_init(|| match std::env::var("FUZZ").unwrap().as_str() {
        "scan" => scanner::requests,
        "events" => talk::events,
        "answers" => talk::answers,
        "bodies" => talk::bodies,
        "markdown" => words::markdown,
        "clean" => words::clean,
        "conversation" => words::conversation,
        other => panic!("{other} is not known"),
    });
    what(data);
});
