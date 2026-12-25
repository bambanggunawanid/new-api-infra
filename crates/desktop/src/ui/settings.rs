use gpui_kit::{
    AnyElement, App, Context, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    PathPromptOptions, Render, SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window,
    div, prelude::FluentBuilder as _,
};

use super::look::{Look, size};
use super::parts::{self, Weight};
use super::store::Hub;
use crate::model::{Act, Export, Lang, Looks, Overlay, Session, Settings, TEXT_SIZES, palette::keys};

/// Everything that can be set, on one page.
pub struct SettingsPage {
    hub: Hub,
    licences: bool,
}

impl SettingsPage {
    /// The settings inside the main window.
    pub fn new(hub: Hub, cx: &mut Context<Self>) -> Self {
        cx.observe(&hub.0, |_, _, cx| cx.notify()).detach();
        Self { hub, licences: false }
    }

    fn set(&self, cx: &App, change: impl FnOnce(&mut Settings)) -> Act {
        let mut settings = self.hub.state(cx).settings.clone();
        change(&mut settings);
        Act::Set(settings)
    }

    fn general(&self, cx: &Context<Self>) -> Div {
        let look = Look::of(cx);
        let state = self.hub.state(cx);
        let (w, s) = (state.words(), &state.settings);
        let yes = (w.t("On", "Nyala"), w.t("Off", "Mati"));
        let looks = [
            (Looks::System, w.t("Like the system", "Ikuti sistem")),
            (Looks::Light, w.t("Light", "Terang")),
            (Looks::Dark, w.t("Dark", "Gelap")),
        ];
        let store = self.hub.0.clone();
        let login = !s.start_at_login;
        group(w.t("General", "Umum"), cx)
            .child(row(w.t("Language", "Bahasa"), None, cx).child(choices(cx).children(
                [(Lang::En, "English"), (Lang::Id, "Bahasa Indonesia")].map(|(lang, name)| {
                    parts::choice(
                        SharedString::from(format!("lang-{name}")),
                        name,
                        s.language == lang,
                        cx,
                        self.hub.on(self.set(cx, |s| s.language = lang)),
                    )
                    .test_support()
                }),
            )))
            .child(row(w.t("Theme", "Tema"), None, cx).child(choices(cx).children(looks.map(|(looks, name)| {
                parts::choice(
                    SharedString::from(format!("looks-{looks:?}")),
                    name,
                    s.looks == looks,
                    cx,
                    self.hub.on(Act::Looks(looks)),
                )
                .test_support()
            }))))
            .child(row(w.t("Text size", "Ukuran teks"), None, cx).child(choices(cx).children(TEXT_SIZES.map(|size| {
                parts::choice(
                    ("text", usize::from(size)),
                    format!("{size}%"),
                    s.text_size == size,
                    cx,
                    self.hub.on(self.set(cx, |s| s.text_size = size)),
                )
                .test_support()
                .px(look.s(10.0))
            }))))
            .child(
                row(
                    w.t("Enter sends", "Enter mengirim"),
                    Some(w.t(
                        "Off: Enter makes a new line and Shift+Enter sends.",
                        "Mati: Enter untuk baris baru dan Shift+Enter mengirim.",
                    )),
                    cx,
                )
                .child(
                    parts::switch(
                        "enter",
                        w.t("Enter sends", "Enter mengirim"),
                        s.enter_sends,
                        yes,
                        cx,
                        self.hub.on(self.set(cx, |s| s.enter_sends = !s.enter_sends)),
                    )
                    .test_support(),
                ),
            )
            .child(
                row(
                    w.t("Notices", "Pemberitahuan"),
                    Some(w.t(
                        "When credit runs low, a cap is reached or a long answer is ready.",
                        "Saat saldo menipis, batas tercapai, atau jawaban panjang selesai.",
                    )),
                    cx,
                )
                .child(parts::switch(
                    "notices",
                    w.t("Notices", "Pemberitahuan"),
                    s.notices,
                    yes,
                    cx,
                    self.hub.on(self.set(cx, |s| s.notices = !s.notices)),
                )),
            )
            .child(row(w.t("Start at login", "Mulai saat masuk komputer"), None, cx).child(parts::switch(
                "login",
                w.t("Start at login", "Mulai saat masuk komputer"),
                s.start_at_login,
                yes,
                cx,
                move |_, _, cx| store.update(cx, |store, cx| store.set_start_at_login(login, cx)),
            )))
    }

