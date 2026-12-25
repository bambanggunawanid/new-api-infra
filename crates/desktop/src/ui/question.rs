use std::ops::Range;

use gpui_kit::{
    App, Div, FontWeight, HighlightStyle, InteractiveElement as _, IntoElement, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, StyledText, TestSupportExt as _, div, prelude::FluentBuilder as _,
    px,
};

use super::icons::Icon;
use super::look::{CODE_FACE, Look, TITLE_FACE, size};
use super::parts::{self, Weight};
use super::store::Hub;
use crate::model::{
    Act, Conversation, FileKind, FileRef, Message, Words, find_all, front, is_short, kind_of, lines, passages,
};

/// How a question is shown at this moment.
pub struct Form<'a> {
    pub number: usize,
    /// The words of Find.
    pub find: Option<&'a str>,
    /// All of a long one is shown.
    pub whole: bool,
    /// Shows all of it, or only the front again.
    pub show: parts::Does,
}

/// Letters in one line of a long question, about.
const WIDE: usize = 84;
/// A question with more lines than this is folded, down to the second number.
const LINES: (usize, usize) = (12, 10);

/// The words of a question. One short sentence is set like a headline; whatever was pasted is set like text, and code like
/// code, so that it never is louder than the answer.
pub fn words(text: &str, find: Option<&str>, cx: &App) -> Div {
    let look = Look::of(cx);
    let marked = |text: &str| {
        let marks: Vec<(Range<usize>, HighlightStyle)> = find
            .map(|words| find_all(text, words))
            .unwrap_or_default()
            .into_iter()
            .map(|r| (r, HighlightStyle { background_color: Some(look.select), ..HighlightStyle::default() }))
            .collect();
        StyledText::new(SharedString::from(text.to_owned())).with_highlights(marks)
    };
    if is_short(text) {
        return div()
            .text_size(look.s(size::HEAD))
            .line_height(look.s(27.0))
            .font_family(TITLE_FACE)
            .font_weight(FontWeight::SEMIBOLD)
            .child(marked(text));
    }
    div().flex().flex_col().gap(look.s(10.0)).text_size(look.s(size::READ)).line_height(look.s(26.0)).children(
        passages(text).into_iter().map(|p| {
            let part = &text[p.at];
            if p.code {
                div()
                    .px(look.s(12.0))
                    .py(look.s(8.0))
                    .bg(look.code)
                    .font_family(CODE_FACE)
                    .text_size(look.s(size::NOTE))
                    .line_height(look.s(22.0))
                    .child(marked(part))
            } else {
                div().max_w(look.s(620.0)).child(marked(part.trim_matches('\n')))
            }
        }),
    )
}

