use std::fmt;
use std::sync::Mutex;
use std::time::Duration;

use chromiumoxide::cdp::browser_protocol::browser::BrowserContextId;
use chromiumoxide::cdp::browser_protocol::dom::{FocusParams, ScrollIntoViewIfNeededParams};
use chromiumoxide::cdp::browser_protocol::emulation::{
    MediaFeature, SetDeviceMetricsOverrideParams, SetEmulatedMediaParams, SetScriptExecutionDisabledParams,
    SetTouchEmulationEnabledParams, SetUserAgentOverrideParams,
};
use chromiumoxide::cdp::browser_protocol::fetch;
use chromiumoxide::cdp::browser_protocol::input::{
    DispatchKeyEventParams, DispatchKeyEventType, DispatchMouseEventParams, DispatchMouseEventType, InsertTextParams,
    MouseButton,
};
use chromiumoxide::cdp::browser_protocol::network;
use chromiumoxide::cdp::browser_protocol::page::CaptureScreenshotFormat;
use chromiumoxide::cdp::browser_protocol::target::CreateTargetParams;
use chromiumoxide::cdp::js_protocol::runtime::EvaluateParams;
use chromiumoxide::element::Element;
use chromiumoxide::layout::Point;
use chromiumoxide::page::ScreenshotParams;
use data_encoding::BASE64;
use futures_util::StreamExt as _;
use serde_json::Value;
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

use super::problems::{EMPTY_ERROR_PAGE, Listener, Notes, Question};
use super::{Browser, Look, Problem};
use crate::net::{PATIENCE, plain_client};

const PHONE: &str = "Mozilla/5.0 (Linux; Android 16; Mobile) AppleWebKit/537.36 (KHTML, like Gecko) \
                     Chrome/158.0.0.0 Mobile Safari/537.36";

/// One page of a [`Browser`]. Everything waits up to ten seconds for what it needs and then ends the test with a
/// sentence that names it.
pub struct Page {
    browser: Browser,
    visitor: BrowserContextId,
    page: chromiumoxide::Page,
    questions: mpsc::Sender<Question>,
    /// How it is looked at now.
    look: Mutex<Look>,
}

impl fmt::Debug for Page {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Page({:?})", self.page.target_id())
    }
}

impl Page {
    pub(super) async fn new(
        browser: Browser,
        visitor: BrowserContextId,
        page: chromiumoxide::Page,
        look: Look,
    ) -> Self {
        let listener = Listener::new(&page).await.expect("Chromium reports what happens on a page");
        let (questions, asked) = mpsc::channel(8);
        browser.0.stop.spawn(listener.run(asked));
        let page = Self { browser, visitor, page, questions, look: Mutex::new(look.clone()) };
        page.page.execute(network::EnableParams::default()).await.expect("Chromium reports requests");
        page.look(&look).await;
        page
    }

    /// Opens another page for the same visitor: it has the same cookies.
    pub async fn another(&self, look: Look) -> Self {
        let mut target = CreateTargetParams::new("about:blank");
        target.browser_context_id = Some(self.visitor.clone());
        let page = self.browser.0.driver.new_page(target).await.expect("Chromium opens a page");
        Self::new(self.browser.clone(), self.visitor.clone(), page, look).await
    }

    /// Answers what this page asks another house for with the answers of a stand-in: `lead("https://a.example", server.url())`
    /// makes `https://a.example/x.js` come from `<server>/x.js`. Whether the page may ask at all is still decided by its
    /// content security policy, before anything comes here.
    pub async fn lead(&self, house: &str, stand_in: &str) {
        let mut asked =
            self.page.event_listener::<fetch::EventRequestPaused>().await.expect("Chromium reports requests");
        let pattern = fetch::RequestPattern { url_pattern: Some(format!("{house}/*")), ..Default::default() };
        let only = fetch::EnableParams { patterns: Some(vec![pattern]), ..Default::default() };
        self.page.execute(only).await.expect("Chromium asks before it loads");
        let (page, house, stand_in) = (self.page.clone(), house.to_owned(), stand_in.to_owned());
        let answer = async move {
            while let Some(event) = asked.next().await {
                let path = event.request.url.trim_start_matches(&house);
                let got = plain_client().get(format!("{stand_in}{path}")).send().await.expect("the stand-in answers");
                let status = i64::from(got.status().as_u16());
                let kind = got.headers().get("content-type").and_then(|kind| kind.to_str().ok()).unwrap_or_default();
                let kind = fetch::HeaderEntry::new("content-type", kind);
                let mut answer = fetch::FulfillRequestParams::new(event.request_id.clone(), status);
                answer.response_headers = Some(vec![kind]);
                answer.body = Some(BASE64.encode(&got.bytes().await.expect("the stand-in answers")).into());
                // The page may have been left.
                let _ = page.execute(answer).await;
            }
        };
        self.browser.0.stop.spawn(answer);
    }

