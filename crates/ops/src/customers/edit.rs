//! A customer made by hand, and the facts and limits of an account (PAR-136).

use axum::extract::Path;
use blance_accounts::Field;
use blance_accounts::countries::{self, COUNTRIES};
use blance_accounts::customers::{Change, Limits, NewAccount};
use blance_common::{Country, Zone};
use blance_store::names::{AccountKind, Language};
use blance_ui::Section;

use super::access::shown_once;
use super::{find, href, link, sheet};
use crate::act::{Choice, Done, Input, Review, Sheet, Show, checked, note, number, run};
use crate::desk::{Answer, Desk};
use crate::fields::Fields;

fn country_list() -> Vec<Choice> {
    COUNTRIES.iter().map(|(code, name)| Choice::new(*code, *name)).collect()
}

fn kinds() -> Vec<Choice> {
    vec![Choice::new("person", "A person"), Choice::new("company", "A company")]
}

fn languages() -> Vec<Choice> {
    vec![Choice::new("en", "English"), Choice::new("id", "Indonesian")]
}

fn owned(word: Option<bool>) -> &'static str {
    match word {
        Some(true) => "yes",
        Some(false) => "no",
        None => "",
    }
}

fn restricted() -> Input {
    let options = vec![Choice::new("no", "No"), Choice::new("yes", "Yes").note("Some model makers do not allow them.")];
    Input::choices("restricted", "Owned by people or companies of a restricted country?", options)
}

pub(super) async fn new(desk: Desk) -> Answer {
    let sheet = Sheet::new(Section::Customers, ("/customers", "Customers"), "Make a customer by hand", "")
        .ask(Input::text("username", "User name").hint("Small letters, digits, hyphens and dots."))
        .ask(Input::text("display_name", "Name").optional().hint("How mails address them."))
        .ask(Input::text("email", "E-mail").optional().hint("They confirm it after the first sign-in."))
        .ask(Input::select("country", "Country", country_list()).value("ID"))
        .ask(Input::choices("kind", "Who is it?", kinds()).value("person"))
        .ask(restricted().value("no"))
        .note("Who asked for the account.")
        .next("Review the account")
        .wide()
        .says("You get a link that works once. With it they choose their password; you never know it.")
        .says("This works also while mail is switched off and sign-up is closed.");
    let review = |form: &Fields| {
        let mut wrong = Vec::new();
        let note = note(form, &mut wrong);
        if form.get("username").is_empty() {
            wrong.push(Field::new("username", "Choose a user name."));
        }
        let country = countries::choice(form.get("country"));
        let or_none = |text: &str| if text.is_empty() { "none".to_owned() } else { text.to_owned() };
        let review = Review::new(format!("Make the customer {}?", form.get("username")), "Make the customer")
            .fact("User name", form.get("username"))
            .fact("Name", or_none(form.get("display_name")))
            .fact("E-mail", or_none(form.get("email")))
            .fact("Country", country.map_or("", countries::name))
            .fact("Who", if form.get("kind") == "company" { "A company" } else { "A person" })
            .fact("Owned from a restricted country", if form.is("restricted") { "yes" } else { "no" })
            .fact("Note", note);
        checked(review, wrong)
    };
    run(&desk, sheet, review, async |form, by| {
        let new = NewAccount {
            username: form.get("username").to_owned(),
            display_name: form.get("display_name").to_owned(),
            email: form.some("email"),
            country: countries::choice(form.get("country")).ok_or_else(|| {
                crate::act::No::Fields(vec![Field::new("country", "Choose a country from the list.")])
            })?,
            kind: AccountKind::parse(form.get("kind")).unwrap_or(AccountKind::Person),
            restricted_owner: form.is("restricted"),
        };
        let name = new.username.clone();
        let (id, link) = desk.ops.accounts.create_customer(by, new, form.get("note").to_owned()).await?;
        Ok(shown_once(&desk, &href(id), &name, link.link.expose(), link.expires_at).await?)
    })
    .await
}

