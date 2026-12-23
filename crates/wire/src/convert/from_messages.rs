use blance_money::Usage;

use super::step::{Step, Stop, Writer, bare_id};
use crate::json::Node;

/// Reads one event of a Messages stream.
pub(super) fn event(event: Node<'_>, usage: &Usage, out: &mut impl Writer) {
    let mut step = |step: Step<'_>| out.step(step, usage);
    match &*event.text("type") {
        "message_start" => {
            let id = event.get("message").map(|m| m.text("id")).unwrap_or_default();
            step(Step::Start { id: bare_id(&id) });
        }
        "content_block_start" => {
            if let Some(block) = event.get("content_block") {
                start(block, &mut step);
            }
        }
        "content_block_delta" => {
            let Some(delta) = event.get("delta") else { return };
            match &*delta.text("type") {
                "text_delta" => step(Step::Text(&delta.text("text"))),
                "input_json_delta" => step(Step::Arguments(&delta.text("partial_json"))),
                "thinking_delta" => step(Step::Thinking(&delta.text("thinking"))),
                "signature_delta" => step(Step::Signature(&delta.text("signature"))),
                _ => {}
            }
        }
        "content_block_stop" => step(Step::BlockEnd),
        "message_delta" => {
            if let Some(delta) = event.get("delta") {
                stop(delta, &mut step);
            }
        }
        "message_stop" => step(Step::End),
        "ping" => step(Step::Alive),
        _ => {}
    }
}

/// Reads a complete message.
pub(super) fn whole(message: Node<'_>, usage: &Usage, out: &mut impl Writer) {
    let mut step = |step: Step<'_>| out.step(step, usage);
    step(Step::Start { id: bare_id(&message.text("id")) });
    for block in message.get("content").into_iter().flat_map(Node::items) {
        start(block, &mut step);
        match &*block.text("type") {
            "thinking" => step(Step::Signature(&block.text("signature"))),
            "tool_use" => {
                let input = block.get("input").map_or(b"{}".as_slice(), Node::raw);
                step(Step::Arguments(&String::from_utf8_lossy(input)));
            }
            _ => {}
        }
        step(Step::BlockEnd);
    }
    stop(message, &mut step);
    step(Step::End);
}

fn start(block: Node<'_>, step: &mut impl FnMut(Step<'_>)) {
    match &*block.text("type") {
        "text" => {
            step(Step::TextStart);
            step(Step::Text(&block.text("text")));
        }
        "thinking" => {
            step(Step::ThinkingStart);
            step(Step::Thinking(&block.text("thinking")));
        }
        "tool_use" => step(Step::ToolStart { id: &block.text("id"), name: &block.text("name") }),
        _ => {}
    }
}

fn stop(node: Node<'_>, step: &mut impl FnMut(Step<'_>)) {
    let stop = match &*node.text("stop_reason") {
        "" => return,
        "tool_use" => Stop::Tool,
        "max_tokens" | "model_context_window_exceeded" | "schema_enforcement_failed" => Stop::Limit,
        "refusal" => Stop::Refusal,
        // `end_turn`, `stop_sequence`, `pause_turn` and whatever comes next year
        _ => Stop::Done,
    };
    let details = node.get("stop_details").map(|d| d.text("explanation").into_owned());
    step(Step::Stop { stop, explanation: details.as_deref().filter(|d| !d.is_empty()) });
}
