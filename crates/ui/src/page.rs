use blance_common::Ms;
use blance_money::Micros;
use serde::{Deserialize, Serialize};

/// Facts about this installation that every template may use as `site`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Site {
    /// The brand, as in "Keys · Brand".
    pub name: String,
    /// Address of the website without a slash at the end.
    pub url: String,
    /// Address of the model API without `/v1`.
    pub api: String,
    pub support_email: String,
    /// Where "Contact us to buy credit" leads when there is no online payment.
    #[serde(default)]
    pub sales_url: Option<String>,
    #[serde(default)]
    pub status_url: Option<String>,
}

/// The entry of the main navigation a page belongs to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Section {
    Home,
    Keys,
    Requests,
    Money,
    Build,
    Account,
    // Operator console
    Today,
    Customers,
    Service,
    Log,
    /// Pages outside the navigation.
    #[default]
    None,
}

/// What the visitor chose; without a choice the system decides.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeChoice {
    Light,
    Dark,
}

impl ThemeChoice {
    /// Reads the cookie `theme`. Anything else means "as the system".
    pub fn parse(cookie: &str) -> Option<Self> {
        match cookie {
            "light" => Some(Self::Light),
            "dark" => Some(Self::Dark),
            _ => None,
        }
    }
}

/// What the shell of a page needs. Handlers fill it once per request.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Page {
    /// First part of the title; the brand follows.
    pub title: String,
    #[serde(default)]
    pub section: Section,
    #[serde(default)]
    pub theme: Option<ThemeChoice>,
    /// Token of this session for the hidden field `_csrf`.
    pub csrf: String,
    /// 22 random characters. Every form on the page gets its own `_once` made from them.
    pub once: String,
    /// The moment the page speaks about.
    pub now: Ms,
    /// Time zone of the account, `Asia/Jakarta`.
    pub zone: String,
    #[serde(default)]
    pub person: Option<Person>,
    #[serde(default)]
    pub money: Option<Money>,
    /// Keys that are stopped at their cap or by us.
    #[serde(default)]
    pub keys_stopped: u32,
    #[serde(default)]
    pub buy: Buy,
    #[serde(default)]
    pub banner: Option<Banner>,
    #[serde(default)]
    pub flash: Option<Flash>,
    /// Address of the live updates, when the page has any.
    #[serde(default)]
    pub live: Option<String>,
    /// Single keys such as `/` and `J`. A setting of the account, because voice control and some people press them by chance.
    #[serde(default = "yes")]
    pub shortcuts: bool,
    /// Counts beside the entries of the operator's navigation.
    #[serde(default)]
    pub ops_counts: OpsCounts,
}

impl Page {
    /// What the filters need where there is no page around the text.
    pub(crate) fn for_mail(now: Ms, zone: &str) -> Self {
        Self {
            title: String::new(),
            section: Section::None,
            theme: None,
            csrf: String::new(),
            once: String::new(),
            now,
            zone: zone.to_owned(),
            person: None,
            money: None,
            keys_stopped: 0,
            buy: Buy::Online,
            banner: None,
            flash: None,
            live: None,
            shortcuts: true,
            ops_counts: OpsCounts::default(),
        }
    }
}

/// Things to do in each part of the operators' console.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct OpsCounts {
    pub today: u32,
    pub money: u32,
    pub service: u32,
}

/// Who is signed in.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Person {
    pub name: String,
}

/// The balance in the header and the thin line of tiles below it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Money {
    pub balance_idr_micro: Micros,
    #[serde(default)]
    pub held_idr_micro: Micros,
    /// What each key spent in the period of the floor.
    #[serde(default)]
    pub spent: Vec<SpentBy>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct SpentBy {
    pub tile: u32,
    pub amount_idr_micro: Micros,
}

/// How this visitor can buy credit. It decides one label for the whole site.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Buy {
    /// "Add credit"
    #[default]
    Online,
    /// "Contact us to buy credit"
    Contact,
}

/// The one line above every page while credit is low or gone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "is")]
pub enum Banner {
    /// Whole days that are left at this week's pace; 0 is "less than a day".
    Low {
        days: u32,
    },
    /// Something is left, but no request is likely to fit into it.
    TooLow,
    Empty,
}

/// What the last action did, shown once.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Flash {
    /// `false` when the action did not work.
    #[serde(default = "yes")]
    pub ok: bool,
    pub text: String,
}

const fn yes() -> bool {
    true
}
