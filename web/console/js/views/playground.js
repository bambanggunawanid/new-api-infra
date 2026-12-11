// Playground: a streamed chat against any model the account can use. Requests are
// billed to the account balance like any other request.
import { h, icon } from "/assets/js/site.js";
import * as api from "../api.js";
import { emptyState, pageHead, toastError } from "../ui.js";

export async function playgroundView({ user, refreshUser }) {
  const models = await api.userModels().catch(() => []);
  if (!models || !models.length) {
    return h("div", { class: "page" }, pageHead("Playground", "Try a model before you write code."),
      h("div", { class: "card" }, emptyState("chat", "No models available", "No models are enabled for your account yet.")));
  }

  const messages = [];
  let controller = null;

  const modelSelect = h("select", { class: "select", "aria-label": "Model" }, models.map((m) => h("option", { value: m }, m)));
  const system = h("textarea", { class: "textarea", rows: 2, placeholder: "Optional: instructions for the model (system prompt)", "aria-label": "System prompt" });
  const thread = h("div", { class: "thread", "aria-live": "polite" });
  const input = h("textarea", { class: "textarea", rows: 2, placeholder: "Write a message. Enter sends, Shift+Enter adds a line.", "aria-label": "Message", required: true });
  const send = h("button", { class: "btn btn-primary", type: "submit" }, icon("send", 16), "Send");
  const stop = h("button", { class: "btn", type: "button", hidden: true }, "Stop");
  const clear = h("button", { class: "btn btn-ghost", type: "button" }, "Clear chat");

  function bubble(role, text) {
    const content = h("div", { class: "bubble-text" }, text);
    const el = h("div", { class: `bubble bubble-${role}` }, h("div", { class: "bubble-role" }, role === "user" ? "You" : "Model"), content);
    thread.append(el);
    thread.scrollTop = thread.scrollHeight;
    return content;
  }

  function drawEmpty() {
    thread.replaceChildren(h("p", { class: "muted thread-empty" }, "Messages are sent to the selected model and charged to your balance at the normal price."));
  }
  drawEmpty();

  async function submit() {
    const text = input.value.trim();
    if (!text || controller) return;
    if (!messages.length) thread.replaceChildren();
    messages.push({ role: "user", content: text });
    bubble("user", text);
    input.value = "";
    const out = bubble("assistant", "");
    out.classList.add("streaming");
    controller = new AbortController();
    send.hidden = true;
    stop.hidden = false;
    let answer = "";
    try {
      const payload = {
        model: modelSelect.value, group: user.group || "default", stream: true,
        messages: [...(system.value.trim() ? [{ role: "system", content: system.value.trim() }] : []), ...messages],
      };
      const res = await api.playground(payload, controller.signal);
      const reader = res.body.getReader();
      const decoder = new TextDecoder();
      let buffer = "";
      for (;;) {
        const { value, done } = await reader.read();
        if (done) break;
        buffer += decoder.decode(value, { stream: true });
        const lines = buffer.split("\n");
        buffer = lines.pop();
        for (const line of lines) {
          if (!line.startsWith("data:")) continue;
          const data = line.slice(5).trim();
          if (!data || data === "[DONE]") continue;
          let event;
          try { event = JSON.parse(data); } catch { continue; }
          if (event.error) throw new Error(event.error.message || "The model returned an error.");
          const delta = event.choices?.[0]?.delta?.content ?? event.choices?.[0]?.message?.content ?? "";
          if (delta) {
            answer += delta;
            out.textContent = answer;
            thread.scrollTop = thread.scrollHeight;
          }
        }
      }
      if (!answer) out.textContent = "(empty response)";
      messages.push({ role: "assistant", content: answer });
    } catch (err) {
      if (err.name === "AbortError") {
        if (answer) messages.push({ role: "assistant", content: answer });
        else { out.closest(".bubble").remove(); messages.pop(); }
      } else {
        out.closest(".bubble").remove();
        messages.pop();
        input.value = text;
        toastError(err);
      }
    } finally {
      out.classList.remove("streaming");
      controller = null;
      send.hidden = false;
      stop.hidden = true;
      refreshUser().catch(() => {});
    }
  }

  const form = h("form", { class: "composer" }, input, h("div", { class: "composer-actions" }, clear, stop, send));
  form.addEventListener("submit", (event) => { event.preventDefault(); submit(); });
  input.addEventListener("keydown", (event) => {
    if (event.key === "Enter" && !event.shiftKey && !event.isComposing) { event.preventDefault(); submit(); }
  });
  stop.addEventListener("click", () => controller && controller.abort());
  clear.addEventListener("click", () => { if (controller) controller.abort(); messages.length = 0; drawEmpty(); });

  return h("div", { class: "page" },
    pageHead("Playground", "Try a model before you write code."),
    h("div", { class: "card playground" },
      h("div", { class: "playground-top" }, modelSelect, system),
      thread, form));
}
