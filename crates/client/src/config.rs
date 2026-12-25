//! `config.toml` and the variables of the environment.
//!
//! What was asked for on the command line comes first, then the environment, then the file. No file inside a project is
//! ever read: a copied project could otherwise point the program to another server.

use std::path::{Path, PathBuf};

use blance_common::{Origin, Secret};
use serde::Deserialize;
use toml_edit::{DocumentMut, Item, value};

use crate::files::{Lock, behind_links, read_at_most, replace};
use crate::places::{Places, Vars};
use crate::text::line_ends_like;

const LARGEST: u64 = 256 * 1024;

/// The site that this program was built for. The release sets it; without it a site has to be named. A variable that GitHub
/// does not know arrives here as an empty text.
pub const USUAL_SITE: Option<&str> = match option_env!("BLANCE_SITE_URL") {
    Some(site) if !site.is_empty() => Some(site),
    _ => None,
};

/// Colours of the program.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    #[default]
    Auto,
    Light,
    Dark,
    /// No colours at all.
    None,
}

/// What `config.toml` says.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub model: Option<String>,
    pub theme: Theme,
    pub save_history: bool,
    pub update_check: bool,
    /// Another folder for conversations, for the command line and the desktop app alike.
    pub history_folder: Option<PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        Self { model: None, theme: Theme::Auto, save_history: true, update_check: true, history_folder: None }
    }
}

/// The names of all settings, in the order of the documentation.
pub const NAMES: [&str; 5] = ["model", "theme", "save_history", "update_check", "history_folder"];

/// Why the settings cannot be used.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("{path} cannot be read: {why}.")]
    Unreadable { path: String, why: String },
    #[error("{path} cannot be written: {why}.")]
    Unwritable { path: String, why: String },
    /// The file stays as it is.
    #[error("{path} has a mistake in line {line}: {why}.")]
    Mistake { path: String, line: usize, why: String },
    #[error("There is no setting {0}. The settings are: model, theme, save_history, update_check, history_folder.")]
    NoSuchName(String),
    #[error("{name} must be {wanted}.")]
    WrongValue { name: &'static str, wanted: &'static str },
    /// `place` says who named it: `--base-url` or `BLANCE_BASE_URL`.
    #[error("{place} is not usable: {why}.")]
    WrongSite { place: &'static str, why: blance_common::OriginError },
    #[error("No server is named.")]
    NoSite,
}

/// The settings of one customer: the file, and what the environment says over it.
#[derive(Clone, Debug)]
pub struct Config {
    path: PathBuf,
    shown: String,
    vars: Vars,
    pub settings: Settings,
}