    /// Changes how the page is looked at. Whether scripts run counts from the next [`Page::goto`].
    pub async fn look(&self, look: &Look) {
        let feature = |name: &str, on: bool, yes: &str, no: &str| {
            MediaFeature::new(name.to_owned(), if on { yes } else { no }.to_owned())
        };
        let features = vec![
            feature("prefers-color-scheme", look.dark, "dark", "light"),
            feature("prefers-reduced-motion", look.less_motion, "reduce", "no-preference"),
        ];
        let media = SetEmulatedMediaParams { features: Some(features), ..SetEmulatedMediaParams::default() };
        let size =
            SetDeviceMetricsOverrideParams::new(i64::from(look.width), i64::from(look.height), look.scale, look.phone);
        let agent = if look.phone { PHONE.to_owned() } else { String::new() };
        let done = async {
            self.page.execute(size).await?;
            self.page.execute(SetTouchEmulationEnabledParams::new(look.phone)).await?;
            self.page.execute(media).await?;
            self.page.execute(SetUserAgentOverrideParams::new(agent)).await?;
            self.page.execute(SetScriptExecutionDisabledParams::new(!look.scripts)).await?;
            Ok::<_, chromiumoxide::error::CdpError>(())
        };
        done.await.expect("Chromium takes the look");
        *self.look.lock().expect("nobody panics with it") = look.clone();
    }

    /// Opens an address, waits until it has loaded and returns the status of the page.
    pub async fn goto(&self, url: &str) -> u16 {
        if let Err(error) = self.page.goto(url).await {
            // An error status with an empty body: Chromium shows a page of its own instead.
            let text = error.to_string();
            assert!(text.contains(EMPTY_ERROR_PAGE), "{url} does not open: {text}");
        }
        self.notes(false).await.status.unwrap_or(0)
    }

    /// Loads the page again.
    pub async fn reload(&self) {
        self.page.reload().await.expect("the page loads again");
    }

    /// The address that is open now.
    pub async fn url(&self) -> String {
        self.page.url().await.ok().flatten().unwrap_or_default()
    }

    /// The title.
    pub async fn title(&self) -> String {
        self.page.get_title().await.ok().flatten().unwrap_or_default()
    }

    /// The whole document as it stands now.
    pub async fn html(&self) -> String {
        self.page.content().await.unwrap_or_default()
    }

    /// Runs a script and returns its value. A promise is waited for.
    pub async fn run(&self, script: &str) -> Value {
        let mut ask = EvaluateParams::new(script);
        ask.await_promise = Some(true);
        ask.return_by_value = Some(true);
        match self.page.execute(ask).await {
            Ok(answer) => match &answer.result.exception_details {
                None => answer.result.result.value.unwrap_or_default(),
                Some(details) => panic!("the script {script:?} failed: {details:?}"),
            },
            Err(error) => panic!("the script {script:?} did not run: {error}"),
        }
    }

    // Finding.

