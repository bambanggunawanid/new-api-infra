//! Conversations in a home folder of their own.

use std::path::Path;
use std::sync::Arc;

use blance_client::history::{Ask, End, History, Meta, NewQuestion, Writer};
use blance_client::places::{Places, System, Vars};
use blance_common::TestClock;
use blance_money::Micros;

pub fn places(home: &Path) -> (Places, Vars) {
    let vars = Vars::from_pairs([("HOME", home.to_str().unwrap())]);
    (Places::find(&vars, System::Linux).unwrap(), vars)
}

pub fn history(home: &Path) -> (History, TestClock) {
    let clock = TestClock::default();
    (History::new(&places(home).0, None, Arc::new(clock.clone())), clock)
}

pub fn meta(title: &str) -> Meta {
    Meta { title: title.into(), model: "m".into(), ..Meta::default() }
}

pub fn end(cost: i64) -> End {
    End { stop: "end_turn".into(), input_tokens: 5, output_tokens: 7, cost: Some(Micros::rupiah(cost)), millis: None }
}

/// One question with its whole answer. Gives the ids of both.
pub fn talk(writer: &mut Writer, parent: Option<&str>, question: &str, answer: &str) -> (String, String) {
    let new = NewQuestion { parent: parent.map(Into::into), text: question.into(), ..NewQuestion::default() };
    let ids = writer.begin(Ask::Question(new), None, "m").unwrap();
    writer.done(&ids.1, answer, &end(3)).unwrap();
    ids
}
