use std::time::Duration;

use blance_client::Fit;
use blance_client::credentials::Kept;
use blance_client::update::InstalledBy;
use serde::Serialize;

use crate::app::App;
use crate::fail::{Done, Failure};
use crate::screen::paint::Ink;
use crate::screen::text::{plural, rp, seconds, wrap};

/// A clock that differs more makes signed times and "today" wrong.
const CLOCKS: Duration = Duration::from_secs(120);

/// Where the words about a finding begin.
const BESIDE: usize = 9;

/// One thing that was looked at.
#[derive(Serialize)]
struct Finding {
    name: &'static str,
    good: bool,
    says: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    todo: Option<String>,
}

fn good(name: &'static str, says: impl Into<String>) -> Finding {
    Finding { name, good: true, says: says.into(), todo: None }
}

fn bad(name: &'static str, failure: Failure) -> Finding {
    Finding { name, good: false, says: failure.what, todo: failure.todo }
}

/// Looks at everything that a question needs, one after the other, and says what helps.
pub async fn doctor(app: &mut App) -> Done {
    let mut all = Vec::new();
    all.push(good("Settings", app.places.short(app.config.path())));
    all.extend(connection(app).await);
    let key = key_of_environment(app).await;
    // On a server a key is enough. Then nobody misses a sign-in.
    let enough = key.as_ref().is_some_and(|key| key.good) && app.vars.get("BLANCE_TOKEN").is_none();
    all.extend(key);
    if !enough || matches!(app.credential().await, Ok(Some(_)) | Err(_)) {
        all.extend(sign_in(app).await);
    }
    for (tool, path) in super::setup::set_up(app).await {
        all.push(good("Coding tool", format!("{} is set up in {path}", tool.name())));
    }
    let fine = all.iter().all(|finding| finding.good);
    if app.out.json {
        app.out.as_json(&serde_json::json!({"ok": fine, "findings": all}))?;
        return if fine { Ok(()) } else { Err(Failure::silent(1)) };
    }
    let paint = app.out.paint;
    for finding in &all {
        let (word, ink) = if finding.good { ("good   ", Ink::Added) } else { ("problem", Ink::Stop) };
        let text = format!("{}: {}\n{}", finding.name, finding.says, finding.todo.as_deref().unwrap_or_default());
        let room = app.out.width().unwrap_or(usize::MAX).saturating_sub(BESIDE).max(20);
        for (at, line) in wrap(text.trim_end(), room).into_iter().enumerate() {
            let head = if at == 0 { paint.ink(ink, word) } else { " ".repeat(word.len()) };
            app.out.line(&format!("{head}  {line}"))?;
        }
    }
    if fine { app.out.say("Everything works.") } else { Err(Failure::silent(1)) }
}

async fn connection(app: &mut App) -> Vec<Finding> {
    let mut all = Vec::new();
    let begun = app.now();
    let site = match app.site().await {
        Ok(site) => site,
        Err(failure) => return vec![bad("Site", failure)],
    };
    let took = i64::try_from(app.now().since(begun).as_millis()).unwrap_or(i64::MAX);
    all.push(good("Site", format!("{} answers after {}", site.origin.authority(), seconds(took))));
    all.push(match &site.fit {
        Fit::Current => good("Version", format!("{} is the newest", app.version)),
        Fit::Newer(latest) => {
            let how = InstalledBy::of(&app.program).command().unwrap_or("blance update");
            Finding {
                todo: Some(format!("Update with: {how}")),
                ..good("Version", format!("{} works, {latest} is out", app.version))
            }
        }
        Fit::TooOld { minimum, .. } => bad(
            "Version",
            Failure::failed("", format!("{} is too old, {minimum} is needed", app.version)).todo("Run: blance update"),
        ),
    });
    if let Err(failure) = app.same_address(&site).await {
        all.push(bad("Address", failure));
    }
    all
}

/// `BLANCE_API_KEY` pays for questions whoever is signed in, so it has to work.
async fn key_of_environment(app: &mut App) -> Option<Finding> {
    app.vars.get("BLANCE_API_KEY")?;
    let listed = match app.payer().await {
        Ok(payer) => payer.models.list().await.map_err(Failure::from),
        Err(failure) => Err(failure),
    };
    Some(match listed {
        Ok(models) => {
            let models = plural(models.len() as u64, "model", "models");
            good("Key", format!("BLANCE_API_KEY works and may use {models}"))
        }
        Err(failure) => bad("Key", failure),
    })
}

async fn sign_in(app: &mut App) -> Vec<Finding> {
    let mut all = Vec::new();
    let credential = match app.credential().await {
        Ok(credential) => credential,
        Err(failure) => return vec![bad("Sign-in", failure)],
    };
    if let Some(credential) = &credential {
        // Storing it once more says where it really is.
        let again = credential.clone();
        match app.stored(move |c| c.save(&again)).await {
            Ok(Kept::Keychain) => all.push(good("Stored", "in the system keychain")),
            Ok(Kept::File(path)) => {
                all.push(good("Stored", format!("in {path}, because there is no system keychain here")));
            }
            Err(failure) => all.push(bad("Stored", failure)),
        }
    }
    let account = match app.account().await {
        Ok(account) => account,
        Err(failure) => {
            all.push(bad("Sign-in", failure));
            return all;
        }
    };
    match account.floor(None).await {
        Ok(floor) => {
            let balance = floor.held_idr_micro + floor.free_idr_micro;
            all.push(good("Sign-in", format!("works, {} left", rp(balance))));
            let (now, theirs) = (app.now(), floor.now);
            let apart = if now > theirs { now.since(theirs) } else { theirs.since(now) };
            all.push(if apart < CLOCKS {
                good("Clock", "right")
            } else {
                let minutes = apart.as_secs() / 60;
                bad(
                    "Clock",
                    Failure::failed("", format!("{minutes} minutes away from the time of the server"))
                        .todo("Set the clock of this computer."),
                )
            });
        }
        Err(error) => all.push(bad("Sign-in", error.into())),
    }
    all
}
