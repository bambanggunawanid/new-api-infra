//! The settings of the server: the file `core.env`, which `blancectl` makes from `.env`, and a few variables that Compose
//! sets. Everything that is wrong is said at once, and then nothing is started.

mod place;
mod show;

use std::path::PathBuf;

use blance_common::{Env, Origin, Problem};
use blance_vault::Masters;

pub use place::{Binds, Folders, Slot};
pub use show::show;

/// Everything from `core.env`.
pub struct Settings {
    pub masters: Masters,
    pub site: Origin,
    pub api: Origin,
    pub ops: Origin,
    pub accounts: blance_accounts::Config,
    pub relay: blance_relay::Config,
    pub pay: blance_pay::Config,
    pub pages: blance_web::Config,
    pub public: blance_site::Config,
    /// The account API and the bot's door.
    pub programs: blance_api::Config,
    /// What works, but is probably not what was meant. Operators see it on Today, which knows about mail and payments by
    /// itself.
    pub remarks: Vec<String>,
}

/// The file could not be read, or something in it is wrong.
#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    #[error("The settings file {} cannot be read: {why}.", path.display())]
    Unreadable { path: PathBuf, why: std::io::Error },
    #[error("{}", list(.0))]
    Wrong(Vec<Problem>),
}

fn list(problems: &[Problem]) -> String {
    let lines: Vec<String> = problems.iter().map(|problem| format!("  {problem}")).collect();
    let how = if problems.len() == 1 { "One setting is" } else { "Some settings are" };
    format!("{how} missing or wrong. Nothing was started.\n{}", lines.join("\n"))
}

/// Collects the problems of all crates. Several read the same name, and say the same about it.
#[derive(Default)]
struct Found(Vec<Problem>);

impl Found {
    fn take<T>(&mut self, result: Result<T, Vec<Problem>>) -> Option<T> {
        result.map_err(|problems| problems.into_iter().for_each(|problem| self.add(problem))).ok()
    }

    fn add(&mut self, problem: Problem) {
        if !self.0.contains(&problem) {
            self.0.push(problem);
        }
    }
}

/// The variables of this process that belong to us. Everything else in the environment is ignored, also when it is no text.
/// One of ours that is no text gets its signs replaced, and whoever reads it says that it is wrong.
pub fn environment() -> Vec<(String, String)> {
    let ours = |name: &str| name.starts_with("BLANCE_") || (cfg!(feature = "testing") && name.starts_with("TEST_"));
    let text = |text: std::ffi::OsString| text.to_string_lossy().into_owned();
    std::env::vars_os().map(|(name, value)| (text(name), text(value))).filter(|(name, _)| ours(name)).collect()
}

/// Reads the settings file and puts the variables of this process beside it. Lines that cannot be read are said by
/// [`Settings::read`], together with everything else.
pub fn load(folders: &Folders) -> Result<Env, SettingsError> {
    let text = std::fs::read_to_string(&folders.settings)
        .map_err(|why| SettingsError::Unreadable { path: folders.settings.clone(), why })?;
    Ok(Env::parse(&text).and(environment()))
}

impl SettingsError {
    /// Both, without saying anything twice.
    pub(crate) fn and(self, more: Vec<Problem>) -> Self {
        let Self::Wrong(problems) = self else { return self };
        let mut found = Found(problems);
        more.into_iter().for_each(|problem| found.add(problem));
        Self::Wrong(found.0)
    }
}

impl Settings {
    /// Reads everything, or says everything that is wrong.
    pub fn read(env: &Env) -> Result<Self, SettingsError> {
        let mut found = Found::default();
        let mut read = env.reader();
        let masters = read.need::<Masters>("CORE_MASTER_KEYS");
        let site = read.need::<Origin>("SITE_URL");
        let api = read.need::<Origin>("API_URL");
        let ops = read.need::<Origin>("OPS_URL");
        // The bot acts on it. Here it is only checked, so that a wrong word does not show after the deploy.
        read.or("BOT_CHAT", false);
        // For the C library and the other programs. Pages use the zone of the customer, sums the one of Jakarta.
        read.maybe::<String>("TZ");
        if let (Some(site), Some(api), Some(ops)) = (&site, &api, &ops) {
            for (name, text) in hosts(site, api, ops) {
                read.problem(name, &text);
            }
        }
        found.take(read.build(|| Some(())));

        #[cfg(not(feature = "testing"))]
        let accounts = blance_accounts::Config::from_env(env);
        #[cfg(feature = "testing")]
        let accounts = crate::testing::accounts(env);
        let accounts = found.take(accounts);
        let relay = found.take(blance_relay::Config::from_env(env));
        let pay = found.take(blance_pay::Config::from_env(env));
        let pages = found.take(blance_web::Config::from_env(env));
        let public = found.take(blance_site::Config::from_env(env));
        let programs = found.take(blance_api::Config::from_env(env));

        if !found.0.is_empty() {
            return Err(SettingsError::Wrong(found.0));
        }
        let all = (|| {
            let remarks = [remarks(accounts.as_ref()?, pay.as_ref()?), typing_errors(env)].concat();
            Some(Self {
                masters: masters?,
                site: site?,
                api: api?,
                ops: ops?,
                accounts: accounts?,
                relay: relay?,
                pay: pay?,
                pages: pages?,
                public: public?,
                programs: programs?,
                remarks,
            })
        })();
        // Whatever is missing has said so above.
        all.ok_or_else(|| SettingsError::Wrong(Vec::new()))
    }
}

