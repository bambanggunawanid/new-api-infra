use blance_common::Ms;
use serde::{Deserialize, Serialize};

use crate::deploy::machine::Run;
use crate::files::{Files, Own};
use crate::layout::{Layout, Slot};
use crate::release::Release;
use crate::trouble::{Result, Trouble};

/// How many earlier releases stay on the disk and can be returned to.
pub const KEEP_RELEASES: usize = 5;

/// What this tool knows about the machine, kept in `state.json`.
///
/// It is written before every step of a deploy, so a program that was killed knows where it stood.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    /// The slot that customers reach. `None` before the first deploy.
    pub live: Option<Slot>,
    /// What each slot was made from.
    pub blue: Option<Release>,
    pub green: Option<Release>,
    /// Since when customers reach the release in each slot.
    #[serde(default)]
    pub since: Since,
    /// A deploy that has not ended.
    pub run: Option<Run>,
    /// A slot that has lost its customers and stops when its last requests are done.
    pub draining: Option<Draining>,
    /// Newest first. The entry after the live one is where `rollback` goes.
    pub releases: Vec<Release>,
    /// The highest number that was ever live here. Older ones are refused unless they are in `releases`.
    pub highest: u64,
    /// The images of nginx, cloudflared and Litestream that were last seen working.
    pub pins: Pins,
    pub last: Option<Outcome>,
    /// The newest release that was not good enough. `blancectl agent` does not take it a second time.
    #[serde(default)]
    pub refused: Option<String>,
    /// A restore that has not ended.
    #[serde(default)]
    pub restore: Option<crate::backup::restore::Swap>,
    /// The public backup key whose paper copy the owner has typed in once.
    #[serde(default)]
    pub paper_backup_key: Option<String>,
}

/// What came to a slot before this moment was meant for the release that had it earlier.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Since {
    pub blue: Option<Ms>,
    pub green: Option<Ms>,
}

impl Since {
    pub const fn slot(self, slot: Slot) -> Option<Ms> {
        match slot {
            Slot::Blue => self.blue,
            Slot::Green => self.green,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draining {
    pub slot: Slot,
    /// Since when it has no new customers.
    pub since: Ms,
    /// When it was told to finish. Before that nginx may still send it the next request of an old connection.
    #[serde(default)]
    pub told: Option<Ms>,
}

/// How the last deploy ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outcome {
    pub ok: bool,
    pub digest: String,
    pub text: String,
    pub at: Ms,
}

/// References of the images that are not ours, each with a digest.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pins {
    pub nginx: String,
    pub cloudflared: String,
    pub litestream: String,
}

impl State {
    pub const fn slot(&self, slot: Slot) -> Option<&Release> {
        match slot {
            Slot::Blue => self.blue.as_ref(),
            Slot::Green => self.green.as_ref(),
        }
    }

    /// The slot gets this release, or is empty. No customer reaches it yet.
    pub fn set_slot(&mut self, slot: Slot, release: Option<Release>) {
        match slot {
            Slot::Blue => (self.blue, self.since.blue) = (release, None),
            Slot::Green => (self.green, self.since.green) = (release, None),
        }
    }

    /// Customers are sent to this slot from now on.
    pub const fn open(&mut self, slot: Slot, now: Ms) {
        match slot {
            Slot::Blue => self.since.blue = Some(now),
            Slot::Green => self.since.green = Some(now),
        }
    }

    /// The release that customers use.
    pub fn live_release(&self) -> Option<&Release> {
        self.live.and_then(|slot| self.slot(slot))
    }

    /// A release that was live here before.
    pub fn known(&self, digest: &str) -> Option<&Release> {
        self.releases.iter().find(|r| r.digest == digest)
    }

    /// Where `rollback` goes: the newest earlier release that is not the live one.
    pub fn previous(&self) -> Option<&Release> {
        let live = self.live_release().map(|r| r.digest.as_str());
        self.releases.iter().find(|r| Some(r.digest.as_str()) != live)
    }

    /// Puts a release that worked at the top of the list.
    pub fn remember(&mut self, release: Release) {
        self.highest = self.highest.max(release.sequence);
        self.releases.retain(|r| r.digest != release.digest);
        self.releases.insert(0, release);
        self.releases.truncate(KEEP_RELEASES);
    }

    pub fn load(files: &dyn Files, layout: &Layout) -> Result<Self> {
        let path = layout.state();
        let Some(bytes) = files.read(&path)? else { return Ok(Self::default()) };
        serde_json::from_slice(&bytes).map_err(|error| {
            Trouble::new(format!("{} cannot be read: {error}", path.display())).next(
                "Do not delete it. Compare it with /opt/blance/compose/edge/live/upstream.conf and `docker ps`, \
                 and repair the line that is named above",
            )
        })
    }

    pub fn save(&self, files: &dyn Files, layout: &Layout) -> Result<()> {
        let mut text = serde_json::to_vec_pretty(self).map_err(|error| Trouble::new(error.to_string()))?;
        text.push(b'\n');
        // While a new server is watched, addresses of customers stand in it.
        files.write(&layout.state(), &text, Own::new(0, 0, 0o600))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::Disk;
    use crate::release::tests::release;

    #[test]
    fn it_comes_back_as_it_was_written() {
        let dir = tempfile::tempdir().unwrap();
        let layout = Layout::at(dir.path());
        let files = Disk { owners: false };
        assert_eq!(State::load(&files, &layout).unwrap(), State::default());
        let mut state = State { live: Some(Slot::Green), ..State::default() };
        state.set_slot(Slot::Green, Some(release(4)));
        state.open(Slot::Green, Ms::new(5));
        state.remember(release(4));
        state.save(&files, &layout).unwrap();
        assert_eq!(State::load(&files, &layout).unwrap(), state);
        files.write(&layout.state(), b"{", Own::PLAIN).unwrap();
        assert!(State::load(&files, &layout).unwrap_err().next.is_some());
    }

    #[test]
    fn the_previous_release_is_the_newest_that_is_not_live() {
        let mut state = State::default();
        for number in 1..=8 {
            state.remember(release(number));
        }
        assert_eq!(state.releases.len(), KEEP_RELEASES);
        state.live = Some(Slot::Blue);
        state.blue = Some(release(8));
        assert_eq!(state.previous().unwrap().sequence, 7);
        // After going back to 7, "back" means 8 again.
        state.blue = Some(release(7));
        state.remember(release(7));
        assert_eq!(state.previous().unwrap().sequence, 8);
        assert_eq!(state.highest, 8);
    }
}
