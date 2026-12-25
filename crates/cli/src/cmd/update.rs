use blance_client::Program;
use blance_client::update::{InstalledBy, Release, UpdateError, replace_program};

use crate::app::App;
use crate::fail::{Done, Failure};

pub async fn update(app: &mut App, check: bool) -> Done {
    let by = InstalledBy::of(&app.program);
    let site = app.site().await?;
    let folder = site.downloads.clone().ok_or_else(|| {
        Failure::failed("no_downloads", "This site offers no downloads.")
            .todo(format!("Look here: {}", site.page("/apps")))
    })?;
    let key = app.release_key.clone().ok_or(UpdateError::NoKey)?;
    let http = app.http()?;
    let release = match Release::newest(&http, &folder, &key).await {
        Ok(release) => release,
        Err(UpdateError::NotNewer { .. }) => {
            if app.out.json {
                return app.out.as_json(&serde_json::json!({"version": app.version, "newest": app.version}));
            }
            return app.out.say(&format!("You have the newest version, {}.", app.version));
        }
        Err(error) => return Err(error.into()),
    };
    if check && app.out.json {
        return app.out.as_json(&serde_json::json!({"version": app.version, "newest": release.version}));
    }
    let own = app.version.clone();
    if check {
        let how = by.command().unwrap_or("blance update");
        return app.out.say(&format!("Version {} is out, you have {own}. Update with: {how}", release.version));
    }
    // What another program has installed, only that program may change.
    if let Some(command) = by.command() {
        let what = format!("Version {} is out, but this copy was not installed by our script.", release.version);
        return Err(Failure::failed("installed_elsewhere", what).todo(format!("Update with: {command}")));
    }
    let file = release.archive(Program::Cli, std::env::consts::OS, std::env::consts::ARCH)?;
    app.out.passing(&format!("Loading version {} …", release.version))?;
    let loaded = release.load(&http, file, Program::Cli).await;
    app.out.passing("")?;
    replace_program(&loaded?, &app.program)?;
    if app.out.json {
        return app.out.as_json(&serde_json::json!({"version": release.version, "newest": release.version}));
    }
    app.out.say(&format!("Updated from {own} to {}.", release.version))
}
