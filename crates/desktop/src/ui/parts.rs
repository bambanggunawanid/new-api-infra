//! The few controls everything is made of. They know names, roles and the keyboard, so no view has to.

use gpui_kit::base::A11yDisabledExt as _;
use gpui_kit::{
    AnyElement, App, ClickEvent, Div, ElementId, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Role, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, canvas,
    div, prelude::FluentBuilder as _, px,
};

use super::icons::Icon;
use super::look::{CODE_FACE, DISPLAY_FACE, Look, TITLE_FACE, size};
use super::store::Hub;

/// What a button does, when that is more than one [`crate::model::Act`].
pub type Does = Box<dyn Fn(&mut App)>;

/// How much a button asks for attention.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Weight {
    /// Filled with ink. At most one in a view.
    Main,
    /// An edge of ink.
    Plain,
    /// Underlined words inside or below text.
    Quiet,
}

/// Something that can be pressed: focus with Tab, Enter or Space to press, a visible frame while focused.
pub fn press(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    cx: &App,
    on: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let look = Look::of(cx);
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(name)
        .focusable()
        .tab_stop(true)
        .cursor_pointer()
        .focus_visible(move |s| s.border_color(look.focus).bg(look.hover))
        .on_click(on)
}

/// A button with words.
pub fn button(
    id: impl Into<ElementId>,
    words: impl Into<SharedString>,
    weight: Weight,
    cx: &App,
    on: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let look = Look::of(cx);
    let words = words.into();
    let base = press(id, words.clone(), cx, on)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(look.s(8.0))
        .whitespace_nowrap()
        .text_size(look.s(size::BODY));
    match weight {
        Weight::Main => base
            .h(look.s(36.0))
            .px(look.s(16.0))
            .border_2()
            .border_color(look.ink)
            .bg(look.ink)
            .text_color(look.slab)
            .font_weight(FontWeight::SEMIBOLD)
            .hover(|s| s.opacity(0.88))
            .focus_visible(move |s| s.bg(look.ink).border_color(look.gold)),
        Weight::Plain => base
            .h(look.s(36.0))
            .px(look.s(14.0))
            .border_1()
            .border_color(look.edge)
            .text_color(look.ink)
            .font_weight(FontWeight::MEDIUM)
            .hover(move |s| s.border_color(look.ink).bg(look.hover)),
        Weight::Quiet => base
            .text_color(look.ink)
            .text_size(look.s(size::NOTE))
            .border_b_1()
            .border_color(look.edge)
            .hover(move |s| s.border_color(look.ink)),
    }
    .child(words)
}

/// The button as it is, or switched off with the reason as its hint. Off means that pressing it does nothing, so it must
/// look so and say so.
pub fn usable(button: Stateful<Div>, off: Option<&'static str>) -> AnyElement {
    let Some(why) = off else { return button.test_support().into_any_element() };
    button
        .opacity(0.5)
        .cursor_default()
        .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .tooltip(move |window, cx| hint(why.into(), window, cx))
        .test_support()
        .a11y_disabled(true)
        .into_any_element()
}

/// A square button with a sign instead of words. The name is for the tooltip and for screen readers.
pub fn icon_button(
    id: impl Into<ElementId>,
    icon: Icon,
    name: impl Into<SharedString>,
    cx: &App,
    on: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let look = Look::of(cx);
    let name = name.into();
    press(id, name.clone(), cx, on)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(look.s(32.0))
        .border_1()
        .border_color(gpui_kit::transparent_black())
        .hover(move |s| s.bg(look.hover))
        .tooltip(move |window, cx| hint(name.clone(), window, cx))
        .child(icon.small(look.second, cx))
}

/// Remembers where a button stands, so that the menu it opens can stand beside it. Put it inside the button.
pub fn anchor(name: &'static str, hub: &Hub) -> impl IntoElement + use<> {
    let hub = hub.clone();
    canvas(
        move |bounds, _, cx| {
            // No news for anybody: the next menu reads it.
            hub.0.update(cx, |store, _| store.anchors.insert(name, bounds));
        },
        |_, (), _, _| {},
    )
    .absolute()
    .inset_0()
}

/// The small box with words that appears beside the pointer.
pub fn hint(words: SharedString, window: &mut Window, cx: &mut App) -> gpui_kit::AnyView {
    let look = Look::of(cx);
    gpui_kit::component::tooltip::Tooltip::element(move |_, _| {
        div().text_size(look.s(size::SMALL)).font_family(super::look::TEXT_FACE).child(words.clone())
    })
    .build(window, cx)
}

