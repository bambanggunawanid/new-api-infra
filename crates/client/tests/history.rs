//! Conversations on the customer's computer.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a test ends where something is wrong")]

mod common;

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use blance_client::attach::Attachment;
use blance_client::history::{
    self, Ask, End, FileRef, History, HistoryError, Meta, NewQuestion, ReadOnly, Said, Writer, stop,
};
use blance_common::{Ms, Zone};
use blance_money::Micros;
use common::facts::request_id;
use common::talk::{end, history, meta, talk};

fn file_of(history: &History, id: &str) -> PathBuf {
    history.folder().join("conversations").join(format!("{id}.jsonl"))
}

#[test]
fn a_conversation_is_written_read_listed_and_gone_on_with() {
    let dir = tempfile::tempdir().unwrap();
    let (history, clock) = history(dir.path());
    assert!(history.list().unwrap().is_empty());
    let mut writer = history.create(None, &meta("Hemat")).unwrap();
    let id = writer.conversation().id.clone();
    assert!(id.starts_with("20261223-") && id == id.to_lowercase());
    let (_, first) = talk(&mut writer, None, "Cara hemat?", "Pakai cache.");
    clock.advance(Duration::from_secs(60));
    talk(&mut writer, Some(&first), "Lagi?", "Pendekkan.");
    writer.set_meta(&Meta { pinned: true, ..meta("Cara hemat") }).unwrap();
    let written = writer.conversation().clone();
    drop(writer);

    let read = history.read(&id).unwrap();
    assert_eq!(read, written);
    let texts: Vec<&str> = read.branch(None).iter().map(|m| m.text.as_str()).collect();
    assert_eq!(texts, ["Cara hemat?", "Pakai cache.", "Lagi?", "Pendekkan."]);
    let (turns, gone) = history.turns(&read, None);
    assert_eq!((turns.len(), turns[3].text.as_str(), gone.len()), (4, "Pendekkan.", 0));

    drop(history.create(None, &meta("empty")).unwrap());
    let mut other = history.create(Some("cAbc0001"), &meta("Newer")).unwrap();
    clock.advance(Duration::from_secs(60));
    talk(&mut other, None, "x", "y");
    drop(other);
    let list = history.list().unwrap();
    assert_eq!(list.iter().map(|h| h.meta.title.as_str()).collect::<Vec<_>>(), ["Cara hemat", "Newer"]);
    assert_eq!((list[0].cost, list[0].questions), (Micros::rupiah(6), 2));
    assert_eq!(history.find("").unwrap(), "cAbc0001", "the newest, pinned or not");
    assert_eq!(history.find("2026").unwrap(), id);
    assert!(matches!(history.find("zz"), Err(HistoryError::Missing(_))));
    assert!(matches!(history.read("../../etc/passwd"), Err(HistoryError::Missing(_))));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&file_of(&history, &id)), mode(history.folder())), (0o600, 0o700));
    }
}

#[test]
fn a_retry_and_an_edit_of_the_first_question_keep_everything() {
    let dir = tempfile::tempdir().unwrap();
    let (history, _) = history(dir.path());
    let mut writer = history.create(None, &meta("t")).unwrap();
    let (question, first) = talk(&mut writer, None, "one", "a");
    let (_, again) = writer.begin(Ask::Again(question.clone()), Some("mine"), "m2").unwrap();
    assert_eq!(again, "mine");
    writer.done(&again, "b", &end(1)).unwrap();
    assert!(writer.begin(Ask::Again(first), None, "m").is_err(), "an answer is not a question");
    assert!(writer.begin(Ask::Again(question), Some("mine"), "m").is_err(), "an id is used once");
    talk(&mut writer, None, "one, better", "c");
    let id = writer.conversation().id.clone();
    drop(writer);
    let read = history.read(&id).unwrap();
    let texts: Vec<&str> = read.branch(None).iter().map(|m| m.text.as_str()).collect();
    assert_eq!(texts, ["one, better", "c"], "the new first question follows nothing");
    assert_eq!(read.branch(Some("mine")).len(), 2);
    assert_eq!(read.cost(), Micros::rupiah(7));
}

