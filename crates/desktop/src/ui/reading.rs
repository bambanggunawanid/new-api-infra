//! How an answer is set: the text a customer reads for hours. Everything in it comes from a model, so nothing is loaded
//! from outside and only links to the web can be opened.

use std::sync::Arc;

use blance_markdown::safe_target;
use gpui_kit::base::text::{
    InlineElement, InlineRenderContext, MarkdownNode, MarkdownParseContext, MarkdownPlugin, TextViewState,
    markdown_ast::Node,
};
use gpui_kit::base::{TextView, TextViewStyle};
use gpui_kit::{
    AbsoluteLength, App, Bounds, Entity, FontWeight, Hsla, ImageSource, InteractiveElement as _, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Overflow, ParentElement as _, Pixels, Role,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, StyleRefinement, Styled as _, TestSupportExt as _,
    WhiteSpace, Window, canvas, div, fill, linear_color_stop, linear_gradient, point, prelude::FluentBuilder as _, px,
    relative, rems, size as area,
};

use super::icons::Icon;
use super::look::{CODE_FACE, Look, TITLE_FACE, size};
use super::parts;
use super::store::Hub;
use crate::model::{Act, ConversationId, Kind, MessageId, Page, Words};

/// The name of the block that stands for a picture from outside.
const PICTURE: &str = "picture";
/// The same inside a sentence.
const SMALL_PICTURE: &str = "small-picture";
/// The widest a line of words may become, about 88 letters. Longer ones are hard to follow to the next line.
const WORDS: f32 = 620.0;

/// Which part of which answer is drawn.
pub struct Part<'a> {
    pub conversation: &'a ConversationId,
    pub message: &'a MessageId,
    /// Its number in the answer.
    pub number: usize,
    pub page: &'a Page,
    /// The words after the fence of a block of code.
    pub language: &'a str,
}

/// One part of an answer. The mouse can select across all parts that are in the window.
pub fn part(part: &Part<'_>, state: &Entity<TextViewState>, hub: &Hub, cx: &App) -> impl IntoElement + use<> {
    let look = Look::of(cx);
    let kind = part.page.kind;
    let text = text(state, kind, part.page.goes_on, hub, cx);
    let first = part.number == 0;
    div()
        .text_size(look.s(size::READ))
        .line_height(look.s(28.0))
        .text_color(look.ink)
        .when(!first && !part.page.joined, |d| d.pt(look.s(14.0)))
        .map(|d| match kind {
            Kind::Words => d.max_w(look.s(WORDS)).child(text),
            Kind::Table => d.child(text),
            Kind::Code => {
                d.child(div().bg(look.code).when(!part.page.joined, |d| d.child(code_head(part, hub, cx))).child(text))
            }
        })
}

/// The head of a block of code: what it is written in, on the edge of the code, and a way to copy all of it.
fn code_head(part: &Part<'_>, hub: &Hub, cx: &App) -> impl IntoElement + use<> {
    let look = Look::of(cx);
    let w = hub.state(cx).words();
    let act = Act::CopyBlock {
        conversation: part.conversation.clone(),
        message: part.message.clone(),
        at: part.page.at.start,
    };
    let language = if part.language.is_empty() { w.t("text", "teks") } else { part.language }.to_owned();
    let language: SharedString = language.into();
    div()
        .flex()
        .items_center()
        .justify_between()
        .h(look.s(32.0))
        .px(look.s(16.0))
        .text_size(look.s(size::SMALL))
        .line_height(look.s(18.0))
        .text_color(look.second)
        .child(language)
        .child(
            parts::button(
                SharedString::from(format!("copy-code-{}-{}", part.message.as_str(), part.number)),
                w.t("Copy", "Salin"),
                parts::Weight::Quiet,
                cx,
                hub.on(act),
            )
            .aria_label(w.t("Copy this code", "Salin kode ini"))
            .test_support(),
        )
}