/// A question: the customer's words beside a line of ink. No bubble; the words are the start of a text, not a chat.
pub fn question(
    form: Form<'_>,
    c: &Conversation,
    m: &Message,
    files: &[FileRef],
    hub: &Hub,
    cx: &App,
) -> impl IntoElement + use<> {
    let look = Look::of(cx);
    let w = hub.state(cx).words();
    let index = form.number;
    let all = m.text();
    let count = lines(all, WIDE);
    let long = count > LINES.0;
    let text = if long && !form.whole { front(all, LINES.1, WIDE) } else { all };
    let group = SharedString::from(format!("question-{index}"));
    let (conversation, message) = (c.id.clone(), m.id.clone());
    let can_change = !c.is_running() && !c.read_only;
    let show = form.show;
    div()
        .id(("question", index))
        .group(group.clone())
        .role(Role::Article)
        // What is drawn as plain words is not read aloud by itself.
        .aria_label(SharedString::from(format!("{}: {text}", w.t("Your question", "Pertanyaan Anda"))))
        .test_support()
        .flex()
        .flex_col()
        .relative()
        .pt(look.s(if index == 0 { 22.0 } else { 40.0 }))
        .pb(look.s(16.0))
        .child(
            div()
                .border_l(px(4.0))
                .border_color(look.ink)
                .pl(look.s(16.0))
                .flex()
                .flex_col()
                .items_start()
                .gap(look.s(9.0))
                .child(words(text, form.find, cx).w_full())
                .when(long, |d| {
                    let words = if form.whole {
                        w.t("Show less", "Tampilkan lebih sedikit").to_owned()
                    } else {
                        format!("{} {count} {}", w.t("Show all", "Tampilkan semua"), w.t("lines", "baris"))
                    };
                    d.child(
                        parts::button(("whole", index), words, Weight::Quiet, cx, move |_, _, cx| show(cx))
                            .test_support(),
                    )
                })
                .when(!files.is_empty(), |d| {
                    d.child(div().flex().flex_wrap().gap(look.s(6.0)).children(files.iter().map(|f| file(f, w, cx))))
                }),
        )
        .child(
            // Out of the way until the pointer comes near or the keyboard arrives at one of them.
            div()
                .id(("question-tools", index))
                .absolute()
                .right_0()
                .top(look.s(if index == 0 { 0.0 } else { 14.0 }))
                .h(look.s(22.0))
                .bg(look.slab)
                .flex()
                .items_center()
                .gap(look.s(14.0))
                .opacity(0.0)
                .group_hover(group, |s| s.opacity(1.0))
                .in_focus(|s| s.opacity(1.0))
                .child(branches(index, c, m, hub, cx))
                .when(can_change, |d| {
                    let act = Act::Edit { conversation: conversation.clone(), question: message.clone() };
                    d.child(
                        parts::button(("edit", index), w.t("Edit", "Ubah"), Weight::Quiet, cx, hub.on(act))
                            .aria_label(w.t("Edit this question", "Ubah pertanyaan ini"))
                            .test_support(),
                    )
                })
                .child(
                    parts::button(
                        ("copy-question", index),
                        w.t("Copy", "Salin"),
                        Weight::Quiet,
                        cx,
                        hub.on(Act::CopyMessage { conversation, message }),
                    )
                    .aria_label(w.t("Copy this question", "Salin pertanyaan ini")),
                ),
        )
}

/// `2 of 3` with a way to the others, when a question was changed or an answer asked for again.
pub fn branches(index: usize, c: &Conversation, m: &Message, hub: &Hub, cx: &App) -> Div {
    let look = Look::of(cx);
    let w = hub.state(cx).words();
    let (at, count) = c.place(m);
    if count < 2 {
        return div();
    }
    let step = |id: &'static str, icon: Icon, by: isize, words: &'static str| {
        let act = Act::Turn { conversation: c.id.clone(), message: m.id.clone(), by };
        let off = (by < 0 && at == 1) || (by > 0 && at == count);
        parts::icon_button((id, index), icon, words, cx, hub.on(act))
            .test_support()
            .size(look.s(22.0))
            .when(off, |d| d.opacity(0.35))
    };
    div()
        .flex()
        .items_center()
        .gap(look.s(2.0))
        .text_size(look.s(size::NOTE))
        .text_color(look.second)
        .child(step("before", Icon::Left, -1, w.t("The one before", "Yang sebelumnya")))
        .child(format!("{at} {} {count}", w.t("of", "dari")))
        .child(step("after", Icon::Right, 1, w.t("The next one", "Yang berikutnya")))
}

/// A file as a small plate: what it is, its name and size.
pub fn file(file: &FileRef, w: Words, cx: &App) -> Div {
    let look = Look::of(cx);
    let kind = match kind_of(&file.name) {
        Some(FileKind::Image) => w.t("Image", "Gambar"),
        Some(FileKind::Pdf) => "PDF",
        _ => w.t("Text", "Teks"),
    };
    div()
        .flex()
        .items_center()
        .gap(look.s(8.0))
        .h(look.s(30.0))
        .px(look.s(9.0))
        .bg(look.code)
        .text_size(look.s(size::NOTE))
        .child(Icon::File.draw(look.s(13.0), look.second))
        .child(div().max_w(look.s(260.0)).truncate().child(SharedString::from(file.name.clone())))
        .child(div().text_color(look.second).child(format!("{kind}, {}", w.size(file.bytes))))
}
