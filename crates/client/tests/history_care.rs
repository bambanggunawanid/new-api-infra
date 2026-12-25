//! Conversation files that are long, damaged or made by somebody else.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a test ends where something is wrong")]

mod common;

use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use blance_client::attach::Attachment;
use blance_client::history::{Ask, HistoryError, LISTS, NewQuestion, from_json, to_json};
use blance_money::Micros;
use common::talk::{history, meta, talk};

/// Half a megabyte of text in 150 parts, each with all the text before it: 39 MB, and with a part for every second of a
/// long answer more than can be opened again.
#[test]
fn a_crash_in_a_long_answer_does_not_make_the_conversation_unreadable() {
    let dir = tempfile::tempdir().unwrap();
    let (history, clock) = history(dir.path());
    let mut writer = history.create(Some("long"), &meta("t")).unwrap();
    talk(&mut writer, None, "first", "an answer that was paid for");
    let (_, answer) = writer.begin(Ask::Question(NewQuestion::default()), None, "m").unwrap();
    let mut text = String::new();
    for _ in 0..150 {
        text.push_str(&"kata ini ".repeat(384));
        clock.advance(Duration::from_secs(1));
        writer.part(&answer, &text).unwrap();
    }
    // The program is killed here.
    drop(writer);
    let size = fs::metadata(history.folder().join("conversations/long.jsonl")).unwrap().len();
    assert!(size < 4 * text.len() as u64, "{} bytes of text became {size}", text.len());
    let read = history.read("long").map(|c| c.messages.len()).map_err(|e| e.to_string());
    let write = history.write("long").map(|_| ()).map_err(|e| e.to_string());
    let listed = history.list().unwrap().len();
    assert!(
        read.is_ok() && write.is_ok() && listed == 1,
        "{} KB of text became a file of {} MB. read: {read:?}, write: {write:?}, in the list: {listed}",
        text.len() / 1000,
        size / 1_000_000
    );
}

#[test]
fn asking_whether_somebody_writes_does_not_disturb_somebody_who_wants_to() {
    let dir = tempfile::tempdir().unwrap();
    let (history, _) = history(dir.path());
    history.create(Some("shared"), &meta("t")).map(|mut w| drop(talk(&mut w, None, "q", "a"))).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let looking = {
        let (history, stop) = (history.clone(), stop.clone());
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                history.is_busy("shared");
                std::thread::sleep(Duration::from_micros(200));
            }
        })
    };
    let mut busy = 0;
    for _ in 0..2000 {
        if matches!(history.write("shared"), Err(HistoryError::Busy)) {
            busy += 1;
        }
    }
    stop.store(true, Ordering::Relaxed);
    looking.join().unwrap();
    assert_eq!(busy, 0, "of 2000 attempts were told that another program is writing, and nobody was");
}

#[test]
fn a_cost_in_a_file_cannot_end_the_program() {
    let dir = tempfile::tempdir().unwrap();
    let (history, _) = history(dir.path());
    let mut good = history.create(Some("good"), &meta("t")).unwrap();
    talk(&mut good, None, "q", "a");
    drop(good);
    let export = to_json(&history.read("good").unwrap());
    let (before, rest) = export.split_once("\"messages\": [").unwrap();
    let messages = rest.trim_end().trim_end_matches('}').trim_end().trim_end_matches(']');
    let twice = format!(
        "{messages},{}",
        messages.replace("\"id\": \"", "\"id\": \"x").replace("\"parent\": \"", "\"parent\": \"x")
    );
    let hostile = format!("{before}\"messages\": [{twice}]}}")
        .replace("\"cost_idr_micro\": 3000000", &format!("\"cost_idr_micro\": {}", i64::MAX));
    let imported = from_json(&history, &hostile);
    let taken_in = history.read(&imported.unwrap()).unwrap();
    assert_eq!((taken_in.cost(), taken_in.open_answers().len()), (Micros::ZERO, 2), "an impossible cost is not known");
    assert_eq!(history.list().unwrap().len(), 2);
}