impl Config {
    /// Reads the file. A missing one means the usual values.
    ///
    /// # Errors
    /// The file cannot be read, or is not TOML with values of the right kind. Names it does not know are left alone.
    pub fn open(places: &Places, vars: &Vars) -> Result<Self, ConfigError> {
        let path = places.config.join("config.toml");
        let shown = places.short(&path);
        let text = read(&path, &shown)?;
        let settings = parse(&text, &shown)?;
        Ok(Self { path, shown, vars: vars.clone(), settings })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The site: what was asked for, `BLANCE_BASE_URL`, or the one the program was built for.
    ///
    /// # Errors
    /// [`ConfigError::WrongSite`], [`ConfigError::NoSite`]
    pub fn site(&self, asked: Option<&str>) -> Result<Origin, ConfigError> {
        let text = asked.or_else(|| self.vars.get("BLANCE_BASE_URL")).or(USUAL_SITE).ok_or(ConfigError::NoSite)?;
        let place = if asked.is_some() { "--base-url" } else { "BLANCE_BASE_URL" };
        Origin::parse(text).map_err(|why| ConfigError::WrongSite { place, why })
    }

    /// The model: what was asked for, `BLANCE_MODEL`, or the file.
    pub fn model(&self, asked: Option<&str>) -> Option<String> {
        asked.or_else(|| self.vars.get("BLANCE_MODEL")).map(str::to_owned).or_else(|| self.settings.model.clone())
    }

    /// `BLANCE_API_KEY`, for servers and CI.
    pub fn api_key(&self) -> Option<Secret<String>> {
        let key = self.vars.get("BLANCE_API_KEY")?;
        crate::text::is_plain_token(key).then(|| Secret::new(key.to_owned()))
    }

    /// Whether to look for a new version by itself. Never in CI.
    pub fn may_look_for_updates(&self) -> bool {
        self.settings.update_check
            && self.vars.get("BLANCE_NO_UPDATE_CHECK").is_none_or(|v| v == "0")
            && self.vars.get("CI").is_none()
    }

    /// The colours, unless `NO_COLOR` says that there are none.
    pub fn theme(&self) -> Theme {
        if self.vars.get("NO_COLOR").is_some() { Theme::None } else { self.settings.theme }
    }

    /// The value of a setting as it would stand in the file.
    ///
    /// # Errors
    /// [`ConfigError::NoSuchName`]
    pub fn get(&self, name: &str) -> Result<String, ConfigError> {
        let now = &self.settings;
        Ok(match name {
            "model" => now.model.clone().unwrap_or_default(),
            "theme" => theme_name(now.theme).to_owned(),
            "save_history" => now.save_history.to_string(),
            "update_check" => now.update_check.to_string(),
            "history_folder" => now.history_folder.as_ref().map(|p| p.display().to_string()).unwrap_or_default(),
            other => return Err(ConfigError::NoSuchName(crate::one_line(other))),
        })
    }

    /// Changes one setting. Comments and everything else in the file stay as they are. An empty text removes the line.
    ///
    /// # Errors
    /// The name or the value is wrong, or the file cannot be written.
    pub fn set(&mut self, name: &str, text: &str) -> Result<(), ConfigError> {
        let item = item_for(name, text)?;
        let trouble = |error: &std::io::Error| ConfigError::Unwritable {
            path: self.shown.clone(),
            why: crate::one_line(&error.to_string()),
        };
        let _lock = Lock::take(&self.path.with_file_name("config.lock")).map_err(|e| trouble(&e))?;
        // Read again under the lock: the other program may have changed something.
        let old = read(&self.path, &self.shown)?;
        parse(&old, &self.shown)?;
        let mut document: DocumentMut =
            old.parse().map_err(|e: toml_edit::TomlError| mistake(&old, &self.shown, e.span(), e.message()))?;
        match item {
            Some(item) => match document.get_mut(name) {
                // Keeps the comment behind the value.
                Some(Item::Value(place)) => {
                    let decor = place.decor().clone();
                    if let Item::Value(mut new) = item {
                        *new.decor_mut() = decor;
                        *place = new;
                    }
                }
                _ => {
                    document.insert(name, item);
                }
            },
            None => {
                document.remove(name);
            }
        }
        let new = line_ends_like(&old, &document.to_string());
        let settings = parse(&new, &self.shown)?;
        // People keep this file in a folder of their own and link to it.
        let place = behind_links(&self.path);
        let like = std::fs::metadata(&place).ok().map(|m| m.permissions());
        replace(&place, new.as_bytes(), like.as_ref()).map_err(|e| trouble(&e))?;
        self.settings = settings;
        Ok(())
    }
}

const fn theme_name(theme: Theme) -> &'static str {
    match theme {
        Theme::Auto => "auto",
        Theme::Light => "light",
        Theme::Dark => "dark",
        Theme::None => "none",
    }
}

fn item_for(name: &str, text: &str) -> Result<Option<Item>, ConfigError> {
    let text = text.trim();
    let Some(name) = NAMES.into_iter().find(|known| *known == name) else {
        return Err(ConfigError::NoSuchName(crate::one_line(name)));
    };
    if text.is_empty() {
        return Ok(None);
    }
    let wrong = |wanted| ConfigError::WrongValue { name, wanted };
    Ok(Some(match name {
        "save_history" | "update_check" => value(text.parse::<bool>().map_err(|_| wrong("true or false"))?),
        "theme" => match text {
            "auto" | "light" | "dark" | "none" => value(text),
            _ => return Err(wrong("auto, light, dark or none")),
        },
        "history_folder" if !Path::new(text).is_absolute() => return Err(wrong("a full path")),
        _ => value(text),
    }))
}

fn read(path: &Path, shown: &str) -> Result<String, ConfigError> {
    let unreadable = |why: &str| ConfigError::Unreadable { path: shown.to_owned(), why: crate::one_line(why) };
    let raw = read_at_most(path, LARGEST).map_err(|e| unreadable(&e.to_string()))?.unwrap_or_default();
    String::from_utf8(raw).map_err(|_| unreadable("it is not text"))
}

fn parse(text: &str, shown: &str) -> Result<Settings, ConfigError> {
    toml::from_str(text).map_err(|error| mistake(text, shown, error.span(), error.message()))
}

