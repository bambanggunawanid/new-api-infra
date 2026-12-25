use blance_money::Usage;

use super::step::{Step, Stop, Writer, bare_id, seal_signature};
use crate::json::Node;
use crate::tap::Seen;

/// Reads a Responses stream. It remembers only what kind of item is open.
#[derive(Default)]
pub(super) struct Reader {
    started: bool,
    open: Open,
    /// The open item has already sent some of its content.
    filled: bool,
    tools: bool,
    refused: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Open {
    #[default]
    Nothing,
    Text,
    Reasoning,
    Tool,
}

impl Reader {
    /// Reads one event. For the last one everything comes from the tap, because that event repeats the whole request
    /// and may be too large to keep.
    pub fn event(&mut self, name: &str, event: Option<Node<'_>>, seen: &Seen, usage: &Usage, out: &mut impl Writer) {
        let mut step = |step: Step<'_>| out.step(step, usage);
        let delta = || event.map(|e| e.text("delta")).unwrap_or_default();
        let item = event.and_then(|e| e.get("item"));
        match name {
            "response.created" => {
                let id = event.and_then(|e| e.get("response")).map(|r| r.text("id")).unwrap_or_default();
                self.start(&id, &mut step);
            }
            "response.output_item.added" => {
                if let Some(item) = item {
                    self.begin(item, &mut step);
                }
            }
            "response.output_text.delta" if self.open == Open::Text => {
                self.filled = true;
                step(Step::Text(&delta()));
            }
            "response.refusal.delta" => {
                (self.filled, self.refused) = (true, true);
                step(Step::Refusal(&delta()));
            }
            "response.reasoning_summary_text.delta" | "response.reasoning_text.delta"
                if self.open == Open::Reasoning =>
            {
                self.filled = true;
                step(Step::Thinking(&delta()));
            }
            // Between two parts of a summary, or they would run into each other.
            "response.reasoning_summary_part.added" if self.open == Open::Reasoning && self.filled => {
                step(Step::Thinking("\n\n"));
            }
            "response.function_call_arguments.delta" if self.open == Open::Tool => {
                self.filled = true;
                step(Step::Arguments(&delta()));
            }
            "response.output_item.done" => {
                if let Some(item) = item {
                    self.finish(item, &mut step);
                }
            }
            "response.completed" | "response.incomplete" => self.end(seen, &mut step),
            _ => {}
        }
    }

    /// Reads a complete response.
    pub fn whole(&mut self, response: Node<'_>, seen: &Seen, usage: &Usage, out: &mut impl Writer) {
        let mut step = |step: Step<'_>| out.step(step, usage);
        self.start(&response.text("id"), &mut step);
        for item in response.get("output").into_iter().flat_map(Node::items) {
            self.begin(item, &mut step);
            self.finish(item, &mut step);
        }
        self.end(seen, &mut step);
    }

    fn start(&mut self, id: &str, step: &mut impl FnMut(Step<'_>)) {
        if !std::mem::replace(&mut self.started, true) {
            step(Step::Start { id: bare_id(id) });
        }
    }

    fn begin(&mut self, item: Node<'_>, step: &mut impl FnMut(Step<'_>)) {
        self.start("", step);
        self.close(step);
        self.filled = false;
        match &*item.text("type") {
            "message" => {
                self.open = Open::Text;
                step(Step::TextStart);
            }
            "reasoning" => {
                self.open = Open::Reasoning;
                step(Step::ThinkingStart);
            }
            "function_call" => {
                (self.open, self.tools) = (Open::Tool, true);
                step(Step::ToolStart { id: &item.text("call_id"), name: &item.text("name") });
            }
            _ => {}
        }
    }

    /// The item is complete here. What did not come in pieces is taken from it.
    fn finish(&mut self, item: Node<'_>, step: &mut impl FnMut(Step<'_>)) {
        let parts = |key| item.get(key).into_iter().flat_map(Node::items);
        match self.open {
            Open::Nothing => return,
            Open::Text if !self.filled => {
                for part in parts("content") {
                    if part.text("type") == "refusal" {
                        self.refused = true;
                        step(Step::Refusal(&part.text("refusal")));
                    } else {
                        step(Step::Text(&part.text("text")));
                    }
                }
            }
            Open::Tool if !self.filled => step(Step::Arguments(&item.text("arguments"))),
            Open::Reasoning => {
                if !self.filled {
                    for part in parts("summary") {
                        step(Step::Thinking(&part.text("text")));
                    }
                }
                let sealed = item.text("encrypted_content");
                if !sealed.is_empty() {
                    step(Step::Signature(&seal_signature(&item.text("id"), &sealed)));
                }
            }
            Open::Text | Open::Tool => {}
        }
        self.close(step);
    }

    fn close(&mut self, step: &mut impl FnMut(Step<'_>)) {
        if std::mem::take(&mut self.open) != Open::Nothing {
            step(Step::BlockEnd);
        }
    }

    fn end(&mut self, seen: &Seen, step: &mut impl FnMut(Step<'_>)) {
        self.start("", step);
        self.close(step);
        let stop = match seen.stop_reason.as_deref() {
            Some("content_filter") => Stop::Refusal,
            Some(_) => Stop::Limit,
            None if self.refused => Stop::Refusal,
            None if self.tools => Stop::Tool,
            None => Stop::Done,
        };
        step(Step::Stop { stop, explanation: None });
        step(Step::End);
    }
}
