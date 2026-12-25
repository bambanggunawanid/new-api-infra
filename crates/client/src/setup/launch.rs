use std::path::PathBuf;

use blance_common::Secret;
use blance_shapes::Endpoint;
use serde_json::{Map, Value};

use super::files::{program_name, settings_file};
use super::steps::no_temperature;
use super::tools::{claude_code, codex};
use super::{Facts, SetupError, Tool, find_program, toml};
use crate::files::write_private;
use crate::places::{Places, System, Vars};

/// How to start a tool with our settings: `blance run`. No file of the customer is changed.
#[derive(Debug)]
pub struct Launch {
    pub program: PathBuf,
    /// Put these before the customer's own arguments.
    pub args: Vec<String>,
    pub variables: Vec<(&'static str, Secret<String>)>,
}

/// The program of a tool that [`launch`] can start.
///
/// # Errors
/// [`SetupError::CannotStart`], [`SetupError::NotInstalled`]
pub fn program_to_start(tool: Tool, vars: &Vars) -> Result<PathBuf, SetupError> {
    if !tool.can_start() {
        return Err(SetupError::CannotStart(tool.name()));
    }
    program_name(tool).and_then(|name| find_program(name, vars)).ok_or(SetupError::NotInstalled(tool.name()))
}

/// Prepares the start of a tool. Files that it writes are ours alone.
///
/// # Errors
/// The tool is not installed, cannot be started in this way, or no model fits.
pub fn launch(tool: Tool, facts: &Facts, vars: &Vars, places: &Places) -> Result<Launch, SetupError> {
    let cannot = || SetupError::CannotStart(tool.name());
    let program = program_to_start(tool, vars)?;
    let write = |path: &PathBuf, text: &str| {
        write_private(path, text.as_bytes())
            .map_err(|e| SetupError::Files { path: places.short(path), why: crate::one_line(&e.to_string()) })
    };
    let (args, variables) = match tool {
        Tool::ClaudeCode => {
            let mut settings = Map::new();
            for (path, value) in claude_code(facts)? {
                put(&mut settings, &path, value);
            }
            let path = places.config.join("setup").join("claude-run.json");
            write(&path, &format!("{:#}\n", Value::Object(settings)))?;
            (vec!["--settings".to_owned(), path.display().to_string()], Vec::new())
        }
        Tool::Codex => {
            let text = toml::text_with("", &codex(facts)?)?;
            let folder = settings_file(tool, vars, &places.home, System::this()).ok_or_else(cannot)?;
            write(&folder.with_file_name("blance.config.toml"), &text)?;
            (vec!["--profile".to_owned(), "blance".to_owned()], Vec::new())
        }
        Tool::Aider => {
            let model = facts.picks.one(Endpoint::Chat, tool)?;
            let variables = vec![
                ("OPENAI_API_BASE", Secret::new(format!("{}/v1", facts.api))),
                ("OPENAI_API_KEY", facts.key.clone()),
            ];
            let path = places.config.join("setup").join("aider-run.yml");
            write(&path, &format!("{}\n", no_temperature(&model.id)))?;
            let args =
                ["--model", &format!("openai/{}", model.id), "--model-settings-file", &path.display().to_string()];
            (args.map(str::to_owned).to_vec(), variables)
        }
        _ => return Err(cannot()),
    };
    Ok(Launch { program, args, variables })
}

fn put(into: &mut Map<String, Value>, path: &[String], value: Value) {
    match path {
        [] => {}
        [name] => {
            into.insert(name.clone(), value);
        }
        [name, rest @ ..] => {
            let inner = into.entry(name.clone()).or_insert_with(|| Value::Object(Map::new()));
            if let Value::Object(inner) = inner {
                put(inner, rest, value);
            }
        }
    }
}