impl Settings {
    /// Everything worth a remark, for the log and for whoever checks the settings.
    pub fn all_remarks(&self) -> Vec<String> {
        let no_mail = "Mail is switched off: nobody can sign up or reset a password. Set MAIL_MODE and MAIL_FROM.";
        let mail = (!self.accounts.has_mail()).then(|| no_mail.to_owned());
        mail.into_iter().chain([self.pay.warnings(), &self.remarks].concat()).collect()
    }
}

/// The three doors must be told apart, and customers find the API at one fixed name.
fn hosts(site: &Origin, api: &Origin, ops: &Origin) -> Vec<(&'static str, String)> {
    let mut wrong = Vec::new();
    let main = site.host().strip_prefix("www.").unwrap_or(site.host());
    let is_local = site.is_this_machine() && api.is_this_machine();
    if api.host() == site.host() {
        wrong.push(("API_URL", "has the same host as SITE_URL: the two are told apart by their hosts".to_owned()));
    } else if !is_local && api.host() != format!("api.{main}") {
        wrong.push(("API_URL", format!("must be https://api.{main}, because the website is {main}")));
    }
    if !is_local && [site.host(), api.host()].contains(&ops.host()) {
        wrong.push((
            "OPS_URL",
            "must be the address of the machine in the private network, not one of the public ones".to_owned(),
        ));
    }
    wrong
}

fn remarks(accounts: &blance_accounts::Config, pay: &blance_pay::Config) -> Vec<String> {
    let mut remarks = Vec::new();
    let mut say = |is_so: bool, text: &str| {
        if is_so {
            remarks.push(text.to_owned());
        }
    };
    say(
        accounts.has_mail() && accounts.turnstile.is_none(),
        "Sign-up has no check against robots. Set TURNSTILE_SITE_KEY and TURNSTILE_SECRET_KEY.",
    );
    say(
        pay.bank().is_none() && !pay.is_crypto_on(),
        "No payment provider is connected: credit can only be added by hand or with codes. Set PAY_PROVIDER.",
    );
    remarks
}

/// Names that nobody asked for are usually written wrong.
fn typing_errors(env: &Env) -> Vec<String> {
    let known = |name: &str| place::NAMES.contains(&name) || name.starts_with("TEST_");
    let unused = env.unused().into_iter().filter(|name| !known(name));
    unused.map(|name| format!("{name} is not a setting of this server. Is it written correctly?")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) const LEAST: [(&str, &str); 4] = [
        ("CORE_MASTER_KEYS", "1:AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE="),
        ("SITE_URL", "https://example.com"),
        ("API_URL", "https://api.example.com"),
        ("OPS_URL", "https://box.tail.ts.net:8443"),
    ];

    fn with(more: &[(&str, &str)]) -> Result<Settings, String> {
        Settings::read(&Env::from_pairs(LEAST).and(more.iter().copied())).map_err(|error| error.to_string())
    }

    #[test]
    fn four_settings_are_enough_and_the_rest_is_said() {
        let settings = with(&[]).unwrap();
        assert_eq!(settings.all_remarks().len(), 2, "{:?}", settings.all_remarks());
        assert!(settings.all_remarks()[0].starts_with("Mail is switched off"));
        assert!(settings.programs.bot_token.is_none());
    }

    #[test]
    fn every_problem_is_said_once_and_all_at_once() {
        let env = Env::from_pairs([("MAIL_MODE", "pigeon"), ("PAY_PROVIDER", "x")]);
        let error = Settings::read(&env).err().unwrap().to_string();
        for name in ["CORE_MASTER_KEYS", "SITE_URL", "API_URL", "OPS_URL", "MAIL_MODE", "PAY_PROVIDER"] {
            assert_eq!(error.matches(&format!("\n  {name}: ")).count(), 1, "{name} in {error}");
        }
    }

    #[test]
    fn a_line_that_cannot_be_read_is_said_once_with_the_rest() {
        let error = Settings::read(&Env::parse("SITE_URL=nonsense\nNO SIGN")).err().unwrap();
        let binds = Binds::read(&Env::parse("SITE_URL=nonsense\nNO SIGN")).unwrap_err();
        let text = error.and(binds).to_string();
        for name in ["line 2", "SITE_URL", "CORE_MASTER_KEYS", "BLANCE_SLOT"] {
            assert_eq!(text.matches(&format!("\n  {name}: ")).count(), 1, "{name} in {text}");
        }
    }

    #[test]
    fn the_api_stands_at_one_fixed_name() {
        assert!(
            with(&[("API_URL", "https://api.other.com")]).err().unwrap().contains("must be https://api.example.com")
        );
        assert!(with(&[("SITE_URL", "https://www.example.com")]).is_ok());
        assert!(with(&[("API_URL", "https://example.com")]).err().unwrap().contains("same host"));
        assert!(with(&[("OPS_URL", "https://example.com:8443")]).err().unwrap().contains("OPS_URL"));
        assert!(with(&[("SITE_URL", "http://localhost:1"), ("API_URL", "http://127.0.0.1:1")]).is_ok());
    }

    #[test]
    fn a_name_written_wrong_is_a_remark_and_a_secret_is_never_repeated() {
        let settings = with(&[("MAIL_FORM", "a"), ("BLANCE_SLOT", "blue")]).unwrap();
        assert!(settings.remarks.iter().any(|remark| remark.starts_with("MAIL_FORM is not a setting")));
        assert!(!settings.remarks.iter().any(|remark| remark.contains("BLANCE_SLOT")));
        let error = with(&[("BOT_SERVICE_TOKEN", "short-secret")]).err().unwrap();
        assert!(error.contains("BOT_SERVICE_TOKEN") && !error.contains("short-secret"));
    }
}