fn text(state: &Entity<TextViewState>, kind: Kind, goes_on: bool, hub: &Hub, cx: &App) -> TextView {
    let look = Look::of(cx);
    let w = hub.state(cx).words();
    let (links, copies, pictures) = (hub.clone(), hub.clone(), hub.clone());
    TextView::new(state)
        .style(style(&look, kind, goes_on))
        .markdown_raw_html(false)
        .image_source(|_| nothing())
        .markdown_block_parser(|node, _| outside_picture(node))
        .markdown_block_renderer(PICTURE, move |node, _, cx| picture(node, w, &pictures, cx))
        .plugin(SmallPicture { w })
        .link(|link, _| {
            let safe = safe_target(&link.url).is_some_and(|l| !l.starts_with(['/', '#']));
            safe.then(|| link.clone())
        })
        // The full address is always shown: the words of a link can say anything.
        .link_tooltip(|url, window, cx| parts::hint(url.clone(), window, cx))
        .on_link_click(move |url, _, _, cx| links.act(Act::OpenLink(url.to_string()), cx))
        .code_block_actions(move |code, window, cx| {
            let look = Look::of(cx);
            if kind == Kind::Code {
                // It has a head of its own; here is only the sign that lines go on beyond the edge. The place is the one
                // under which the toolkit keeps how far this block is scrolled.
                let handle = scroll_of(("codeblock-scroll", 0), window, cx);
                return div().child(more_beside(handle, 6.0, look.code, "code-bar", window, cx));
            }
            let text = code.code().to_string();
            div()
                .flex()
                .items_center()
                .gap(look.s(12.0))
                .px(look.s(6.0))
                .text_size(look.s(size::SMALL))
                .text_color(look.second)
                .children(code.lang())
                .child(parts::button(
                    "copy",
                    w.t("Copy", "Salin"),
                    parts::Weight::Quiet,
                    cx,
                    copies.on(Act::CopyText(text)),
                ))
        })
        .table_actions(move |table, window, cx| {
            let look = Look::of(cx);
            let start = table.span.as_ref().map_or(0, |s| s.start);
            let handle = scroll_of(("table-scroll", start), window, cx);
            div().h(px(16.0)).child(more_beside(handle, -6.0, look.slab, "table-bar", window, cx))
        })
}

fn scroll_of(place: (&'static str, usize), window: &mut Window, cx: &mut App) -> ScrollHandle {
    window.use_keyed_state(place, cx, |_, _| ScrollHandle::default()).read(cx).clone()
}

/// Says that code or a table goes on beside its place: it fades at the side where it is cut, and a bar shows how far. The
/// bar lies `inside` the lower edge, or below it. It is painted over what is there already and takes no room.
fn more_beside(
    handle: ScrollHandle,
    inside: f32,
    ground: Hsla,
    id: &'static str,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    const HIGH: f32 = 6.0;
    const FADE: f32 = 24.0;
    let look = Look::of(cx);
    // Where in the bar the button of the mouse went down, while it is held.
    let grip: Entity<Option<Pixels>> = window.use_keyed_state(id, cx, |_, _| None);
    canvas(
        |_, _, _| (),
        move |_, (), window, _| {
            let (place, beyond, at) = (handle.bounds(), handle.max_offset().x, -handle.offset().x);
            if beyond < px(1.0) || place.size.width < px(1.0) {
                return;
            }
            let fade = |left: bool| {
                let x = if left { place.left() } else { place.right() - px(FADE) };
                let (from, to) = if left { (ground, ground.opacity(0.0)) } else { (ground.opacity(0.0), ground) };
                let colour = linear_gradient(90.0, linear_color_stop(from, 0.0), linear_color_stop(to, 1.0));
                (Bounds::new(point(x, place.top()), area(px(FADE), place.size.height)), colour)
            };
            for (left, on) in [(true, at > px(0.5)), (false, at < beyond - px(0.5))] {
                if on {
                    let (bounds, colour) = fade(left);
                    window.paint_quad(fill(bounds, colour));
                }
            }
            let wide = place.size.width;
            let part = wide / (wide + beyond);
            let track = Bounds::new(point(place.left(), place.bottom() - px(inside)), area(wide, px(HIGH)));
            let thumb = Bounds::new(point(track.left() + at * part, track.top()), area(wide * part, px(HIGH)));
            window.paint_quad(fill(track, look.rule));
            window.paint_quad(fill(thumb, look.edge));

            let (held, bar) = (grip.clone(), handle.clone());
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase.capture() && event.button == MouseButton::Left && track.contains(&event.position) {
                    let inside = event.position.x - thumb.left();
                    let inside = if thumb.contains(&event.position) { inside } else { thumb.size.width / 2.0 };
                    held.update(cx, |h, _| *h = Some(inside));
                    drag(&bar, event.position.x - inside - track.left(), part, beyond);
                    cx.stop_propagation();
                    window.refresh();
                }
            });
            let (held, bar) = (grip.clone(), handle.clone());
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase.capture()
                    && let Some(inside) = *held.read(cx)
                {
                    drag(&bar, event.position.x - inside - track.left(), part, beyond);
                    cx.stop_propagation();
                    window.refresh();
                }
            });
            let held = grip.clone();
            window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                if phase.capture() && held.read(cx).is_some() {
                    held.update(cx, |h, _| *h = None);
                }
            });
        },
    )
    .absolute()
    .size_0()
}

