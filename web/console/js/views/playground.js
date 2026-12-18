// Playground (spec 8.9): a streamed chat with any model the account can use. Requests are
// paid from the balance, not from a key, so there is no key picker. Under each reply a
// receipt line: tokens (when the stream reports them), duration, and the cost once the
// request is found in the usage log by its request ID.
import { count, duration, h } from "/assets/js/site.js";
import * as api from "../api.js";
import { emptyState, field, fill, messageBox, pageHead, quotaMoney, selectBox } from "../ui.js";

const MODEL_KEY = "blance-pg-model";
const wide = window.matchMedia("(min-width:1101px)");
const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

// One pair of window listeners serves whichever playground is on screen, so a visit adds
// none. live: { view, relayout(), stop() } of the newest view, or null.
let live = null;
function onWindowChange() {
  if (!live || !live.mounted) return;
  if (!live.view.isConnected) { live.stop(); live = null; return; }        // the page was left
  live.relayout();
}
wide.addEventListener("change", onWindowChange);
window.addEventListener("resize", onWindowChange);

function remembered() { try { return sessionStorage.getItem(MODEL_KEY) || ""; } catch { return ""; } }
function remember(model) { try { sessionStorage.setItem(MODEL_KEY, model); } catch { /* private mode */ } }

export async function playgroundView({ user, refreshUser, query }) {
  const models = await api.userModels().catch(() => []);
  const head = pageHead("Playground",
    "Try a model before you write code. Playground requests are paid from your balance. They do not count against any key's cap.");
  if (!models || !models.length) {
    return h("div", { class: "page" }, head,
      h("div", { class: "pg-none" }, emptyState({ title: "No models available", text: "No models are enabled for your account yet." })));
  }

  const messages = [];          // the conversation sent to the model
  let epoch = 0;                // goes up with "Clear chat": a reply from before it is not kept
  let controller = null;        // the reply being streamed
  let pending = null;           // { block, error } of a message that got no answer

  // --- the rail: model, system prompt, clear
  const first = [query.get("model"), remembered()].find((m) => m && models.includes(m)) || models[0];
  const modelSelect = h("select", { class: "select mono", name: "model" }, models.map((m) => h("option", { value: m, selected: m === first }, m)));
  const system = h("textarea", { class: "input input-full", name: "system", rows: 4 });
  const clear = h("button", { class: "btn btn-quiet", type: "button" }, "Clear chat");
  const fields = h("div", { class: "pg-fields" },
    field("Model", modelSelect, null, { wrap: selectBox(modelSelect) }),
    field("System prompt", system, "Optional instructions for the model."),
    clear);
  const rail = h("aside", { class: "pg-rail", "aria-label": "Model and system prompt" });
  const now = h("span", { class: "fold-now mono" }, modelSelect.value);
  const foldBody = h("div", { class: "fold-body" });
  const fold = h("details", { class: "fold pg-fold" }, h("summary", null, "Model and system prompt", now), foldBody);
  // From 1101 px the settings stand beside the conversation; below, in a closed row above it.
  function place() {
    if (wide.matches) { rail.append(fields); rail.hidden = false; fold.hidden = true; } else { foldBody.append(fields); fold.hidden = false; rail.hidden = true; }
  }
  place();
  modelSelect.addEventListener("change", () => { now.textContent = modelSelect.value; remember(modelSelect.value); });

  // --- the conversation
  const thread = h("div", { class: "pg-thread", "aria-live": "polite" });
  const intro = h("p", { class: "pg-intro" }, "Messages are sent to the selected model and charged to your balance at the listed price.");
  thread.append(intro);
  const input = h("textarea", { class: "input input-full", name: "message", rows: 2, "aria-label": "Message", "aria-describedby": "pg-help", placeholder: "Write a message" });
  const send = h("button", { class: "btn btn-primary", type: "submit" }, "Send");
  const stop = h("button", { class: "btn", type: "button", hidden: true }, "Stop");
  const form = h("form", { class: "pg-composer", novalidate: true },
    input,
    h("div", { class: "pg-actions" }, h("p", { class: "help", id: "pg-help" }, "Enter sends. Shift and Enter adds a line."), stop, send));

  // The message field grows from 2 to 8 lines.
  function grow() {
    input.style.setProperty("height", "auto");
    const line = parseFloat(getComputedStyle(input).lineHeight) || 22;
    const frame = input.offsetHeight - input.clientHeight;
    const pad = parseFloat(getComputedStyle(input).paddingTop) + parseFloat(getComputedStyle(input).paddingBottom);
    input.style.setProperty("height", `${Math.min(input.scrollHeight, line * 8 + pad) + frame}px`);
  }
  // Keeps the newest text in view, unless the reader has scrolled up to read something.
  function follow(force = false) {
    const page = document.scrollingElement;
    if (!page || !form.isConnected) return;
    if (force || page.scrollHeight - page.scrollTop - page.clientHeight < 240) page.scrollTop = page.scrollHeight;
  }

  function block(who, text, mono = false) {
    const body = h("div", { class: "pg-text" }, text);
    const el = h("div", { class: "pg-msg" }, h("p", { class: `pg-who${mono ? " mono" : ""}` }, who), body);
    thread.append(el);
    return { el, body };
  }

  // The receipt line of a finished reply. The cost is added when the log has the request.
  function receiptLine(reply, { model, usage, seconds, requestId, stopped }) {
    const tokens = h("span", { class: "num", hidden: !usage }, usage ? `${count(usage.in)} tokens in, ${count(usage.out)} out` : "");
    const cost = h("span", null, "Cost is listed in Usage.");
    const line = h("p", { class: "pg-receipt" },
      stopped ? h("span", null, "Stopped.") : null,
      h("span", { class: "mono" }, model), tokens,
      h("span", { class: "num" }, duration(seconds)), cost,
      h("a", { class: "link link-solo", href: requestId ? `#/usage?open=${encodeURIComponent(requestId)}` : "#/usage" }, "Open in Usage"));
    reply.el.append(line);
    if (!requestId) return;
    (async () => {
      for (const delay of [700, 2000, 5000]) {
        await wait(delay);
        if (!line.isConnected) return;
        try {
          const found = await api.listLogs({ p: 1, page_size: 1, type: 2, request_id: requestId });
          const row = (found?.items || []).find((r) => r.request_id === requestId);
          if (!row) continue;
          fill(cost, "Cost ", h("b", { class: "num" }, quotaMoney(row.quota, { cost: true })));
          if (!usage) { tokens.textContent = `${count(row.prompt_tokens || 0)} tokens in, ${count(row.completion_tokens || 0)} out`; tokens.hidden = false; }
          refreshUser().catch(() => {});
          return;
        } catch { return; }
      }
    })();
  }

  function dropPending() {
    if (!pending) return;
    if (pending.error) pending.error.remove();
    if (pending.block) { pending.block.remove(); messages.pop(); }
    pending = null;
  }

  // Streams the answer to the conversation as it stands (its last message is the user's).
  async function answer(userBlock) {
    const started = epoch;
    const model = modelSelect.value;
    const reply = block(model, "", true);
    reply.body.classList.add("is-streaming");
    controller = new AbortController();
    send.hidden = true;
    stop.hidden = false;
    thread.setAttribute("aria-busy", "true");
    const began = performance.now();
    let text = "";
    let usage = null;
    let requestId = "";
    let failure = null;
    let stopped = false;
    try {
      const payload = {
        model, group: user.group || "default", stream: true, stream_options: { include_usage: true },
        messages: [...(system.value.trim() ? [{ role: "system", content: system.value.trim() }] : []), ...messages],
      };
      const res = await api.playground(payload, controller.signal);
      requestId = res.headers.get("x-oneapi-request-id") || res.headers.get("x-request-id") || "";
      const reader = res.body.getReader();
      const decoder = new TextDecoder();
      let buffer = "";
      for (;;) {
        const { value, done } = await reader.read();
        if (done) break;
        if (!thread.isConnected) { controller.abort(); break; }        // the page was left
        buffer += decoder.decode(value, { stream: true });
        const lines = buffer.split("\n");
        buffer = lines.pop();
        for (const line of lines) {
          if (!line.startsWith("data:")) continue;
          const data = line.slice(5).trim();
          if (!data || data === "[DONE]") continue;
          let event;
          try { event = JSON.parse(data); } catch { continue; }
          if (event.error) {
            // the gateway's sentence is not shown; its code picks ours
            const code = event.error.code || event.error.type || "";
            throw Object.assign(new Error("stream error"), { code: typeof code === "string" ? code : "", status: 0 });
          }
          if (event.usage && (event.usage.prompt_tokens || event.usage.completion_tokens)) {
            usage = { in: Number(event.usage.prompt_tokens) || 0, out: Number(event.usage.completion_tokens) || 0 };
          }
          const delta = event.choices?.[0]?.delta?.content ?? event.choices?.[0]?.message?.content ?? "";
          if (delta) {
            text += delta;
            reply.body.textContent = text;
            follow();
          }
        }
      }
    } catch (err) {
      if (err && err.name === "AbortError") stopped = true; else failure = err;
    }
    reply.body.classList.remove("is-streaming");
    controller = null;
    send.hidden = false;
    stop.hidden = true;
    thread.removeAttribute("aria-busy");
    // The chat was cleared while this reply was streaming: it belongs to no conversation now.
    // It is not added to the next one (the model would read it, and the customer pay for it).
    if (started !== epoch) { refreshUser().catch(() => {}); return; }
    const seconds = (performance.now() - began) / 1000;

    if (text) {
      messages.push({ role: "assistant", content: text });
      receiptLine(reply, { model, usage, seconds, requestId, stopped });
    } else {
      reply.el.remove();
    }
    if (failure) {
      const error = messageBox(failure, {
        kind: "error", fallback: text ? "The reply stopped before it was finished." : "The model did not answer.",
        action: text ? null : { label: "Try again", onClick: () => { error.remove(); pending = null; answer(userBlock); } },
      });
      thread.append(error);
      // an unanswered message is taken back when the next one is sent
      pending = text ? { error } : { error, block: userBlock };
    } else if (!text && stopped) {
      // stopped before anything arrived: the message goes back into the field
      const last = messages.pop();
      userBlock.remove();
      if (last && !input.value) { input.value = last.content; grow(); }
      if (!messages.length && !thread.querySelector(".pg-msg")) thread.append(intro);
    } else if (!text) {
      reply.el.remove();
      const error = messageBox("The model sent an empty answer.", { kind: "error", action: { label: "Try again", onClick: () => { error.remove(); pending = null; answer(userBlock); } } });
      thread.append(error);
      pending = { error, block: userBlock };
    }
    follow();
    refreshUser().catch(() => {});
    if (!failure) input.focus({ preventScroll: true });
  }

  function submit() {
    const text = input.value.trim();
    if (controller) return;
    if (!text) { input.focus(); return; }
    dropPending();
    intro.remove();
    messages.push({ role: "user", content: text });
    const mine = block("You", text);
    input.value = "";
    grow();
    follow(true);
    answer(mine.el);
  }

  form.addEventListener("submit", (event) => { event.preventDefault(); submit(); });
  input.addEventListener("input", grow);
  input.addEventListener("keydown", (event) => {
    if (event.key === "Enter" && !event.shiftKey && !event.isComposing) { event.preventDefault(); submit(); }
  });
  stop.addEventListener("click", () => controller && controller.abort());
  clear.addEventListener("click", () => {
    epoch += 1;
    if (controller) controller.abort();
    messages.length = 0;
    pending = null;
    thread.replaceChildren(intro);
    input.focus();
  });

  const view = h("div", { class: "page pg-page" }, head,
    h("div", { class: "pg" },
      h("div", { class: "pg-main" }, fold, thread, form),
      rail));
  const main = view.querySelector(".pg-main");
  // The conversation column reaches the foot of the window (the tab bar on phones), so the
  // composer rests there while the thread is short.
  const fit = () => {
    const tabbar = document.querySelector(".tabbar");
    const reserve = tabbar && tabbar.offsetHeight ? tabbar.offsetHeight : 24;
    const top = main.getBoundingClientRect().top + window.scrollY;
    main.style.setProperty("min-height", `${Math.max(280, Math.floor(window.innerHeight - top - reserve))}px`);
  };
  if (live) live.stop();                 // a view that was left without a resize in between
  const mine = { view, mounted: false, relayout() { place(); fit(); }, stop() { if (controller) controller.abort(); } };
  live = mine;
  const whenMounted = (tries = 180) => {
    if (view.isConnected) { mine.mounted = true; fit(); if (window.ResizeObserver) new ResizeObserver(fit).observe(view.querySelector(".page-head")); } else if (tries > 0) requestAnimationFrame(() => whenMounted(tries - 1));
  };
  whenMounted();
  return view;
}