/// A switch with its state in words, because a colour alone says nothing.
pub fn switch(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    on: bool,
    (yes, no): (&'static str, &'static str),
    cx: &App,
    change: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let look = Look::of(cx);
    let word = div()
        .px(look.s(8.0))
        .h_full()
        .flex()
        .items_center()
        .text_size(look.s(size::SMALL))
        .font_weight(FontWeight::SEMIBOLD);
    let knob = if on {
        word.bg(look.ink).text_color(look.slab).child(yes)
    } else {
        word.bg(look.second).text_color(look.slab).child(no)
    };
    press(id, name, cx, change)
        .role(Role::Switch)
        .aria_toggled(if on { gpui_kit::accesskit::Toggled::True } else { gpui_kit::accesskit::Toggled::False })
        .flex()
        .flex_none()
        .items_center()
        .when(on, |d| d.justify_end())
        .w(look.s(86.0))
        .h(look.s(30.0))
        .p(px(2.0))
        .border_1()
        .border_color(look.edge)
        .child(knob)
}

/// One of a few choices that stand beside each other.
pub fn choice(
    id: impl Into<ElementId>,
    words: impl Into<SharedString>,
    chosen: bool,
    cx: &App,
    on: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let look = Look::of(cx);
    let words = words.into();
    press(id, words.clone(), cx, on)
        .role(Role::RadioButton)
        .aria_toggled(if chosen { gpui_kit::accesskit::Toggled::True } else { gpui_kit::accesskit::Toggled::False })
        .flex()
        .flex_none()
        .items_center()
        .h(look.s(34.0))
        .px(look.s(13.0))
        .border_1()
        .text_size(look.s(size::BODY))
        .whitespace_nowrap()
        .map(|d| {
            if chosen {
                d.border_color(look.ink).bg(look.ink).text_color(look.slab).font_weight(FontWeight::SEMIBOLD)
            } else {
                d.border_color(look.edge).hover(move |s| s.border_color(look.ink).bg(look.hover))
            }
        })
        .child(words)
}

/// A shortcut as small words at the end of a line.
pub fn keys(words: &'static str, cx: &App) -> Div {
    let look = Look::of(cx);
    div().flex_none().text_size(look.s(size::SMALL)).text_color(look.second).child(words)
}

/// A long name without its middle: `nightly-transl...tions-v2`. Names of one family differ at their end.
pub fn middle(name: &str, most: usize) -> SharedString {
    let count = name.chars().count();
    if count <= most.max(3) {
        return SharedString::from(name.to_owned());
    }
    let end = (most - 1) / 2;
    let front: String = name.chars().take(most - 1 - end).collect();
    let back: String = name.chars().skip(count - end).collect();
    format!("{}\u{2026}{}", front.trim_end(), back.trim_start()).into()
}

/// Words in the face for keys, ids and times.
pub fn code(words: impl Into<SharedString>, size: f32, cx: &App) -> Div {
    let look = Look::of(cx);
    div().font_family(CODE_FACE).text_size(look.s(size)).child(words.into())
}

/// The large line at the top of a page: what counts in ink, the rest in second ink.
pub fn page_title(first: impl Into<SharedString>, rest: impl Into<SharedString>, cx: &App) -> Stateful<Div> {
    let look = Look::of(cx);
    let (first, rest) = (first.into(), rest.into());
    div()
        .id("page-title")
        .role(Role::Heading)
        .aria_level(1)
        .aria_label(SharedString::from(format!("{first} {rest}").trim().to_owned()))
        .flex()
        .flex_wrap()
        .gap_x(look.s(9.0))
        .text_size(look.s(size::PAGE))
        .line_height(look.s(40.0))
        .font_family(DISPLAY_FACE)
        .font_weight(FontWeight::BOLD)
        .child(first)
        .when(!rest.is_empty(), |d| d.child(div().text_color(look.second).child(rest)))
}

/// The name of a part of a page, over a strong line.
pub fn section(words: impl Into<SharedString>, cx: &App) -> Div {
    let look = Look::of(cx);
    div().flex().items_baseline().justify_between().pb(look.s(8.0)).border_b_2().border_color(look.ink).child(
        div()
            .text_size(look.s(size::HEAD))
            .font_family(TITLE_FACE)
            .font_weight(FontWeight::SEMIBOLD)
            .child(words.into()),
    )
}

/// The frame of a text field.
pub fn field(cx: &App) -> Div {
    let look = Look::of(cx);
    div()
        .flex()
        .items_center()
        .h(look.s(38.0))
        .px(look.s(10.0))
        .border_1()
        .border_color(look.edge)
        .bg(look.slab)
        .text_size(look.s(size::BODY))
}

#[cfg(test)]
mod tests {
    use super::middle;

    #[test]
    fn a_long_name_keeps_its_end() {
        assert_eq!(middle("rina-laptop", 17), "rina-laptop");
        assert_eq!(middle("nightly-translations-v2", 13), "nightl\u{2026}ons-v2");
        assert_eq!(middle("\u{1f642}\u{1f642}\u{1f642}\u{1f642}\u{1f642}", 4), "\u{1f642}\u{1f642}\u{2026}\u{1f642}");
    }
}