fn mistake(text: &str, shown: &str, span: Option<std::ops::Range<usize>>, why: &str) -> ConfigError {
    let before = span.and_then(|span| text.get(..span.start)).unwrap_or_default();
    let line = before.matches('\n').count() + 1;
    ConfigError::Mistake { path: shown.to_owned(), line, why: crate::text::short_line(why, 200) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::places::System;

    fn open(dir: &Path, pairs: &[(&str, &str)]) -> Result<Config, ConfigError> {
        let home = dir.to_str().unwrap();
        let vars = Vars::from_pairs([("HOME", home)].into_iter().chain(pairs.iter().copied()));
        Config::open(&Places::find(&vars, System::Linux).unwrap(), &vars)
    }

    fn write(dir: &Path, text: &str) -> PathBuf {
        let path = dir.join(".config/blance/config.toml");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    }

    #[test]
    fn asked_for_then_the_environment_then_the_file() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "model = \"from-file\"\nnew_thing = 1\n");
        let config = open(dir.path(), &[]).unwrap();
        assert_eq!(config.model(None).as_deref(), Some("from-file"));
        let vars = [("BLANCE_MODEL", "from-env"), ("BLANCE_BASE_URL", "https://env.example"), ("NO_COLOR", "1")];
        let config = open(dir.path(), &vars).unwrap();
        assert_eq!(config.model(None).as_deref(), Some("from-env"));
        assert_eq!(config.model(Some("asked")).as_deref(), Some("asked"));
        assert_eq!(config.site(None).unwrap().to_string(), "https://env.example");
        assert_eq!(config.site(Some("https://asked.example")).unwrap().to_string(), "https://asked.example");
        assert!(matches!(
            config.site(Some("http://asked.example")),
            Err(ConfigError::WrongSite { place: "--base-url", .. })
        ));
        assert_eq!(config.theme(), Theme::None);
    }

    #[test]
    fn a_key_in_the_environment_is_never_printed() {
        let dir = tempfile::tempdir().unwrap();
        let config = open(dir.path(), &[("BLANCE_API_KEY", " sk-blc-secret ")]).unwrap();
        assert_eq!(config.api_key().unwrap().expose(), "sk-blc-secret");
        assert!(!format!("{:?}{config:?}", config.api_key()).contains("sk-blc"));
        assert!(open(dir.path(), &[("BLANCE_API_KEY", "a\nb")]).unwrap().api_key().is_none());
    }

    #[test]
    fn setting_a_value_keeps_comments_and_unknown_lines() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "# mine\nmodel = \"a\"  # good one\n\nfuture = [1, 2]\n");
        let mut config = open(dir.path(), &[]).unwrap();
        config.set("model", "b").unwrap();
        config.set("update_check", "false").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# mine\nmodel = \"b\"  # good one\n\nfuture = [1, 2]\n"), "{text}");
        assert!(text.contains("update_check = false"));
        assert_eq!((config.get("model").unwrap(), config.get("update_check").unwrap()), ("b".into(), "false".into()));
        config.set("model", "").unwrap();
        assert_eq!(config.model(None), None);
    }

    #[test]
    fn a_wrong_file_is_named_with_its_line_and_never_written_over() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "model = \"a\"\ntheme = \"pink\"\n");
        let error = open(dir.path(), &[]).unwrap_err().to_string();
        assert!(error.starts_with("~/.config/blance/config.toml has a mistake in line 2:"), "{error}");
        write(dir.path(), "model = \"a\"\n");
        let mut config = open(dir.path(), &[]).unwrap();
        std::fs::write(&path, "model = = 1").unwrap();
        assert!(matches!(config.set("model", "b"), Err(ConfigError::Mistake { line: 1, .. })));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "model = = 1");
    }

    #[test]
    fn wrong_names_and_values_are_explained() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = open(dir.path(), &[]).unwrap();
        assert!(config.set("colour", "x").unwrap_err().to_string().starts_with("There is no setting colour."));
        assert_eq!(config.set("save_history", "maybe").unwrap_err().to_string(), "save_history must be true or false.");
        assert_eq!(config.set("theme", "x").unwrap_err().to_string(), "theme must be auto, light, dark or none.");
        assert!(config.set("history_folder", "here").is_err());
        assert!(config.get("x").is_err());
        assert!(!config.path().exists());
        for name in NAMES {
            assert!(config.get(name).is_ok(), "{name}");
        }
    }

    #[test]
    fn without_a_home_folder_the_usual_settings_hold_and_nothing_can_be_written() {
        let places = Places::nowhere();
        let mut config = Config::open(&places, &Vars::default()).unwrap();
        assert!(config.may_look_for_updates());
        let error = config.set("model", "a").unwrap_err().to_string();
        assert!(error.contains("cannot be written"), "{error}");
        let clock = std::sync::Arc::new(blance_common::TestClock::default());
        assert!(crate::history::History::new(&places, None, clock).list().unwrap().is_empty());
    }

    #[test]
    fn a_wrong_address_is_reported_with_the_name_of_what_held_it() {
        let dir = tempfile::tempdir().unwrap();
        let config = open(dir.path(), &[("BLANCE_BASE_URL", "foo")]).unwrap();
        assert!(config.site(None).unwrap_err().to_string().starts_with("BLANCE_BASE_URL is not usable"));
        assert!(config.site(Some("foo")).unwrap_err().to_string().starts_with("--base-url is not usable"));
    }

    #[test]
    fn updates_are_not_looked_for_in_ci() {
        let dir = tempfile::tempdir().unwrap();
        assert!(open(dir.path(), &[]).unwrap().may_look_for_updates());
        for pair in [("CI", "true"), ("BLANCE_NO_UPDATE_CHECK", "1")] {
            assert!(!open(dir.path(), &[pair]).unwrap().may_look_for_updates());
        }
        write(dir.path(), "update_check = false");
        assert!(!open(dir.path(), &[]).unwrap().may_look_for_updates());
    }
}
