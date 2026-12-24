//! Claude Code and Codex with their own screens, as a customer meets them: the first start, a question, the list of models.

use std::io::{Read as _, Write};
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use blance_testkit::Answer;
use portable_pty::{Child, CommandBuilder, PtySize, native_pty_system};

use crate::common::{GPT_MINI, PATIENCE, Shop, others};
use crate::docs::Page;
use crate::setup::Home;

type Keyboard = Arc<Mutex<Box<dyn Write + Send>>>;

/// A program in a terminal of 120 by 50.
struct Screen {
    child: Box<dyn Child + Send + Sync>,
    keyboard: Keyboard,
    parser: Arc<Mutex<vt100::Parser>>,
}

/// What a terminal answers when a program asks where the cursor is and what it can do.
fn answers(piece: &[u8]) -> &'static str {
    let asks = |code: &[u8]| piece.windows(code.len()).any(|part| part == code);
    match (asks(b"\x1b[6n"), asks(b"\x1b[c")) {
        (true, true) => "\x1b[1;1R\x1b[?62;22c",
        (true, false) => "\x1b[1;1R",
        (false, true) => "\x1b[?62;22c",
        (false, false) => "",
    }
}

impl Screen {
    /// Starts what this command describes.
    fn start(command: &Command, folder: &Path) -> Self {
        let size = PtySize { rows: 50, cols: 120, pixel_width: 0, pixel_height: 0 };
        let pair = native_pty_system().openpty(size).unwrap();
        let mut own = CommandBuilder::new(command.get_program());
        own.args(command.get_args());
        own.env_clear();
        for (name, value) in command.get_envs().filter_map(|(name, value)| Some((name, value?))) {
            own.env(name, value);
        }
        own.env("TERM", "xterm-256color");
        own.cwd(folder);
        let child = pair.slave.spawn_command(own).unwrap();
        drop(pair.slave);
        let parser = Arc::new(Mutex::new(vt100::Parser::new(
            size.rows.try_into().unwrap(),
            size.cols.try_into().unwrap(),
            1000,
        )));
        let keyboard: Keyboard = Arc::new(Mutex::new(pair.master.take_writer().unwrap()));
        let mut from = pair.master.try_clone_reader().unwrap();
        let (to, reply) = (parser.clone(), keyboard.clone());
        std::thread::spawn(move || {
            // The terminal lives as long as somebody reads from it.
            let _master = pair.master;
            let mut piece = [0_u8; 8192];
            while let Ok(count @ 1..) = from.read(&mut piece) {
                to.lock().unwrap().process(&piece[..count]);
                let _ = reply.lock().unwrap().write_all(answers(&piece[..count]).as_bytes());
            }
        });
        Self { child, keyboard, parser }
    }

    fn text(&self) -> String {
        self.parser.lock().unwrap().screen().contents()
    }

    fn keys(&self, keys: &str) {
        let mut keyboard = self.keyboard.lock().unwrap();
        keyboard.write_all(keys.as_bytes()).unwrap();
        keyboard.flush().unwrap();
    }

    /// Waits for these words. On the way it answers each of these questions of a first start once, with these keys.
    async fn reaches(&self, words: &str, questions: &[(&str, &str)]) {
        let end = Instant::now() + PATIENCE;
        let mut left = questions.to_vec();
        loop {
            let text = self.text();
            if text.contains(words) {
                return;
            }
            if let Some(at) = left.iter().position(|(question, _)| text.contains(question)) {
                for key in left.remove(at).1.split_inclusive(['B', '\r']) {
                    self.keys(key);
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
            assert!(Instant::now() < end, "waited for {words:?}, the screen is\n{text}");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Types a line and presses Enter until this answer stands there: a program takes Enter for a part of a paste when
    /// it comes with the words.
    async fn asks(&self, line: &str, answer: &str) {
        self.keys(line);
        self.reaches(line, &[]).await;
        let end = Instant::now() + PATIENCE;
        while !self.text().contains(answer) {
            assert!(Instant::now() < end, "waited for {answer:?}, the screen is\n{}", self.text());
            tokio::time::sleep(Duration::from_millis(700)).await;
            if !self.text().contains(answer) {
                self.keys("\r");
            }
        }
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The lines of the page in a shell, with the real program behind its name.
fn shell(home: &Home, lines: &str, name: &str) -> Command {
    let _ = std::os::unix::fs::symlink(others().join("node/node_modules/.bin").join(name), home.path("bin").join(name));
    std::fs::create_dir_all(home.path("work")).unwrap();
    let mut command = home.command("bash");
    command.arg("-ec").arg(lines).env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1").env("DISABLE_AUTOUPDATER", "1");
    command
}

#[tokio::test]
#[ignore = "needs the programs of others: crates/e2e/clients/run.sh"]
async fn e37_claude_code_with_its_screen_never_asks_for_a_login_and_lists_our_models() {
    let shop = Shop::open().await;
    let page = Page::read(&shop, "coding-tools").await;
    shop.model().always(Answer::text("Selamat pagi."));
    let by_hand =
        page.block("Set up Claude Code by hand", "bash").text.replace("YOUR_API_KEY", shop.key.secret.expose());
    for (lines, by_command) in [(by_hand.as_str(), false), ("claude", true)] {
        let home = Home::with_key(&shop).await;
        if by_command {
            home.blance("setup claude-code --yes").await.good();
        }
        let screen = Screen::start(&shell(&home, lines, "claude"), &home.path("work"));
        // Whether there is a login or not, this variable makes it ask first, as the page says.
        if !by_command {
            let other = Home::new(&shop);
            let lines = lines.replace("ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_API_KEY");
            let screen = Screen::start(&shell(&other, &lines, "claude"), &other.path("work"));
            screen.reaches("Do you want to use this API key?", &[("text style", "\r")]).await;
        }
        let first = [("text style", "\r"), ("Security notes", "\r"), ("Trust this folder?", "\x1b[B\r")];
        screen.reaches("API Usage Billing", &first).await;
        screen.asks("Halo", "Selamat pagi.").await;
        // It gives its own names to the three families, and says of the others where it has them from.
        screen.asks("/model", "Select model").await;
        for says in ["Sonnet 5.6", "Haiku 5.5", "From gateway (claude-opus-5-5)", "From gateway (claude-fable-5-2)"] {
            screen.reaches(says, &[]).await;
        }
    }
    shop.is_honest();
    shop.is_clean().await;
}

#[tokio::test]
#[ignore = "needs the programs of others: crates/e2e/clients/run.sh"]
async fn e37_codex_with_its_screen_never_asks_for_a_login() {
    let shop = Shop::open().await;
    let page = Page::read(&shop, "coding-tools").await;
    shop.model().always(Answer::text("Selamat pagi."));
    let block = page.block("Set up Codex by hand", "toml").text.replace("YOUR_OPENAI_MODEL", GPT_MINI);
    let by_hand = page.block("Set up Codex by hand", "bash").text.replace("YOUR_API_KEY", shop.key.secret.expose());
    for (lines, by_command) in [(by_hand.as_str(), false), ("codex", true)] {
        let home = Home::with_key(&shop).await;
        if by_command {
            home.blance(&format!("setup codex -m {GPT_MINI} --yes")).await.good();
        } else {
            home.write(".codex/config.toml", &block);
        }
        let screen = Screen::start(&shell(&home, lines, "codex"), &home.path("work"));
        screen.reaches("To get started", &[("Do you trust", "\r")]).await;
        screen.asks("Halo", "Selamat pagi.").await;
    }
    shop.is_honest();
    shop.is_clean().await;
}
