//! Which entries of a settings file are ours, told from the file alone. People copy their settings from computer to
//! computer, and tools write their files anew: our own note says what we did once, the file says what is there now.

use serde_json::Value;

use super::jsonc::Jsonc;
use super::tools::SMALL_ANSWER;
use super::{SetupError, Tool, toml, yaml};

/// What was recognised.
pub(super) enum Ours {
    /// Names from the outside in.
    Entries(Vec<Vec<String>>),
    /// Lines of a YAML file.
    Block(String),
}

fn path(names: &[&str]) -> Vec<String> {
    names.iter().map(|n| (*n).to_owned()).collect()
}

/// Looks for our entries. `api` is our address for model requests, if it is known; Zed and Continue have no other mark.
pub(super) fn look(tool: Tool, text: &str, api: Option<&str>) -> Result<Option<Ours>, SetupError> {
    let found = match tool {
        Tool::ClaudeCode => claude_code(&Jsonc::parse(text)?, api)?,
        Tool::Codex => {
            let all = toml::parse(text)?;
            let says =
                |name: &str| toml::get(&all, &path(&[name])).and_then(|raw| raw.parse::<toml_edit::Value>().ok());
            let is = |name: &str, wanted: &str| says(name).is_some_and(|value| value.as_str() == Some(wanted));
            if toml::has(&all, &path(&["model_providers", "blance"])) {
                let mut mine = vec![path(&["model_providers", "blance"])];
                // The model and the switched off search belong to the provider, as long as it is the chosen one.
                if is("model_provider", "blance") {
                    mine.extend([path(&["model_provider"]), path(&["model"])]);
                    if is("web_search", "disabled") {
                        mine.push(path(&["web_search"]));
                    }
                }
                mine
            } else {
                Vec::new()
            }
        }
        Tool::OpenCode => {
            let mine = path(&["providers", "blance"]);
            Jsonc::parse(text)?.get(&mine)?.map(|_| mine).into_iter().collect()
        }
        Tool::Zed => {
            let all = Jsonc::parse(text)?;
            let above = path(&["language_models", "anthropic_compatible"]);
            let mut mine = Vec::new();
            for name in all.names(&above)? {
                let one: Vec<String> = above.iter().cloned().chain([name]).collect();
                let address: Vec<String> = one.iter().cloned().chain(["api_url".to_owned()]).collect();
                if api.is_some() && word(&all, &address)?.as_deref() == api {
                    mine.push(one);
                }
            }
            mine
        }
        Tool::Continue => return Ok(api.and_then(|api| yaml::find(text, &format!("{api}/v1"))).map(Ours::Block)),
        _ => Vec::new(),
    };
    Ok((!found.is_empty()).then_some(Ours::Entries(found)))
}

/// The text of an entry that is a string.
fn word(all: &Jsonc, at: &[String]) -> Result<Option<String>, SetupError> {
    Ok(all.get(at)?.and_then(|raw| serde_json::from_str(&raw).ok()))
}

fn claude_code(all: &Jsonc, api: Option<&str>) -> Result<Vec<Vec<String>>, SetupError> {
    let env = |name: &str| path(&["env", name]);
    let (helper, address) = (path(&["apiKeyHelper"]), env("ANTHROPIC_BASE_URL"));
    let helped =
        word(all, &helper)?.is_some_and(|line| line.contains("blance") && line.ends_with(" token claude-code"));
    let known = word(all, &address)?;
    // Our command gives a key that works at one address only.
    let addressed = known.is_some() && if api.is_some() { known.as_deref() == api } else { helped };
    if !helped && !addressed {
        return Ok(Vec::new());
    }
    let mut mine = Vec::new();
    mine.extend(helped.then_some(helper));
    mine.extend(addressed.then_some(address));
    let small = SMALL_ANSWER.to_string();
    for (name, only) in [
        ("CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY", Some("1")),
        ("CLAUDE_CODE_MAX_OUTPUT_TOKENS", Some(small.as_str())),
        ("ANTHROPIC_DEFAULT_OPUS_MODEL", None),
        ("ANTHROPIC_DEFAULT_SONNET_MODEL", None),
        ("ANTHROPIC_DEFAULT_HAIKU_MODEL", None),
    ] {
        if word(all, &env(name))?.is_some_and(|value| only.is_none_or(|only| only == value)) {
            mine.push(env(name));
        }
    }
    Ok(mine)
}

/// The text without them. An object or a table that becomes empty goes, too.
pub(super) fn remove(tool: Tool, text: &str, ours: &Ours) -> Result<String, SetupError> {
    let paths = match ours {
        Ours::Block(block) => return Ok(yaml::remove(text, block).unwrap_or_else(|| text.to_owned())),
        Ours::Entries(paths) => paths,
    };
    if tool == Tool::Codex {
        let mut all = toml::parse(text)?;
        for path in paths {
            toml::restore(&mut all, path, None);
        }
        toml::prune(&mut all, &path(&["model_providers"]));
        return Ok(toml::text(&all, text));
    }
    let mut all = Jsonc::parse(text)?;
    for path in paths {
        all.remove(path)?;
        for depth in (1..path.len()).rev() {
            if all.is_empty_object(&path[..depth])? {
                all.remove(&path[..depth])?;
            }
        }
    }
    Ok(all.into_text())
}

/// The text for a copy: a key of ours in it does not stay behind.
pub(super) fn without_key(text: &str, ours: &Ours) -> String {
    let Ours::Block(block) = ours else { return text.to_owned() };
    // Only the last line of a block holds the key.
    let Some((rest, key)) = block.split_once("apiKey:") else { return text.to_owned() };
    let end = &key[key.trim_end_matches(['\r', '\n']).len()..];
    text.replacen(block, &format!("{rest}apiKey: YOUR_API_KEY{end}"), 1)
}

/// Whether an entry of the note still says what we wrote.
pub(super) fn still_says(tool: Tool, text: &str, path: &[String], wrote: &str) -> bool {
    if tool == Tool::Codex {
        return toml::parse(text).is_ok_and(|all| toml::get(&all, path).as_deref() == Some(wrote));
    }
    Jsonc::parse(text).and_then(|all| all.get(path)).is_ok_and(|now| now.as_deref() == Some(wrote))
}

/// The model that a tool starts with after this change, when it is one.
pub(super) fn first_model(entries: &[(Vec<String>, Value)]) -> Option<String> {
    entries.iter().find(|(at, _)| at.len() == 1 && at[0] == "model")?.1.as_str().map(str::to_owned)
}
