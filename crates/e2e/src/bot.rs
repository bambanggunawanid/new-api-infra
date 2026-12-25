//! The bots for Telegram as a finished program beside the servers.

use std::fs::File;
use std::path::PathBuf;
use std::process::Child;
use std::time::Duration;

use rustix::process::{Pid, Signal, kill_process};

use crate::programs::{Program, wait};
use crate::stack::BOT_TOKEN;
use crate::{Slot, Stack};

/// The group of the operators.
pub const OPERATORS: i64 = -1_001;

/// A running bot. It ends when it is dropped.
pub struct Bot {
    child: Child,
    log: PathBuf,
}

impl Stack {
    /// Starts the program with both bots, and lets customers ask models there or not. Both places for a server are in its
    /// settings, whether somebody is there or not.
    pub fn bot(&self, chat: bool) -> Bot {
        let telegram = &self.outside.telegram;
        telegram.ops().knows(OPERATORS);
        let settings = [
            ("BOT_SERVICE_TOKEN", BOT_TOKEN.to_owned()),
            ("TG_BOT_TOKEN", telegram.token().to_owned()),
            ("TG_OPS_BOT_TOKEN", telegram.ops().token().to_owned()),
            ("TG_OPS_CHAT_ID", OPERATORS.to_string()),
            ("BOT_CHAT", if chat { "on" } else { "off" }.to_owned()),
            ("TEST_CLOCK_FILE", self.folder().join("clock").display().to_string()),
            ("TEST_BASE_URLS", format!("{{\"telegram\":\"{}\"}}", telegram.url())),
        ];
        let lines: String = settings.iter().map(|(name, value)| format!("{name}='{value}'\n")).collect();
        let number = (1..).find(|n| !self.folder().join(format!("bot-{n}.log")).exists()).unwrap();
        let file = self.folder().join("bot.env");
        std::fs::write(&file, lines).unwrap();
        let path = self.folder().join(format!("bot-{number}.log"));
        let log = File::create(&path).unwrap();
        let program = std::fs::read(Program::Bot.path()).unwrap();
        let name = b"TEST_BASE_URLS";
        assert!(
            program.windows(name.len()).any(|part| part == name),
            "this is no test build: it would talk to Telegram"
        );
        let mut command = Program::Bot.command();
        command.env("BLANCE_SETTINGS", file).env("BOT_CORE_URLS", self.internal_addresses());
        let child = command.stdout(log.try_clone().unwrap()).stderr(log).spawn().unwrap();
        Bot { child, log: path }
    }

    /// The doors for the bot of the servers that run.
    fn internal_addresses(&self) -> String {
        let running = [Slot::Blue, Slot::Green].into_iter().filter(|slot| self.is_running(*slot));
        running.map(|slot| self.listeners(slot)[2].clone()).collect::<Vec<_>>().join(",")
    }
}

impl Bot {
    /// What it has written into its log so far.
    pub fn log(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }

    /// Asks it to stop and waits for its end.
    pub async fn stop(mut self) -> bool {
        kill_process(Pid::from_child(&self.child), Signal::TERM).unwrap();
        wait(&mut self.child, Duration::from_secs(60)).await.is_some_and(|status| status.success())
    }

    /// Ends it as a crash would.
    pub async fn kill9(mut self) {
        let _ = self.child.kill();
        wait(&mut self.child, Duration::from_secs(60)).await;
    }
}

impl Drop for Bot {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if std::thread::panicking() {
            eprintln!("--- the log of the bot ---\n{}", self.log());
        }
    }
}
