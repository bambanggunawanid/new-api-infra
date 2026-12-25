//! The second place for copies: anything that rclone knows, or a folder such as a mounted disk.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;

use super::keep;
use crate::ctl::Ctl;
use crate::files::Own;
use crate::process::Call;
use crate::trouble::{At as _, Result, Trouble};

pub enum Place {
    Folder(PathBuf),
    /// `b2:my-backups`
    Remote(String),
}

/// One copy in the second place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Far {
    pub name: String,
    pub size: u64,
}

#[derive(Deserialize)]
struct Listed {
    #[serde(rename = "Name")]
    name: String,
    #[serde(rename = "Size")]
    size: i64,
}

impl Place {
    pub fn parse(text: &str) -> Self {
        if text.starts_with('/') {
            Self::Folder(PathBuf::from(text))
        } else {
            Self::Remote(text.trim_end_matches('/').to_owned())
        }
    }

    /// Copies one file to `<day>/<name>` and looks whether it arrived whole.
    pub fn send(&self, ctl: &Ctl, file: &Path, day: &str) -> Result<()> {
        let name = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let size = ctl.files.meta(file)?.map_or(0, |m| m.size);
        match self {
            Self::Folder(root) => {
                // A disk that is not mounted looks like an empty folder on the system disk: do not create the root.
                if !ctl.files.exists(root) {
                    return Err(Trouble::new(format!("{} does not exist.", root.display()))
                        .next("Mount the disk, or change BACKUP_RCLONE_REMOTE in .env"));
                }
                let folder = root.join(day);
                ctl.files.folder(&folder, Own::PRIVATE_FOLDER)?;
                let part = folder.join(format!(".{name}.part"));
                std::fs::copy(file, &part).at(&part)?;
                std::fs::File::open(&part).and_then(|f| f.sync_all()).at(&part)?;
                ctl.files.rename(&part, &folder.join(&name))?;
            }
            Self::Remote(root) => {
                let target = format!("{root}/{day}/{name}");
                let call = rclone(ctl).args(["copyto", "--retries", "5", "--low-level-retries", "10"]);
                let call = call.arg(file.display().to_string()).arg(target).within(Duration::from_hours(1));
                ctl.run.must(&call)?;
            }
        }
        match self.list(ctl, day)?.into_iter().find(|f| f.name == name) {
            Some(far) if far.size == size => Ok(()),
            Some(far) => Err(Trouble::new(format!("{name} arrived with {} of {size} bytes.", far.size))),
            None => Err(Trouble::new(format!("{name} did not arrive in the second place."))),
        }
    }

    pub fn list(&self, ctl: &Ctl, day: &str) -> Result<Vec<Far>> {
        match self {
            Self::Folder(root) => {
                let entries = ctl.files.list(&root.join(day))?;
                Ok(entries.into_iter().map(|e| Far { name: e.name, size: e.meta.size }).collect())
            }
            Self::Remote(root) => {
                let call = rclone(ctl).args(["lsjson", "--files-only", "--no-modtime"]).arg(format!("{root}/{day}"));
                let output = ctl.run.run(&call.within(Duration::from_mins(2)))?;
                // Code 3: the folder does not exist.
                if output.code == 3 {
                    return Ok(Vec::new());
                }
                let listed: Vec<Listed> = serde_json::from_slice(&output.out)
                    .map_err(|_| Trouble::new(format!("rclone cannot read the second place: {}", output.tail())))?;
                Ok(listed.into_iter().map(|l| Far { name: l.name, size: u64::try_from(l.size).unwrap_or(0) }).collect())
            }
        }
    }

    /// The days that have a folder, newest first.
    pub fn days(&self, ctl: &Ctl) -> Result<Vec<String>> {
        let mut days = match self {
            Self::Folder(root) => ctl.files.list(root)?.into_iter().map(|e| e.name).collect(),
            Self::Remote(root) => {
                let call = rclone(ctl).args(["lsf", "--dirs-only", root]).within(Duration::from_mins(2));
                let text = ctl.run.must(&call)?.text();
                text.lines().map(|l| l.trim_end_matches('/').to_owned()).collect::<Vec<_>>()
            }
        };
        days.sort_by(|a, b| b.cmp(a));
        Ok(days)
    }

    /// Brings one file of a copy here.
    pub fn fetch(&self, ctl: &Ctl, name: &str, to: &Path) -> Result<()> {
        let stamp =
            keep::stamp_in(name).ok_or_else(|| Trouble::new(format!("\"{name}\" is not the name of a copy.")))?;
        let day = keep::folder(stamp);
        match self {
            Self::Folder(root) => {
                let from = root.join(day).join(name);
                std::fs::copy(&from, to).at(&from).map(|_| ())
            }
            Self::Remote(root) => {
                let call = rclone(ctl).arg("copyto").arg(format!("{root}/{day}/{name}")).arg(to.display().to_string());
                ctl.run.must(&call.within(Duration::from_hours(1))).map(|_| ())
            }
        }
    }

    /// The stamp of the newest copy.
    pub fn newest(&self, ctl: &Ctl) -> Result<Option<String>> {
        for day in self.days(ctl)? {
            let stamps = self.list(ctl, &day)?.into_iter().filter_map(|f| keep::stamp_of(&f.name).map(str::to_owned));
            if let Some(newest) = stamps.max() {
                return Ok(Some(newest));
            }
        }
        Ok(None)
    }

    /// Removes copies older than `days`. The login of a good second place may not delete, and then its own rule does it.
    pub fn prune(&self, ctl: &Ctl, days: u64, first: &str) -> Result<()> {
        match self {
            Self::Folder(root) => {
                for entry in keep::expired(&ctl.files.list(root)?, first) {
                    ctl.files.remove(&entry.path)?;
                }
            }
            Self::Remote(root) => {
                let age = format!("{days}d");
                let call = rclone(ctl).args(["delete", "--min-age", &age, "--rmdirs", root]);
                // Not being allowed to is the better setting, so it is no error.
                let _ = ctl.run.run(&call.within(Duration::from_mins(5)))?;
            }
        }
        Ok(())
    }
}

fn rclone(ctl: &Ctl) -> Call {
    // A good token opens one bucket and makes none. Without the flag rclone first tries to make the bucket that is there, is
    // refused, and sends nothing. For places that are no bucket it means nothing.
    let config = ctl.layout.path("rclone/rclone.conf").display().to_string();
    Call::new("rclone").args(["--config", &config, "--s3-no-check-bucket"])
}
