//! The panels with fields: presets, a new key, and the questions before something final.

use blance_shapes::CapPeriod;
use gpui_kit::component::input::{Input, Textarea};
use gpui_kit::{
    App, Context, Div, FontWeight, InteractiveElement as _, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, div, prelude::FluentBuilder as _,
};

use super::Panel;
use crate::model::{Act, Place, Preset, palette::shortcuts};
use crate::ui::icons::Icon;
use crate::ui::look::{Look, TITLE_FACE, size};
use crate::ui::parts::{self, Weight};
use crate::ui::{composer, question};

impl Panel {
    pub(super) fn form(&self, title: &'static str, cx: &App) -> Div {
        let look = Look::of(cx);
        div().p(look.s(26.0)).flex().flex_col().gap(look.s(18.0)).child(
            div()
                .text_size(look.s(size::TITLE))
                .line_height(look.s(30.0))
                .font_family(TITLE_FACE)
                .font_weight(FontWeight::BOLD)
                .child(title),
        )
    }

    /// The end of a form: why it was not taken, Cancel, and the button that does it.
    pub(super) fn foot(&self, words: &'static str, act: Option<parts::Does>, cx: &Context<Self>) -> Div {
        let look = Look::of(cx);
        let w = self.hub.state(cx).words();
        let main = match act {
            Some(act) => parts::button("panel-ok", words, Weight::Main, cx, move |_, _, cx| act(cx)),
            None => parts::button(
                "panel-ok",
                words,
                Weight::Main,
                cx,
                cx.listener(|this, _, window, cx| this.save(window, cx)),
            ),
        };
        div()
            .flex()
            .items_center()
            .gap(look.s(10.0))
            .child(
                div()
                    .id("wrong")
                    .role(Role::Alert)
                    .flex_1()
                    .text_size(look.s(size::NOTE))
                    .text_color(look.stop)
                    .children(self.wrong),
            )
            .child(
                parts::button("panel-cancel", w.t("Cancel", "Batal"), Weight::Plain, cx, self.hub.on(Act::Close))
                    .test_support(),
            )
            .child(main.test_support())
    }