#[test]
fn a_file_cut_at_any_byte_is_repaired_and_gone_on_with() {
    let dir = tempfile::tempdir().unwrap();
    let (history, _) = history(dir.path());
    let mut writer = history.create(Some("c1"), &meta("t")).unwrap();
    talk(&mut writer, None, "Halo 🙂", "Ya");
    drop(writer);
    let path = file_of(&history, "c1");
    let whole = fs::read(&path).unwrap();
    let first = whole.iter().position(|b| *b == b'\n').unwrap() + 1;
    for cut in first..whole.len() {
        fs::write(&path, &whole[..cut]).unwrap();
        assert!(history.read("c1").is_ok(), "{cut}");
        let mut writer = history.write("c1").unwrap();
        let before = writer.conversation().messages.len();
        talk(&mut writer, None, "next", "ok");
        drop(writer);
        let read = history.read("c1").unwrap();
        assert_eq!((read.messages.len(), read.read_only), (before + 2, None), "{cut}");
    }
    // Reading alone never changes a file, because another program may be writing its last line.
    fs::write(&path, &whole[..whole.len() - 3]).unwrap();
    history.read("c1").unwrap();
    history.list().unwrap();
    assert_eq!(fs::read(&path).unwrap().len(), whole.len() - 3);
}

#[test]
fn a_damaged_or_newer_file_is_read_and_never_written() {
    let dir = tempfile::tempdir().unwrap();
    let (history, _) = history(dir.path());
    let mut writer = history.create(Some("c1"), &meta("t")).unwrap();
    talk(&mut writer, None, "q", "a");
    drop(writer);
    let path = file_of(&history, "c1");
    let good = fs::read_to_string(&path).unwrap();
    fs::write(&path, good.replacen("{\"t\":\"user\"", "{\"t\":\"user", 1)).unwrap();
    let before = fs::read(&path).unwrap();
    assert_eq!(history.read("c1").unwrap().read_only, Some(ReadOnly::Damaged { line: 3 }));
    let error = history.write("c1").unwrap_err();
    assert_eq!(error.to_string(), "Line 3 of this conversation is damaged. It can be read, not continued.");
    fs::write(&path, good.replacen("\"v\":1", "\"v\":2", 1)).unwrap();
    assert!(matches!(history.write("c1"), Err(HistoryError::ReadOnly(ReadOnly::Newer))));
    assert_ne!(fs::read(&path).unwrap(), before);
    assert_eq!(history.list().unwrap()[0].read_only, Some(ReadOnly::Newer));
}

#[test]
fn repeated_parts_are_taken_out_and_foreign_lines_stay() {
    let dir = tempfile::tempdir().unwrap();
    let (history, clock) = history(dir.path());
    let mut writer = history.create(Some("c1"), &meta("t")).unwrap();
    talk(&mut writer, None, "q", "a");
    drop(writer);
    let path = file_of(&history, "c1");
    fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(b"{\"t\":\"mood\",\"x\":  1}\n").unwrap();
    let mut writer = history.write("c1").unwrap();
    let (_, answer) = writer.begin(Ask::Question(NewQuestion::default()), None, "m").unwrap();
    let mut text = String::new();
    let mut written = 0;
    for _ in 0..200 {
        text.push_str(&"word ".repeat(20));
        written += u32::from(writer.part(&answer, &text).unwrap());
        assert!(!writer.part(&answer, &text).unwrap(), "once a second at most");
        clock.advance(Duration::from_secs(1));
    }
    assert_eq!(written, 200);
    writer.request(&answer, request_id()).unwrap();
    assert!(fs::metadata(&path).unwrap().len() > 10 * text.len() as u64);
    writer.done(&answer, &text, &end(1)).unwrap();
    assert!(fs::metadata(&path).unwrap().len() < 2 * text.len() as u64 + 2_000);
    // The file was replaced: what is written now must land in the new one.
    talk(&mut writer, Some(&answer), "after", "ok");
    let all = writer.conversation().clone();
    drop(writer);
    assert_eq!(history.read("c1").unwrap(), all);
    assert!(fs::read_to_string(&path).unwrap().contains("{\"t\":\"mood\",\"x\":  1}\n"));
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
}

