//! The text of a conversation: questions, answers and what they cost, as rows of a list. Only rows that can be seen are
//! made and laid out, and an answer is many rows, so a long one costs no more than what is in the window.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use gpui_kit::base::text::{RangeHighlight, TextViewState};
use gpui_kit::component::message_scroller::{MessageScroller, MessageScrollerState};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Role, StatefulInteractiveElement as _, StyleRefinement, Styled as _, TestSupportExt as _, Window, div,
    prelude::FluentBuilder as _,
};

use super::look::Look;
use super::store::{Hub, Signal};
use super::{answer, question, reading};
use crate::model::{Conversation, ConversationId, Message, MessageId, Pages, Place, Said, State, find_all, title_from};

/// The widest that code, a table, a receipt and the field become. Words keep to less.
pub const COLUMN: f32 = 720.0;
/// The air at both sides of the column.
pub const SIDE: f32 = 32.0;
/// Parts that are kept ready beside those in sight.
const READY: usize = 60;

/// What a row shows.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Shows {
    Question,
    /// This part of an answer.
    Part(usize),
    /// The end of an answer: what went wrong, and what it cost.
    End,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Row {
    message: MessageId,
    /// The number of the message in the branch that is shown.
    number: usize,
    shows: Shows,
}

/// A part of an answer as the window keeps it.
struct Body {
    view: Entity<TextViewState>,
    /// The Markdown the view has.
    source: String,
    /// The length of the answer when the source was made. A part that is finished does not change any more.
    length: usize,
    marked: Option<Marked>,
    used: u64,
}

/// What Find has coloured in a part.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Marked {
    words: String,
    /// The hit that Find stands on, counted in this part.
    here: Option<usize>,
    /// Bytes of the text as it is shown.
    shown: usize,
}

/// The rows of the main window, or of the quick window with its last question.
pub struct Reader {
    hub: Hub,
    quick: bool,
    pub scroller: Entity<MessageScrollerState>,
    shown: Option<ConversationId>,
    rows: Vec<Row>,
    pages: HashMap<MessageId, Pages>,
    bodies: HashMap<(MessageId, usize), Body>,
    /// Long questions that the customer wants to see whole.
    whole: HashSet<MessageId>,
    turn: u64,
    /// The highest row that each answer had in the last frame, and in the one that is made now.
    articles: HashMap<usize, usize>,
    in_frame: HashMap<usize, usize>,
    /// The row at the upper edge.
    top: usize,
    /// The first question has left the window at the top.
    pub past_first: bool,
}

impl Reader {
    /// Rows that follow the state.
    pub fn new(hub: Hub, quick: bool, cx: &mut Context<Self>) -> Self {
        let scroller = cx.new(|cx| MessageScrollerState::new(0, cx));
        cx.observe(&scroller, |_, _, cx| cx.notify()).detach();
        cx.observe(&hub.0, |this, _, cx| this.follow(cx)).detach();
        cx.subscribe(&hub.0, |this, _, signal: &Signal, cx| match signal {
            Signal::Grew { conversation, .. } if this.shown.as_ref() == Some(conversation) => this.follow(cx),
            Signal::Reveal if !this.quick => this.reveal(cx),
            _ => {}
        })
        .detach();
        let mut this = Self {
            hub,
            quick,
            scroller,
            shown: None,
            rows: Vec::new(),
            pages: HashMap::new(),
            bodies: HashMap::new(),
            whole: HashSet::new(),
            turn: 0,
            articles: HashMap::new(),
            in_frame: HashMap::new(),
            top: 0,
            past_first: false,
        };
        this.follow(cx);
        this
    }

