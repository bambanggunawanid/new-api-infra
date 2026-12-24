use blance_money::{Micros, text::rupiah};
use blance_shapes::KeyState;

use crate::engine::{Command, Event, Start};
use crate::model::clean::tidy;
use crate::model::{
    Account, Answer, Conversation, ConversationId, Effect, End, MessageId, Notice, Phase, Receipt, Refusal, Say,
    Session, State, Step, View,
};

/// An answer that took longer than this is worth a notice of the operating system.
const LONG_ANSWER_MS: i64 = 20_000;

impl State {
    pub(super) fn engine(&mut self, event: Event, out: &mut Step) {
        match tidy(event) {
            Event::Ready(start) => self.begin_with(*start, out),
            Event::Online(online) => self.online = online,
            Event::Session(session) => self.session(session, out),
            Event::SigningIn(step) => {
                self.account.sign_in = step;
                self.tick(out);
            }
            Event::Site(site) => self.account.site = Some(site.trim_end_matches('/').to_owned()),
            Event::Zone(zone) => self.account.zone = zone,
            Event::Models(models) => self.account.models = models,
            Event::Balance(balance) => {
                self.account.balance = Some(balance);
                self.watch_balance(out);
            }
            Event::Floor(floor) => self.account.floor = Some(*floor),
            Event::Keys { keys, own, usable } => {
                self.account.keys = keys;
                self.account.own_key = own;
                self.account.usable = usable;
                self.key_form.waiting.clear();
                // It was deleted while the app was closed.
                if self.settings.key.is_some_and(|key| self.account.key(key).is_none()) {
                    self.pay_with_the_own_key(out);
                }
                self.watch_cap(out);
            }
            Event::Key(key) => {
                self.key_form.waiting.remove(&key.id);
                self.account.put_key(*key);
                self.watch_cap(out);
            }
            Event::KeyGone(id) => {
                self.account.keys.retain(|k| k.id != id);
                self.account.usable.retain(|k| *k != id);
                self.key_form.waiting.remove(&id);
                if self.settings.key == Some(id) {
                    self.pay_with_the_own_key(out);
                }
            }
            Event::KeyMade { key, secret } => {
                let name = key.name.clone();
                self.account.usable.push(key.id);
                self.account.put_key(*key);
                self.tell(Notice::KeySecret { name, secret }, out);
            }
            Event::KeyRefused { key, message, page } => {
                if let Some(key) = key {
                    self.key_form.waiting.remove(&key);
                }
                self.tell(page.map_or(Notice::Trouble(message), |page| Notice::InBrowser { page }), out);
            }
            Event::Requests(rows) => {
                self.account.requests.clear();
                rows.into_iter().for_each(|row| self.account.put_request(row));
            }
            Event::Request(row) => self.account.put_request(*row),
            Event::Update(update) => self.account.update = update,
            Event::Heads { heads, gone } => self.heads(heads, &gone, out),
            Event::Folder(folder, bytes) => self.folder = Some((folder, bytes)),
            Event::NoKeychain => self.tell(Notice::NoKeychain, out),
            Event::Loaded { conversation, messages, read_only } => {
                if let Some(c) = self.conversations.get_mut(&conversation) {
                    c.load(messages);
                    c.read_only = read_only;
                }
                self.find_again();
            }
            Event::Held { conversation, answer, amount } => self.on_answer(&conversation, &answer, |a| {
                a.held = Some(amount);
                if a.phase == Phase::Asked {
                    a.phase = Phase::Waiting;
                }
            }),
            Event::Text { conversation, answer, piece } => self.on_answer(&conversation, &answer, |a| {
                a.write(&piece);
                if a.phase != Phase::Stopping {
                    a.phase = Phase::Writing;
                }
            }),
            Event::SoFar { conversation, answer, cost } => {
                self.on_answer(&conversation, &answer, |a| a.so_far = Some(cost));
            }
            Event::Ended { conversation, answer, end, receipt } => {
                self.ended(&conversation, &answer, end, receipt, out);
            }
            Event::Cost { conversation, answer, receipt } => self.cost(&conversation, &answer, receipt),
            Event::Counted { place, revision, most } => {
                if let Some(draft) = self.drafts.get_mut(&place).filter(|d| d.revision == revision) {
                    draft.most = Some((revision, most));
                }
            }
            Event::Found { words, hits } => {
                if words == self.query.trim() {
                    self.found = hits;
                }
            }
            Event::Attached { place, file } => self.attached(&place, file, out),
            Event::NotAttached { trouble, .. } => self.tell(Notice::File(trouble), out),
            Event::Exported { path } => self.tell(Notice::Saved { path }, out),
            Event::Trouble(text) => self.tell(Notice::Trouble(text), out),
        }
    }

