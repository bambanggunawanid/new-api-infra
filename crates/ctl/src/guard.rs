//! What protects this machine beside the containers: who may read the files with secrets, and our firewall rules.

use std::path::PathBuf;
use std::time::Duration;

use crate::ctl::Ctl;
use crate::files::Own;
use crate::layout::{BOT_UID, CORE_UID};
use crate::process::Call;
use crate::trouble::{Result, Trouble};

/// Files and folders below `/opt/blance` that hold secrets, and who may read them.
const SECRETS: [(&str, Own); 7] = [
    (".env", Own::SECRET),
    ("secrets", Own::PRIVATE_FOLDER),
    ("secrets/env.good", Own::SECRET),
    ("secrets/core.env", Own::new(0, CORE_UID, 0o440)),
    ("secrets/bot.env", Own::new(0, BOT_UID, 0o440)),
    ("rclone/rclone.conf", Own::new(0, 0, 0o600)),
    ("backup", Own::PRIVATE_FOLDER),
];

/// Those that somebody else can read or change, with the rights they should have.
pub fn loose(ctl: &Ctl) -> Vec<(PathBuf, Own)> {
    let meta = |path: &PathBuf| ctl.files.meta(path).ok().flatten();
    let root = meta(&ctl.layout.root).map(|meta| meta.own.uid);
    let is_loose = |(path, wanted): &(PathBuf, Own)| {
        meta(path).is_some_and(|m| m.own.mode & 0o777 & !wanted.mode & !0o600 != 0 || Some(m.own.uid) != root)
    };
    SECRETS.iter().map(|(name, own)| (ctl.layout.path(name), *own)).filter(is_loose).collect()
}

/// Whether our rules and those of Docker are in place. The script knows them; `Err` names what is missing.
pub fn firewall(ctl: &Ctl) -> Result<()> {
    let call = Call::new("blance-firewall").arg("check").within(Duration::from_secs(20));
    let output = ctl.run.run(&call).map_err(|_| {
        Trouble::new("blance-firewall is not installed.").next("sudo bash /opt/blance/host/bootstrap.sh")
    })?;
    if output.ok() {
        return Ok(());
    }
    let next = if output.err.contains("systemctl restart docker") {
        // Docker writes its rules only when it starts. Our containers go on meanwhile.
        "sudo systemctl restart docker"
    } else {
        "sudo blance-firewall apply"
    };
    Err(Trouble::new(output.err.trim().replace('\n', "; ")).next(next))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::Sim;

    /// PAR-341
    #[test]
    fn files_that_others_can_read_are_found_and_closed() {
        use std::os::unix::fs::PermissionsExt as _;
        let sim = Sim::new();
        let ctl = sim.ctl();
        for (path, own) in loose(&ctl) {
            ctl.files.own(&path, own).unwrap();
        }
        assert_eq!(loose(&ctl), []);
        std::fs::set_permissions(sim.path(".env"), std::fs::Permissions::from_mode(0o644)).unwrap();
        let found = loose(&ctl);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].1, Own::SECRET);
    }
}
