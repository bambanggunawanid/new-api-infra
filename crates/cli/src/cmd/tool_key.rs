//! A key that belongs to one coding tool: what has to be done for it, and doing it after the customer has said yes.

use blance_client::credentials::ToolKey;
use blance_client::places::device_name;
use blance_client::setup::Tool;
use blance_client::{Account, Kind};
use blance_common::Secret;
use blance_money::Micros;
use blance_shapes::{CapPeriod, Code, Key, KeyChange, NewKey};

use super::keys::shell_word;
use crate::app::{App, Payer};
use crate::fail::{Done, Failure};
use crate::screen::text::cap;

/// What `--cap` means for this tool today.
pub enum Wish {
    /// No key of its own is wanted, or it has one with this cap.
    AsItIs,
    New(NewKey),
    /// It has a key: another cap, not another key that nobody remembers.
    Cap(Box<Key>, Micros),
}

/// A key that was made just now.
pub struct Made {
    pub key: Key,
    pub secret: Secret<String>,
}

fn account(payer: &Payer) -> Done<&Account> {
    let missing = || Failure::usage("A key of its own needs a sign-in.").todo("Run: blance login");
    payer.account.as_ref().ok_or_else(missing)
}

/// How a sign-in gets room for another key: the one of this computer counts with its whole cap, and at first that is all
/// that the customer has allowed. `None`: that key is not known here.
pub async fn make_room(app: &App, account: &Account) -> Option<String> {
    let own = app.credential().await.ok().flatten()?.key_id?;
    let key = account.key(own).await.ok()?;
    let most = cap(key.cap_idr_micro, key.cap_period);
    Some(format!(
        "The key of this computer counts with its whole cap of {most}.\nLower it first: blance keys cap {} AMOUNT",
        shell_word(&key.name)
    ))
}

impl Wish {
    /// Looks at the keys that are there. Nothing is changed.
    pub async fn find(app: &mut App, payer: &Payer, tool: Tool, most: Micros) -> Done<Self> {
        let account = account(payer)?;
        let site = payer.site.clone();
        let own = app.stored(move |c| c.tool(&site, tool.id())).await?;
        if let Some(id) = own.and_then(|own| own.key_id) {
            match account.key(id).await {
                Ok(key) if key.cap_idr_micro == most && key.cap_period == CapPeriod::Month => return Ok(Self::AsItIs),
                Ok(key) => return Ok(Self::Cap(Box::new(key), most)),
                // Somebody has deleted it on the website.
                Err(error) if error.is(Code::NotFound) => {}
                Err(error) => return Err(error.into()),
            }
        }
        // An earlier key of this name may live on after `--undo`. Two with one name could not be told apart.
        let taken: Vec<String> =
            account.keys().await.map(|page| page.keys.into_iter().map(|key| key.name).collect()).unwrap_or_default();
        let name: String = format!("{} on {}", tool.id(), device_name(&app.vars)).chars().take(46).collect();
        let name = std::iter::once(name.clone())
            .chain((2..100).map(|number| format!("{name} {number}")))
            .find(|name| !taken.contains(name))
            .unwrap_or(name);
        Ok(Self::New(NewKey {
            name,
            cap_idr_micro: Some(most),
            cap_period: CapPeriod::Month,
            models: None,
            addresses: None,
            expires_at: None,
        }))
    }

    pub const fn is_new(&self) -> bool {
        matches!(self, Self::New(_))
    }

    /// What will happen, for the question before it.
    pub fn says(&self) -> Option<String> {
        match self {
            Self::AsItIs => None,
            Self::New(new) => {
                let most = cap(new.cap_idr_micro.unwrap_or_default(), new.cap_period);
                Some(format!("It gets a key of its own, \"{}\", with a cap of {most}.", new.name))
            }
            Self::Cap(key, most) => Some(format!(
                "The cap of its key \"{}\" changes from {} to {}.",
                key.name,
                cap(key.cap_idr_micro, key.cap_period),
                cap(*most, CapPeriod::Month)
            )),
        }
    }

    /// Does it, and stores a new key. A key that cannot be stored does not stay behind.
    pub async fn fulfil(self, app: &mut App, payer: &Payer, tool: Tool) -> Done<Option<Made>> {
        let account = account(payer);
        match self {
            Self::AsItIs => Ok(None),
            Self::New(new) => {
                let account = account?;
                let created = match account.create_key(&new).await {
                    Ok(created) => created,
                    // A key that is made on the website would not reach the tool: there must be room for one here.
                    Err(error) if error.is(Code::ConfirmInBrowser) => {
                        let how = make_room(app, account).await;
                        let failure = Failure::from(error);
                        return Err(match how {
                            Some(how) => failure.todo(how),
                            None => failure,
                        });
                    }
                    Err(error) => return Err(error.into()),
                };
                let made = Made { key: created.key, secret: Secret::new(created.secret) };
                let (site, stored) =
                    (payer.site.clone(), ToolKey { key: made.secret.clone(), key_id: Some(made.key.id) });
                let kept = match app.stored(move |c| c.save_tool(&site, tool.id(), &stored)).await {
                    Ok(kept) => kept,
                    Err(failure) => return Err(made.take_back(app, payer, tool, failure).await),
                };
                let most = cap(made.key.cap_idr_micro, made.key.cap_period);
                app.out.say(&format!("Created the key \"{}\" with a cap of {most}.", made.key.name))?;
                app.out.say(&kept.sentence())?;
                Ok(Some(made))
            }
            Self::Cap(key, most) => {
                let change = KeyChange {
                    version: key.version,
                    cap_idr_micro: Some(most),
                    cap_period: Some(CapPeriod::Month),
                    ..KeyChange::default()
                };
                let new = account?.change_key(key.id, &change).await?;
                let most = cap(new.cap_idr_micro, new.cap_period);
                app.out.say(&format!("The cap of \"{}\" is now {most}.", new.name))?;
                Ok(None)
            }
        }
    }
}

impl Made {
    /// The rest did not work, so the key goes again. Gives the failure with what is left to do.
    pub async fn take_back(self, app: &mut App, payer: &Payer, tool: Tool, why: Failure) -> Failure {
        let deleted = match &payer.account {
            Some(account) => account.delete_key(self.key.id).await.is_ok(),
            None => false,
        };
        if deleted {
            let site = payer.site.clone();
            let _ = app.stored(move |c| c.forget_tool(&site, tool.id())).await;
            return Failure { what: format!("{} The new key was deleted again.", why.what), ..why };
        }
        let what = format!("{} The key \"{}\" was made and still exists.", why.what, self.key.name);
        let left = format!("Delete it: blance keys delete {}", self.key.id);
        Failure { what, exit: Kind::Failed.exit_code(), ..why }.todo(left)
    }
}
