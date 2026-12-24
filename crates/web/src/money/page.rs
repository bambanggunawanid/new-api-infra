//! `/app/money`: the amount, how to pay, what waits, the payments and the statement; and the forms on it.

use std::time::Duration;

use axum::extract::Query;
use axum::http::StatusCode;
use blance_common::Ms;
use blance_money::text::{ParseAmountError, parse_rupiah, rupiah};
use blance_money::{MAX_AMOUNT, Micros};
use blance_pay::{CRYPTO_NOTICE, NewOrder, PayError, PayOptions, Visitor};
use blance_shapes::{Code, Floor, OrderState};
use blance_store::names::PayMethod;
use blance_ui::Section;
use blance_views::{Cursor, Part, Payment, Period};
use serde::{Deserialize, Serialize};

use super::books::Books;
use super::buys::{Bought, Pack, buy};
use super::methods::{self, Group, Shown};
use crate::base::{Answer, Broken, Console, F, Outcome, Sent, Who as _, ticked};
use crate::live::{self, View};

/// Payments on one page.
const PAYMENTS: usize = 10;
/// Amounts beside the field for another one.
const PACKS: usize = 4;

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Asked {
    /// An amount in digits, from a link or while it is typed.
    amount: String,
    days: String,
    cursor: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Typed {
    /// Whole rupiah, or `own`.
    amount: String,
    own: String,
    method: String,
    phone: String,
    email: String,
    #[serde(deserialize_with = "ticked")]
    crypto_notice: bool,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct TypedCode {
    code: String,
}

/// The data of `money/page.html`.
#[derive(Serialize)]
struct Shows {
    balance_idr_micro: Micros,
    held_idr_micro: Micros,
    pace_idr_micro: Micros,
    /// The day the balance ends, `2026-12-30`.
    lasts_until: Option<String>,
    floor: Floor,
    /// What can be paid now, the newest first.
    waiting: Vec<Shown>,
    waiting_idr: i64,
    /// The newest payment that we look at by hand. Whoever does not see it here pays twice.
    checked: Option<Shown>,
    /// Why no payment can begin now, although payments are open.
    shut: Option<Shut>,
    /// The form.
    #[serde(flatten)]
    choice: Choice,
    /// The amounts, for the page without online payment.
    packs: Vec<Pack>,
    /// What the answers in "about 220 answers" come from.
    buys_model: Option<String>,
    note: String,
    username: String,
    payments: Option<Vec<Shown>>,
    payments_more: Option<String>,
    is_older: bool,
    statement: Option<Books>,
    broken: Broken,
}

/// The forms, as somebody left them.
#[derive(Serialize)]
struct Choice {
    amounts: Vec<Amount>,
    own_amount: Option<i64>,
    /// "about 660 answers", for the own amount.
    own_buys: String,
    own: F,
    amount_error: Option<String>,
    limits: Limits,
    room_idr: i64,
    daily_idr: i64,
    methods: Vec<Group>,
    /// The provider's list did not come.
    methods_missing: bool,
    method_error: Option<String>,
    /// Something that belongs to no field.
    problem: Option<String>,
    phone: F,
    /// Asked for only when the account has no address.
    email: Option<F>,
    crypto: Option<Crypto>,
    code: F,
}

#[derive(Serialize)]
struct Amount {
    idr: i64,
    chosen: bool,
    /// "about 660 answers"
    buys: String,
}

/// Why no payment can begin now.
#[derive(Serialize)]
struct Shut {
    says: String,
    /// The limit of the day is reached: from then on there is room again.
    again_at: Option<Ms>,
}

#[derive(Serialize)]
struct Limits {
    least: i64,
    most: i64,
}

#[derive(Serialize)]
struct Crypto {
    /// The text that the customer accepts, one sentence in each.
    says: Vec<String>,
    notice: F<bool>,
}

/// What a form brought back: what was typed and what is wrong with it.
#[derive(Default)]
struct Wrong {
    typed: Typed,
    error: Option<PayError>,
    /// An amount was chosen and another one typed.
    both: Option<String>,
    code: F,
}

pub(super) async fn page(who: Console, Query(asked): Query<Asked>) -> Outcome {
    let digits: String = asked.amount.chars().filter(char::is_ascii_digit).take(12).collect();
    let wrong = Wrong { typed: Typed { amount: digits, ..Typed::default() }, ..Wrong::default() };
    show(&who, StatusCode::OK, &asked, wrong).await
}

/// `POST /app/money`: starts a payment. Nothing leads away from our pages here; the payment's page has the way to pay.
pub(super) async fn start(form: Sent<Console, Typed>) -> Outcome {
    let (who, mut typed) = (form.who, form.fields);
    // Without the script nothing chooses "Other" for somebody who types beside it.
    if typed.amount != "own" && !typed.own.trim().is_empty() && typed.own.trim() != typed.amount {
        let chosen = parse_rupiah(&typed.amount).map(rupiah).unwrap_or_default();
        let says = format!(
            "{chosen} was chosen, and another amount typed. The typed one counts now. Empty this field to take one of the others."
        );
        "own".clone_into(&mut typed.amount);
        let wrong = Wrong { typed, both: Some(says), ..Wrong::default() };
        return show(&who, StatusCode::UNPROCESSABLE_ENTITY, &Asked::default(), wrong).await;
    }
    let (method, channel) = methods::chosen(&typed.method);
    let text = |text: &str| Some(text.trim().to_owned()).filter(|text| !text.is_empty());
    let wish = if typed.amount == "own" { &typed.own } else { &typed.amount };
    let error = match parse_rupiah(wish) {
        Err(ParseAmountError::Amount(_)) => PayError::AmountTooHigh(MAX_AMOUNT.whole_rupiah()),
        Err(_) => Code::AmountInvalid.into(),
        Ok(amount) => {
            let order = NewOrder {
                method,
                rupiah: amount.whole_rupiah(),
                channel,
                email: text(&typed.email),
                phone: text(&typed.phone),
                accepts_notice: typed.crypto_notice,
                form: form.once.unwrap_or_default(),
            };
            match who.web().pay.start(who.customer(), order, who.network()).await {
                Ok(order) => return Ok(who.go(&format!("/app/money/{}", order.id))),
                Err(error) => error,
            }
        }
    };
    let status = status(&error);
    show(&who, status, &Asked::default(), Wrong { typed, error: Some(error), ..Wrong::default() }).await
}

/// `POST /app/money/redeem`: a top-up code.
pub(super) async fn redeem(form: Sent<Console, TypedCode>) -> Outcome {
    let (who, code) = (form.who, form.fields.code);
    let once = form.once.unwrap_or_default();
    let error = match who.web().pay.redeem(who.customer(), &code, who.network(), &once).await {
        Ok(redeemed) => {
            return Ok(who.done("/app/money", &format!("{} added to your balance.", rupiah(redeemed.amount))));
        }
        Err(error) => error,
    };
    let says = if code.trim().is_empty() { "Enter the code.".to_owned() } else { error.to_string() };
    show(&who, status(&error), &Asked::default(), Wrong { code: F::wrong(code, says), ..Wrong::default() }).await
}

/// A form that is shown again is 422 (50-web.md 0.4). Trouble on our side or on the provider's keeps its own status.
fn status(error: &PayError) -> StatusCode {
    let own = StatusCode::from_u16(error.code().info().http).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    if own.is_server_error() || own == StatusCode::TOO_MANY_REQUESTS { own } else { StatusCode::UNPROCESSABLE_ENTITY }
}

/// How long the page waits for the provider's list of ways to pay when there is none yet.
const FOR_THE_LIST: Duration = Duration::from_secs(2);

/// Everything that the database knows for this page, in one read.
struct Facts {
    floor: Floor,
    waiting: Vec<Payment>,
    checked: Option<Payment>,
    payments: Result<Part<Payment>, blance_store::StoreError>,
    statement: Result<blance_views::Statement, blance_store::StoreError>,
}

async fn show(who: &Console, status: StatusCode, asked: &Asked, wrong: Wrong) -> Outcome {
    let (web, live) = (who.web(), live::address(who, View::Parts));
    let customer = who.customer().clone();
    let visitor = Visitor { network: who.network(), customer: Some(who.customer()) };
    let options = web.pay.options(&visitor).await.map_err(|error| Answer::broken(&error))?;
    let (is_long, after) = (asked.days == "30", Cursor::parse(&asked.cursor));
    let (is_older, period) = (after.is_some(), Period::Last(if is_long { 30 } else { 7 }));
    let facts = web.store.read(move |c| {
        let now = c.now();
        // At most three wait at once, and an account rarely starts more than that after one that waits.
        let newest = blance_views::payments(c, &customer, None, 20)?.rows;
        let is_waiting = |p: &&Payment| is_open(p.state) && p.expires_at > now;
        Ok::<_, blance_store::StoreError>(Facts {
            floor: blance_views::floor(c, &customer)?,
            waiting: newest.iter().filter(is_waiting).cloned().collect(),
            checked: newest.into_iter().find(|payment| payment.state == OrderState::NeedsReview),
            payments: blance_views::payments(c, &customer, after.as_ref(), PAYMENTS),
            statement: blance_views::statement(c, &customer, period),
        })
    });
    // The provider can be slow, and the rest of the page does not need it.
    let (facts, choice) = tokio::join!(facts, choice(who, &options, wrong));
    let (facts, now) = (facts?, web.store.now());
    let mut broken = Broken::new(who);
    let payments = broken.or("payments", facts.payments);
    let more = payments.as_ref().and_then(|part| part.next.as_ref()).map(|next| {
        let days = if is_long { "&days=30" } else { "" };
        format!("/app/money?cursor={next}{days}#payments-head")
    });
    let statement = broken.or("statement", facts.statement);
    let (choice, bought) = choice;
    let shows = Shows {
        balance_idr_micro: facts.floor.free_idr_micro + facts.floor.held_idr_micro,
        held_idr_micro: facts.floor.held_idr_micro,
        pace_idr_micro: facts.floor.pace_idr_micro,
        lasts_until: facts.floor.lasts_until.map(|day| blance_views::date(&who.customer().zone, day)),
        floor: facts.floor,
        waiting_idr: facts.waiting.iter().map(|payment| payment.amount_idr).sum(),
        shut: shut(&options, facts.waiting.len()),
        waiting: facts.waiting.iter().map(|payment| Shown::new(payment, now)).collect(),
        checked: facts.checked.as_ref().map(|payment| Shown::new(payment, now)),
        packs: if options.is_open() { Vec::new() } else { bought.packs(options.packs.iter().take(PACKS)) },
        buys_model: bought.model,
        note: options.note,
        username: who.customer().username.clone(),
        payments: payments.map(|part| part.rows.iter().map(|payment| Shown::new(payment, now)).collect()),
        payments_more: more,
        is_older,
        statement: statement.map(|statement| Books::new(statement, &who.customer().zone, is_long)),
        broken,
        choice,
    };
    Ok(who.page("Money").section(Section::Money).live(live).status(status).show("web/money/page.html", shows).await)
}

const fn is_open(state: OrderState) -> bool {
    matches!(state, OrderState::Created | OrderState::Pending)
}

/// The part of the page that is the form.
async fn choice(who: &Console, options: &PayOptions, wrong: Wrong) -> (Choice, Bought) {
    let Wrong { typed, error, both, code } = wrong;
    let is_own = typed.amount == "own";
    let wish = parse_rupiah(if is_own { &typed.own } else { &typed.amount }).ok().map(Micros::whole_rupiah);
    let mut idr: Vec<i64> = options.packs.iter().copied().take(PACKS).collect();
    idr.sort_unstable();
    // The second one unless something else was asked for: the first is the smallest, and nobody has to choose at all.
    let usual = idr.get(1).or(idr.first()).copied();
    let known = wish.filter(|wish| idr.contains(wish) && !is_own);
    let own_amount = wish.filter(|wish| known.is_none() && (options.least..=options.most).contains(wish));
    let is_blank = wish.is_none() && !is_own;
    let chosen = known.or(usual.filter(|_| is_blank));

    let said = error.as_ref().map(ToString::to_string);
    let at = |fields: &[&str]| {
        said.clone().filter(|_| error.as_ref().and_then(PayError::field).is_some_and(|f| fields.contains(&f)))
    };
    let (own_error, amount_error) = if is_own { (at(&["amount"]), None) } else { (None, at(&["amount"])) };
    let wanted: Vec<i64> = idr.iter().copied().chain(own_amount).collect();
    let picks_channel = options.methods.iter().any(|offer| offer.picks_channel);
    let list = async { if picks_channel { channels(who, options, &wanted).await } else { Ok(Vec::new()) } };
    let (bought, list) = tokio::join!(buy(who, wanted.clone()), list);
    let methods_missing = list.is_err();
    let channels = list.unwrap_or_default();
    let is_field = error.as_ref().and_then(PayError::field).is_some_and(|field| field != "code");
    let email_error = at(&["email"]);
    let amount = |idr: &i64| Amount { idr: *idr, chosen: chosen == Some(*idr), buys: bought.words(*idr) };
    let choice = Choice {
        amounts: idr.iter().map(amount).collect(),
        own_buys: own_amount.map(|idr| bought.words(idr)).unwrap_or_default(),
        own_amount,
        own: F { value: own_words(&typed, own_amount), error: both.or(own_error) },
        amount_error,
        limits: Limits { least: options.least, most: options.most },
        room_idr: options.left.unwrap_or(options.daily),
        daily_idr: options.daily,
        methods: methods::groups(options, &channels, &typed.method),
        methods_missing,
        method_error: at(&["method", "channel"]),
        problem: said.clone().filter(|_| !is_field),
        phone: F { value: typed.phone, error: at(&["phone"]) },
        email: (!who.customer().has_email || email_error.is_some())
            .then_some(F { value: typed.email, error: email_error }),
        crypto: options.method(PayMethod::Crypto).map(|_| Crypto {
            says: sentences(CRYPTO_NOTICE),
            notice: F { value: typed.crypto_notice, error: at(&["notice"]) },
        }),
        code,
    };
    (choice, bought)
}

fn own_words(typed: &Typed, own_amount: Option<i64>) -> String {
    if typed.amount == "own" { typed.own.clone() } else { own_amount.map(digits).unwrap_or_default() }
}

/// `325.000`, as the field shows it while somebody types.
fn digits(idr: i64) -> String {
    blance_money::text::count(u64::try_from(idr).unwrap_or(0))
}

/// The channels for any of the amounts on the page. The provider's list is kept in memory, so this asks once.
async fn channels(who: &Console, options: &PayOptions, idr: &[i64]) -> Result<Vec<blance_pay::Channel>, PayError> {
    let mut all: Vec<blance_pay::Channel> = Vec::new();
    for amount in idr.iter().copied().chain([options.least, options.most]) {
        for channel in who.web().pay.channels(amount, FOR_THE_LIST).await? {
            if !all.iter().any(|known| known.code == channel.code) {
                all.push(channel);
            }
        }
    }
    Ok(all)
}

/// `waiting`: how many payments stand at the top of the page. With more than one each has its buttons there.
fn shut(options: &PayOptions, waiting: usize) -> Option<Shut> {
    let left = options.left.unwrap_or(options.daily);
    let made = |says: String| Some(Shut { says, again_at: None });
    if options.is_paused {
        made(Code::PaymentsPaused.info().says.to_owned())
    } else if options.open >= options.most_open {
        made(if waiting > 1 { String::new() } else { PayError::TooManyOpen(options.open).to_string() })
    } else if left < options.least {
        let says = format!(
            "{} is the most that can be added in 24 hours. Waiting and freshly cancelled payments count.",
            rupiah(Micros::rupiah(options.daily))
        );
        Some(Shut { says, again_at: options.again_at })
    } else {
        None
    }
}

fn sentences(text: &str) -> Vec<String> {
    text.split_inclusive(". ").map(|sentence| sentence.trim_end().to_owned()).collect()
}