pub(super) async fn edit(desk: Desk, Path(id): Path<String>) -> Answer {
    let page = find(&desk, &id).await?;
    let who = &page.who;
    let country = page.country.clone().unwrap_or_default();
    let kind = page.kind.map_or("", AccountKind::as_str);
    let mut countries_all = country_list();
    if country.is_empty() {
        countries_all.insert(0, Choice::new("", "Not said yet"));
    }
    let zones = Zone::choices().into_iter().map(|zone| Choice::new(zone.clone(), zone)).collect();
    let is_owner = desk.is_owner();
    let mut sheet = sheet(who, format!("Change the facts about {}", who.name), "")
        .ask(Input::text("username", "User name").value(&who.name))
        .ask(Input::text("display_name", "Name").value(&page.display_name).optional())
        .ask(Input::select("language", "Language of mails", languages()).value(&page.language))
        .ask(Input::select("time_zone", "Time zone", zones).value(&page.time_zone));
    // Who they are and where decides which models they may use.
    sheet = if is_owner {
        sheet
            .ask(Input::select("country", "Country", countries_all).value(&country))
            .ask(Input::choices("kind", "Who is it?", kinds()).value(kind).optional())
            .ask(restricted().value(owned(page.restricted_owner)).optional())
            .says("The country decides which models are offered. The customer cannot change it.")
    } else {
        sheet.says(format!("Only an owner can change country, company and who owns it. Ask {}.", desk.owners().await?))
    };
    let sheet = sheet
        .ask(Input::area("remark", "Remark").value(&page.remark).optional().hint("Never shown to the customer."))
        .note("Why it changes.")
        .keep("version", desk.ops.accounts.customer_version(who.id).await?)
        .next("Review the changes")
        .wide()
        .says("The address and the password belong to the customer alone. Nobody of the house can change them.");
    let zone_before = page.time_zone.clone();
    let review = |form: &Fields| {
        let mut wrong = Vec::new();
        let note = note(form, &mut wrong);
        let country_of = |code: &str| Country::parse(code).map_or("not said", countries::name).to_owned();
        let kind_of = |kind: &str| match kind {
            "company" => "A company",
            "person" => "A person",
            _ => "not said",
        };
        let or = |text: &str| if text.is_empty() { "none".to_owned() } else { text.to_owned() };
        let yes = |word: &str| if word.is_empty() { "not said".to_owned() } else { word.to_owned() };
        let language_of = |code: &str| if code == "id" { "Indonesian" } else { "English" };
        let mut review = Review::new(format!("Change these facts about {}?", who.name), "Save the changes")
            .change("User name", who.name.as_str(), form.get("username"))
            .change("Name", or(&page.display_name), or(form.get("display_name")))
            .change("Language", language_of(&page.language), language_of(form.get("language")))
            .change("Time zone", zone_before.as_str(), form.get("time_zone"));
        if is_owner {
            let (before, after) = (owned(page.restricted_owner), form.get("restricted"));
            review = review
                .change("Country", country_of(&country), country_of(form.get("country")))
                .change("Who", kind_of(kind), kind_of(form.get("kind")))
                .change("Owned from a restricted country", yes(before), yes(after));
        }
        let review = review
            .change("Remark", or(&page.remark), or(form.get("remark")))
            .fact("Note", note)
            .warn_if(form.get("username") != who.name, "They sign in with the new name from now on.");
        checked(review, wrong)
    };
    run(&desk, sheet, review, async |form, by| {
        // A field that was not in the form changes nothing.
        let changed =
            |name: &str, old: &str| Some(form.get(name).to_owned()).filter(|new| form.has(name) && new != old);
        let change = Change {
            username: changed("username", &who.name),
            display_name: changed("display_name", &page.display_name),
            country: changed("country", &country).and_then(|code| Country::parse(&code)),
            kind: changed("kind", kind).and_then(|kind| AccountKind::parse(&kind)),
            restricted_owner: changed("restricted", owned(page.restricted_owner)).map(|word| word == "yes"),
            time_zone: changed("time_zone", &page.time_zone),
            language: changed("language", &page.language).and_then(|language| Language::parse(&language)),
            remark: changed("remark", &page.remark),
        };
        let version = form.get("version").to_owned();
        desk.ops.accounts.change_customer(by, who.id, version, change, form.get("note").to_owned()).await?;
        Ok(Done::to(href(who.id), "The changes are saved."))
    })
    .await
}