    fn quick(&self, cx: &Context<Self>) -> Div {
        let state = self.hub.state(cx);
        let (w, on) = (state.words(), state.settings.quick_shortcut);
        let store = self.hub.0.clone();
        group(w.t("Shortcuts", "Pintasan"), cx)
            .child(
                row(
                    w.t("Quick window from anywhere", "Jendela cepat dari mana saja"),
                    Some(w.t(
                        keys(
                            "Ctrl Shift Space. Ask something without leaving what you do.",
                            "Option Shift Space. Ask something without leaving what you do.",
                        ),
                        keys(
                            "Ctrl Shift Space. Bertanya tanpa meninggalkan pekerjaan Anda.",
                            "Option Shift Space. Bertanya tanpa meninggalkan pekerjaan Anda.",
                        ),
                    )),
                    cx,
                )
                .child(
                    parts::switch(
                        "quick-shortcut",
                        w.t("Quick window from anywhere", "Jendela cepat dari mana saja"),
                        on,
                        (w.t("On", "Nyala"), w.t("Off", "Mati")),
                        cx,
                        move |_, _, cx| store.update(cx, |store, cx| store.set_shortcut(!on, cx)),
                    )
                    .test_support(),
                ),
            )
            .child(row(w.t("All shortcuts", "Semua pintasan"), None, cx).child(parts::button(
                "shortcuts",
                w.t("Show the list", "Tampilkan daftar"),
                Weight::Plain,
                cx,
                self.hub.on(Act::Show(Overlay::Shortcuts)),
            )))
    }

