use std::path::{Path, PathBuf};

use super::Tool;
use super::note::{self, LARGEST};
use super::ours;
use crate::files::{behind_links, read_at_most};
use crate::places::{Places, System, Vars};

/// What is known about a tool on this computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub tool: Tool,
    /// Its program is on the path, or its settings folder is there.
    pub installed: bool,
    /// The file that `blance setup` would change.
    pub settings: Option<PathBuf>,
    /// Our entries are in that file, whoever wrote them there.
    pub set_up: bool,
}

/// Looks for a tool. Nothing is started and nothing is written. `api` is our address for model requests, if it is known.
pub fn find(tool: Tool, vars: &Vars, places: &Places, api: Option<&str>) -> Found {
    let settings = settings_file(tool, vars, &places.home, System::this());
    let folder = settings.as_ref().and_then(|path| path.parent()).is_some_and(Path::is_dir);
    let program = program_name(tool).is_some_and(|name| find_program(name, vars).is_some());
    let set_up = settings.as_deref().is_some_and(|path| is_set_up(tool, path, places, api));
    Found { tool, installed: folder || program, settings, set_up }
}

/// The file decides. Our note only helps to recognise what is in it.
fn is_set_up(tool: Tool, path: &Path, places: &Places, api: Option<&str>) -> bool {
    let Ok(Some(raw)) = read_at_most(path, LARGEST) else { return false };
    let Ok(text) = String::from_utf8(raw) else { return false };
    if ours::look(tool, &text, api).is_ok_and(|found| found.is_some()) {
        return true;
    }
    // These two cannot be recognised without our address.
    matches!(tool, Tool::Zed | Tool::Continue)
        && note::of(tool, &behind_links(path), places).is_some_and(|note| {
            let note = note.in_force(tool, &text);
            note.block.as_ref().is_some_and(|block| text.contains(block.as_str()))
                || note.entries.iter().any(|entry| ours::still_says(tool, &text, &entry.path, &entry.new))
        })
}

pub(super) const fn program_name(tool: Tool) -> Option<&'static str> {
    match tool {
        Tool::ClaudeCode => Some("claude"),
        Tool::Codex => Some("codex"),
        Tool::OpenCode => Some("opencode"),
        Tool::Zed => Some("zed"),
        Tool::VsCode => Some("code"),
        Tool::Aider => Some("aider"),
        Tool::Llm => Some("llm"),
        Tool::Continue | Tool::Cline | Tool::OpenAiSdk | Tool::AnthropicSdk => None,
    }
}

/// The settings file of a tool, whether it exists or not.
pub(super) fn settings_file(tool: Tool, vars: &Vars, home: &Path, system: System) -> Option<PathBuf> {
    let from = |name: &str| vars.get(name).map(PathBuf::from).filter(|p| p.is_absolute());
    let config = || from("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"));
    Some(match tool {
        Tool::ClaudeCode => from("CLAUDE_CONFIG_DIR").unwrap_or_else(|| home.join(".claude")).join("settings.json"),
        Tool::Codex => from("CODEX_HOME").unwrap_or_else(|| home.join(".codex")).join("config.toml"),
        Tool::OpenCode => {
            let folder = config().join("opencode");
            let with_comments = folder.join("opencode.jsonc");
            let plain = folder.join("opencode.json");
            if with_comments.exists() && !plain.exists() { with_comments } else { plain }
        }
        Tool::Zed => match (system, from("APPDATA")) {
            (System::Windows, Some(data)) => data.join("Zed").join("settings.json"),
            (System::Mac, _) => home.join(".config/zed/settings.json"),
            _ => config().join("zed/settings.json"),
        },
        Tool::Continue => home.join(".continue/config.yaml"),
        Tool::VsCode | Tool::Cline | Tool::Aider | Tool::Llm | Tool::OpenAiSdk | Tool::AnthropicSdk => return None,
    })
}

/// Looks for a program in the folders of `PATH`.
pub fn find_program(name: &str, vars: &Vars) -> Option<PathBuf> {
    let endings: &[&str] = if cfg!(windows) { &[".exe", ".cmd", ".bat"] } else { &[""] };
    let folders = vars.get("PATH")?;
    std::env::split_paths(folders)
        .filter(|folder| folder.is_absolute())
        .flat_map(|folder| endings.iter().map(move |ending| folder.join(format!("{name}{ending}"))))
        .find(|path| can_run(path))
}

#[cfg(unix)]
fn can_run(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn can_run(path: &Path) -> bool {
    path.is_file()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_tool_has_its_place() {
        let home = Path::new("/home/budi");
        let at = |tool, pairs: &[(&str, &str)], system| {
            let vars = Vars::from_pairs(pairs.iter().copied());
            settings_file(tool, &vars, home, system).map(|p| p.display().to_string())
        };
        let usual = |tool| at(tool, &[], System::Linux).unwrap();
        assert_eq!(usual(Tool::ClaudeCode), "/home/budi/.claude/settings.json");
        assert_eq!(usual(Tool::Codex), "/home/budi/.codex/config.toml");
        assert_eq!(usual(Tool::OpenCode), "/home/budi/.config/opencode/opencode.json");
        assert_eq!(usual(Tool::Zed), "/home/budi/.config/zed/settings.json");
        assert_eq!(usual(Tool::Continue), "/home/budi/.continue/config.yaml");
        assert_eq!(at(Tool::ClaudeCode, &[("CLAUDE_CONFIG_DIR", "/c")], System::Linux).unwrap(), "/c/settings.json");
        assert_eq!(at(Tool::Codex, &[("CODEX_HOME", "/x")], System::Mac).unwrap(), "/x/config.toml");
        assert_eq!(at(Tool::Zed, &[("APPDATA", "/r")], System::Windows).unwrap(), "/r/Zed/settings.json");
        assert_eq!(at(Tool::Cline, &[], System::Linux), None);
        for tool in Tool::ALL {
            assert_eq!(at(tool, &[], System::Linux).is_some(), tool.has_file());
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_program_is_found_only_when_it_can_run() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("codex");
        std::fs::write(&path, "").unwrap();
        let vars = Vars::from_pairs([("PATH", format!("relative:{}", dir.path().display()))]);
        assert_eq!(find_program("codex", &vars), None);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(find_program("codex", &vars), Some(path));
        assert_eq!(find_program("codex", &Vars::default()), None);
    }
}
