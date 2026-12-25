//! A home folder of its own for the set-up of coding tools.

use std::fs;
use std::path::PathBuf;

use blance_client::places::{Places, System, Vars};
use blance_client::setup::{Edit, Facts, Found, Picks, Plan, SetupError, TakenBack, Tool, Undone, find, plan, undo};
use blance_common::TestClock;
use blance_shapes::Endpoint::{Chat, Messages, Responses};
use blance_shapes::ModelCard;

use super::facts::{KEY, card};
use super::secret;

pub const API: &str = "https://api.example.com";

pub fn cards() -> Vec<ModelCard> {
    vec![
        card("claude-opus-5-6", &[Messages, Chat], "x"),
        card("claude-sonnet-5-6", &[Messages, Chat], "x"),
        card("claude-haiku-4-5", &[Messages, Chat], "x"),
        card("gpt-6", &[Responses, Messages, Chat], "x"),
    ]
}

pub struct Bench {
    pub dir: tempfile::TempDir,
    pub vars: Vars,
    pub places: Places,
    pub facts: Facts,
    pub clock: TestClock,
}

impl Bench {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        // The real path, because the library shows the file behind every link.
        let home = fs::canonicalize(dir.path()).unwrap();
        let vars = Vars::from_pairs([("HOME", home.to_str().unwrap()), ("PATH", home.join("bin").to_str().unwrap())]);
        let places = Places::find(&vars, System::Linux).unwrap();
        let facts = Facts {
            api: API.into(),
            service: "BlanceAI".into(),
            program: "/opt/blance/blance".into(),
            program_on_path: true,
            picks: Picks { models: cards(), wished: None },
            key: secret(KEY),
            small_balance: false,
        };
        Self { dir, vars, places, facts, clock: TestClock::default() }
    }

    /// What is known about a tool. `true`: together with our address.
    pub fn find(&self, tool: Tool, api: bool) -> Found {
        find(tool, &self.vars, &self.places, api.then_some(API))
    }

    /// Where the settings of a tool are. The folder is made.
    pub fn settings(&self, tool: Tool) -> PathBuf {
        let path = self.find(tool, true).settings.unwrap();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        path
    }

    pub fn write(&self, tool: Tool, text: &str) -> PathBuf {
        let path = self.settings(tool);
        fs::write(&path, text).unwrap();
        path
    }

    pub fn plan(&self, tool: Tool) -> Result<Plan, SetupError> {
        plan(tool, &self.facts, &self.vars, &self.places)
    }

    pub fn edit(&self, tool: Tool) -> Edit {
        match self.plan(tool).unwrap() {
            Plan::Edit(edit) => *edit,
            other => panic!("{other:?}"),
        }
    }

    /// Sets a tool up and gives the copy of the old file.
    pub fn set_up(&self, tool: Tool) -> Option<PathBuf> {
        self.edit(tool).apply(&self.clock).unwrap().copy
    }

    /// As on a computer that these settings were copied to.
    pub fn forget_the_notes(&self) {
        fs::remove_dir_all(self.places.config.join("setup")).unwrap();
    }

    /// Takes every change of a tool back.
    pub fn undo_all(&self, tool: Tool) -> Result<Vec<TakenBack>, SetupError> {
        undo(tool, &self.vars, &self.places, Some(API), &self.clock)
    }

    /// Takes the only change of a tool back.
    pub fn undo(&self, tool: Tool) -> Undone {
        let mut done = self.undo_all(tool).unwrap();
        assert_eq!(done.len(), 1, "{done:?}");
        done.remove(0).how
    }
}
