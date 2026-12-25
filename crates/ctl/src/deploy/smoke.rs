//! The first questions to a new server, before any customer can reach it.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::Deserialize;

use crate::ctl::Ctl;
use crate::layout::Slot;
use crate::trouble::{Result, Trouble};

/// What `blance-server probe get <door> <path>` prints.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Page {
    pub status: u16,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    /// At most the first 64 KB.
    #[serde(default)]
    pub body: String,
}

/// What `blance-server probe stream` prints about one short streamed answer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Stream {
    pub status: u16,
    pub events: u64,
    /// Milliseconds between the first and the last event.
    #[serde(default)]
    pub spread_ms: u64,
    /// The longest silence in it.
    #[serde(default)]
    pub gap_ms: u64,
    /// The closing event of the format arrived.
    pub ended: bool,
    /// The error, when it was one.
    #[serde(default)]
    pub message: String,
}

impl Stream {
    /// `min_spread_ms` 0: do not ask whether somebody on the way collects the answer.
    pub fn problem(&self, min_spread_ms: u64) -> Option<String> {
        if self.status != 200 {
            Some(format!("the streamed answer came with status {}: {}", self.status, self.message))
        } else if self.events < 2 {
            Some(format!("the streamed answer had {} events", self.events))
        } else if !self.ended {
            Some(format!("the streamed answer broke off after {} events", self.events))
        } else if self.gap_ms > 30_000 {
            Some(format!("the streamed answer was silent for {} ms", self.gap_ms))
        } else if self.spread_ms < min_spread_ms {
            Some(format!(
                "all {} events came within {} ms: something on the way collects them",
                self.events, self.spread_ms
            ))
        } else {
            None
        }
    }
}

/// Asks a server inside its own container.
pub fn get(ctl: &Ctl, slot: Slot, door: &str, path: &str, key: Option<&str>) -> Result<Page> {
    let output = ctl.server_with(slot, &["probe", "get", door, path], &keys(key, None), Duration::from_secs(20))?;
    if !output.ok() {
        return Err(Trouble::new(format!("the server {} does not answer {path}: {}", slot.name(), output.tail())));
    }
    serde_json::from_slice(&output.out)
        .map_err(|error| Trouble::new(format!("the answer of `probe get` cannot be read: {error}")))
}

pub fn stream(ctl: &Ctl, slot: Slot, key: &str, model: &str) -> Result<Stream> {
    let output = ctl.server_with(slot, &["probe", "stream"], &keys(Some(key), Some(model)), Duration::from_secs(90))?;
    if !output.ok() {
        return Err(Trouble::new(format!("the server {} gave no streamed answer: {}", slot.name(), output.tail())));
    }
    serde_json::from_slice(&output.out)
        .map_err(|error| Trouble::new(format!("the answer of `probe stream` cannot be read: {error}")))
}

fn keys(key: Option<&str>, model: Option<&str>) -> BTreeMap<String, String> {
    [("VERIFY_API_KEY", key), ("VERIFY_MODEL", model)]
        .into_iter()
        .filter_map(|(name, value)| Some((name.to_owned(), value?.to_owned())))
        .collect()
}

/// Readiness, the sign-in page, the list of models, and one streamed answer. `other`: the server that is there beside it.
pub fn test(ctl: &Ctl, slot: Slot, other: Option<Slot>) -> Result<()> {
    pages(ctl, slot)?;
    real_answer(ctl, slot, other)
}

/// Everything of it that costs nothing.
pub fn pages(ctl: &Ctl, slot: Slot) -> Result<()> {
    let ready = get(ctl, slot, "ops", "/readyz", None)?;
    if ready.status != 200 {
        return Err(Trouble::new(format!(
            "The new server is not ready ({}): {}",
            ready.status,
            first_line(&ready.body)
        )));
    }
    let page = get(ctl, slot, "web", "/login", None)?;
    if page.status != 200 || !page.body.contains("<form") {
        return Err(Trouble::new(format!("The sign-in page answered {} without a form.", page.status)));
    }
    let refused = get(ctl, slot, "api", "/v1/models", None)?;
    if refused.status != 401 {
        return Err(Trouble::new(format!("/v1/models without a key answered {} instead of 401.", refused.status)));
    }
    Ok(())
}

/// One streamed answer, when there is a key for it.
pub fn real_answer(ctl: &Ctl, slot: Slot, other: Option<Slot>) -> Result<()> {
    // Somebody may be at work on `.env` for the next deploy. That says nothing about this server.
    let settings = ctl.settings_or_good()?;
    let (Some(key), Some(model)) = (&settings.host.verify_key, &settings.host.verify_model) else {
        return Ok(());
    };
    let ask = |slot| match stream(ctl, slot, key.expose(), model) {
        Ok(stream) => stream.problem(0).map(|problem| (stream.status, problem)),
        Err(error) => Some((0, error.what)),
    };
    let Some((status, problem)) = ask(slot) else { return Ok(()) };
    // On a new machine the settings are those of before, and the database is empty until the restore, which needs a server.
    if other.is_none() && status == 401 {
        ctl.line("  Warning: no real answer was tested, because this database does not know VERIFY_API_KEY.");
        return Ok(());
    }
    // When the old server cannot do it either, the model maker is down or the test key is used up. That is no
    // reason to keep a repair from going live.
    if let Some(old) = other
        && let Some((_, same)) = ask(old)
    {
        ctl.line(format!("  Warning: {problem}. The old server has the same trouble ({same}), so this goes on."));
        return Ok(());
    }
    // One bad moment of a model maker is no fault of the new server either, and the old one may just have had luck.
    let mut problem = problem;
    for _ in 1..ASKS {
        match ask(slot) {
            Some((_, again)) => problem = again,
            None => return Ok(()),
        }
    }
    Err(Trouble::new(format!("With the new server {}.", problem.trim_end_matches('.'))))
}

/// So often the test question is asked: a maker that has too much to do refuses only some, and one may have luck.
const ASKS: u32 = 3;
/// As long as customers wait before they give up.
const SLOW: Duration = Duration::from_secs(30);

/// Whether this server cannot answer the test question either, because the maker of the model does not answer, or because
/// somebody paused it.
pub fn is_turned_away(ctl: &Ctl, slot: Slot) -> bool {
    let Ok(settings) = ctl.settings_or_good() else { return false };
    let (Some(key), Some(model)) = (&settings.host.verify_key, &settings.host.verify_model) else { return false };
    (0..ASKS).any(|_| {
        let begin = ctl.time.steady();
        let answer = stream(ctl, slot, key.expose(), model);
        ctl.time.steady().saturating_sub(begin) >= SLOW || answer.is_ok_and(|stream| matches!(stream.status, 503 | 529))
    })
}

pub fn first_line(text: &str) -> String {
    text.lines().next().unwrap_or_default().chars().take(200).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stream_is_judged_by_its_events_and_its_time() {
        let good = Stream { status: 200, events: 12, spread_ms: 900, gap_ms: 200, ended: true, message: String::new() };
        assert_eq!(good.problem(100), None);
        let bad = |change: fn(&mut Stream)| {
            let mut stream = good.clone();
            change(&mut stream);
            stream.problem(100).unwrap()
        };
        assert!(bad(|s| s.status = 503).contains("503"));
        assert!(bad(|s| s.events = 1).contains("1 events"));
        assert!(bad(|s| s.ended = false).contains("broke off"));
        assert!(bad(|s| s.gap_ms = 31_000).contains("silent"));
        assert!(bad(|s| s.spread_ms = 3).contains("collects"));
        assert_eq!(Stream { spread_ms: 3, ..good }.problem(0), None);
    }
}
