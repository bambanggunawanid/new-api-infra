use blance_common::{Env, Secret};

use super::names::{NAMES, To};
use crate::files::{Files, Own};
use crate::layout::{BOT_UID, CORE_UID, Layout};
use crate::trouble::Result;

const HEAD: &str = "# Written by blancectl from /opt/blance/.env at every deploy. Change that file, not this one.\n";

/// The settings of one program, as text for its own file.
pub fn split(env: &Env, to: To) -> String {
    let mut text = HEAD.to_owned();
    let mut read = env.reader();
    for name in NAMES.iter().filter(|n| n.to.contains(&to)) {
        if let Some(value) = read.maybe::<Secret<String>>(name.name) {
            text.push_str(&format!("{}={}\n", name.name, quoted(value.expose())));
        }
    }
    text
}

/// Written so that the reader in `blance_common` gives back the same value. A value never holds both `'` and `$`,
/// because that reader accepts `$` only between single quotes.
fn quoted(value: &str) -> String {
    if value.contains('\'') || value.contains('\n') {
        let escaped = value.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n");
        format!("\"{escaped}\"")
    } else {
        format!("'{value}'")
    }
}

/// Whether `.env` names other master keys than the server was started with. That happens when a wrong one was typed on a new
/// machine: its empty database belongs to the wrong one, and only the copy that comes back belongs to the right one.
pub fn has_other_master_keys(files: &dyn Files, layout: &Layout, env: &Env) -> Result<bool> {
    let keys = |env: &Env| env.reader().maybe::<Secret<String>>("CORE_MASTER_KEYS").map(|keys| keys.expose().clone());
    let started_with = files.text(&layout.core_env())?.map(|text| keys(&Env::parse(&text)));
    Ok(started_with.is_some_and(|before| before != keys(env)))
}

/// Writes `secrets/core.env` and `secrets/bot.env`. What was in force before is kept until [`accept`] or [`give_back`].
pub fn write(files: &dyn Files, layout: &Layout, env: &Env) -> Result<()> {
    files.folder(&layout.path("secrets"), Own::PRIVATE_FOLDER)?;
    if let Some(whole) = files.read(&layout.env())? {
        files.write(&next(layout), &whole, Own::SECRET)?;
    }
    for (path, to, group) in [(layout.core_env(), To::Core, CORE_UID), (layout.bot_env(), To::Bot, BOT_UID)] {
        let own = Own::new(0, group, 0o440);
        let before = before(&path);
        // An older copy stays: it belongs to the server that is live, also when this runs twice.
        if !files.exists(&before)
            && let Some(old) = files.read(&path)?
        {
            files.write(&before, &old, Own::SECRET)?;
        }
        files.write(&path, split(env, to).as_bytes(), own)?;
    }
    Ok(())
}

/// The new server works: the old settings are not needed any more.
pub fn accept(files: &dyn Files, layout: &Layout) -> Result<()> {
    if files.exists(&next(layout)) {
        files.rename(&next(layout), &layout.good_env())?;
    }
    files.remove(&before(&layout.core_env()))?;
    files.remove(&before(&layout.bot_env()))
}

/// A service runs with values that are newer than the last good deploy, such as another token of the tunnel. They are the
/// good ones from now on: the old token may not work any more.
pub fn accept_for(files: &dyn Files, layout: &Layout, env: &Env, to: To) -> Result<()> {
    let Some(mut text) = files.text(&layout.good_env())? else { return Ok(()) };
    let mut read = env.reader();
    for name in NAMES.iter().filter(|n| n.to.contains(&to)) {
        let head = format!("{}=", name.name);
        text = text.lines().filter(|line| !line.starts_with(&head)).map(|line| format!("{line}\n")).collect();
        if let Some(value) = read.maybe::<Secret<String>>(name.name) {
            text.push_str(&format!("{head}{}\n", quoted(value.expose())));
        }
    }
    files.write(&layout.good_env(), text.as_bytes(), Own::SECRET)
}

/// Puts back what the live server was started with, so that it also starts again after a crash.
pub fn give_back(files: &dyn Files, layout: &Layout) -> Result<()> {
    files.remove(&next(layout))?;
    for (path, group) in [(layout.core_env(), CORE_UID), (layout.bot_env(), BOT_UID)] {
        let before = before(&path);
        if files.exists(&before) {
            files.own(&before, Own::new(0, group, 0o440))?;
            files.rename(&before, &path)?;
        }
    }
    Ok(())
}

/// The settings file that the deploy of now uses.
fn next(layout: &Layout) -> std::path::PathBuf {
    layout.good_env().with_extension("next")
}

fn before(path: &std::path::Path) -> std::path::PathBuf {
    path.with_extension("env.before")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::Disk;

    const FILES: Disk = Disk { owners: false };

    #[test]
    fn each_program_gets_only_its_own_settings() {
        let env = Env::from_pairs([
            ("SITE_URL", "https://example.com"),
            ("TUNNEL_TOKEN", "tunnel"),
            ("CORE_MASTER_KEYS", "1:x"),
            ("TG_BOT_TOKEN", "1:y"),
        ]);
        let (core, bot) = (split(&env, To::Core), split(&env, To::Bot));
        assert!(core.contains("SITE_URL='https://example.com'") && core.contains("CORE_MASTER_KEYS"));
        assert!(!core.contains("tunnel") && !core.contains("TG_BOT_TOKEN"));
        assert!(bot.contains("SITE_URL") && bot.contains("TG_BOT_TOKEN") && !bot.contains("CORE_MASTER_KEYS"));
    }

    #[test]
    fn every_value_comes_back_unchanged() {
        for value in ["plain", "p$ss # word", "it's", "a\\b\"c'd", "line\nnext", "{\"tripay\":\"http://x\"}"] {
            let env = Env::from_pairs([("SMTP_PASSWORD", value)]);
            let again = Env::parse(&split(&env, To::Core));
            let got = again.reader().need::<String>("SMTP_PASSWORD").unwrap();
            assert_eq!(got, value);
        }
    }

    #[test]
    fn a_failed_deploy_gives_the_old_settings_back() {
        let dir = tempfile::tempdir().unwrap();
        let layout = Layout::at(dir.path());
        let file = || FILES.text(&layout.core_env()).unwrap().unwrap();
        let good = || FILES.text(&layout.good_env()).unwrap();
        let with = |port: &str| {
            std::fs::write(layout.env(), format!("SMTP_PORT={port}")).unwrap();
            Env::from_pairs([("SMTP_PORT", port)])
        };
        write(&FILES, &layout, &with("1")).unwrap();
        assert_eq!(good(), None);
        accept(&FILES, &layout).unwrap();
        assert_eq!(good().unwrap(), "SMTP_PORT=1");
        // Twice, as after an interruption: the first copy must survive.
        write(&FILES, &layout, &with("2")).unwrap();
        write(&FILES, &layout, &with("3")).unwrap();
        assert!(file().contains("'3'"));
        give_back(&FILES, &layout).unwrap();
        assert!(file().contains("'1'"));
        give_back(&FILES, &layout).unwrap();
        assert!(file().contains("'1'"));
        accept(&FILES, &layout).unwrap();
        assert_eq!(good().unwrap(), "SMTP_PORT=1", "what did not work is never the good one");
        accept_for(&FILES, &layout, &Env::from_pairs([("TUNNEL_TOKEN", "new")]), To::Tunnel).unwrap();
        assert_eq!(good().unwrap(), "SMTP_PORT=1\nTUNNEL_TOKEN='new'\n");
        assert_eq!(FILES.meta(&layout.core_env()).unwrap().unwrap().own.mode, 0o440);
    }
}