#[test]
fn a_crash_leaves_an_answer_that_can_be_asked_about() {
    let dir = tempfile::tempdir().unwrap();
    let (history, _) = history(dir.path());
    let mut writer = history.create(Some("c1"), &meta("t")).unwrap();
    let (_, answer) = writer.begin(Ask::Question(NewQuestion::default()), None, "m").unwrap();
    writer.request(&answer, request_id()).unwrap();
    writer.part(&answer, "so far").unwrap();
    assert!(history.is_busy("c1"));
    drop(writer);
    assert!(!history.is_busy("c1"));
    let read = history.read("c1").unwrap();
    let open = &read.open_answers()[0];
    assert_eq!((open.unfinished, open.request), (true, Some(request_id())));
    let mut writer = history.write("c1").unwrap();
    let found = End { stop: stop::CUT_OFF.into(), ..end(212) };
    writer.settle(&answer, &found).unwrap();
    assert!(writer.conversation().open_answers().is_empty());
    assert_eq!(writer.conversation().messages[1].text, "so far");
}

fn png(byte: u8) -> Attachment {
    Attachment::from_bytes("a.png", [b"\x89PNG\r\n\x1a\n".as_slice(), &[byte; 40]].concat()).unwrap()
}

fn ask_with(writer: &mut Writer, files: Vec<FileRef>) {
    let new = NewQuestion { text: "look".into(), files, ..NewQuestion::default() };
    writer.begin(Ask::Question(new), None, "m").unwrap();
}

#[test]
fn files_are_kept_once_and_go_with_their_last_conversation() {
    let dir = tempfile::tempdir().unwrap();
    let (history, clock) = history(dir.path());
    let files = history.folder().join("files");
    let shared = history.keep_file(&png(1)).unwrap();
    assert_eq!(history.keep_file(&png(1)).unwrap(), shared);
    let own = history.keep_file(&png(2)).unwrap();
    let draft = history.keep_file(&png(3)).unwrap();
    let mut first = history.create(Some("c1"), &meta("1")).unwrap();
    ask_with(&mut first, vec![shared.clone(), own.clone()]);
    let mut second = history.create(Some("c2"), &meta("2")).unwrap();
    ask_with(&mut second, vec![shared.clone()]);
    assert!(matches!(history.delete("c1"), Err(HistoryError::Busy)));
    drop((first, second));
    assert_eq!(history.load_file(&own).unwrap(), png(2));

    history.delete("c1").unwrap();
    assert!(history.load_file(&own).is_none() && history.load_file(&shared).is_some());
    assert!(history.load_file(&draft).is_some(), "somebody may just be typing the question for it");
    let read = history.read("c2").unwrap();
    assert_eq!(history.turns(&read, None).0[0].files, [png(1)]);
    clock.set(Ms::new(i64::MAX / 4));
    fs::write(files.join(&shared.sha256), "changed").unwrap();
    assert_eq!(history.turns(&read, None).1, ["a.png"], "a changed file is not sent");
    assert_eq!(history.delete_all().unwrap(), 0);
    assert_eq!(fs::read_dir(&files).unwrap().count(), 0);
    assert!(matches!(history.delete("c2"), Err(HistoryError::Missing(_))));
    let odd = FileRef { sha256: "../../secret".into(), ..shared };
    assert!(history.load_file(&odd).is_none());
}

