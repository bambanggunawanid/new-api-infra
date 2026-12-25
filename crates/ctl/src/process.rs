use std::collections::BTreeMap;
use std::io::{Read, Write as _};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use crate::trouble::{Result, Trouble};

/// The most text that is kept from one stream of a program. The rest is read and dropped.
const KEEP: usize = 4 * 1024 * 1024;

/// One program to start: a list of arguments, never a line for a shell.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Call {
    pub program: String,
    pub args: Vec<String>,
    /// Values that must not show in the list of processes travel here.
    pub env: BTreeMap<String, String>,
    pub input: Option<String>,
    pub limit: Duration,
}

impl Call {
    pub fn new(program: &str) -> Self {
        Self { program: program.to_owned(), limit: Duration::from_secs(60), ..Self::default() }
    }

    #[must_use]
    pub fn arg(mut self, arg: impl Into<String>) -> Self {
        self.args.push(arg.into());
        self
    }

    #[must_use]
    pub fn args<S: Into<String>>(mut self, args: impl IntoIterator<Item = S>) -> Self {
        self.args.extend(args.into_iter().map(Into::into));
        self
    }

    #[must_use]
    pub fn env(mut self, name: &str, value: &str) -> Self {
        self.env.insert(name.to_owned(), value.to_owned());
        self
    }

    #[must_use]
    pub const fn within(mut self, limit: Duration) -> Self {
        self.limit = limit;
        self
    }

    /// Program and arguments for a message. Values from `env` are never part of it.
    pub fn shown(&self) -> String {
        std::iter::once(self.program.as_str()).chain(self.args.iter().map(String::as_str)).collect::<Vec<_>>().join(" ")
    }
}

/// What a program left behind.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Output {
    /// Exit code; -1 when a signal ended it.
    pub code: i32,
    pub out: Vec<u8>,
    pub err: String,
}

impl Output {
    pub const fn ok(&self) -> bool {
        self.code == 0
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.out).trim().to_owned()
    }

    /// The last lines a person needs to see: the error stream, or the output when that is empty.
    pub fn tail(&self) -> String {
        let text = if self.err.trim().is_empty() { self.text() } else { self.err.trim().to_owned() };
        let lines: Vec<&str> = text.lines().rev().take(6).collect();
        let text = lines.into_iter().rev().collect::<Vec<_>>().join("\n    ");
        text.chars().take(1200).collect()
    }
}

/// Starts programs on this machine. Tests put a list of answers here.
pub trait Runner {
    fn run(&self, call: &Call) -> Result<Output>;

    /// Runs with this terminal attached, for logs and for typing. Returns the exit code.
    fn attach(&self, call: &Call) -> Result<i32>;

    /// Runs and refuses every exit code but 0.
    fn must(&self, call: &Call) -> Result<Output> {
        let output = self.run(call)?;
        if output.ok() {
            Ok(output)
        } else {
            Err(Trouble::new(format!("{} ended with code {}\n    {}", short(call), output.code, output.tail())))
        }
    }
}

fn short(call: &Call) -> String {
    let text = call.shown();
    if text.chars().count() > 160 { format!("{} …", text.chars().take(160).collect::<String>()) } else { text }
}

/// The real thing.
#[derive(Clone, Copy, Debug, Default)]
pub struct System;

impl System {
    fn command(call: &Call) -> Command {
        let mut command = Command::new(&call.program);
        command.args(&call.args).envs(&call.env);
        command
    }
}

impl Runner for System {
    fn run(&self, call: &Call) -> Result<Output> {
        let mut child = Self::command(call)
            .stdin(if call.input.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| cannot_start(call, &error))?;
        if let (Some(text), Some(mut pipe)) = (&call.input, child.stdin.take()) {
            // A program that does not read its input may already be gone. Its exit code says more than this error.
            let _ = pipe.write_all(text.as_bytes());
        }
        let (Some(out), Some(err)) = (child.stdout.take(), child.stderr.take()) else {
            return Err(Trouble::new(format!("{} has no output to read", short(call))));
        };
        let (out, err) = (reader(out), reader(err));
        let code = wait(&mut child, call)?;
        // A grandchild may keep the pipe open after the program has ended: do not wait for it for ever.
        let take = |from: mpsc::Receiver<Vec<u8>>| from.recv_timeout(Duration::from_secs(5)).unwrap_or_default();
        Ok(Output { code, out: take(out), err: String::from_utf8_lossy(&take(err)).into_owned() })
    }