    /// Repeats `look` until it finds something.
    async fn until<T, F: Future<Output = Option<T>>>(&self, wanted: &str, mut look: impl FnMut() -> F) -> T {
        let end = Instant::now() + PATIENCE;
        loop {
            if let Some(found) = look().await {
                return found;
            }
            if Instant::now() > end {
                let text = self.text_now("body").await.unwrap_or_default();
                panic!("{wanted} within {PATIENCE:?} at {}; the page says: {text}", self.url().await);
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    }

    async fn find(&self, selector: &str) -> Element {
        self.until(&format!("no {selector}"), || async move { self.page.find_element(selector).await.ok() }).await
    }

    async fn text_now(&self, selector: &str) -> Option<String> {
        self.page.find_element(selector).await.ok()?.inner_text().await.ok().flatten()
    }

    /// Waits for an element.
    pub async fn wait_for(&self, selector: &str) {
        self.find(selector).await;
    }

    /// Waits until an element shows this text, perhaps among other text.
    pub async fn wait_for_text(&self, selector: &str, text: &str) {
        self.until(&format!("no {text:?} in {selector}"), || async move {
            self.text_now(selector).await.filter(|now| now.contains(text))
        })
        .await;
    }

    /// Waits until an element is gone.
    pub async fn wait_until_gone(&self, selector: &str) {
        let look = || async move { self.page.find_element(selector).await.err() };
        self.until(&format!("{selector} still stands there"), look).await;
    }

    /// Waits until the address contains this text.
    pub async fn wait_for_url(&self, part: &str) {
        let look = || async move { Some(self.url().await).filter(|url| url.contains(part)) };
        self.until(&format!("the address has no {part}"), look).await;
    }

    /// The visible text of the first element that fits. Waits for the element.
    pub async fn text(&self, selector: &str) -> String {
        self.find(selector).await.inner_text().await.ok().flatten().unwrap_or_default()
    }

    /// An attribute of the first element that fits. Waits for the element.
    pub async fn attribute(&self, selector: &str, name: &str) -> Option<String> {
        self.find(selector).await.attribute(name).await.ok().flatten()
    }

    /// How many elements fit now.
    pub async fn count(&self, selector: &str) -> usize {
        self.page.find_elements(selector).await.map_or(0, |all| all.len())
    }

    // Doing.

    /// Clicks the middle of the first element that fits, with a real mouse, after scrolling to it.
    ///
    /// Chromium loses a press on a page that is not quite drawn yet, and styles that arrive late move everything. So the
    /// button of the mouse is let go only over the element that felt it; otherwise it is tried again.
    pub async fn click(&self, selector: &str) {
        self.until(&format!("{selector} cannot be clicked"), || async move {
            let element = self.page.find_element(selector).await.ok()?;
            let scroll = ScrollIntoViewIfNeededParams {
                backend_node_id: Some(element.backend_node_id),
                ..ScrollIntoViewIfNeededParams::default()
            };
            self.page.execute(scroll).await.ok()?;
            let point = element.clickable_point().await.ok()?;
            self.mouse(DispatchMouseEventType::MouseMoved, point).await?;
            self.mouse(DispatchMouseEventType::MousePressed, point).await?;
            let is_felt = format!("!!document.querySelector({})?.matches(':active')", Value::from(selector));
            let answer = self.page.execute(EvaluateParams::new(is_felt)).await.ok()?;
            let is_felt = answer.result.result.value == Some(Value::Bool(true));
            if !is_felt {
                // Let go where nothing is, so that nothing else is clicked.
                self.mouse(DispatchMouseEventType::MouseMoved, Point::new(0.0, 0.0)).await?;
            }
            self.mouse(DispatchMouseEventType::MouseReleased, if is_felt { point } else { Point::new(0.0, 0.0) })
                .await?;
            is_felt.then_some(())
        })
        .await;
    }

    async fn mouse(&self, what: DispatchMouseEventType, at: Point) -> Option<()> {
        let is_button = what != DispatchMouseEventType::MouseMoved;
        let mut event = DispatchMouseEventParams::new(what, at.x, at.y);
        if is_button {
            (event.button, event.click_count) = (Some(MouseButton::Left), Some(1));
        }
        self.page.execute(event).await.ok().map(drop)
    }

    async fn focus(&self, selector: &str) {
        let element = self.find(selector).await;
        let focus = FocusParams { backend_node_id: Some(element.backend_node_id), ..FocusParams::default() };
        if let Err(error) = self.page.execute(focus).await {
            panic!("{selector} takes no text: {error}");
        }
    }

    /// Replaces the text of a field, as if it was pasted.
    pub async fn fill(&self, selector: &str, text: &str) {
        self.focus(selector).await;
        let mut select = DispatchKeyEventParams::new(DispatchKeyEventType::RawKeyDown);
        select.commands = Some(vec!["selectAll".to_owned()]);
        self.page.execute(select).await.expect("Chromium takes the key");
        if text.is_empty() {
            self.press("Backspace").await;
        } else {
            self.page.execute(InsertTextParams::new(text)).await.expect("Chromium takes the text");
        }
    }

    /// Types into a field, key by key, behind what it holds.
    pub async fn type_text(&self, selector: &str, text: &str) {
        self.focus(selector).await;
        self.find(selector).await.type_str(text).await.expect("Chromium takes the keys");
    }

    /// Presses a key, for example `Enter`, `Tab` or `Escape`.
    pub async fn press(&self, key: &str) {
        // The key goes to whatever has the focus; the element is only the way to this function.
        let pressed = self.find("body").await.press_key(key).await.map(drop);
        pressed.unwrap_or_else(|error| panic!("the key {key} is not known: {error}"));
    }

    /// Picks an entry of a drop-down field by its value. Needs scripts.
    pub async fn choose(&self, selector: &str, value: &str) {
        self.wait_for(selector).await;
        let (selector, value) = (Value::from(selector), Value::from(value));
        let done = self
            .run(&format!(
                "(() => {{ const field = document.querySelector({selector}); field.value = {value}; \
                 field.dispatchEvent(new Event('input', {{bubbles: true}})); \
                 field.dispatchEvent(new Event('change', {{bubbles: true}})); return field.value === {value}; }})()"
            ))
            .await;
        assert!(done == true, "{selector} has no entry {value}");
    }

    // Looking.

    /// A picture of what is visible, as PNG.
    pub async fn screenshot(&self) -> Vec<u8> {
        self.picture(false).await
    }

    /// A picture of the whole page, as PNG.
    pub async fn screenshot_whole(&self) -> Vec<u8> {
        self.picture(true).await
    }

    async fn picture(&self, whole: bool) -> Vec<u8> {
        let look = self.look.lock().expect("nobody panics with it").clone();
        let screen =
            |height: i64| SetDeviceMetricsOverrideParams::new(i64::from(look.width), height, look.scale, look.phone);
        if whole {
            // A screen as high as the page, so that what stays at the lower edge is there and not in the middle.
            let page = self.page.layout_metrics().await.expect("Chromium measures the page").css_content_size;
            #[expect(clippy::cast_possible_truncation, reason = "a page is not that high")]
            let height = i64::from(look.height).max(page.height.ceil() as i64);
            self.page.execute(screen(height)).await.expect("Chromium takes the height of the page");
        }
        let ask = ScreenshotParams::builder().format(CaptureScreenshotFormat::Png).build();
        let picture = self.page.screenshot(ask).await.expect("Chromium takes a picture");
        if whole {
            self.page.execute(screen(i64::from(look.height))).await.expect("Chromium takes the old height");
        }
        picture
    }

    /// Whether the page is wider than the screen, so that it can be moved sideways.
    pub async fn scrolls_sideways(&self) -> bool {
        let sizes = self.page.layout_metrics().await.expect("Chromium measures the page");
        sizes.css_content_size.width
            > f64::from(u32::try_from(sizes.css_layout_viewport.client_width).unwrap_or(0)) + 0.5
    }

    /// Name and value of the visitor's cookies for the open page, also those that scripts cannot see.
    pub async fn cookies(&self) -> Vec<(String, String)> {
        let all = self.page.get_cookies().await.unwrap_or_default();
        all.into_iter().map(|cookie| (cookie.name, cookie.value)).collect()
    }

    /// Gives the visitor cookies for this website, as if a page of it had set them: somebody who has signed in elsewhere.
    pub async fn take_cookies<'a>(&self, website: &str, cookies: impl IntoIterator<Item = (&'a str, &'a str)>) {
        for (name, value) in cookies {
            let mut cookie = network::SetCookieParams::new(name, value);
            (cookie.url, cookie.path) = (Some(website.to_owned()), Some("/".to_owned()));
            (cookie.secure, cookie.http_only) = (Some(true), Some(true));
            self.page.execute(cookie).await.expect("Chromium takes the cookie");
        }
    }

    // Problems.

    async fn notes(&self, forget: bool) -> Notes {
        // When these two have come back, everything Chromium reported before is with the listener.
        for _ in 0..2 {
            let _ = self.page.execute(EvaluateParams::new("0")).await;
        }
        let (answer, notes) = oneshot::channel();
        let _ = self.questions.send(Question { forget, answer }).await;
        notes.await.unwrap_or_default()
    }

    /// Everything that went wrong so far: console errors, script errors, policy violations, failed requests, dialogs.
    /// Waits for requests that are still under way, at most a second. What a script does later is not in it: repeat
    /// the question with [`crate::eventually`] when you expect a problem.
    pub async fn problems(&self) -> Vec<Problem> {
        self.notes(false).await.problems
    }

    /// The same, and starts again with an empty list.
    pub async fn take_problems(&self) -> Vec<Problem> {
        self.notes(true).await.problems
    }

    /// Ends the test when anything went wrong on this page.
    pub async fn assert_clean(&self) {
        let found = self.problems().await;
        let lines: Vec<String> = found.iter().map(ToString::to_string).collect();
        assert!(lines.is_empty(), "problems at {}:\n{}", self.url().await, lines.join("\n"));
    }

    /// Closes the page. Dropping it leaves it open until the browser ends.
    pub async fn close(self) {
        // It may have closed itself.
        let _ = self.page.clone().close().await;
    }
}
