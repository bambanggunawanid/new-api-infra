//! Going through a form of the console step by step.

use blance_common::random_base62;
use blance_e2e::{Desk, Got, Scene, Stack};

/// What the console has changed so far: every change writes a line. Looking at a customer is no change.
pub async fn changes(stack: &Stack) -> i64 {
    stack
        .db
        .one("SELECT count(*) FROM audit_log WHERE action <> 'customer.viewed' AND action NOT LIKE 'operator.sign%'")
        .await
}

/// Opens the form and fills it in, up to the page with the last button. `Err`: there is no form for this person, or it is
/// refused before its end.
pub async fn fill(desk: &mut Desk<'_>, scene: &Scene) -> Result<String, Got> {
    let page = desk.visitor.get(&scene.path).await;
    if page.status != 200 {
        return Err(page);
    }
    let fields = scene.fields();
    if page.count("button[value=review]") == 0 {
        return Ok(desk.visitor.form(scene.to(), &fields));
    }
    let mut asked = fields.clone();
    asked.push(("go", "review"));
    let review = desk.visitor.send(scene.to(), &asked).await;
    if review.status != 200 {
        return Err(review);
    }
    // The review keeps what was typed. A key is asked for only there.
    let form = desk.visitor.form(scene.to(), &[]);
    let missing: Vec<(&str, &str)> =
        fields.into_iter().filter(|(name, _)| !form.contains(&format!("{name}="))).collect();
    let typed = fields_of(&form);
    let secret: Vec<(&str, &str)> = scene
        .fields()
        .into_iter()
        .filter(|(name, _)| typed.iter().any(|(own, value)| own == name && value.is_empty()))
        .collect();
    Ok(desk.visitor.form(scene.to(), &[missing, secret].concat()))
}

fn fields_of(form: &str) -> Vec<(String, String)> {
    url::form_urlencoded::parse(form.as_bytes()).into_owned().collect()
}

/// Presses the last button of a form that was filled in, with or without a fresh code.
pub async fn press(desk: &mut Desk<'_>, scene: &Scene, form: &str, with_code: bool) -> Got {
    let code = if with_code { desk.code().await } else { String::new() };
    desk.visitor.post(scene.to(), &with(form, &random_base62(22), &code)).await
}

/// The form as the last button sends it, with this token and this code.
pub fn with(form: &str, once: &str, code: &str) -> String {
    let mut all = fields_of(form);
    all.retain(|(name, _)| !["go", "code", "_once"].contains(&name.as_str()));
    all.extend(
        [("go", "do"), ("_once", once), ("code", code)].map(|(name, value)| (name.to_owned(), value.to_owned())),
    );
    url::form_urlencoded::Serializer::new(String::new()).extend_pairs(all).finish()
}

/// Form, review where there is one, and the last button.
pub async fn through(desk: &mut Desk<'_>, scene: &Scene, with_code: bool) -> Got {
    match fill(desk, scene).await {
        Ok(form) => press(desk, scene, &form, with_code).await,
        Err(got) => got,
    }
}

/// The last step at once, as somebody does who knows the names of the fields.
pub async fn straight(desk: &mut Desk<'_>, scene: &Scene, with_code: bool) -> Got {
    desk.page("/me").await;
    let query = scene.path.split_once('?').map_or("", |(_, query)| query);
    let form = url::form_urlencoded::Serializer::new(query.to_owned())
        .append_pair("_csrf", &desk.visitor.token())
        .extend_pairs(scene.fields())
        .finish();
    press(desk, scene, &form, with_code).await
}

/// Whether a change was made: a message on the next page, or a page or file with what was made.
pub fn is_done(got: &Got) -> bool {
    got.status == 303 || (got.status == 200 && got.count("#code-error, .error") == 0)
}