    fn attach(&self, call: &Call) -> Result<i32> {
        let status = Self::command(call).status().map_err(|error| cannot_start(call, &error))?;
        Ok(status.code().unwrap_or(-1))
    }
}

fn wait(child: &mut Child, call: &Call) -> Result<i32> {
    let end = Instant::now() + call.limit;
    let mut nap = Duration::from_millis(2);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status.code().unwrap_or(-1)),
            Ok(None) if Instant::now() >= end => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Trouble::new(format!(
                    "{} did not finish within {} seconds",
                    short(call),
                    call.limit.as_secs()
                )));
            }
            Ok(None) => thread::sleep(nap),
            Err(error) => return Err(Trouble::new(format!("{}: {error}", short(call)))),
        }
        nap = (nap * 2).min(Duration::from_millis(100));
    }
}

fn reader(mut from: impl Read + Send + 'static) -> mpsc::Receiver<Vec<u8>> {
    let (give, take) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let mut kept = Vec::new();
        let mut part = vec![0; 64 * 1024];
        while let Ok(count) = from.read(&mut part) {
            if count == 0 {
                break;
            }
            let room = KEEP.saturating_sub(kept.len()).min(count);
            kept.extend_from_slice(&part[..room]);
        }
        let _ = give.send(kept);
    });
    take
}

fn cannot_start(call: &Call, error: &std::io::Error) -> Trouble {
    if error.kind() == std::io::ErrorKind::NotFound {
        Trouble::new(format!("The program {} is not installed.", call.program))
            .next("sudo bash /opt/blance/host/bootstrap.sh")
    } else {
        Trouble::new(format!("{} did not start: {error}", call.program))
    }
}

/// Runs a program and sends what it writes to a file instead of keeping it in memory.
pub fn run_to_file(call: &Call, to: &PathBuf) -> Result<()> {
    let file = std::fs::File::create(to).map_err(|error| Trouble::file(to, &error))?;
    let mut child = System::command(call)
        .stdin(Stdio::null())
        .stdout(file)
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| cannot_start(call, &error))?;
    let errors = child.stderr.take().map(reader);
    let code = wait(&mut child, call)?;
    if code == 0 {
        return Ok(());
    }
    let err = errors.and_then(|e| e.recv_timeout(Duration::from_secs(5)).ok()).unwrap_or_default();
    let output = Output { code, out: Vec::new(), err: String::from_utf8_lossy(&err).into_owned() };
    Err(Trouble::new(format!("{} ended with code {code}\n    {}", short(call), output.tail())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_never_read_by_a_shell() {
        let output = System.run(&Call::new("echo").arg("$HOME; rm -rf *")).unwrap();
        assert_eq!(output.text(), "$HOME; rm -rf *");
    }

    #[test]
    fn a_program_that_hangs_is_ended() {
        let start = Instant::now();
        let error = System.run(&Call::new("sleep").arg("30").within(Duration::from_millis(50))).unwrap_err();
        assert!(error.what.contains("did not finish"), "{error}");
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_missing_program_says_what_to_do() {
        let error = System.run(&Call::new("no-such-program-here")).unwrap_err();
        assert!(error.what.contains("not installed"));
        assert!(error.next.is_some());
    }

    #[test]
    fn a_failure_shows_the_code_and_the_last_lines_but_no_secret() {
        let call = Call::new("sh").args(["-c", "echo one >&2; exit 7"]).env("TOKEN", "hunter2");
        let error = System.must(&call).unwrap_err();
        assert!(error.what.contains("code 7") && error.what.contains("one"), "{error}");
        assert!(!error.to_string().contains("hunter2"));
    }

    #[test]
    fn input_reaches_the_program_and_much_output_does_not_block_it() {
        let call = Call { input: Some("abc".to_owned()), ..Call::new("cat") };
        assert_eq!(System.run(&call).unwrap().text(), "abc");
        let output = System.run(&Call::new("head").args(["-c", "9000000", "/dev/zero"])).unwrap();
        assert_eq!(output.out.len(), KEEP);
    }
}