    fn conversation<'a>(&self, state: &'a State) -> Option<&'a Conversation> {
        if self.quick { state.target(&Place::Quick) } else { state.current() }
    }

    /// Makes the rows what the state says they are.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let state = self.hub.state(cx);
        let conversation = self.conversation(state);
        let id = conversation.map(|c| c.id.clone());
        let mut path: Vec<&Message> = conversation.map(Conversation::path).unwrap_or_default();
        if self.quick {
            // The quick window shows one question and its answer; the rest is in the app.
            let last = path.iter().rposition(|m| m.answer().is_none()).unwrap_or(0);
            path.drain(..last);
        }
        let mut rows = Vec::with_capacity(path.len() * 3);
        for (number, m) in path.iter().enumerate() {
            // The only question of the quick window is its first.
            let number = if self.quick { 0 } else { number };
            let row = |shows| Row { message: m.id.clone(), number, shows };
            match &m.said {
                Said::Question { .. } => rows.push(row(Shows::Question)),
                Said::Answer(a) => {
                    let pages = self.pages.entry(m.id.clone()).or_default();
                    pages.follow(a.text());
                    rows.extend((0..pages.len()).map(|n| row(Shows::Part(n))));
                    rows.push(row(Shows::End));
                }
            }
        }
        if id != self.shown {
            self.shown = id;
            self.bodies.clear();
            self.whole.clear();
            self.past_first = false;
            self.scroller.update(cx, |s, cx| s.reset(rows.len(), cx));
        } else if rows != self.rows {
            let same = self.rows.iter().zip(&rows).take_while(|(a, b)| a == b).count();
            let most = self.rows.len().min(rows.len()) - same;
            let end = self.rows.iter().rev().zip(rows.iter().rev()).take(most).take_while(|(a, b)| a == b).count();
            let (old, new) = (same..self.rows.len() - end, rows.len() - end - same);
            // The customer has just asked something: the end is where the answer will be.
            let is_end = |r: &&Row| r.shows == Shows::End;
            let asked = rows.iter().rfind(is_end) != self.rows.iter().rfind(is_end);
            self.scroller.update(cx, |s, cx| {
                s.splice(old, new, cx);
                if asked {
                    s.scroll_to_end(cx);
                }
            });
        }
        if rows != self.rows {
            self.pages.retain(|m, _| rows.iter().any(|r| r.message == *m));
            self.bodies.retain(|(m, n), _| self.pages.get(m).is_some_and(|p| *n < p.len()));
            self.rows = rows;
        }
        self.refresh(cx);
        cx.notify();
    }

    /// Gives the views that exist what their parts have gained.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let state = self.hub.state(cx);
        let Some(conversation) = self.conversation(state) else { return };
        let mut news = Vec::new();
        for ((message, n), body) in &mut self.bodies {
            let (Some(answer), Some(pages)) = (conversation.answer(message), self.pages.get(message)) else { continue };
            if body.length != answer.text().len() {
                body.length = answer.text().len();
                let source = pages.source(answer.text(), *n);
                if source != body.source {
                    news.push((body.view.clone(), source.clone()));
                    body.source = source;
                }
            }
        }
        for (view, source) in news {
            // What only grew is read on from where it was; the view finds that out itself.
            view.update(cx, |v, cx| v.set_text(&source, cx));
        }
    }

    /// The view of a part, made when it is needed for the first time.
    fn body(&mut self, message: &MessageId, n: usize, cx: &mut Context<Self>) -> Option<Entity<TextViewState>> {
        self.turn += 1;
        let key = (message.clone(), n);
        if let Some(body) = self.bodies.get_mut(&key) {
            body.used = self.turn;
            return Some(body.view.clone());
        }
        let state = self.hub.state(cx);
        let answer = self.conversation(state)?.answer(message)?;
        let (source, length) = (self.pages.get(message)?.source(answer.text(), n), answer.text().len());
        let view = cx.new(|cx| TextViewState::markdown(&source, cx));
        self.bodies.insert(key, Body { view: view.clone(), source, length, marked: None, used: self.turn });
        if self.bodies.len() > READY * 2 {
            let mut turns: Vec<u64> = self.bodies.values().map(|b| b.used).collect();
            turns.sort_unstable();
            let old = turns.get(turns.len() - READY).copied().unwrap_or(0);
            self.bodies.retain(|_, b| b.used >= old);
        }
        Some(view)
    }

    /// Where the hits of an answer lie: the part, and the number inside it.
    fn hit_in(
        &self,
        conversation: &Conversation,
        message: &MessageId,
        words: &str,
        nth: usize,
    ) -> Option<(usize, usize)> {
        let text = conversation.answer(message)?.text();
        let pages = self.pages.get(message)?;
        let hits = find_all(text, words);
        let part = pages.holding(hits.get(nth)?.start);
        let from = pages.get(part)?.at.start;
        Some((part, nth - hits.partition_point(|h| h.start < from)))
    }

    /// Moves to the hit that Find stands on.
    fn reveal(&mut self, cx: &mut Context<Self>) {
        let state = self.hub.state(cx);
        let Some((words, hit)) =
            state.finding.as_ref().and_then(|f| Some((f.words.clone(), f.hits.get(f.at)?.clone())))
        else {
            return;
        };
        let inside = self.conversation(state).and_then(|c| self.hit_in(c, &hit.message, &words, hit.nth));
        let shows = inside.map_or(Shows::Question, |(part, _)| Shows::Part(part));
        if let Some(row) = self.rows.iter().position(|r| r.message == hit.message && r.shows == shows) {
            self.scroller.update(cx, |s, cx| {
                s.scroll_to_item(row, cx);
            });
        }
        if let Some((part, nth)) = inside
            && let Some(view) = self.body(&hit.message, part, cx)
        {
            view.update(cx, |view, cx| {
                let shown = view.rendered_text();
                // A hit may lie in signs that are not shown, such as the address of a link; then the row is enough.
                if let Some(range) = find_all(shown.as_str(), &words).get(nth).cloned() {
                    view.reveal_range(range, cx).ok();
                }
            });
        }
        cx.notify();
    }

    /// Colours the hits of Find in a part that is about to be drawn.
    fn mark(&mut self, message: &MessageId, n: usize, cx: &mut Context<Self>) {
        let look = Look::of(cx);
        let state = self.hub.state(cx);
        let finding = state.finding.as_ref().filter(|f| !self.quick && !f.words.trim().is_empty());
        let words = finding.map(|f| f.words.clone()).unwrap_or_default();
        let here = finding
            .and_then(|f| f.hits.get(f.at))
            .filter(|h| h.message == *message)
            .and_then(|h| self.hit_in(self.conversation(state)?, message, &words, h.nth))
            .filter(|(part, _)| *part == n)
            .map(|(_, nth)| nth);
        let Some(body) = self.bodies.get_mut(&(message.clone(), n)) else { return };
        if words.is_empty() && body.marked.is_none() {
            return;
        }
        let shown = body.view.read(cx).rendered_text();
        let now = Marked { words, here, shown: shown.as_str().len() };
        if body.marked.as_ref() == Some(&now) {
            return;
        }
        let ranges: Vec<Range<usize>> = find_all(shown.as_str(), &now.words);
        body.marked = Some(now).filter(|m| !m.words.is_empty());
        body.view.update(cx, |view, cx| {
            let marks = ranges.into_iter().enumerate().map(|(n, range)| {
                let here = here == Some(n);
                let mark = RangeHighlight::new(range, if here { look.ink } else { look.select });
                if here { mark.with_foreground(look.slab) } else { mark }
            });
            view.set_range_highlights(marks.collect::<Vec<_>>(), cx).ok();
        });
    }

    fn row(&mut self, index: usize, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.rows.get(index).cloned() else { return div().into_any_element() };
        let view = match row.shows {
            Shows::Part(n) => {
                let view = self.body(&row.message, n, cx);
                self.mark(&row.message, n, cx);
                view
            }
            _ => None,
        };
        let look = Look::of(cx);
        let last = index + 1 == self.rows.len();
        let pane =
            if self.quick { window.viewport_size().width.as_f32() } else { super::window::pane_width(window, &look) };
        let wide = pane >= look.s(COLUMN - 40.0).as_f32();
        let side = if self.quick { 16.0 } else { SIDE };
        // One article for a screen reader, however many rows an answer has: it stands behind the highest one in sight, as
        // the last frame had it. The rows themselves keep their names, because the toolkit remembers under them how far
        // code is scrolled.
        let mut article = false;
        if row.shows != Shows::Question {
            article = self.articles.get(&row.number) == Some(&index);
            // While the end is followed, the toolkit names the place behind the last row as the top.
            if index >= self.top || self.top >= self.rows.len() {
                let highest = self.in_frame.entry(row.number).or_insert(index);
                *highest = index.min(*highest);
                if !self.articles.contains_key(&row.number) {
                    // It is seen for the first time, so the next frame knows where it begins.
                    let me = cx.entity();
                    cx.defer(move |cx| me.update(cx, |_, cx| cx.notify()));
                }
            }
        }
        let state = self.hub.state(cx);
        let Some((c, m)) = self.conversation(state).and_then(|c| Some((c, c.message(&row.message)?))) else {
            return div().into_any_element();
        };
        let body =
            div().relative().w_full().max_w(look.s(COLUMN) + look.s(side) * 2.0).mx_auto().px(look.s(side)).when(
                article,
                |d| {
                    d.child(
                        div()
                            .id(("answer", row.number))
                            .role(Role::Article)
                            .aria_label(state.words().t("Answer", "Jawaban"))
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left(look.s(side))
                            .right(look.s(side))
                            .test_support(),
                    )
                },
            );
        let number = row.number;
        match (&row.shows, &m.said) {
            (Shows::Question, Said::Question { files, .. }) => {
                let find = state.finding.as_ref().filter(|_| !self.quick).map(|f| f.words.as_str());
                let me = cx.entity().downgrade();
                let id = row.message.clone();
                let form = question::Form {
                    number,
                    find: find.filter(|w| !w.trim().is_empty()),
                    whole: self.whole.contains(&row.message),
                    show: Box::new(move |cx: &mut App| {
                        me.update(cx, |this, cx| {
                            if !this.whole.remove(&id) {
                                this.whole.insert(id.clone());
                            }
                            cx.notify();
                        })
                        .ok();
                    }),
                };
                body.child(question::question(form, c, m, files, &self.hub, cx))
            }
            (Shows::Part(n), Said::Answer(a)) => {
                let (Some(view), Some(page)) = (view, self.pages.get(&row.message).and_then(|p| p.get(*n))) else {
                    return div().into_any_element();
                };
                let part = reading::Part {
                    conversation: &c.id,
                    message: &m.id,
                    number: *n,
                    page,
                    language: page.language(a.text()),
                };
                let text = reading::part(&part, &view, &self.hub, cx);
                body.child(text)
            }
            (Shows::End, Said::Answer(a)) => {
                body.child(answer::end(answer::At { number, wide }, c, m, a, &self.hub, cx))
            }
            _ => body,
        }
        .when(last, |d| d.pb(look.s(if self.quick { 10.0 } else { 26.0 })))
        .into_any_element()
    }

    /// The title says nothing new while the question it was made from stands right below it.
    pub fn repeats_title(&self, cx: &App) -> bool {
        let state = self.hub.state(cx);
        let Some(c) = self.conversation(state) else { return false };
        let first = c.path().first().map(|m| title_from(m.text(), ""));
        !self.past_first && first.as_deref() == Some(c.title.as_str())
    }
}

impl Render for Reader {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.articles = std::mem::take(&mut self.in_frame);
        let me = cx.entity();
        self.top = self.scroller.read(cx).logical_scroll_top().item_ix;
        let past = self.top > 0;
        if past != self.past_first {
            self.past_first = past;
            // The title above follows with the next frame.
            let me = me.clone();
            cx.defer(move |cx| me.update(cx, |_, cx| cx.notify()));
        }
        MessageScroller::new(
            if self.quick { "quick-messages" } else { "messages" },
            self.scroller.clone(),
            move |index, window, cx| me.update(cx, |this, cx| this.row(index, window, cx)),
        )
        .scrollbar(true)
        .jump_button(false)
        .with_row_style(StyleRefinement::default().p_0())
    }
}
