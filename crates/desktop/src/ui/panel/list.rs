//! The panels that are operated with a few letters and the arrow keys.

use gpui_kit::component::input::Input;
use gpui_kit::{
    AnyElement, App, Div, InteractiveElement as _, IntoElement as _, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, div, prelude::FluentBuilder as _,
};

use super::Panel;
use crate::model::{Act, Overlay};
use crate::ui::icons::Icon;
use crate::ui::look::{Look, size};
use crate::ui::store::Hub;
use crate::ui::{parts, settings};

impl Panel {
    /// Names of groups are lines as well, but the arrow keys pass them.
    pub(super) fn child_of_scroll(&self, cx: &App) -> usize {
        let (mut seen, mut lines) = (0, 0);
        for (name, items) in self.palette(cx).map(|p| p.groups).unwrap_or_default() {
            if items.is_empty() {
                continue;
            }
            lines += usize::from(!name.is_empty());
            if self.at < seen + items.len() {
                return lines + self.at - seen;
            }
            seen += items.len();
            lines += items.len();
        }
        lines
    }

    pub(super) fn list(&self, cx: &App) -> AnyElement {
        let look = Look::of(cx);
        let w = self.hub.state(cx).words();
        let Some(palette) = self.palette(cx) else { return div().into_any_element() };
        let empty = palette.is_empty();
        // Notes stand below each other, so that prices and times can be compared.
        let wide = palette.items().map(|i| i.title.chars().count()).max().unwrap_or(0);
        let wide = (wide as f32 * 7.9).clamp(150.0, 290.0);
        // In the small menu under the three dots there is no room for more than what it does.
        let small = matches!(self.overlay, Some(Overlay::Actions(_)));
        let mut number = 0;
        let mut out = div()
            .id("panel-list")
            .role(Role::ListBox)
            .aria_label(w.t("Results", "Hasil"))
            .track_scroll(&self.scroll)
            .max_h(self.room)
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .py(look.s(6.0));
        for (name, items) in palette.groups {
            if items.is_empty() {
                continue;
            }
            if !name.is_empty() {
                out = out.child(
                    div()
                        .flex_none()
                        .px(look.s(18.0))
                        .pt(look.s(10.0))
                        .pb(look.s(3.0))
                        .text_size(look.s(size::SMALL))
                        .text_color(look.second)
                        .child(name),
                );
            }
            for item in items {
                let on = number == self.at;
                let (hub, act) = (self.hub.clone(), item.act.clone());
                out = out.child(
                    div()
                        .id(("item", number))
                        .role(Role::ListBoxOption)
                        .aria_label(SharedString::from(item.title.clone()))
                        .aria_selected(on)
                        .test_support()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(look.s(12.0))
                        .h(look.s(36.0))
                        .px(look.s(18.0))
                        .cursor_pointer()
                        .text_size(look.s(size::BODY))
                        .when(on, |d| d.bg(look.ink).text_color(look.slab))
                        .when(!on, |d| d.hover(move |s| s.bg(look.hover)))
                        .on_click(move |_, _, cx| run(&hub, act.clone(), cx))
                        .child(div().flex_none().when(!small, |d| d.w(look.s(wide))).truncate().child(item.title))
                        .when(!small, |d| {
                            d.child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(look.s(size::NOTE))
                                    .text_color(if on { look.slab.opacity(0.8) } else { look.second })
                                    .child(item.note),
                            )
                        })
                        .when(item.chosen, |d| {
                            d.child(Icon::Check.draw(look.s(13.0), if on { look.slab } else { look.ink }))
                        })
                        .children(
                            item.keys.map(|k| parts::keys(k, cx).when(on, |d| d.text_color(look.slab.opacity(0.8)))),
                        ),
                );
                number += 1;
            }
        }
        out.when(empty, |d| {
            d.child(
                div()
                    .px(look.s(18.0))
                    .py(look.s(10.0))
                    .text_size(look.s(size::BODY))
                    .text_color(look.second)
                    .child(w.t("Nothing found.", "Tidak ada yang ditemukan.")),
            )
        })
        .into_any_element()
    }

    pub(super) fn search(&self, words: &'static str, cx: &App) -> Div {
        let look = Look::of(cx);
        let w = self.hub.state(cx).words();
        div()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(look.s(10.0))
                    .h(look.s(48.0))
                    .px(look.s(18.0))
                    .border_b_1()
                    .border_color(look.rule)
                    .child(Icon::Search.small(look.second, cx))
                    .child(Input::new(&self.first).appearance(false).aria_label(words).text_size(look.s(size::READ))),
            )
            .when(matches!(self.overlay, Some(Overlay::Models(_))), |d| {
                d.child(
                    div()
                        .px(look.s(18.0))
                        .pt(look.s(9.0))
                        .text_size(look.s(size::SMALL))
                        .line_height(look.s(18.0))
                        .text_color(look.second)
                        .child(w.t(
                            "Prices for one million tokens, about 750.000 words",
                            "Harga untuk satu juta token, sekitar 750.000 kata",
                        )),
                )
            })
            .child(self.list(cx))
    }
}

/// Does what a line says. An export first asks where to write.
pub(super) fn run(hub: &Hub, act: Act, cx: &mut App) {
    if let Act::Export { conversation, as_, .. } = act {
        let title = conversation.as_ref().and_then(|id| hub.state(cx).conversations.get(id)).map(|c| c.title.clone());
        let end = if as_ == crate::model::Export::Json { "json" } else { "md" };
        let name = format!("{}.{end}", file_name(&title.unwrap_or_default()));
        hub.act(Act::Close, cx);
        settings::export(hub, conversation, as_, &name, cx);
        return;
    }
    // A line that opens nothing itself has done its work when it was pressed.
    let stays = matches!(act, Act::Show(_));
    if !stays {
        hub.act(Act::Close, cx);
    }
    hub.act(act, cx);
}

/// A title as the name of a file, on every system.
fn file_name(title: &str) -> String {
    let clean: String =
        title.chars().map(|c| if c.is_alphanumeric() || " -_.".contains(c) { c } else { ' ' }).collect();
    let name = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    let name = name.trim_matches(['.', ' ']);
    if name.is_empty() { "conversation".to_owned() } else { name.chars().take(80).collect() }
}

#[cfg(test)]
mod tests {
    use super::file_name;

    #[test]
    fn a_title_becomes_a_name_every_system_takes() {
        assert_eq!(file_name("SQL: monthly cohort/table?"), "SQL monthly cohort table");
        assert_eq!(file_name("..."), "conversation");
        assert_eq!(file_name("PPN untuk jasa digital"), "PPN untuk jasa digital");
    }
}
