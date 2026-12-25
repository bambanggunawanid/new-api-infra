use std::cell::Cell;
use std::rc::Rc;

use blance_money::text::rupiah;
use blance_shapes::KeyState;
use blance_tiles::{Fill, LabelRule, Place, Slot, Way};
use gpui_kit::{
    App, Context, Entity, FocusHandle, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Pixels,
    Render, Role, ScrollStrategy, SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _,
    UniformListScrollHandle, Window, canvas, div, prelude::FluentBuilder as _, px, uniform_list,
};

use super::icons::Icon;
use super::look::{Look, TITLE_FACE, size};
use super::mark::brand;
use super::store::Hub;
use super::window::{
    ListActions, ListDown, ListFirst, ListLast, ListOpen, ListPageDown, ListPageUp, ListTab, ListTabBack, ListUp,
};
use super::{parts, tiles};
use crate::model::{Act, Conversation, ConversationId, Overlay, Phase, View, draw, moment, palette::keys};

/// Width of the left column at the normal text size.
pub const WIDTH: f32 = 264.0;

/// The left column: where to go, the conversations, and at its foot what is left.
pub struct Side {
    hub: Hub,
    /// The list, for F6.
    pub list: FocusHandle,
    scroll: UniformListScrollHandle,
    shows: Option<ConversationId>,
    /// The conversation the arrow keys stand on, while the list has the keyboard.
    at: Option<ConversationId>,
    /// The whole rows that fit, as the last frame found out.
    room: Rc<Cell<f32>>,
}

/// The name of the list for its shortcuts.
pub const KEYS: &str = "Conversations";
const ROW: f32 = 52.0;

impl Side {
    /// The column of the main window.
    pub fn new(hub: Hub, cx: &mut Context<Self>) -> Self {
        cx.observe(&hub.0, |this, hub, cx| {
            let state = &hub.read(cx).state;
            if state.open != this.shows {
                this.shows.clone_from(&state.open);
                // Opened with the keyboard or from the search it may lie outside the part that is seen.
                if let Some(at) = state.listed().iter().position(|c| Some(&c.id) == state.open.as_ref()) {
                    this.scroll.scroll_to_item(at, ScrollStrategy::Nearest);
                }
            }
            cx.notify();
        })
        .detach();
        Self {
            hub,
            list: cx.focus_handle().tab_stop(true),
            scroll: UniformListScrollHandle::new(),
            shows: None,
            at: None,
            room: Rc::default(),
        }
    }

    /// Moves the keyboard inside the list. `false`: it stands at the end already.
    fn step(&mut self, by: isize, cx: &mut Context<Self>) -> bool {
        let state = self.hub.state(cx);
        let listed = state.listed();
        let place = |id: &Option<ConversationId>| listed.iter().position(|c| Some(&c.id) == id.as_ref());
        let last = listed.len().saturating_sub(1);
        // The first step only shows where the keyboard is: on the conversation that is open, or on the first.
        let next = match place(&self.at) {
            Some(at) => at.saturating_add_signed(by).min(last),
            None if by == isize::MAX => last,
            None => place(&state.open).filter(|_| by != isize::MIN).unwrap_or(0),
        };
        let id = listed.get(next).map(|c| c.id.clone());
        let moved = id != self.at;
        self.at = id;
        if moved {
            self.scroll.scroll_to_item(next, ScrollStrategy::Nearest);
            cx.notify();
        }
        moved
    }

    fn open(&mut self, cx: &mut Context<Self>) {
        match self.at.clone() {
            Some(id) => self.hub.act(Act::Open(id), cx),
            None => {
                self.step(0, cx);
            }
        }
    }

    fn actions(&mut self, cx: &mut Context<Self>) {
        let id = self.at.clone().or_else(|| self.hub.state(cx).open.clone());
        if let Some(id) = id {
            // The menu opens beside the row.
            self.hub.0.update(cx, |store, _| store.pointer = store.anchors.get("row").map(|b| b.center()));
            self.hub.act(Act::Show(Overlay::Actions(id)), cx);
        }
    }