pub(super) async fn limits(desk: Desk, Path(id): Path<String>) -> Answer {
    let page = find(&desk, &id).await?;
    let who = &page.who;
    let usual = desk.ops.store().settings().limits.clone();
    let (a_minute, at_once) =
        if page.paid { (usual.per_minute, usual.running) } else { (usual.new_per_minute, usual.new_running) };
    let text = |value: Option<u32>| value.map(|v| v.to_string()).unwrap_or_default();
    let sheet = sheet(who, format!("Limits of {}", who.name), "")
        .ask(
            Input::number("per_minute", "Requests a minute")
                .value(text(page.max_per_minute))
                .optional()
                .hint(format!("Empty: the general limit, {a_minute} for this account.")),
        )
        .ask(
            Input::number("running", "Requests at once")
                .value(text(page.max_running))
                .optional()
                .hint(format!("Empty: the general limit, {at_once} for this account.")),
        );
    // The server switches this on by itself; an operator can only end it.
    let sheet = if page.strict {
        sheet.ask(
            Input::check("strict", "Go on counting every request at the provider first")
                .value("yes")
                .hint("Switched on by itself after a request that cost more than was held. Slower, and never too low."),
        )
    } else {
        sheet
    };
    let sheet = sheet
        .note("Why this account is different.")
        .keep("version", desk.ops.accounts.customer_version(who.id).await?)
        .next("Review the limits")
        .for_owners()
        .wide();
    let review = |form: &Fields| {
        let mut wrong = Vec::new();
        let note = note(form, &mut wrong);
        let new = (number(form, "per_minute", &mut wrong), number(form, "running", &mut wrong));
        let show = |value: Option<u32>| Show::count(value.map(u64::from), "the general limit");
        let mut review = Review::new(format!("Change the limits of {}?", who.name), "Save the limits")
            .fact("Customer", link(who))
            .change("Requests a minute", show(page.max_per_minute), show(new.0))
            .change("Requests at once", show(page.max_running), show(new.1))
            .fact("Note", note);
        if page.strict {
            review =
                review.change("Counted at the provider first", "yes", if form.is("strict") { "yes" } else { "no" });
        }
        checked(review, wrong)
    };
    run(&desk, sheet, review, async |form, by| {
        let mut none = Vec::new();
        let limits = Limits {
            per_minute: number(&form, "per_minute", &mut none),
            running: number(&form, "running", &mut none),
            strict_bound: page.strict && form.is("strict"),
        };
        let (version, note) = (form.get("version").to_owned(), form.get("note").to_owned());
        desk.ops.accounts.limit_customer(by, who.id, version, limits, note).await?;
        Ok(Done::to(href(who.id), "The limits are saved. They hold from the next request on."))
    })
    .await
}

pub(super) async fn internal(desk: Desk, Path(id): Path<String>) -> Answer {
    let page = find(&desk, &id).await?;
    let (who, is_internal) = (&page.who, page.internal);
    let head = if is_internal {
        format!("End {} as an internal account?", who.name)
    } else {
        format!("Make {} an internal account?", who.name)
    };
    let sheet = sheet(who, head, "")
        .fact("Customer", link(who))
        .for_owners()
        .note("Whose account it is, and what for.")
        .says("Internal accounts are the owner’s own: they may use a provider before its approval for resale is recorded. The rules about countries hold for them too.")
        .says("There can be five. Today always names them.")
        .at_once();
    let review = |_: &_| {
        let word = |on: bool| if on { "yes" } else { "no" };
        let button = if is_internal { "End the internal account" } else { "Make an internal account" };
        Ok(Review::new("", button)
            .change("Internal", word(is_internal), word(!is_internal))
            .code("Internal accounts pass a rule that others cannot."))
    };
    run(&desk, sheet, review, async |form, by| {
        desk.ops.accounts.set_internal(by, who.id, !is_internal, form.get("note").to_owned()).await?;
        let word = if is_internal { "is a customer like any other now" } else { "is an internal account now" };
        Ok(Done::to(href(who.id), format!("{} {word}.", who.name)))
    })
    .await
}