    pub(super) fn preset_form(&self, preset: &Preset, cx: &Context<Self>) -> Div {
        let look = Look::of(cx);
        let state = self.hub.state(cx);
        let w = state.words();
        let new = preset.id.as_str().is_empty();
        let any = w.t("The one chosen in the field", "Yang dipilih di kolom");
        let mut models: Vec<(Option<String>, String)> = vec![(None, any.to_owned())];
        models.extend(state.models().iter().map(|m| (Some(m.id.clone()), m.name.clone())));
        let chosen = self.model.as_ref().map_or(any, |id| state.model_name(id)).to_owned();
        let choices = models.into_iter().enumerate().map(|(n, (id, name))| {
            let on = self.model == id;
            parts::choice(
                ("preset-model", n),
                name,
                on,
                cx,
                cx.listener(move |this, _, _, cx| {
                    this.model.clone_from(&id);
                    this.choosing = false;
                    cx.notify();
                }),
            )
        });
        let id = preset.id.clone();
        let fields = self
            .form(if new { w.t("New preset", "Preset baru") } else { w.t("Change preset", "Ubah preset") }, cx)
            .gap(look.s(16.0))
            .child(labelled(w.t("Name", "Nama"), None, cx).child(
                parts::field(cx).child(Input::new(&self.first).appearance(false).aria_label(w.t("Name", "Nama"))),
            ))
            .child(
                labelled(w.t("Model", "Model"), None, cx)
                    .child(
                        parts::press(
                            "choose-model",
                            format!("{} {chosen}", w.t("Model", "Model")),
                            cx,
                            cx.listener(|this, _, _, cx| {
                                this.choosing = !this.choosing;
                                cx.notify();
                            }),
                        )
                        .aria_expanded(self.choosing)
                        .flex()
                        .items_center()
                        .justify_between()
                        .h(look.s(38.0))
                        .px(look.s(12.0))
                        .border_1()
                        .border_color(look.edge)
                        .child(chosen)
                        .child(Icon::Down.draw(look.s(11.0), look.second)),
                    )
                    .when(self.choosing, |d| d.child(div().flex().flex_wrap().gap(look.s(6.0)).children(choices))),
            )
            .child(
                labelled(
                    w.t("Instructions", "Instruksi"),
                    Some(w.t(
                        "The model reads this before every question. It counts as input.",
                        "Dibaca model sebelum setiap pertanyaan. Dihitung sebagai input.",
                    )),
                    cx,
                )
                .child(
                    div().border_1().border_color(look.edge).px(look.s(10.0)).py(look.s(8.0)).child(
                        Textarea::new(&self.instructions)
                            .appearance(false)
                            .aria_label(w.t("Instructions", "Instruksi"))
                            .text_size(look.s(size::BODY))
                            .line_height(look.s(22.0)),
                    ),
                ),
            )
            .child(
                labelled(
                    w.t("Longest answer", "Jawaban terpanjang"),
                    Some(w.t(
                        "In tokens. A shorter answer can cost less. Empty: as long as the model wants.",
                        "Dalam token. Jawaban lebih pendek bisa lebih murah. Kosong: terserah model.",
                    )),
                    cx,
                )
                .child(parts::field(cx).w(look.s(150.0)).child(
                    Input::new(&self.number).appearance(false).aria_label(w.t("Longest answer", "Jawaban terpanjang")),
                )),
            )
            .child(
                labelled(
                    w.t("Files", "File"),
                    Some(w.t(
                        "They go along with every question, for example a style guide or a list of names.",
                        "Ikut serta di setiap pertanyaan, misalnya panduan gaya atau daftar nama.",
                    )),
                    cx,
                )
                .child(self.preset_files(cx)),
            );
        // Only the fields scroll. What the form does stands still below them.
        div()
            .flex()
            .flex_col()
            .min_h_0()
            .child(div().id("preset-fields").flex_1().min_h_0().overflow_y_scroll().child(fields))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(look.s(16.0))
                    .px(look.s(26.0))
                    .py(look.s(14.0))
                    .border_t_1()
                    .border_color(look.edge)
                    .when(!new, |d| {
                        d.child(
                            parts::button(
                                "delete-preset",
                                w.t("Delete this preset", "Hapus preset ini"),
                                Weight::Quiet,
                                cx,
                                self.hub.on(Act::DeletePreset(id)),
                            )
                            .text_color(look.stop),
                        )
                    })
                    .child(self.foot(w.t("Save", "Simpan"), None, cx).flex_1()),
            )
    }

    pub(super) fn preset_files(&self, cx: &Context<Self>) -> Div {
        let look = Look::of(cx);
        let state = self.hub.state(cx);
        let w = state.words();
        let files = state.draft(&Place::Preset).map(|d| d.files.clone()).unwrap_or_default();
        let hub = self.hub.clone();
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(look.s(6.0))
            .children(files.into_iter().enumerate().map(|(index, file)| {
                let name = format!("{} {}", w.t("Remove", "Hapus"), file.name);
                question::file(&file, w, cx).child(
                    parts::press(
                        ("preset-file", index),
                        name,
                        cx,
                        self.hub.on(Act::Detach { place: Place::Preset, index }),
                    )
                    .child(Icon::Close.draw(look.s(10.0), look.second)),
                )
            }))
            .child(parts::button("add-file", w.t("Add files", "Tambah file"), Weight::Plain, cx, move |_, _, cx| {
                composer::choose_files(hub.clone(), Place::Preset, cx);
            }))
    }

    pub(super) fn key_form(&self, cx: &Context<Self>) -> Div {
        let look = Look::of(cx);
        let w = self.hub.state(cx).words();
        let periods = CapPeriod::ALL.into_iter().rev().map(|p| {
            parts::choice(
                SharedString::from(format!("period-{}", p.as_str())),
                w.period(p),
                self.period == p,
                cx,
                cx.listener(move |this, _, _, cx| {
                    this.period = p;
                    cx.notify();
                }),
            )
            .test_support()
        });
        self.form(w.t("New key", "Kunci baru"), cx)
            .child(
                labelled(
                    w.t("Name", "Nama"),
                    Some(w.t("Where it will be used, for example my-app.", "Tempat pemakaiannya, misalnya my-app.")),
                    cx,
                )
                .child(
                    parts::field(cx).child(Input::new(&self.first).appearance(false).aria_label(w.t("Name", "Nama"))),
                ),
            )
            .child(
                labelled(
                    w.t("Cap", "Batas"),
                    Some(w.t(
                        "Requests are refused when it is reached. Nothing can spend more.",
                        "Permintaan ditolak saat tercapai. Tidak ada yang bisa memakai lebih.",
                    )),
                    cx,
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(look.s(8.0))
                        .child(
                            parts::field(cx).w(look.s(150.0)).child(div().text_color(look.second).child("Rp")).child(
                                Input::new(&self.number)
                                    .appearance(false)
                                    .aria_label(w.t("Cap in rupiah", "Batas dalam rupiah")),
                            ),
                        )
                        .children(periods),
                ),
            )
            .child(self.foot(w.t("Make the key", "Buat kunci"), None, cx))
    }

    pub(super) fn shortcut_list(&self, cx: &App) -> Div {
        let look = Look::of(cx);
        let w = self.hub.state(cx).words();
        let mut all = shortcuts(w);
        let right = all.split_off(all.len().div_ceil(2));
        let column = |lines: Vec<(&'static str, &'static str)>| {
            div().flex_1().children(lines.into_iter().map(|(keys, does)| {
                div()
                    .flex()
                    .items_center()
                    .gap(look.s(12.0))
                    .min_h(look.s(34.0))
                    .py(look.s(5.0))
                    .border_b_1()
                    .border_color(look.rule)
                    .text_size(look.s(size::BODY))
                    .line_height(look.s(19.0))
                    .child(div().w(look.s(118.0)).flex_none().font_weight(FontWeight::SEMIBOLD).child(keys))
                    .child(div().flex_1().child(does))
            }))
        };
        self.form(w.t("Keyboard shortcuts", "Pintasan papan ketik"), cx)
            .child(div().flex().gap(look.s(36.0)).child(column(all)).child(column(right)))
    }
}

fn labelled(name: &'static str, about: Option<&'static str>, cx: &App) -> Div {
    let look = Look::of(cx);
    div()
        .flex()
        .flex_col()
        .gap(look.s(6.0))
        .child(div().text_size(look.s(size::BODY)).font_weight(FontWeight::SEMIBOLD).child(name))
        .children(about.map(|a| div().text_size(look.s(size::NOTE)).text_color(look.second).child(a)))
}
