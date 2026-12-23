use blance_client::places::device_name;
use blance_client::signin::{Wish, browser, device, sign_out, with_key};
use blance_client::{Account, Http, Site};
use blance_common::Zone;
use blance_shapes::{Me, Scope};
use serde::Serialize;

use crate::app::App;
use crate::args::Login;
use crate::fail::{Done, Failure, LOCKED};
use crate::known;
use crate::screen::paint::Ink;
use crate::screen::text::cap;
use crate::screen::when::When;

/// The page with the computers that are signed in.
const DEVICES: &str = "/app/account/devices";

#[derive(Serialize)]
struct SignedIn<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    user: Option<&'a Me>,
    site: String,
    stored: String,
}

/// The first of two lines with `--json --device`.
#[derive(Serialize)]
struct Code<'a> {
    code: &'a str,
    page: &'a str,
    expires_at: String,
}

pub async fn login(app: &mut App, args: Login) -> Done {
    let site = app.site().await?;
    site.need_current()?;
    let http = app.http()?;
    // Damaged or not: it is replaced.
    let (old, locked) = match app.credential().await {
        Ok(old) => (old, false),
        Err(failure) => (None, failure.code == LOCKED),
    };
    let credential = if args.with_key {
        if app.out.term.input {
            app.out.prompt("Paste the key and press Enter. It is not shown. ")?;
        }
        let key = app.input.secret();
        if app.out.term.input {
            // Nothing was shown of it, the end of the line neither.
            app.out.prompt("\n")?;
        }
        let key = key?.unwrap_or_default();
        let credential = with_key(&http, &site, &key)?;
        // A wrong key should be found now, not at the first question.
        let models = blance_client::ask::Models::new(&http, &site.origin, &site.api, credential.key.clone());
        models.list().await?;
        credential
    } else {
        let name = args.name.clone().unwrap_or_else(|| device_name(&app.vars));
        let mut wish = Wish::everything(&name);
        if args.read_only {
            wish.scopes = vec![Scope::AccountRead, Scope::KeysRead];
        }
        // On a computer that somebody uses from afar a browser would open where nobody sits.
        let far = app.vars.get("SSH_CONNECTION").is_some();
        if args.device || far {
            by_code(app, &http, &site, &wish).await?
        } else {
            by_browser(app, &http, &site, &wish).await?
        }
    };
    let account = credential.token.clone().map(|token| Account::new(&http, &site.origin, token));
    let me = match &account {
        Some(account) => account.me().await.ok(),
        None => None,
    };
    // Before it is stored: somebody else may have allowed it, and then this is another account.
    if let Some(me) = me.as_ref().filter(|_| !app.out.json) {
        app.out.say_in(Ink::Strong, &format!("Signed in as {}.", who(me)))?;
    }
    let kept = {
        let credential = credential.clone();
        app.stored(move |c| c.save(&credential)).await?
    };
    known::forget(&app.places);
    // Otherwise the key of the old sign-in would go on for ever without anybody using it.
    if let Some(old) = old.filter(|old| old.token.is_some()) {
        let _ = sign_out(&http, &site, &old).await;
    }
    if locked {
        let page = site.origin.at(DEVICES);
        app.out.warn("The system keychain is locked and holds an older sign-in, which could not be ended.")?;
        app.out.say(&format!("Remove it on the website: {page}"))?;
    }
    if app.out.json {
        return app.out.as_json(&SignedIn {
            user: me.as_ref(),
            site: site.origin.to_string(),
            stored: kept.sentence(),
        });
    }
    let Some(me) = me else {
        app.out.say(if account.is_some() {
            "Signed in. The account could not be read. See which one it is: blance whoami"
        } else {
            "The key is stored. It pays for blance ask and blance chat."
        })?;
        return app.out.say(&kept.sentence());
    };
    app.remember(|known| known.zone = Some(me.time_zone.clone())).await;
    if let (Some(account), Some(key)) = (&account, me.device.as_ref().and_then(|device| device.key_id))
        && let Ok(key) = account.key(key).await
    {
        let cap = cap(key.cap_idr_micro, key.cap_period);
        app.out.say(&format!("This computer may spend up to {cap}. Change it on the website under Keys."))?;
    }
    app.out.say(&kept.sentence())
}