    fn begin_with(&mut self, start: Start, out: &mut Step) {
        self.settings = start.settings;
        self.presets = start.presets;
        self.folder = Some(start.folder);
        for conversation in start.conversations {
            // A question that was sent before the disk was read must not be lost.
            self.conversations.entry(conversation.id.clone()).or_insert(conversation);
        }
        for (place, draft) in start.drafts {
            self.drafts.entry(place.clone()).or_insert(draft);
            out.push(Effect::Fill(place));
        }
        self.ready = true;
        if let Some(report) = start.crash {
            self.tell(Notice::Crashed { report }, out);
        }
        out.push(Effect::Restyle);
        // What the app was closed in the middle of: the server knows what it cost.
        let open: Vec<(ConversationId, MessageId)> = self
            .conversations
            .values()
            .flat_map(|c| c.messages().iter().map(move |m| (&c.id, m)))
            .filter(|(_, m)| m.answer().is_some_and(Answer::cost_unknown))
            .map(|(c, m)| (c.clone(), m.id.clone()))
            .collect();
        out.extend(
            open.into_iter().map(|(conversation, answer)| Effect::Engine(Command::FindCost { conversation, answer })),
        );
    }

    /// Takes over what another program did with the conversations. One that is being written here is ours alone.
    fn heads(&mut self, heads: Vec<Conversation>, gone: &[ConversationId], out: &mut Step) {
        for head in heads {
            match self.conversations.get_mut(&head.id) {
                Some(known) if known.is_running() => {}
                Some(known) => {
                    (known.title, known.model) = (head.title, head.model);
                    (known.pinned, known.archived) = (head.pinned, head.archived);
                    (known.changed_at, known.cost) = (head.changed_at, head.cost);
                    // Read again when it is opened. The messages of the open one come by themselves.
                    if self.open.as_ref() != Some(&head.id) && self.quick.conversation.as_ref() != Some(&head.id) {
                        known.unload();
                    }
                }
                None if self.deleted.contains(&head.id) => {}
                None => {
                    self.conversations.insert(head.id.clone(), head);
                }
            }
        }
        for id in gone {
            if self.conversations.get(id).is_some_and(|c| !c.is_running()) {
                self.forget(id);
                if self.quick.conversation.as_ref() == Some(id) {
                    self.quick.conversation = None;
                }
                if self.open.as_ref() == Some(id) {
                    self.open = None;
                    out.push(Effect::Fill(self.place()));
                }
            }
        }
    }

    /// The key that was chosen in Settings is gone. Without it the app spends with the one from its sign-in.
    fn pay_with_the_own_key(&mut self, out: &mut Step) {
        self.settings.key = None;
        self.keep_settings(out);
    }

    fn session(&mut self, session: Session, out: &mut Step) {
        if self.account.session == session {
            return;
        }
        let first = matches!(self.account.session, Session::Unknown);
        self.account.sign_in = None;
        if let Session::SignedIn { .. } = session {
            self.account.session = session;
            self.key_form.waiting.clear();
            if !first {
                out.push(Effect::Raise);
            }
            out.push(Effect::Focus(self.place()));
            return;
        }
        // The chosen key ended together with the sign-in.
        if self.account.signed_in() && self.settings.key.is_some() {
            self.pay_with_the_own_key(out);
        }
        // Nothing of the account may stay on the screen. The conversations belong to this computer and stay.
        let (update, site) = (self.account.update.take(), self.account.site.take());
        // What models are called is no secret of anybody, and old answers still say who wrote them.
        let models = std::mem::take(&mut self.account.models);
        self.account = Account { session, update, site, models, ..Account::default() };
        self.key_form = crate::model::KeyForm::default();
        self.said_low = false;
        self.said_cap = None;
        self.notices.retain(|n| {
            !matches!(n.1, Notice::LowBalance { .. } | Notice::CapReached { .. } | Notice::KeySecret { .. })
        });
        if matches!(self.view, View::Home | View::Keys) {
            self.go(View::Chat, out);
        }
    }

    /// The engine is gone, and with it every answer it was writing. What has arrived stays, and the next engine looks up
    /// what it cost.
    pub(super) fn engine_gone(&mut self, gone: bool, out: &mut Step) {
        self.engine_gone = gone;
        if !gone {
            return;
        }
        for conversation in self.conversations.values_mut() {
            conversation.break_off();
        }
        self.key_form.waiting.clear();
        out.push(Effect::Announce(self.words().engine_gone().to_owned()));
    }

    /// Changes an answer that is still running. Whatever comes after its end changes nothing.
    fn on_answer(&mut self, id: &ConversationId, answer: &MessageId, change: impl FnOnce(&mut Answer)) {
        if let Some(answer) =
            self.conversations.get_mut(id).and_then(|c| c.answer_mut(answer)).filter(|a| a.is_running())
        {
            change(answer);
        }
    }