    fn models(&self, cx: &Context<Self>) -> Div {
        let look = Look::of(cx);
        let state = self.hub.state(cx);
        let (w, s) = (state.words(), &state.settings);
        let rows: Vec<AnyElement> = state
            .account
            .models
            .iter()
            .enumerate()
            .map(|(n, m)| {
                let hidden = s.hidden_models.contains(&m.id);
                let usual = s.model.as_deref() == Some(m.id.as_str());
                let id = m.id.clone();
                let hide = self.set(cx, |s| {
                    if !s.hidden_models.remove(&id) {
                        s.hidden_models.insert(id.clone());
                        s.model = s.model.take().filter(|m| *m != id);
                    }
                });
                let id = m.id.clone();
                let make = self.set(cx, |s| s.model = Some(id));
                div()
                    .flex()
                    .items_center()
                    .gap(look.s(16.0))
                    .py(look.s(9.0))
                    .border_b_1()
                    .border_color(look.rule)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .when(hidden, |d| d.opacity(0.6))
                            .child(
                                div()
                                    .text_size(look.s(size::BODY))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(SharedString::from(m.name.clone())),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_x(look.s(10.0))
                                    .text_size(look.s(size::NOTE))
                                    .text_color(look.second)
                                    .child(SharedString::from(m.description.clone()))
                                    .child(parts::code(m.id.clone(), size::SMALL, cx)),
                            ),
                    )
                    .child(
                        div()
                            .text_size(look.s(size::NOTE))
                            .text_color(look.second)
                            .text_right()
                            .child(format!(
                                "{} {}",
                                blance_money::text::rate(m.price.input_idr_per_mtok),
                                w.t("in", "masuk")
                            ))
                            .child(div().child(format!(
                                "{} {}",
                                blance_money::text::rate(m.price.output_idr_per_mtok),
                                w.t("out", "keluar")
                            ))),
                    )
                    .child(div().w(look.s(118.0)).flex_none().flex().justify_end().child(if usual {
                        div()
                            .text_size(look.s(size::NOTE))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(w.t("Used first", "Dipakai dulu"))
                            .into_any_element()
                    } else {
                        parts::button(
                            ("usual", n),
                            w.t("Use first", "Pakai dulu"),
                            Weight::Quiet,
                            cx,
                            self.hub.on(make),
                        )
                        .aria_label(SharedString::from(format!("{} {}", w.t("Use first:", "Pakai dulu:"), m.name)))
                        .when(hidden, |d| d.opacity(0.0))
                        .into_any_element()
                    }))
                    .child(parts::switch(
                        ("offer", n),
                        format!("{} {}", w.t("Offer", "Tawarkan"), m.name),
                        !hidden,
                        (w.t("Shown", "Tampil"), w.t("Hidden", "Sembunyi")),
                        cx,
                        self.hub.on(hide),
                    ))
                    .into_any_element()
            })
            .collect();
        group(w.t("Models", "Model"), cx)
            .child(div().pb(look.s(4.0)).text_size(look.s(size::NOTE)).text_color(look.second).child(w.t(
                "Prices are for one million tokens, about 750.000 words.",
                "Harga untuk satu juta token, sekitar 750.000 kata.",
            )))
            .children(rows)
    }

    fn presets(&self, cx: &Context<Self>) -> Div {
        let look = Look::of(cx);
        let state = self.hub.state(cx);
        let w = state.words();
        let rows: Vec<AnyElement> = state
            .presets
            .iter()
            .enumerate()
            .map(|(n, p)| {
                div()
                    .flex()
                    .items_center()
                    .gap(look.s(16.0))
                    .py(look.s(10.0))
                    .border_b_1()
                    .border_color(look.rule)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(look.s(size::BODY))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(SharedString::from(p.name.clone())),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(look.s(size::NOTE))
                                    .text_color(look.second)
                                    .child(SharedString::from(p.instructions.clone())),
                            ),
                    )
                    .children(p.model.as_ref().map(|m| {
                        div()
                            .text_size(look.s(size::NOTE))
                            .text_color(look.second)
                            .child(SharedString::from(state.model_name(m).to_owned()))
                    }))
                    .child(
                        parts::button(
                            ("edit-preset", n),
                            w.t("Change", "Ubah"),
                            Weight::Quiet,
                            cx,
                            self.hub.on(Act::Show(Overlay::Preset(p.clone()))),
                        )
                        .aria_label(SharedString::from(format!("{} {}", w.t("Change", "Ubah"), p.name)))
                        .test_support(),
                    )
                    .into_any_element()
            })
            .collect();
        group(w.t("Presets", "Preset"), cx).children(rows).child(
            div().pt(look.s(12.0)).flex().child(
                parts::button(
                    "new-preset",
                    w.t("New preset", "Preset baru"),
                    Weight::Plain,
                    cx,
                    self.hub.on(Act::Show(Overlay::Preset(state.empty_preset()))),
                )
                .test_support(),
            ),
        )
    }

    fn data(&self, cx: &Context<Self>) -> Div {
        let look = Look::of(cx);
        let state = self.hub.state(cx);
        let w = state.words();
        let (folder, bytes) = state.folder.clone().unwrap_or_default();
        let (hub, other) = (self.hub.clone(), self.hub.clone());
        group(w.t("Your conversations", "Percakapan Anda"), cx)
            .child(
                row(
                    w.t("Where they are", "Tempatnya"),
                    Some(w.t(
                        "Only on this computer. The command line uses the same ones.",
                        "Hanya di komputer ini. Command line memakai yang sama.",
                    )),
                    cx,
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(look.s(14.0))
                        .child(parts::code(folder, size::NOTE, cx))
                        .child(div().text_size(look.s(size::NOTE)).text_color(look.second).child(w.size(bytes)))
                        .child(
                            parts::button("folder", w.t("Move", "Pindah"), Weight::Quiet, cx, move |_, _, cx| {
                                other.act(Act::Show(Overlay::MoveHistory), cx);
                            })
                            .test_support(),
                        ),
                ),
            )
            .child(
                row(
                    w.t("Take them with you", "Bawa semuanya"),
                    Some(w.t(
                        "One archive with every conversation and file.",
                        "Satu arsip berisi semua percakapan dan file.",
                    )),
                    cx,
                )
                .child(parts::button(
                    "export-all",
                    w.t("Export everything", "Ekspor semua"),
                    Weight::Plain,
                    cx,
                    move |_, _, cx| export(&hub, None, Export::Zip, "conversations.zip", cx),
                )),
            )
            .child(
                row(
                    w.t("Delete everything", "Hapus semua"),
                    Some(w.t("This cannot be undone.", "Ini tidak bisa dibatalkan.")),
                    cx,
                )
                .child(
                    parts::button(
                        "delete-all",
                        w.t("Delete everything", "Hapus semua"),
                        Weight::Plain,
                        cx,
                        self.hub.on(Act::Show(Overlay::DeleteAll)),
                    )
                    .test_support()
                    .text_color(look.stop),
                ),
            )
    }

    fn account(&self, cx: &Context<Self>) -> Div {
        let look = Look::of(cx);
        let state = self.hub.state(cx);
        let w = state.words();
        let words = match &state.account.session {
            Session::SignedIn { name } => format!("{} {name}.", w.t("Signed in as", "Masuk sebagai")),
            _ => w.t("Nobody is signed in.", "Belum ada yang masuk.").to_owned(),
        };
        let signed_in = state.account.signed_in();
        let version = env!("CARGO_PKG_VERSION");
        let button = if signed_in {
            parts::button(
                "sign-out",
                w.t("Sign out", "Keluar"),
                Weight::Plain,
                cx,
                self.hub.on(Act::Show(Overlay::SignOut)),
            )
            .test_support()
        } else {
            parts::button(
                "sign-in",
                w.t("Sign in", "Masuk"),
                Weight::Plain,
                cx,
                self.hub.on(Act::SignIn { device: false }),
            )
            .test_support()
        };
        group(w.t("Account and app", "Akun dan aplikasi"), cx)
            .child(row(words, None, cx).child(button))
            .child(
                row(
                    format!("BlanceAI {version}"),
                    Some(w.t(
                        "Sends nothing about you or how you use it.",
                        "Tidak mengirim apa pun tentang Anda atau cara Anda memakainya.",
                    )),
                    cx,
                )
                .child(parts::button(
                    "licences",
                    if self.licences {
                        w.t("Hide licences", "Sembunyikan lisensi")
                    } else {
                        w.t("Licences", "Lisensi")
                    },
                    Weight::Quiet,
                    cx,
                    cx.listener(|this, _, _, cx| {
                        this.licences = !this.licences;
                        cx.notify();
                    }),
                )),
            )
            .when(self.licences, |d| {
                d.child(div().pt(look.s(12.0)).flex().flex_col().gap(look.s(18.0)).children(LICENCES.map(|text| {
                    div()
                        .p(look.s(16.0))
                        .bg(look.code)
                        .text_size(look.s(size::SMALL))
                        .line_height(look.s(18.0))
                        .font_family(super::look::CODE_FACE)
                        .child(text)
                })))
            })
    }
}