fn drag(handle: &ScrollHandle, to: Pixels, part: f32, beyond: Pixels) {
    let at = (to / part).clamp(px(0.0), beyond);
    handle.set_offset(point(-at, handle.offset().y));
}

fn style(look: &Look, kind: Kind, goes_on: bool) -> TextViewStyle {
    let look = *look;
    let mut code = StyleRefinement::default()
        .bg(look.code)
        .border_0()
        .px(look.s(16.0))
        .font_family(CODE_FACE)
        .text_size(look.s(size::NOTE))
        .line_height(look.s(22.0));
    code = if kind == Kind::Code {
        code.pt_0().pb(look.s(if goes_on { 6.0 } else { 20.0 }))
    } else {
        code.pt(look.s(34.0)).pb(look.s(14.0))
    };
    // Long lines scroll sideways: a broken line of code is hard to read and wrong to copy.
    code.overflow.x = Some(Overflow::Scroll);
    code.text.white_space = Some(WhiteSpace::Nowrap);
    let mut table =
        StyleRefinement::default().bg(look.slab).border_0().border_t_2().border_b_1().border_color(look.ink);
    table.overflow.x = Some(Overflow::Scroll);
    TextViewStyle::default()
        .with_foreground(look.ink)
        .with_muted_foreground(look.second)
        .with_link(look.ink)
        .with_selection(look.select)
        .with_code_background(look.code)
        .with_border(look.rule)
        .with_paragraph_gap(rems(0.85))
        .with_heading(move |level| {
            let (size, space) = match level {
                1 => (size::TITLE, 14.0),
                2 => (size::HEAD, 12.0),
                _ => (size::READ, 8.0),
            };
            let heading = StyleRefinement::default()
                .text_size(look.s(size))
                .font_weight(FontWeight::BOLD)
                .line_height(relative(1.3))
                .pt(look.s(space));
            if level < 3 { heading.font_family(TITLE_FACE) } else { heading }
        })
        .with_code_block(code)
        .with_inline_code_style(
            StyleRefinement::default().bg(look.code).font_family(CODE_FACE).text_size(look.s(size::BODY)).px(px(4.0)),
        )
        .with_table(table)
        .with_table_head(
            StyleRefinement::default()
                .bg(look.slab)
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(look.s(size::NOTE))
                .line_height(look.s(20.0))
                .text_color(look.second),
        )
        // Rows are enough to follow a line; upright rules only cut the numbers apart. The words of the first column stand
        // on the edge of the text above, and a short cell beside a long one stays at the top, where the row begins.
        .with_table_cell(
            StyleRefinement::default()
                .pl_0()
                .pr(look.s(28.0))
                .py(look.s(8.0))
                .justify_start()
                .text_size(look.s(size::BODY))
                .line_height(look.s(22.0))
                .border_color(gpui_kit::transparent_black()),
        )
        .with_list_style(StyleRefinement::default().text_color(look.second))
        .with_blockquote_style(
            StyleRefinement::default()
                .border_l(AbsoluteLength::from(px(3.0)))
                .border_color(look.edge)
                .text_color(look.second)
                .pl(look.s(14.0)),
        )
        .with_dark(look.is_dark())
}

