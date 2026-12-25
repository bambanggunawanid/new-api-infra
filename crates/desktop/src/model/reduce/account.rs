use crate::engine::Command;
use crate::model::{Act, Effect, Looks, Notice, Place, State, Step, View};

impl State {
    /// Everything that is about the account, the keys and the settings.
    pub(super) fn act_on_account(&mut self, act: Act, out: &mut Step) {
        match act {
            Act::SignIn { device } => out.push(Effect::Engine(Command::SignIn { device })),
            Act::CancelSignIn => {
                self.account.sign_in = None;
                out.push(Effect::Engine(Command::CancelSignIn));
            }
            Act::SignOut => {
                self.overlay = None;
                out.push(Effect::Engine(Command::SignOut));
            }
            Act::MakeKey { name, cap, period } => {
                self.overlay = None;
                out.push(Effect::Engine(Command::MakeKey { name, cap, period }));
            }
            Act::SetCap { key, cap } => {
                self.key_form.waiting.insert(key);
                self.key_form.open = None;
                out.push(Effect::Engine(Command::SetCap { key, cap }));
            }
            Act::Pause { key, paused } => {
                self.key_form.waiting.insert(key);
                out.push(Effect::Engine(Command::Pause { key, paused }));
            }
            Act::UseKey(key) => {
                if self.account.usable.contains(&key) {
                    self.settings.key = Some(key).filter(|k| self.account.own_key != Some(*k));
                    self.notices.retain(|n| !matches!(n.1, Notice::CapReached { .. }));
                    self.keep_settings(out);
                }
            }
            Act::OpenKey(key) => {
                self.key_form.open = key;
                if key.is_some() && self.view != View::Keys {
                    self.go(View::Keys, out);
                }
            }
            Act::AddCredit => {
                if let Some(site) = &self.account.site {
                    out.push(Effect::OpenPage(format!("{site}/app/money")));
                }
            }
            Act::OpenLink(link) => {
                // The rule of all our clients, without their links inside a page: a path means nothing here, and a
                // model must not send anybody to a page of the customer's own account.
                if let Some(link) = blance_markdown::safe_target(&link).filter(|l| !l.starts_with(['/', '#'])) {
                    out.push(Effect::OpenPage(link.to_owned()));
                }
            }
            Act::Set(settings) => {
                self.settings = settings;
                self.keep_settings(out);
            }
            Act::Looks(looks) => {
                self.settings.looks = looks;
                self.keep_settings(out);
            }
            Act::TextSize(step) => {
                self.settings.step_text(step);
                self.keep_settings(out);
            }
            Act::SavePreset(mut preset) => {
                self.overlay = None;
                if preset.id.as_str().is_empty() {
                    preset.id = self.mint.preset();
                }
                preset.files = self.drafts.remove(&Place::Preset).map(|d| d.files).unwrap_or_default();
                match self.presets.iter_mut().find(|p| p.id == preset.id) {
                    Some(old) => *old = preset,
                    None => self.presets.push(preset),
                }
                out.push(Effect::Engine(Command::KeepPresets(self.presets.clone())));
            }
            Act::DeletePreset(id) => {
                self.overlay = None;
                self.presets.retain(|p| p.id != id);
                for draft in self.drafts.values_mut().filter(|d| d.preset.as_ref() == Some(&id)) {
                    draft.preset = None;
                }
                out.push(Effect::Engine(Command::KeepPresets(self.presets.clone())));
            }
            _ => {}
        }
    }

    pub(super) fn keep_settings(&mut self, out: &mut Step) {
        out.push(Effect::Engine(Command::KeepSettings(Box::new(self.settings.clone()))));
        out.push(Effect::Restyle);
        // Hidden or not: a draft must not keep a model that is gone.
        if let Some(draft) = self.drafts.get_mut(&Place::New)
            && draft.model.as_ref().is_some_and(|m| self.settings.hidden_models.contains(m))
        {
            draft.model = None;
        }
    }

    /// Switches between light and dark. `dark` is what the window shows now.
    pub fn other_looks(dark: bool) -> Act {
        Act::Looks(if dark { Looks::Light } else { Looks::Dark })
    }
}