#[test]
fn words_are_found_in_every_place_and_case() {
    let dir = tempfile::tempdir().unwrap();
    let (history, _) = history(dir.path());
    for (id, title, question, answer) in [
        ("c1", "Retry", "say \"HALO Dunia\"\nnow", "baik"),
        ("c2", "Lain", "apa", "ÉCOLE halo"),
        ("c3", "x", "path C:\\new", "y"),
    ] {
        let mut writer = history.create(Some(id), &meta(title)).unwrap();
        talk(&mut writer, None, question, answer);
    }
    let found = |words: &str| {
        let mut ids: Vec<String> = history.search(words, 9).unwrap().into_iter().map(|h| h.conversation).collect();
        ids.sort();
        ids
    };
    assert_eq!(found("halo"), ["c1", "c2"]);
    assert_eq!(found("\"halo dunia\""), ["c1"]);
    assert_eq!(found("école"), ["c2"]);
    assert_eq!(found("c:\\NEW"), ["c3"]);
    assert_eq!(found("retry"), ["c1"]);
    assert!(found("t\":\"user").is_empty() && found(" ").is_empty() && found(".*").is_empty());
    let hit = &history.search("dunia", 9).unwrap()[0];
    assert_eq!((hit.around.as_str(), hit.title.as_str()), ("say \"HALO Dunia\" now", "Retry"));
    assert_eq!(history.search("a", 2).unwrap().len(), 2);
}

#[test]
fn a_conversation_travels_as_markdown_json_and_zip() {
    let dir = tempfile::tempdir().unwrap();
    let (history, _) = history(dir.path());
    let picture = history.keep_file(&png(1)).unwrap();
    let mut writer = history.create(Some("c1"), &meta("Hemat")).unwrap();
    let (question, first) = talk(&mut writer, None, "Cara hemat?", "Pakai **cache**.");
    let (_, again) = writer.begin(Ask::Again(question), None, "m2").unwrap();
    writer.done(&again, "", &End { stop: stop::BROKEN.into(), cost: None, ..end(0) }).unwrap();
    let new = NewQuestion { parent: Some(first), text: "Ini?".into(), files: vec![picture], ..NewQuestion::default() };
    let (_, last) = writer.begin(Ask::Question(new), None, "m").unwrap();
    writer.done(&last, "Tidak.", &end(41)).unwrap();
    drop(writer);
    let read = history.read("c1").unwrap();
    let markdown = history::to_markdown(&read, &Zone::jakarta());
    let wanted = "# Hemat\n\n## You, 23 December 2026, 14:00 WIB\n\nCara hemat?\n\n## m, 23 December 2026, 14:00 WIB\n\n\
                  Pakai **cache**.\n\n_Rp 3,00, 5 in, 7 out_\n\n## You, 23 December 2026, 14:00 WIB\n\nIni?\n\n- File: a.png\n\n\
                  ## m, 23 December 2026, 14:00 WIB\n\nTidak.\n\n_Rp 41,00, 5 in, 7 out_\n";
    assert_eq!(markdown, wanted);

    let copy = history::from_json(&history, &history::to_json(&read)).unwrap();
    let copied = history.read(&copy).unwrap();
    let shape = |c: &history::Conversation| {
        c.messages
            .iter()
            .map(|m| (m.id.clone(), m.parent.clone(), m.text.clone(), m.end().map(|e| e.cost)))
            .collect::<Vec<_>>()
    };
    assert_eq!((shape(&copied), copied.meta.title.as_str()), (shape(&read), "Hemat"));
    assert!(matches!(&copied.messages[3].said, Said::Question { files } if files.len() == 1));
    for bad in ["", "{}", "[]", &history::to_json(&read).replace("conversation-1", "conversation-2")] {
        assert!(matches!(history::from_json(&history, bad), Err(HistoryError::NotAnExport)));
    }

    let mut raw = std::io::Cursor::new(Vec::new());
    assert_eq!(history::export_all(&history, &Zone::jakarta(), &mut raw).unwrap(), 2);
    let mut zip = zip::ZipArchive::new(raw).unwrap();
    assert_eq!(zip.len(), 5);
    let mut text = String::new();
    std::io::Read::read_to_string(&mut zip.by_name("c1.md").unwrap(), &mut text).unwrap();
    assert_eq!(text, wanted);
}