/// A picture that is never there. Loading one would tell its server what was asked.
fn nothing() -> ImageSource {
    ImageSource::Custom(Arc::new(|_, _| None))
}

/// The address of a paragraph that holds only a picture.
fn outside_picture(node: &Node) -> Option<MarkdownNode> {
    let Node::Paragraph(paragraph) = node else { return None };
    let [Node::Image(image)] = paragraph.children.as_slice() else { return None };
    Some(MarkdownNode::new(PICTURE, image.url.clone()).text(image.alt.clone()))
}

/// `Picture from example.com`
fn from_where(url: &str, w: Words) -> String {
    let host = url.split_once("://").map_or("", |(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or_default());
    if host.is_empty() {
        w.t("A picture that is not shown", "Gambar yang tidak ditampilkan").to_owned()
    } else {
        format!("{} {}", w.t("Picture from", "Gambar dari"), crate::model::one_line(host))
    }
}

fn picture(node: &MarkdownNode, w: Words, hub: &Hub, cx: &mut App) -> gpui_kit::AnyElement {
    let look = Look::of(cx);
    let url = node.data::<String>().cloned().unwrap_or_default();
    let words = from_where(&url, w);
    div()
        .id(SharedString::from(format!("picture-{url}")))
        .role(Role::Figure)
        .aria_label(SharedString::from(words.clone()))
        .test_support()
        .flex()
        .items_center()
        .gap(look.s(10.0))
        .px(look.s(12.0))
        .py(look.s(9.0))
        .bg(look.code)
        .text_size(look.s(size::NOTE))
        .line_height(look.s(20.0))
        .child(Icon::File.small(look.second, cx))
        .child(div().flex_1().child(words))
        .child(parts::button("open-picture", w.t("Open", "Buka"), parts::Weight::Quiet, cx, hub.on(Act::OpenLink(url))))
        .into_any_element()
}

/// A picture between words: a short word that says where it is from. The address is never asked for, only offered.
struct SmallPicture {
    w: Words,
}

impl MarkdownPlugin for SmallPicture {
    fn name(&self) -> &str {
        SMALL_PICTURE
    }

    fn parse(&self, node: &Node, _: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let Node::Image(image) = node else { return None };
        Some(MarkdownNode::new(SMALL_PICTURE, image.url.clone()).text(format!("[{}]", from_where(&image.url, self.w))))
    }

    fn render_inline(
        &self,
        node: &MarkdownNode,
        context: &InlineRenderContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Option<InlineElement> {
        let look = Look::of(cx);
        let url = node.data::<String>().cloned().unwrap_or_default();
        let words = from_where(&url, self.w);
        // The rule for every address from a model; the plugin has no way to the store.
        let safe = safe_target(&url).filter(|l| !l.starts_with(['/', '#'])).map(str::to_owned);
        let hint = SharedString::from(url.clone());
        Some(InlineElement::new(
            div()
                .id(SharedString::from(format!("picture-{url}")))
                .role(Role::Link)
                .aria_label(SharedString::from(words.clone()))
                .test_support()
                .px(px(4.0))
                .bg(look.code)
                .text_size(context.font_size() * 0.88)
                .cursor_pointer()
                .tooltip(move |window, cx| parts::hint(hint.clone(), window, cx))
                .when_some(safe, |d, safe| d.on_click(move |_, _, cx| cx.open_url(&safe)))
                .child(words),
        ))
    }
}