#[test]
fn a_file_that_is_not_taken_in_leaves_nothing_behind() {
    let dir = tempfile::tempdir().unwrap();
    let (history, _) = history(dir.path());
    let mut good = history.create(Some("good"), &meta("t")).unwrap();
    talk(&mut good, None, "one", "a");
    talk(&mut good, None, "two", "b");
    drop(good);
    // The last answer follows a question that is not there.
    let all = history.read("good").unwrap();
    let last = all.messages[2].id.clone();
    let text = to_json(&all);
    let broken = {
        let at = text.rfind(&format!("\"parent\": \"{last}\"")).unwrap();
        format!("{}{}", &text[..at], text[at..].replacen(&last, "nothing", 1))
    };
    assert!(matches!(from_json(&history, &broken), Err(HistoryError::NotAnExport)));
    assert_eq!(history.list().unwrap().len(), 1, "it was refused and half of it is in the list");
}

#[test]
fn a_question_without_an_answer_survives_an_export() {
    let dir = tempfile::tempdir().unwrap();
    let (history, _) = history(dir.path());
    let mut raw = String::new();
    raw.push_str("{\"t\":\"head\",\"v\":1,\"id\":\"q\",\"at\":\"2026-12-23T07:00:00Z\"}\n");
    raw.push_str("{\"t\":\"meta\",\"title\":\"t\",\"model\":\"m\"}\n");
    for n in 0..3 {
        raw.push_str(&format!(
            "{{\"t\":\"user\",\"id\":\"u{n}\",\"at\":\"2026-12-23T07:00:00Z\",\"text\":\"q{n}\"}}\n"
        ));
    }
    raw.push_str(
        "{\"t\":\"started\",\"id\":\"a1\",\"parent\":\"u1\",\"model\":\"m\",\"at\":\"2026-12-23T07:00:00Z\"}\n",
    );
    raw.push_str("{\"t\":\"user\",\"id\":\"u9\",\"at\":\"2026-12-23T07:00:00Z\",\"text\":\"last\"}\n");
    let folder = history.folder().join("conversations");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("q.jsonl"), raw).unwrap();
    let all = history.read("q").unwrap();
    assert_eq!((all.messages.len(), all.read_only), (5, None));
    let new = from_json(&history, &to_json(&all));
    let found = new.as_ref().map(|id| history.read(id).unwrap().messages.len()).map_err(ToString::to_string);
    assert_eq!(found, Ok(5), "messages after a round trip");
}

#[test]
fn a_long_conversation_is_taken_in_quickly() {
    let dir = tempfile::tempdir().unwrap();
    let (history, _) = history(dir.path());
    let export = |many: usize| {
        let messages: Vec<String> = (0..many)
            .map(|n| {
                let text = "kata ".repeat(200);
                let above = if n == 0 { "null".to_owned() } else { format!("\"a{}\"", n - 1) };
                format!(
                    "{{\"id\":\"u{n}\",\"parent\":{above},\"role\":\"user\",\"at\":\"2026-12-23T07:00:00Z\",\"text\":\"q\"}},\
                     {{\"id\":\"a{n}\",\"parent\":\"u{n}\",\"role\":\"assistant\",\"at\":\"2026-12-23T07:00:00Z\",\"text\":\"{text}\"}}"
                )
            })
            .collect();
        format!(
            "{{\"format\":\"blance-conversation-1\",\"title\":\"t\",\"model\":\"m\",\"at\":\"2026-12-23T07:00:00Z\",\"messages\":[{}]}}",
            messages.join(",")
        )
    };
    // With a file that is read again after every message this would take an hour.
    let begin = Instant::now();
    let id = from_json(&history, &export(5000)).unwrap();
    assert!(begin.elapsed() < Duration::from_secs(20), "{:?}", begin.elapsed());
    assert_eq!(history.read(&id).unwrap().messages.len(), 10_000);
}