fn who(me: &Me) -> &str {
    me.email.as_deref().unwrap_or(&me.username)
}

async fn by_browser(
    app: &mut App,
    http: &Http,
    site: &Site,
    wish: &Wish,
) -> Done<blance_client::credentials::Credential> {
    let pending = browser::begin(http, site, wish).await?;
    // Not the address itself: every user of this computer can read what a browser is started with.
    let opened = pending.open(&*app.opener);
    if app.out.json {
        return Ok(pending.finish().await?);
    }
    // Shown with --quiet too: without it nobody could sign in.
    app.out.prompt(if opened {
        "The browser opens now. If it does not, go to:\n"
    } else {
        "Open this page in a browser on this computer:\n"
    })?;
    let address = app.out.paint_error.ink(Ink::Copy, &pending.address);
    app.out.prompt(&format!("{address}\n\n"))?;
    app.out.say("Allow it there and choose what this computer may spend.")?;
    app.out.say_in(Ink::Quiet, "No browser on this computer? Stop with Ctrl+C and use: blance login --device")?;
    Ok(pending.finish().await?)
}

async fn by_code(app: &mut App, http: &Http, site: &Site, wish: &Wish) -> Done<blance_client::credentials::Credential> {
    let pending = device::begin(http, site, wish).await?;
    if app.out.json {
        let code = Code { code: &pending.code, page: &pending.page, expires_at: pending.until.rfc3339() };
        app.out.as_json(&code)?;
        return Ok(pending.finish().await?);
    }
    let until = When { zone: Zone::jakarta(), now: app.now() };
    let minutes = pending.until.since(until.now).as_secs().div_ceil(60);
    let paint = app.out.paint_error;
    let lines = format!(
        "Your code:  {}\n\nOpen  {}  on any device and type the code there.\n",
        paint.ink(Ink::Strong, &pending.code),
        paint.ink(Ink::Copy, &pending.page)
    );
    app.out.prompt(&lines)?;
    app.out.say(&format!("Waiting for you to allow it. The code works for {minutes} minutes."))?;
    Ok(pending.finish().await?)
}

/// A sign-out that could not reach into the keychain has to be done again.
fn still_there(locked: &Failure) -> Failure {
    let what = format!("The sign-in is still on this computer. {}", locked.what);
    Failure { what, ..locked.clone() }.todo("Then sign out again: blance logout")
}

pub async fn logout(app: &mut App) -> Done {
    let origin = app.origin()?;
    let credential = match app.credential().await {
        Err(failure) if failure.code == LOCKED => return Err(still_there(&failure)),
        // A damaged one counts as none. What is left of it goes away below.
        read => read.unwrap_or_default(),
    };
    let told = match &credential {
        Some(credential) if credential.token.is_some() => match app.site().await {
            Ok(site) => sign_out(&app.http()?, &site, credential).await.map_err(Failure::from),
            Err(failure) => Err(failure),
        },
        _ => Ok(()),
    };
    let left = if credential.is_some() { super::setup::set_up(app).await } else { Vec::new() };
    let forgotten = origin.clone();
    if let Err(failure) = app.stored(move |c| c.forget(&forgotten)).await {
        return Err(if failure.code == LOCKED { still_there(&failure) } else { failure });
    }
    known::forget(&app.places);
    if let Err(failure) = told {
        let what = format!("Signed out on this computer, but the website could not be told: {}", failure.what);
        let page = origin.at(DEVICES);
        return Err(Failure { what, ..failure }.todo(format!("Its key still works. Remove this computer here: {page}")));
    }
    if app.out.json {
        let tools: Vec<&str> = left.iter().map(|(tool, _)| tool.id()).collect();
        return app.out.as_json(&serde_json::json!({"signed_out": credential.is_some(), "tools_still_set_up": tools}));
    }
    match &credential {
        None => app.out.say("You were not signed in."),
        Some(credential) if credential.token.is_none() => {
            app.out.say("The stored key is forgotten. It still works for others.")
        }
        Some(_) => app.out.say("Signed out. The key of this computer has stopped."),
    }?;
    for (tool, _) in left {
        let name = tool.name();
        app.out.warn(&format!("{name} is still set up to use your credit and will stop working. Take it back:"))?;
        app.out.copy(&format!("blance setup {} --undo", tool.id()))?;
    }
    Ok(())
}