    fn go(
        &self,
        icon: Icon,
        words: &'static str,
        on: bool,
        hint: Option<&'static str>,
        act: Act,
        cx: &App,
    ) -> impl IntoElement {
        let look = Look::of(cx);
        parts::press(SharedString::from(format!("go-{words}")), words, cx, self.hub.on(act))
            .test_support()
            .aria_selected(on)
            .flex()
            .items_center()
            .gap(look.s(11.0))
            .h(look.s(33.0))
            .px(look.s(20.0))
            .text_size(look.s(size::BODY))
            .text_color(look.ink)
            .when(on, |d| d.bg(look.slab).font_weight(FontWeight::SEMIBOLD))
            .when(!on, |d| d.hover(move |s| s.bg(look.slab.opacity(0.5))))
            .child(icon.small(if on { look.ink } else { look.second }, cx))
            .child(div().flex_1().child(words))
            .children(hint.map(|h| parts::keys(h, cx)))
    }

    fn row(&self, c: &Conversation, number: usize, count: usize, line: bool, cx: &App) -> impl IntoElement + use<> {
        let look = Look::of(cx);
        let state = self.hub.state(cx);
        let w = state.words();
        let on = state.view == View::Chat && state.open.as_ref() == Some(&c.id);
        let here = self.at.as_ref() == Some(&c.id);
        let running = c.messages().iter().rev().filter_map(|m| m.answer()).find(|a| a.is_running());
        let writes = running.is_some();
        let when = if let Some(answer) = running {
            // The same words as under the answer.
            SharedString::from(match answer.phase {
                Phase::Asked | Phase::Waiting => w.t("Waiting", "Menunggu"),
                _ => w.t("Writing", "Menulis"),
            })
        } else {
            moment(c.changed_at, state.now, &state.account.zone, w.0).into()
        };
        let cost = c.cost.is_positive().then(|| rupiah(c.cost));
        let name = format!("{}, {when}, {}", c.title, cost.clone().unwrap_or_default());
        let (hub, id) = (self.hub.clone(), c.id.clone());
        let menu = move |event: &gpui_kit::MouseDownEvent, _: &mut Window, cx: &mut App| {
            let at = event.position;
            hub.0.update(cx, |store, _| store.pointer = Some(at));
            hub.act(Act::Show(Overlay::Actions(id.clone())), cx);
        };
        parts::press(("conversation", number), name, cx, self.hub.on(Act::Open(c.id.clone())))
            .test_support()
            // The list as a whole is one stop for Tab; its keys move from row to row.
            .tab_stop(false)
            .when(here, gpui_kit::StatefulInteractiveElement::aria_active_descendant)
            .role(Role::ListItem)
            .aria_selected(on)
            .aria_position_in_set(number + 1)
            .aria_size_of_set(count)
            .on_mouse_down(gpui_kit::MouseButton::Right, menu)
            .relative()
            .w_full()
            .h(look.s(ROW))
            .flex()
            .flex_col()
            .justify_center()
            .px(look.s(20.0))
            .gap(look.s(1.0))
            .when(line, |d| {
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .left(look.s(20.0))
                        .right(look.s(20.0))
                        .h(px(1.0))
                        .bg(look.edge.opacity(0.5)),
                )
            })
            .when(on, |d| d.bg(look.slab))
            .when(!on, |d| d.hover(move |s| s.bg(look.slab.opacity(0.5))))
            .when(here, |d| {
                d.child(
                    div().absolute().inset_0().border_2().border_color(look.ink).child(parts::anchor("row", &self.hub)),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(look.s(7.0))
                    .text_size(look.s(size::BODY))
                    .line_height(look.s(20.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(if on { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                            .child(SharedString::from(c.title.clone())),
                    )
                    .when(c.pinned, |d| d.child(Icon::Pin.draw(look.s(11.0), look.second))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(look.s(6.0))
                    .text_size(look.s(size::SMALL))
                    .line_height(look.s(17.0))
                    .text_color(look.second)
                    // Held money is the sign of an answer that is being written: that is what happens at this moment.
                    .when(writes, |d| {
                        let dim = self.hub.0.read(cx).blink;
                        d.text_color(look.ink).child(tiles::blinking_icon(Fill::Held, look.s(12.0), dim, cx))
                    })
                    .child(div().flex_1().child(when))
                    .children(cost),
            )
    }

    /// Only the lines that can be seen are made, so five thousand conversations cost as much as ten.
    fn list(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement + use<> {
        let look = Look::of(cx);
        let state = self.hub.state(cx);
        let w = state.words();
        let listed = state.listed();
        // The line between pinned and other conversations belongs to the first of the others.
        let split = listed.iter().position(|c| !c.pinned).filter(|at| *at > 0);
        let ids: Vec<ConversationId> = listed.into_iter().map(|c| c.id.clone()).collect();
        let (count, empty) = (ids.len(), ids.is_empty());
        let me = cx.entity();
        let rows = uniform_list("lines", count, move |range, _, cx| {
            let side = me.read(cx);
            let state = side.hub.state(cx);
            let lines = range.filter_map(|n| Some((n, state.conversations.get(ids.get(n)?)?)));
            lines.map(|(n, c)| side.row(c, n, count, Some(n) == split, cx)).collect()
        });
        let row = look.s(ROW).as_f32();
        // Whole rows only, so that nothing is cut through at the foot. What is left stays wall.
        let (room, asked) = (self.room.clone(), cx.entity());
        let measure = canvas(
            move |bounds: gpui_kit::Bounds<Pixels>, _, cx| {
                let fits = (bounds.size.height.as_f32() / row).floor() * row;
                if (fits - room.get()).abs() > 0.5 {
                    room.set(fits);
                    // Found out while this frame is made; the next one has it right.
                    cx.defer(move |cx| asked.update(cx, |_, cx| cx.notify()));
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .inset_0();
        let high = self.room.get();
        #[expect(clippy::cast_precision_loss, reason = "a height on the screen")]
        let more = count as f32 * row > high + 1.0;
        let scrolled = self.scroll.0.borrow().base_handle.offset().y;
        #[expect(clippy::cast_precision_loss, reason = "a height on the screen")]
        let below = more && -scrolled.as_f32() + high < count as f32 * row - 1.0;
        let lost = self.at.is_none() && self.list.is_focused(window);
        div()
            .id("conversations")
            .role(Role::List)
            .aria_label(w.t("Conversations", "Percakapan"))
            .test_support()
            .key_context(KEYS)
            .track_focus(&self.list)
            .on_action(cx.listener(|this, _: &ListDown, _, cx| {
                this.step(1, cx);
            }))
            .on_action(cx.listener(|this, _: &ListUp, _, cx| {
                this.step(-1, cx);
            }))
            .on_action(cx.listener(|this, _: &ListPageDown, _, cx| {
                this.step(8, cx);
            }))
            .on_action(cx.listener(|this, _: &ListPageUp, _, cx| {
                this.step(-8, cx);
            }))
            .on_action(cx.listener(|this, _: &ListFirst, _, cx| {
                this.step(isize::MIN, cx);
            }))
            .on_action(cx.listener(|this, _: &ListLast, _, cx| {
                this.step(isize::MAX, cx);
            }))
            .on_action(cx.listener(|this, _: &ListTab, _, cx| {
                if !this.step(1, cx) {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &ListTabBack, _, cx| {
                if this.at.is_none() || !this.step(-1, cx) {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &ListOpen, _, cx| this.open(cx)))
            .on_action(cx.listener(|this, _: &ListActions, _, cx| this.actions(cx)))
            .relative()
            .flex_1()
            .min_h_0()
            .mb(look.s(12.0))
            .child(measure)
            .when(!empty, |d| {
                d.child(div().h(px(high)).w_full().child(rows.track_scroll(&self.scroll).size_full())).when(
                    below,
                    |d| {
                        // The list goes on: its last row fades into the wall.
                        let fade = gpui_kit::linear_gradient(
                            180.0,
                            gpui_kit::linear_color_stop(look.wall.opacity(0.0), 0.0),
                            gpui_kit::linear_color_stop(look.wall, 1.0),
                        );
                        let tall = look.s(11.0);
                        d.child(div().absolute().left_0().right_0().top(px(high) - tall).h(tall).bg(fade))
                    },
                )
            })
            .when(lost, |d| d.child(div().absolute().inset_0().border_2().border_color(look.ink)))
            .when(empty && state.ready, |d| {
                d.child(
                    div().px(look.s(20.0)).py(look.s(8.0)).text_size(look.s(size::NOTE)).text_color(look.second).child(
                        w.t("Your conversations stay on this computer.", "Percakapan Anda tetap di komputer ini."),
                    ),
                )
            })
    }

    /// The foot: the same floor as on Home, small, with the balance and what the key of this app may still spend.
    fn credit(&self, width: f32, cx: &App) -> Option<impl IntoElement + use<>> {
        let look = Look::of(cx);
        let state = self.hub.state(cx);
        let w = state.words();
        let balance = state.account.balance?;
        let blink = self.hub.0.read(cx).blink;
        let floor = state.account.floor.as_ref().map(|floor| {
            let drawn = draw(floor, &state.account.zone);
            let place = Place {
                way: Way::Columns,
                across: 4,
                max_tiles: 96,
                min_along: 14,
                door: (14, 4),
                labels: LabelRule::Beside { letter: 1.0, air: 1.0 },
                lang: w.0,
            };
            blance_tiles::Floor::lay(&drawn.account, &place)
        });
        let left = rupiah(balance.balance_idr_micro);
        let ends = floor.as_ref().and_then(|f| match f.forecast {
            blance_tiles::Forecast::Until(day) => Some(format!("{} {}", w.t("left, to", "sampai"), day.date(w.0))),
            _ => None,
        });
        let ends = ends.unwrap_or_else(|| w.t("left", "tersisa").to_owned());
        let key = state.spending_key().map(|key| {
            let stopped =
                matches!(key.state, KeyState::AtCap | KeyState::Paused | KeyState::Expired | KeyState::Blocked);
            let words = if stopped {
                w.key_state(key.state).to_owned()
            } else {
                format!("{} {}", rupiah(key.left_idr_micro), w.t("to its cap", "sampai batasnya"))
            };
            #[expect(clippy::cast_precision_loss, reason = "a part of a line on the screen")]
            let used = (key.spent_idr_micro.get() as f32 / key.cap_idr_micro.get().max(1) as f32).clamp(0.0, 1.0);
            let wide = width - 40.0 * look.scale;
            div()
                .id("cap")
                .role(Role::Meter)
                .aria_label(SharedString::from(format!("{}: {words}", key.name)))
                .aria_numeric_value(f64::from((used * 100.0).round()))
                .aria_min_numeric_value(0.0)
                .aria_max_numeric_value(100.0)
                .test_support()
                .flex()
                .flex_col()
                .gap(look.s(5.0))
                .child(cap_line(Fill::Key(Slot(key.tile)), used, wide, cx))
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .gap(look.s(8.0))
                        .text_size(look.s(size::SMALL))
                        .line_height(look.s(17.0))
                        .text_color(if stopped { look.stop } else { look.second })
                        .child(
                            div()
                                .id("cap-name")
                                .min_w_0()
                                .truncate()
                                .tooltip({
                                    let name = SharedString::from(key.name.clone());
                                    move |window, cx| parts::hint(name.clone(), window, cx)
                                })
                                .child(parts::middle(&key.name, 17)),
                        )
                        .child(div().flex_none().child(words)),
                )
        });
        Some(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .children(floor.map(|f| tiles::floor(std::rc::Rc::new(f), px(width), false, blink, cx)))
                .child(
                    parts::press(
                        "balance",
                        format!("{} {left}, {ends}", w.t("Balance", "Saldo")),
                        cx,
                        self.hub.on(Act::Go(View::Home)),
                    )
                    .test_support()
                    .flex()
                    .items_baseline()
                    .gap(look.s(7.0))
                    .px(look.s(20.0))
                    .pt(look.s(12.0))
                    .pb(look.s(10.0))
                    .child(
                        div()
                            .text_size(look.s(size::TITLE))
                            .line_height(look.s(28.0))
                            .font_family(TITLE_FACE)
                            .font_weight(FontWeight::BOLD)
                            .child(left),
                    )
                    .child(div().text_size(look.s(size::SMALL)).text_color(look.second).child(ends)),
                )
                .children(key.map(|key| div().px(look.s(20.0)).pb(look.s(16.0)).child(key))),
        )
    }
}

/// The cap of a key as one line of its tiles up to what it spent, then an empty course, then the cap as a post.
fn cap_line(fill: Fill, used: f32, width: f32, cx: &App) -> impl IntoElement + use<> {
    let look = Look::of(cx);
    let tile = look.s(6.0).as_f32();
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a small count of tiles")]
    let columns = ((width - 4.0) / tile / 2.0).floor().max(4.0) as u32 * 2;
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a small count of tiles")]
    let spent = (used * columns as f32).round() as u32;
    // Something spent is never drawn as nothing.
    let spent = if used > 0.0 { spent.max(1) } else { 0 };
    div()
        .flex()
        .items_center()
        .child(tiles::field(fill, spent, 2, px(tile), cx))
        .child(tiles::field(Fill::Empty, columns - spent.min(columns), 2, px(tile), cx))
        .child(div().ml(px(2.0)).w(px(3.0)).h(px(tile * 2.0 + 6.0)).bg(look.ink))
}

impl Render for Side {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        if !self.list.contains_focused(window, cx) {
            self.at = None;
        }
        let state = self.hub.state(cx);
        let w = state.words();
        let view = state.view;
        let fresh = view == View::Chat && state.open.is_none();
        let update = state.account.update.clone();
        let width = look.s(WIDTH);
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(look.wall)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(look.s(9.0))
                    .px(look.s(20.0))
                    .h(look.s(58.0))
                    .child(brand(look.s(24.0), cx))
                    .child(
                        div()
                            .text_size(look.s(size::HEAD))
                            .font_family(TITLE_FACE)
                            .font_weight(FontWeight::BOLD)
                            .child("BlanceAI"),
                    ),
            )
            .child(self.go(
                Icon::Plus,
                w.t("New conversation", "Percakapan baru"),
                fresh,
                Some(keys("Ctrl N", "Cmd N")),
                Act::New,
                cx,
            ))
            .child(self.go(
                Icon::Search,
                w.t("Search", "Cari"),
                false,
                Some(keys("Ctrl K", "Cmd K")),
                Act::Show(Overlay::Palette),
                cx,
            ))
            .child(self.go(Icon::Home, w.t("Home", "Beranda"), view == View::Home, None, Act::Go(View::Home), cx))
            .child(self.go(Icon::Key, w.t("Keys", "Kunci"), view == View::Keys, None, Act::Go(View::Keys), cx))
            .child(self.go(
                Icon::Settings,
                w.t("Settings", "Pengaturan"),
                view == View::Settings,
                None,
                Act::Go(View::Settings),
                cx,
            ))
            .child(div().flex_none().h(look.s(18.0)))
            .child(self.list(window, cx))
            .children(update.map(|u| {
                let words = format!("{} {} {}", w.t("Version", "Versi"), u.latest, w.t("is here", "sudah ada"));
                div()
                    .px(look.s(20.0))
                    .py(look.s(9.0))
                    .flex()
                    .justify_between()
                    .text_size(look.s(size::NOTE))
                    .child(words)
                    .child(parts::button(
                        "update",
                        w.t("Get it", "Ambil"),
                        parts::Weight::Quiet,
                        cx,
                        self.hub.on(Act::OpenLink(u.page)),
                    ))
            }))
            .children(self.credit(width.as_f32(), cx))
    }
}

/// The column as a view that is only drawn again when something in it changed. The toolkit forgets the names of what it
/// draws from memory, so for a screen reader it is drawn each time.
pub fn cached(side: &Entity<Side>, width: gpui_kit::Pixels, window: &gpui_kit::Window) -> gpui_kit::AnyElement {
    if window.is_a11y_active() {
        div().w(width).h_full().flex_none().child(side.clone()).into_any_element()
    } else {
        let style = gpui_kit::StyleRefinement::default().w(width).h_full().flex_none();
        side.clone().cached(style).into_any_element()
    }
}