    fn ended(&mut self, id: &ConversationId, at: &MessageId, end: End, receipt: Option<Receipt>, out: &mut Step) {
        let words = self.words();
        let Some(conversation) = self.conversations.get_mut(id) else { return };
        let Some(answer) = conversation.answer_mut(at).filter(|a| a.is_running()) else { return };
        answer.phase = Phase::Ended(end);
        answer.receipt = receipt.or(answer.receipt.take());
        let (cost, unknown) = (answer.cost(), answer.cost_unknown());
        let long = answer.receipt.as_ref().is_some_and(|r| r.millis >= LONG_ANSWER_MS);
        let sentence = words.ending(answer);
        conversation.cost = conversation.cost.saturating_add(cost.unwrap_or(Micros::ZERO));
        conversation.changed_at = self.now;
        let title = conversation.title.clone();

        // The words themselves are never read aloud while they arrive, only that they are complete.
        let done = match (&sentence, cost) {
            (Some(sentence), _) => sentence.clone(),
            (None, Some(cost)) => format!("{}, {}", words.t("Answer finished", "Jawaban selesai"), rupiah(cost)),
            (None, None) => words.t("Answer stopped", "Jawaban dihentikan").to_owned(),
        };
        out.push(Effect::Announce(done.clone()));
        if unknown {
            out.push(Effect::Engine(Command::FindCost { conversation: id.clone(), answer: at.clone() }));
        }
        if long || sentence.is_some() {
            self.tell_system(Say { title, text: done, conversation: Some(id.clone()) }, out);
        }
        self.find_again();
    }

    /// The cost of an answer that had none when it ended.
    fn cost(&mut self, id: &ConversationId, at: &MessageId, receipt: Receipt) {
        let Some(conversation) = self.conversations.get_mut(id) else { return };
        let (cost, loaded) = (receipt.cost, conversation.loaded);
        match conversation.answer_mut(at) {
            Some(answer) if !answer.is_running() && answer.cost().is_none() => answer.receipt = Some(receipt),
            // Its messages may have left the memory meanwhile. The head stays, and the sum on it must be right.
            None if !loaded => {}
            _ => return,
        }
        if cost.is_some() && conversation.late.insert(at.clone()) {
            conversation.cost = conversation.cost.saturating_add(cost.unwrap_or(Micros::ZERO));
        }
    }

    /// Says once that the balance is low, and again only after it was not.
    fn watch_balance(&mut self, out: &mut Step) {
        let low = self.account.is_low();
        let left = self.account.balance.map_or(Micros::ZERO, |b| b.balance_idr_micro);
        if low && !self.said_low && !self.answer_says(|why| matches!(why, Refusal::Balance { .. })) {
            self.tell(Notice::LowBalance { left }, out);
            let say = Say {
                title: self.words().t("Your credit is running out", "Saldo Anda hampir habis").to_owned(),
                text: self.words().notice(&Notice::LowBalance { left }),
                conversation: None,
            };
            self.tell_system(say, out);
        }
        if !low {
            self.notices.retain(|n| !matches!(n.1, Notice::LowBalance { .. }));
        }
        self.said_low = low;
    }

    /// The open conversation ends with an answer that was refused for this reason. Saying it twice helps nobody.
    fn answer_says(&self, is: impl Fn(&Refusal) -> bool) -> bool {
        let last = self.current().and_then(|c| c.last_answer()).and_then(|m| m.answer());
        self.view == View::Chat && matches!(last.and_then(Answer::end), Some(End::Refused(why)) if is(why))
    }

    fn watch_cap(&mut self, out: &mut Step) {
        let Some(key) = self.spending_key() else { return };
        let (id, state, cap) = (key.id, key.state, key.cap_idr_micro);
        self.pattern = key.tile;
        // The list of keys comes again whenever Home or Keys is opened. What was said once about this key and this cap
        // stays said, also after it was put away.
        let before = self.said_cap;
        self.said_cap = (state == KeyState::AtCap).then_some((id, cap));
        match (self.said_cap, before) {
            (Some(now), before)
                if before != Some(now) && !self.answer_says(|why| matches!(why, Refusal::Cap { .. })) =>
            {
                self.tell(Notice::CapReached { cap }, out);
                let say = Say {
                    title: self.words().t("A key has stopped", "Sebuah kunci berhenti").to_owned(),
                    text: self.words().cap_reached(cap),
                    conversation: None,
                };
                self.tell_system(say, out);
            }
            (None, Some(_)) => self.notices.retain(|n| !matches!(n.1, Notice::CapReached { .. })),
            _ => {}
        }
    }
}