const LICENCES: [&str; 2] = [
    include_str!("../../assets/fonts/FamiljenGrotesk-OFL.txt"),
    include_str!("../../assets/fonts/AtkinsonHyperlegibleMono-OFL.txt"),
];

fn group(name: &'static str, cx: &App) -> Div {
    let look = Look::of(cx);
    div().flex().flex_col().pt(look.s(34.0)).child(parts::section(name, cx))
}

fn choices(cx: &App) -> Div {
    div().flex().flex_wrap().gap(Look::of(cx).s(6.0))
}

fn row(name: impl Into<SharedString>, about: Option<&'static str>, cx: &App) -> Div {
    let look = Look::of(cx);
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(look.s(24.0))
        .min_h(look.s(56.0))
        .py(look.s(9.0))
        .border_b_1()
        .border_color(look.rule)
        .child(
            div()
                .flex_1()
                .min_w(look.s(150.0))
                .child(div().text_size(look.s(size::BODY)).child(name.into()))
                .children(about.map(|a| div().text_size(look.s(size::NOTE)).text_color(look.second).child(a))),
        )
}

/// Asks where to write, then lets the engine write.
pub fn export(hub: &Hub, conversation: Option<crate::model::ConversationId>, format: Export, name: &str, cx: &mut App) {
    let prompt = cx.prompt_for_new_path(&std::env::home_dir().unwrap_or_default(), Some(name));
    let hub = hub.clone();
    cx.spawn(async move |cx| {
        if let Ok(Ok(Some(to))) = prompt.await {
            cx.update(|cx| hub.act(Act::Export { conversation, as_: format, to }, cx));
        }
    })
    .detach();
}

/// Asks for the folder where the conversations will be.
pub fn move_history(hub: &Hub, cx: &mut App) {
    let prompt =
        cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: None });
    let hub = hub.clone();
    cx.spawn(async move |cx| {
        if let Ok(Ok(Some(mut paths))) = prompt.await
            && let Some(folder) = paths.pop()
        {
            cx.update(|cx| {
                let mut settings = hub.state(cx).settings.clone();
                settings.history = Some(folder);
                hub.act(Act::Set(settings), cx);
            });
        }
    })
    .detach();
}

impl Render for SettingsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let w = self.hub.state(cx).words();
        div().id("settings").size_full().overflow_y_scroll().child(
            div()
                .flex()
                .flex_col()
                .max_w(look.s(860.0))
                .px(look.s(32.0))
                .pt(look.s(30.0))
                .pb(look.s(60.0))
                .child(parts::page_title(w.t("Settings", "Pengaturan"), "", cx).test_support())
                .child(self.general(cx))
                .child(self.quick(cx))
                .child(self.models(cx))
                .child(self.presets(cx))
                .child(self.data(cx))
                .child(self.account(cx)),
        )
    }
}