/// Ids and presets come out of a file as well.
#[test]
fn nothing_in_a_conversation_file_can_steer_a_terminal() {
    let dir = tempfile::tempdir().unwrap();
    let (history, _) = history(dir.path());
    let evil = "\\u001b]0;title\\u0007bad";
    let raw = format!(
        "{{\"t\":\"head\",\"v\":1,\"id\":\"q\",\"at\":\"2026-12-23T07:00:00Z\"}}\n\
         {{\"t\":\"meta\",\"title\":\"{evil}\",\"model\":\"{evil}\",\"preset\":\"{evil}\"}}\n\
         {{\"t\":\"user\",\"id\":\"{evil}\",\"at\":\"2026-12-23T07:00:00Z\",\"text\":\"{evil}\"}}\n"
    );
    let folder = history.folder().join("conversations");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("q.jsonl"), raw).unwrap();
    common::assert_safe(&history.read("q").unwrap());
}

#[test]
fn a_conversation_without_room_for_an_answer_takes_no_new_question_and_can_be_read() {
    let dir = tempfile::tempdir().unwrap();
    let (history, _) = history(dir.path());
    let mut writer = history.create(Some("full"), &meta("t")).unwrap();
    talk(&mut writer, None, "q", "a");
    drop(writer);
    let path = history.folder().join("conversations/full.jsonl");
    let long = format!("{}{{\"t\":\"mood\",\"x\":\"{}\"}}\n", fs::read_to_string(&path).unwrap(), "x".repeat(65 << 20));
    fs::write(&path, long).unwrap();
    let mut writer = history.write("full").unwrap();
    let refused = writer.begin(Ask::Question(NewQuestion::default()), None, "m");
    assert!(matches!(refused, Err(HistoryError::TooLarge)), "{refused:?}");
    drop(writer);
    assert_eq!(history.read("full").unwrap().messages.len(), 2);
}

#[test]
fn files_of_presets_and_drafts_survive_when_conversations_are_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let (history, clock) = history(dir.path());
    let keep = |text: &str| {
        let file = Attachment::from_bytes("a.txt", text.as_bytes().to_vec()).unwrap();
        history.keep_file(&file).unwrap()
    };
    let (preset, draft, lost) = (keep("preset"), keep("draft"), keep("nobody"));
    let mut writer = history.create(None, &meta("x")).unwrap();
    let id = writer.conversation().id.clone();
    let new = NewQuestion { text: "x".into(), files: vec![preset.clone()], ..NewQuestion::default() };
    writer.begin(Ask::Question(new), None, "m").unwrap();
    drop(writer);
    for (list, file) in LISTS.iter().zip([&preset, &draft]) {
        fs::write(history.folder().join(list), serde_json::to_string_pretty(&[file]).unwrap()).unwrap();
    }
    clock.advance(Duration::from_secs(3 * 24 * 60 * 60));
    history.delete(&id).unwrap();
    assert!(history.load_file(&preset).is_some() && history.load_file(&draft).is_some());
    assert!(history.load_file(&lost).is_none());
    history.delete_all().unwrap();
    assert!(history.load_file(&preset).is_some() && history.load_file(&draft).is_some());
}

#[test]
fn everything_moves_to_another_folder_or_nothing_does() {
    let dir = tempfile::tempdir().unwrap();
    let (old, _) = history(dir.path());
    let file = old.keep_file(&Attachment::from_bytes("a.txt", b"satu".to_vec()).unwrap()).unwrap();
    fs::write(old.folder().join(LISTS[0]), "[]").unwrap();
    let mut ids = Vec::new();
    for title in ["first", "second"] {
        let mut writer = old.create(None, &meta(title)).unwrap();
        talk(&mut writer, None, "x", "y");
        ids.push(writer.conversation().id.clone());
    }
    let to = dir.path().join("elsewhere");
    let list = old.list().unwrap();
    let writer = old.write(&ids[1]).unwrap();
    assert!(matches!(old.move_to(&to), Err(HistoryError::Busy)));
    assert_eq!(old.list().unwrap(), list, "nothing has moved");
    drop(writer);

    let new = old.move_to(&to).unwrap();
    assert!(new.is_in_use() && old.list().unwrap().is_empty() && old.load_file(&file).is_none());
    assert_eq!(new.list().unwrap(), list);
    assert!(new.load_file(&file).is_some() && to.join(LISTS[0]).is_file());
    // Once more, and to itself: nothing is lost.
    assert_eq!(new.move_to(&to.join("../elsewhere")).unwrap().list().unwrap(), list);
}
