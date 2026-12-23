//! The finished program in a real terminal: what stands on its screen, and what its keys do.

use std::io::{Read, Write};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

use crate::house::{House, Memory, Person};

/// The program, its keyboard and its screen.
pub struct Terminal {
    child: Box<dyn Child + Send + Sync>,
    keyboard: Box<dyn Write + Send>,
    screen: Arc<Mutex<vt100::Parser>>,
    raw: Arc<Mutex<Vec<u8>>>,
    master: Box<dyn MasterPty + Send>,
    /// Kept as long as the program runs in it.
    pub home: Option<Person>,
}

impl Terminal {
    pub fn start(person: &Person, words: &[&str], columns: u16, rows: u16) -> Self {
        let size = PtySize { rows, cols: columns, pixel_width: 0, pixel_height: 0 };
        let pair = native_pty_system().openpty(size).unwrap();
        let mut command = CommandBuilder::new(env!("CARGO_BIN_EXE_blance"));
        command.env_clear();
        for (name, value) in [("TERM", "xterm-256color"), ("COLORTERM", "truecolor"), ("LANG", "en_US.UTF-8")] {
            command.env(name, value);
        }
        for (name, value) in &person.vars {
            command.env(name, value);
        }
        // Nothing of this program goes anywhere but to the stand-in.
        command.env("NO_PROXY", "*");
        // Where a measurement of the coverage wants its numbers.
        if let Ok(file) = std::env::var("LLVM_PROFILE_FILE") {
            command.env("LLVM_PROFILE_FILE", file);
        }
        command.args(words);
        command.cwd(person.folder.path());
        let child = pair.slave.spawn_command(command).unwrap();
        drop(pair.slave);
        let parser = vt100::Parser::new(rows.try_into().unwrap(), columns.try_into().unwrap(), 1000);
        let (screen, raw) = (Arc::new(Mutex::new(parser)), Arc::new(Mutex::new(Vec::new())));
        let mut from = pair.master.try_clone_reader().unwrap();
        let (to, all) = (screen.clone(), raw.clone());
        std::thread::spawn(move || {
            let mut piece = [0_u8; 8192];
            while let Ok(count @ 1..) = from.read(&mut piece) {
                all.lock().unwrap().extend_from_slice(&piece[..count]);
                to.lock().unwrap().process(&piece[..count]);
            }
        });
        Self { child, keyboard: pair.master.take_writer().unwrap(), screen, raw, master: pair.master, home: None }
    }

    pub fn text(&self) -> String {
        self.screen.lock().unwrap().screen().contents()
    }

    /// Everything that was ever written, with its codes.
    pub fn raw(&self) -> String {
        String::from_utf8_lossy(&self.raw.lock().unwrap()).into_owned()
    }

    /// Waits until this was written, codes included.
    pub async fn wrote(&self, text: &str) {
        let end = Instant::now() + Duration::from_secs(20);
        while !self.raw().contains(text) {
            assert!(Instant::now() < end, "waited for {text:?}");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    pub fn drawing(&self, theme: blance_tiles::colour::Theme) -> String {
        let screen = self.screen.lock().unwrap();
        let rows = u16::from(screen.screen().size().0);
        crate::photo::drawing(screen.screen(), rows, theme)
    }

    /// Waits until something is true about the screen.
    #[track_caller]
    pub fn wait<F: Fn(&str) -> bool>(&self, what: &str, is: F) -> impl Future<Output = ()> + use<F> {
        let (screen, what) = (self.screen.clone(), what.to_owned());
        let from = std::panic::Location::caller();
        async move {
            let end = Instant::now() + Duration::from_secs(20);
            loop {
                let text = screen.lock().unwrap().screen().contents();
                if is(&text) {
                    return;
                }
                assert!(Instant::now() < end, "{from}: waited for {what}, the screen is\n{text}");
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }
    }

    #[track_caller]
    pub fn sees(&self, text: &str) -> impl Future<Output = ()> + use<> {
        let wanted = text.to_owned();
        self.wait(text, move |screen| screen.contains(&wanted))
    }

    #[track_caller]
    pub fn sees_no_more(&self, text: &str) -> impl Future<Output = ()> + use<> {
        let unwanted = text.to_owned();
        self.wait(&format!("the end of {text}"), move |screen| !screen.contains(&unwanted))
    }

    pub fn keys(&mut self, keys: &str) {
        self.keyboard.write_all(keys.as_bytes()).unwrap();
        self.keyboard.flush().unwrap();
    }

    pub fn resize(&self, columns: u16, rows: u16) {
        self.master.resize(PtySize { rows, cols: columns, pixel_width: 0, pixel_height: 0 }).unwrap();
        self.screen.lock().unwrap().screen_mut().set_size(rows.try_into().unwrap(), columns.try_into().unwrap());
    }

    pub fn signal(&self, name: &str) {
        let id = self.child.process_id().unwrap().to_string();
        assert!(std::process::Command::new("kill").args([name, &id]).status().unwrap().success());
    }

    /// Waits for the end and gives the exit code.
    pub async fn ended(&mut self) -> u32 {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status.exit_code();
            }
            assert!(Instant::now() < end, "it did not end, the screen is\n{}", self.text());
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Signed in, with everything in files below its own home folder.
pub fn person(house: &House) -> Person {
    let mut person = Person::new(house);
    // The finished program finds no keychain either, so the sign-in goes into the file that it reads.
    person.sign_in_with(house, crate::house::now(), Box::new(Memory::broken()));
    person.set("BLANCE_NO_UPDATE_CHECK", "1");
    person.set("TEST_CLOCK_FILE", &person.home("clock").display().to_string());
    person
}
