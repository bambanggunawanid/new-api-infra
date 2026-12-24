use gpui_kit::{
    AnyElement, App, InteractiveElement as _, IntoElement, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, div, prelude::FluentBuilder as _,
};

use super::icons::Icon;
use super::look::{CODE_FACE, Look, size};
use super::parts::{self, Weight};
use super::store::Hub;
use crate::model::{Act, Notice, View};

/// Notices that stay until they are put away: lines above the page, so that they never cover what is being read.
pub fn lasting(hub: &Hub, cx: &App) -> Vec<AnyElement> {
    let state = hub.state(cx);
    // Home says how much is left in its largest letters.
    let said = |n: &Notice| state.view == View::Home && matches!(n, Notice::LowBalance { .. });
    let all: Vec<_> = state.notices.iter().filter(|n| !n.1.is_brief() && !said(&n.1)).collect();
    let (deleted, all): (Vec<_>, Vec<_>) = all.into_iter().partition(|n| matches!(n.1, Notice::Deleted { .. }));
    // A secret is shown once and never again, so nothing may hide it.
    let (secrets, others): (Vec<_>, Vec<_>) = all.into_iter().partition(|n| matches!(n.1, Notice::KeySecret { .. }));
    let more = others.len().saturating_sub(3);
    // The newest three of the others; more would push the page away.
    let mut out: Vec<AnyElement> =
        secrets.into_iter().chain(others.into_iter().skip(more)).map(|(n, notice)| line(*n, notice, hub, cx)).collect();
    match deleted[..] {
        [] => {}
        [(n, one)] => out.push(line(*n, one, hub, cx)),
        _ => out.push(all_deleted(&deleted, hub, cx)),
    }
    out
}

/// Several conversations were deleted one after the other: one line, and one button that brings all of them back.
fn all_deleted(deleted: &[&(u64, Notice)], hub: &Hub, cx: &App) -> AnyElement {
    let look = Look::of(cx);
    let w = hub.state(cx).words();
    let words =
        SharedString::from(format!("{} {}", deleted.len(), w.t("conversations are deleted.", "percakapan dihapus.")));
    let away: Vec<Act> = deleted.iter().map(|n| Act::Dismiss(n.1.clone())).collect();
    let hub_away = hub.clone();
    div()
        .id("notices-deleted")
        .role(Role::Status)
        .aria_label(words.clone())
        .test_support()
        .flex()
        .flex_none()
        .items_center()
        .gap(look.s(18.0))
        .pl(look.s(28.0))
        .pr(look.s(18.0))
        .py(look.s(10.0))
        .bg(look.band)
        .text_color(look.on_band)
        .child(words)
        .child(
            parts::button("undo-all", w.t("Undo", "Batalkan"), Weight::Quiet, cx, hub.on(Act::UndoAll))
                .test_support()
                .text_color(look.on_band)
                .border_color(look.on_band),
        )
        .child(div().flex_1())
        .child(
            parts::press("dismiss-deleted", w.t("Put away", "Singkirkan"), cx, move |_, _, cx| {
                away.iter().for_each(|act| hub_away.act(act.clone(), cx));
            })
            .flex()
            .items_center()
            .justify_center()
            .size(look.s(24.0))
            .hover(|s| s.opacity(0.7))
            .child(Icon::Close.draw(look.s(12.0), look.on_band)),
        )
        .into_any_element()
}

/// A notice that goes by itself after a moment, small and at the edge.
pub fn brief(hub: &Hub, cx: &App) -> Option<impl IntoElement + use<>> {
    let look = Look::of(cx);
    let state = hub.state(cx);
    let (_, notice) = state.notices.iter().rfind(|n| n.1.is_brief())?;
    let words = state.words().notice(notice);
    Some(
        div()
            .id("brief")
            .role(Role::Status)
            .aria_label(SharedString::from(words.clone()))
            .test_support()
            .absolute()
            .top(look.s(68.0))
            .right(look.s(18.0))
            .max_w(look.s(420.0))
            .px(look.s(14.0))
            .py(look.s(9.0))
            .bg(look.band)
            .text_color(look.on_band)
            .text_size(look.s(size::BODY))
            .line_height(look.s(20.0))
            .child(words),
    )
}

fn line(number: u64, notice: &Notice, hub: &Hub, cx: &App) -> AnyElement {
    let look = Look::of(cx);
    let w = hub.state(cx).words();
    let words = w.notice(notice);
    let act: Option<(&'static str, Act)> = match notice {
        Notice::Deleted { conversation, .. } => Some((w.t("Undo", "Batalkan"), Act::Undo(conversation.clone()))),
        Notice::LowBalance { .. } => Some((w.t("Add credit", "Tambah saldo"), Act::AddCredit)),
        Notice::CapReached { .. } => Some((w.t("Change the cap", "Ubah batasnya"), Act::Go(View::Keys))),
        Notice::InBrowser { page } => Some((w.t("Open the page", "Buka halamannya"), Act::OpenLink(page.clone()))),
        Notice::KeySecret { secret, .. } => {
            Some((w.t("Copy the key", "Salin kuncinya"), Act::CopySecret(secret.clone())))
        }
        _ => None,
    };
    let report = match notice {
        Notice::Crashed { report } => Some(report.clone()),
        _ => None,
    };
    let secret = match notice {
        Notice::KeySecret { secret, .. } => Some(secret.clone()),
        _ => None,
    };
    let id = usize::try_from(number).unwrap_or(0);
    div()
        .id(("notice", id))
        .role(Role::Status)
        .aria_label(SharedString::from(words.clone()))
        .test_support()
        .flex()
        .flex_none()
        .items_center()
        .gap(look.s(12.0))
        .pl(look.s(28.0))
        .pr(look.s(18.0))
        .py(look.s(10.0))
        .bg(look.band)
        .text_color(look.on_band)
        .border_b_1()
        .border_color(look.on_band.opacity(0.25))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x(look.s(18.0))
                .gap_y(look.s(5.0))
                .child(div().text_size(look.s(size::BODY)).line_height(look.s(21.0)).child(words))
                .children(
                    secret.map(|s| {
                        div().font_family(CODE_FACE).text_size(look.s(size::NOTE)).child(s.expose().to_owned())
                    }),
                )
                .children(act.map(|(words, act)| {
                    parts::button(("notice-act", id), words, Weight::Quiet, cx, hub.on(act))
                        .test_support()
                        .text_color(look.on_band)
                        .border_color(look.on_band)
                }))
                .when_some(report, |d, report| {
                    d.child(
                        parts::button(
                            ("notice-act", id),
                            w.t("Show the report", "Tampilkan laporan"),
                            Weight::Quiet,
                            cx,
                            move |_, _, cx| {
                                cx.reveal_path(std::path::Path::new(&report));
                            },
                        )
                        .text_color(look.on_band)
                        .border_color(look.on_band),
                    )
                }),
        )
        .child(
            parts::press(("dismiss", id), w.t("Put away", "Singkirkan"), cx, hub.on(Act::Dismiss(notice.clone())))
                .test_support()
                .flex()
                .items_center()
                .justify_center()
                .size(look.s(24.0))
                .hover(|s| s.opacity(0.7))
                .child(Icon::Close.draw(look.s(12.0), look.on_band)),
        )
        .into_any_element()
}
