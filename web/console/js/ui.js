// UI toolkit of the console: units, errors in our words, page scaffold, feedback (message
// area, banner, inline confirmation), dialog and sheet, menu, tables, forms, the cap field,
// loading / empty / error states.
//
// The shared design system (tokens, components, money, meter) is /assets/css/base.css and
// /assets/js/site.js; this file only adds what is specific to the console. How a page is
// put together from these parts is written down in console-shell.md.
import {
  codeLine, config, copyButton as siteCopyButton, count, currencyMark, decimalSeparator, formatAmount, fromDisplay, h,
  highlightDisplay, icon, meter, money, moneyDisplay, parseAmount, toDisplay, wholeDigits,
} from "/assets/js/site.js";
import { siteStatus } from "./api.js";

let uid = 0;
export function nextId(prefix = "u") { uid += 1; return `${prefix}-${uid}`; }

// fill(el, ...children) replaces an element's content the way h() takes children: strings
// become text, arrays are flattened, null and false are skipped.
export function fill(el, ...children) {
  el.replaceChildren(...h("div", null, ...children).childNodes);
  return el;
}

// ---- units ------------------------------------------------------------------

// The gateway stores money as integer "quota" units (500,000 per USD by default).
export function quotaPerUnit() { return Number(siteStatus().quota_per_unit) || 500000; }
export function quotaToUsd(quota) { return (Number(quota) || 0) / quotaPerUnit(); }
// Gateway units -> text in the display currency. Options are money()'s.
export function quotaMoney(quota, opts) { return money(quotaToUsd(quota), opts); }
// An amount typed in the display currency -> gateway units, and back (spec 11.1).
export function displayToQuota(amount) { return Math.round(fromDisplay(amount) * quotaPerUnit()); }
export function quotaToDisplay(quota) { return toDisplay(quotaToUsd(quota)); }

// ---- errors in our words (spec 8.12) -------------------------------------------

// An error whose message is already our own sentence and may be shown as it is.
export class Notice extends Error {
  constructor(message) { super(message); this.friendly = true; }
}
// A validation error that belongs to one control: the dialog marks the field and focuses it.
export class FieldError extends Notice {
  constructor(control, message) { super(message); this.control = control; }
}

const GENERIC = "Something went wrong. Try again.";

// errorText(err, fallback) -> the sentence a customer reads. The gateway's own message is
// never printed: known statuses and codes map to our sentences, anything else becomes
// `fallback` (a sentence for the action that failed) or the generic one.
export function errorText(err, fallback) {
  if (typeof err === "string") return err;
  if (err && err.friendly) return err.message;
  const status = Number(err?.status) || 0;
  const code = String(err?.code || "");
  if (code === "NETWORK") return "No connection. Check your network and try again.";
  if (code === "AUTH_UNAUTHORIZED") return "Your session has ended. Sign in again.";
  if (code === "AUTH_SESSION_LIMIT") return "This account is signed in on too many devices. Sign out on one of them, then sign in here again.";
  if (code === "LOGIN_STEP_UNSUPPORTED") return "This account needs an extra sign-in step that the console does not support yet. Contact us.";
  if (status === 429) return "Too many requests. Wait a moment and try again.";
  if (status >= 500) return "The service is restarting. Try again in a few seconds.";
  if (code === "insufficient_user_quota") return "Your balance is empty. Add credit to continue.";
  if (code === "pre_consume_token_quota_failed") return "This key does not have enough left under its cap for that request.";
  return fallback || GENERIC;
}
export function isSessionError(err) { return err?.code === "AUTH_UNAUTHORIZED"; }

// "First sentence. The rest." -> ["First sentence.", " The rest."]
function splitSentence(text) {
  const at = text.search(/[.?!](\s|$)/);
  return at < 0 ? [text, ""] : [text.slice(0, at + 1), text.slice(at + 1)];
}

// The body of a .msg-error: the first sentence in <strong> (that is what turns it red),
// then the rest, then the request ID when the gateway gave one.
function errorNodes(err, fallback) {
  const [lead, rest] = splitSentence(errorText(err, fallback));
  const generic = !err?.friendly && typeof err !== "string";
  return [h("strong", null, lead), rest,
    generic && err?.requestId ? h("span", { class: "msg-id" }, " Request ID ", h("span", { class: "mono" }, err.requestId)) : null];
}

// ---- page scaffold --------------------------------------------------------------

// pageHead("API keys", "One sentence.", actionButton, ...) -> <header class="page-head">
// The h1 takes focus after a route change (main.js). Actions sit at the right; under the
// text and full width at 920 px and below.
export function pageHead(title, sentence, ...actions) {
  const end = actions.flat().filter(Boolean);
  return h("header", { class: "page-head" },
    h("div", { class: "page-title" }, h("h1", { tabindex: "-1" }, title), sentence ? h("p", null, sentence) : null),
    end.length ? h("div", { class: "page-end" }, end) : null);
}

// sectionHead("Statement", { end: node, note: "Last 7 days", level: 2 }) -> <div class="sec-head">
export function sectionHead(title, { end, note, id, level = 2 } = {}) {
  return h("div", { class: "sec-head" },
    h(`h${level}`, { id: id || null }, title),
    note ? h("span", { class: "sec-note" }, note) : null,
    end ? h("div", { class: "sec-end" }, end) : null);
}

// ---- message area: one per page, under the page head ------------------------------

function messageHost() {
  const main = document.getElementById("main");
  if (!main) return null;
  let slot = main.querySelector(":scope .msg-slot");
  if (!slot) {
    slot = h("div", { class: "msg-slot" });
    const head = main.querySelector(".page-head");
    if (head) head.after(slot); else main.prepend(slot);
  }
  return slot;
}

// messageBox(textOrError, { kind, action, dismiss, fallback }) -> the .msg element (not placed).
export function messageBox(content, { kind, action, dismiss, onDismiss, fallback } = {}) {
  const isError = kind === "error" || content instanceof Error;
  const el = h("div", { class: `msg${isError ? " msg-error" : ""}`, role: isError ? "alert" : "status", tabindex: "-1" },
    isError ? errorNodes(content, fallback) : content);
  if (action) el.append(" ", h("button", { class: "link-btn", type: "button", onclick: action.onClick }, action.label));
  if (dismiss) {
    el.append(" ", h("button", { class: "link-btn", type: "button", onclick: () => { el.remove(); if (onDismiss) onDismiss(); } }, "Dismiss"));
  }
  return el;
}

// message("The key staging was deleted.")                      a note, with "Dismiss"
// message(err, { kind: "error", action: { label: "Try again", onClick } })
// It holds one message; a new one replaces it; a route change clears it.
export function message(content, options = {}) {
  const host = messageHost();
  if (!host) return null;
  if (isSessionError(content)) return null;           // the router is already on its way to Sign in
  const el = messageBox(content, { dismiss: options.action ? false : options.dismiss !== false, ...options });
  host.replaceChildren(el);
  return el;
}
export function clearMessage() {
  const slot = document.querySelector("#main .msg-slot");
  if (slot) slot.replaceChildren();
}

// One message carried across a route change (sign-in page: "Account created.", "Your
// session has ended."). setFlash({ text, username }); takeFlash() reads and clears it.
let flash = null;
export function setFlash(value) { flash = value; }
export function takeFlash() { const value = flash; flash = null; return value; }

// ---- banner: an account condition that persists ------------------------------------

// banner("near" | "stop", [strongText, rest], { label, href }) -> <div class="banner banner-near">
export function banner(kind, [lead, rest], action) {
  return h("div", { class: `banner banner-${kind === "stop" ? "stop" : "near"}`, role: "status" },
    h("p", null, h("strong", null, lead), rest ? ` ${rest}` : null),
    action ? h("a", { class: "btn btn-sm", href: action.href }, action.label) : null);
}

// ---- inline confirmation -----------------------------------------------------------

// const saved = confirmSlot();  ...append it beside the button...  confirmText(saved, "Saved");
export function confirmSlot() { return h("span", { class: "confirm", role: "status" }); }
const confirmTimers = new WeakMap();
export function confirmText(slot, text, ms = 4000) {
  clearTimeout(confirmTimers.get(slot));
  slot.textContent = text;
  if (ms) confirmTimers.set(slot, setTimeout(() => { slot.textContent = ""; }, ms));
}

// A row that was just created or changed holds the band ground for 1.6 s.
export function flashRow(el) {
  if (!el) return;
  el.classList.add("is-changed");
  setTimeout(() => el.classList.remove("is-changed"), 1600);
}

// ---- running an action from a button -------------------------------------------------

// run(button, async () => { ... }) keeps the label, sets aria-busy and disabled while the
// action runs. A failure is shown where the action happened: in the open dialog when the
// button is inside one, otherwise in the page's message area. Pass { onError } to place it
// yourself, { fallback } for the sentence used when the cause is not a known one.
export async function run(button, fn, { onError, fallback } = {}) {
  if (button.disabled) return undefined;
  button.disabled = true;
  button.setAttribute("aria-busy", "true");
  try {
    return await fn();
  } catch (err) {
    if (onError) onError(err);
    else reportError(err, button, fallback);
    return undefined;
  } finally {
    button.disabled = false;
    button.removeAttribute("aria-busy");
  }
}

export function reportError(err, near, fallback) {
  if (isSessionError(err)) return;
  if (!(err && (err.friendly || err.status !== undefined || err.code !== undefined))) console.error(err);
  const host = near && near.closest ? near.closest("dialog.dialog") : null;
  const ctl = host && controllers.get(host);
  if (ctl) ctl.setError(err, fallback);
  else message(err, { kind: "error", fallback });
}

// ---- dialog and sheet ------------------------------------------------------------------

// Every open dialog is named in the URL hash query (dialog=<name>), so the Back button
// closes it, which is what a phone user expects of a full-height sheet. Closing with a
// button goes back in history. The router in main.js ignores hash changes that only
// touch this parameter.
const controllers = new WeakMap();
const stack = [];
let settle = Promise.resolve();

function hashState() {
  const raw = location.hash.replace(/^#/, "");
  const at = raw.indexOf("?");
  return { path: at < 0 ? raw : raw.slice(0, at), params: new URLSearchParams(at < 0 ? "" : raw.slice(at + 1)) };
}
function hashWith(name) {
  const { path, params } = hashState();
  if (name) params.set("dialog", name); else params.delete("dialog");
  const qs = params.toString();
  return `${location.pathname}${location.search}#${path || "/"}${qs ? `?${qs}` : ""}`;
}
export function dialogInUrl() { return hashState().params.get("dialog") || ""; }
export function openDialogName() { return stack.length ? stack[stack.length - 1].name : ""; }
// Resolves when no history step of a closing dialog is still pending. navigate() waits for it.
export function dialogsSettled() { return settle; }

function syncDialogs() {
  const wanted = dialogInUrl();
  // A dialog whose URL step is still waiting (opened while another one closes) is left alone.
  while (stack.length) {
    const top = stack[stack.length - 1];
    if (!top.pushed || top.name === wanted) break;
    top.close("back", true);
  }
}
window.addEventListener("popstate", syncDialogs);
window.addEventListener("hashchange", syncDialogs);

function goBack() {
  settle = new Promise((resolve) => {
    let done = false;
    const finish = () => { if (done) return; done = true; window.removeEventListener("popstate", finish); resolve(); };
    window.addEventListener("popstate", finish);
    setTimeout(finish, 400);
    history.back();
  });
  return settle;
}

// Closes every open dialog without touching history (sign-out, session end).
export function closeAllDialogs() {
  while (stack.length) stack[stack.length - 1].close("route", true);
}

const stillMotion = window.matchMedia("(prefers-reduced-motion: reduce)");
const FOCUSABLE = "input:not([type=hidden]):not(:disabled), select:not(:disabled), textarea:not(:disabled), button:not(:disabled), a[href], summary";

// dialog({
//   name: "create-key",            appears in the URL as dialog=create-key
//   title: "Create key",
//   body: node | [nodes],
//   submitLabel: "Create key",     omit for a dialog without a submit button
//   submitKind: "primary" | "danger" | "quiet" | "default",
//   cancelLabel: "Cancel",         null for none
//   onSubmit: async (ctl) => {},   throw to show an error: a FieldError marks its field, anything
//                                  else appears in a .msg-error at the top of the body
//   fallback: "sentence",          used for errors that are not a known gateway case
//   onClose: (reason) => {},       reason: "cancel" | "submit" | "back" | "route"
//   initialFocus: element | "cancel" | "submit",   default: the first control in the body
//   returnFocus: element | () => element,          default: what had focus when it opened
//   wide: false, class: "",
// }) -> ctl { el, form, body, foot, submit, confirm, close(reason), setError(err), clearErrors(),
//             setTitle(text), closed (Promise<reason>) }
//
// A native <dialog> opened with showModal(): focus is trapped, Esc cancels. At 640 px and
// below base.css turns it into a full-height sheet.
export function dialog(opts) {
  const name = opts.name || "dialog";
  const titleId = nextId("dlg-t");
  const title = h("h2", { id: titleId }, opts.title || "");
  const errorSlot = h("div", { class: "dialog-msg" });
  const body = h("div", { class: "dialog-body" }, errorSlot, opts.body);
  const confirm = confirmSlot();
  const kind = opts.submitKind || "primary";
  const cancel = opts.cancelLabel === null ? null
    : h("button", { class: "btn", type: "button", dataset: { role: "cancel" } }, opts.cancelLabel || "Cancel");
  const submit = opts.submitLabel
    ? h("button", { class: `btn${kind === "default" ? "" : ` btn-${kind}`}`, type: "submit" }, opts.submitLabel) : null;
  const foot = h("footer", { class: "dialog-foot", hidden: !cancel && !submit }, confirm, cancel, submit);
  const closeBtn = h("button", { class: "icon-btn", type: "button", "aria-label": "Close" }, icon("close"));
  const form = h("form", { class: "dialog-form", method: "dialog", novalidate: true },
    h("header", { class: "dialog-head" }, title, closeBtn), body, foot);
  const el = h("dialog", { class: `dialog${opts.wide ? " dialog-wide" : ""}${opts.class ? ` ${opts.class}` : ""}`, "aria-labelledby": titleId }, form);

  const opener = document.activeElement;
  let closed = false;
  let resolveClosed;
  const closedPromise = new Promise((resolve) => { resolveClosed = resolve; });

  const ctl = {
    name, el, form, body, foot, submit, cancel, confirm,
    pushed: false,
    closed: closedPromise,
    setTitle(text) { title.textContent = text; },
    clearErrors() {
      errorSlot.replaceChildren();
      clearFieldErrors(body);
    },
    setError(err, fallback) {
      if (isSessionError(err)) return;
      if (err instanceof FieldError && err.control) {
        const fold = err.control.closest("details");
        if (fold) fold.open = true;
        setFieldError(err.control, err.message);
        const box = err.control.closest(".field, .cap-field");
        if (box) box.scrollIntoView({ block: "nearest" });
        err.control.focus({ preventScroll: true });
        return;
      }
      const box = messageBox(err, { kind: "error", fallback: fallback || opts.fallback });
      errorSlot.replaceChildren(box);
      body.scrollTop = 0;
      box.focus();
    },
    // close(reason): fromHistory is true when the Back button (or a route change) already
    // moved the URL, so no history step is taken.
    close(reason = "cancel", fromHistory = false) {
      if (closed) return settle;
      closed = true;
      const at = stack.indexOf(ctl);
      if (at >= 0) stack.splice(at, 1);
      if (el.open) el.close();
      // base.css fades a closed dialog out in 100 ms; the element goes after that. A route
      // change and reduced motion remove it at once.
      if (reason === "route" || stillMotion.matches) el.remove(); else setTimeout(() => el.remove(), 140);
      const target = typeof opts.returnFocus === "function" ? opts.returnFocus() : opts.returnFocus;
      const back = target && target.isConnected ? target : (opener && opener.isConnected && opener !== document.body ? opener : null);
      if (back && reason !== "route") back.focus();
      if (opts.onClose) opts.onClose(reason);
      resolveClosed(reason);
      if (!fromHistory && ctl.pushed && dialogInUrl() === name) return goBack();
      return settle;
    },
  };

  closeBtn.addEventListener("click", () => ctl.close("cancel"));
  if (cancel) cancel.addEventListener("click", () => ctl.close("cancel"));
  el.addEventListener("cancel", (event) => { event.preventDefault(); ctl.close("cancel"); });
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    if (!submit || !opts.onSubmit) { ctl.close("submit"); return; }
    ctl.clearErrors();
    run(submit, () => opts.onSubmit(ctl), { onError: (err) => ctl.setError(err) });
  });

  clearOnEdit(body);
  controllers.set(el, ctl);
  stack.push(ctl);
  document.body.append(el);
  el.showModal();
  let first = opts.initialFocus;
  if (first === "cancel") first = cancel;
  else if (first === "submit") first = submit;
  if (!first || typeof first === "string") first = body.querySelector(FOCUSABLE) || submit || cancel || closeBtn;
  first.focus();

  // The URL step waits for a previous dialog's "back" to finish (create -> reveal).
  settle.then(() => {
    if (closed) return;
    history.pushState({ dialog: name }, "", hashWith(name));
    ctl.pushed = true;
  });
  return ctl;
}

// confirmDialog({ title, message, confirmLabel, cancelLabel, danger = true }) -> Promise<boolean>
// A destructive confirm opens with focus on Cancel; its button repeats the verb and object.
// cancelLabel replaces "Cancel" where that word would be ambiguous ("Cancel payment").
export function confirmDialog({ title, message: text, confirmLabel = "Confirm", cancelLabel = "Cancel", danger = true, name = "confirm", returnFocus }) {
  return new Promise((resolve) => {
    let answer = false;
    dialog({
      name, title,
      body: h("p", { class: "dialog-text" }, text),
      submitLabel: confirmLabel, submitKind: danger ? "danger" : "primary", cancelLabel,
      initialFocus: "cancel", returnFocus,
      onSubmit: (ctl) => { answer = true; ctl.close("submit"); },
      onClose: () => { settle.then(() => resolve(answer)); },
    });
  });
}

// ---- menu (row "more", account) -----------------------------------------------------------

// withMenu(button, { label: "Actions for staging", items: [{ label, onSelect } | { label, href } | "hr"] })
//   -> [button, menuElement]   place both next to each other (h() flattens the array)
// The menu is a popover opened by the button's popovertarget. It is positioned under the
// button with right edges aligned, and above it when there is no room below.
export function withMenu(button, { label, items }) {
  const id = nextId("menu");
  const el = h("div", { class: "menu", id, popover: "auto", role: "menu", "aria-label": label || null });
  for (const item of items) {
    if (!item) continue;
    if (item === "hr") { el.append(h("hr")); continue; }
    const node = item.href
      ? h("a", { role: "menuitem", href: item.href }, item.label)
      : h("button", { role: "menuitem", type: "button" }, item.label);
    node.addEventListener("click", () => {
      el.hidePopover();
      if (item.onSelect) item.onSelect(button);
    });
    el.append(node);
  }
  button.setAttribute("popovertarget", id);
  button.setAttribute("aria-haspopup", "menu");
  button.setAttribute("aria-expanded", "false");

  const place = () => {
    const anchor = button.getBoundingClientRect();
    const box = el.getBoundingClientRect();
    let left = anchor.right - box.width;
    left = Math.max(8, Math.min(left, window.innerWidth - box.width - 8));
    let top = anchor.bottom + 4;
    if (top + box.height > window.innerHeight - 8) top = Math.max(8, anchor.top - 4 - box.height);
    el.style.setProperty("left", `${Math.round(left)}px`);
    el.style.setProperty("top", `${Math.round(top)}px`);
  };
  const closeOnScroll = () => { if (el.matches(":popover-open")) el.hidePopover(); };
  el.addEventListener("beforetoggle", (event) => {
    if (event.newState !== "open") return;
    requestAnimationFrame(() => {
      place();
      const first = el.querySelector('[role="menuitem"]');
      if (first) first.focus();
    });
  });
  el.addEventListener("toggle", (event) => {
    const open = event.newState === "open";
    button.setAttribute("aria-expanded", String(open));
    if (open) window.addEventListener("scroll", closeOnScroll, { passive: true, once: true });
  });
  el.addEventListener("keydown", (event) => {
    const list = [...el.querySelectorAll('[role="menuitem"]')];
    const at = list.indexOf(document.activeElement);
    let next = -1;
    if (event.key === "ArrowDown") next = (at + 1) % list.length;
    else if (event.key === "ArrowUp") next = (at - 1 + list.length) % list.length;
    else if (event.key === "Home") next = 0;
    else if (event.key === "End") next = list.length - 1;
    else if (event.key === "Tab") { el.hidePopover(); return; }
    if (next >= 0) { event.preventDefault(); list[next].focus(); }
  });
  return [button, el];
}

// ---- tables -------------------------------------------------------------------------------

// table(columns, rows, options) -> <table class="ledger" role="table"> with thead and tbody
//   columns: [{ label, cell(row) -> node | string, align: "right", cls: "mono", head: "class" }]
//   options: caption (visually hidden), class (extra classes, e.g. "reqs"), empty (node shown
//            instead when there are no rows), onRow(row) (the first cell gets a .row-btn),
//            rowClass(row), foot (array of <tr> for a tfoot)
// Right-aligned columns get class "r num". ARIA table roles are set on every part, so a
// table that is restacked with CSS grid on phones keeps its semantics.
export function table(columns, rows, { onRow, empty, caption, class: cls, rowClass, foot } = {}) {
  if (!rows.length && empty) return empty;
  const head = h("tr", { role: "row" }, columns.map((c) => h("th", {
    role: "columnheader", scope: "col", class: [c.align === "right" ? "r" : "", c.head || ""].join(" ").trim() || null,
  }, c.label)));
  const body = h("tbody", { role: "rowgroup" }, rows.map((row) => {
    const tr = h("tr", { role: "row", class: [onRow ? "is-clickable" : "", rowClass ? rowClass(row) || "" : ""].join(" ").trim() || null },
      columns.map((c, i) => {
        let content = c.cell(row);
        if (onRow && i === 0) content = h("button", { class: "row-btn", type: "button", onclick: (event) => { event.stopPropagation(); onRow(row); } }, content);
        return h("td", { role: "cell", class: [c.align === "right" ? "r num" : "", c.cls || ""].join(" ").trim() || null }, content);
      }));
    if (onRow) tr.addEventListener("click", (event) => { if (!event.target.closest("button, a, input, select")) onRow(row); });
    return tr;
  }));
  return h("table", { class: `ledger${cls ? ` ${cls}` : ""}`, role: "table" },
    caption ? h("caption", { class: "sr-only" }, caption) : null,
    h("thead", { role: "rowgroup" }, head), body,
    foot && foot.length ? h("tfoot", { role: "rowgroup" }, foot) : null);
}

// pager({ page, pageSize, total, onPage }) -> <nav class="pager"> or null for a single page.
export function pager({ page, pageSize, total, onPage, label = "Pages" }) {
  const pages = Math.max(1, Math.ceil(total / pageSize));
  if (pages <= 1) return null;
  const from = (page - 1) * pageSize + 1;
  const to = Math.min(page * pageSize, total);
  return h("nav", { class: "pager", "aria-label": label },
    h("span", { class: "num" }, `Rows ${count(from)} to ${count(to)} of ${count(total)}`),
    h("button", { class: "btn btn-sm", type: "button", disabled: page <= 1, onclick: () => onPage(page - 1) }, "Previous"),
    h("button", { class: "btn btn-sm", type: "button", disabled: page >= pages, onclick: () => onPage(page + 1) }, "Next"));
}

// ---- forms ---------------------------------------------------------------------------------

// field("Name", inputElement, "Help text.", { labelEnd: node }) -> <div class="field">
// The label is tied to the control, the help text to aria-describedby. `control` may be
// wrapped (an .input-row with a button): pass { wrap: node } to place that node instead.
// labelEnd (a link such as "Forgot password") is drawn at the right end of the label's line
// but comes after the control in the document, so Tab goes from one field to the next.
export function field(label, control, help, { labelEnd, wrap } = {}) {
  const id = control.id || nextId("f");
  control.id = id;
  const labelEl = h("label", { for: id }, label);
  let helpEl = null;
  if (help) {
    helpEl = h("p", { class: "help", id: `${id}-help` }, help);
    control.setAttribute("aria-describedby", `${id}-help`);
  }
  if (labelEnd) labelEnd.classList.add("label-end");
  return h("div", { class: `field${labelEnd ? " field-split" : ""}` }, labelEl, wrap || control, labelEnd || null, helpEl);
}

// passwordField("Password", input, "8 to 20 characters.", { labelEnd }) -> a field whose
// input has a "Show" / "Hide" text button inside it.
export function passwordField(label, input, help, opts = {}) {
  const id = input.id || nextId("f");
  input.id = id;
  // a shown password is plain text: keep it away from spelling services and auto-capitals
  input.setAttribute("spellcheck", "false");
  input.setAttribute("autocapitalize", "none");
  const toggle = h("button", { class: "link-btn input-end", type: "button", "aria-pressed": "false", "aria-controls": id, "aria-label": "Show password" }, "Show");
  toggle.addEventListener("click", () => {
    const show = input.type === "password";
    input.type = show ? "text" : "password";
    toggle.textContent = show ? "Hide" : "Show";
    toggle.setAttribute("aria-pressed", String(show));
  });
  return field(label, input, help, { ...opts, wrap: h("div", { class: "input-wrap" }, input, toggle) });
}

// setFieldError(control, "Give the key a name.") marks the field invalid and puts the
// sentence in place of its help text. clearFieldErrors(root) restores every field in root.
export function setFieldError(control, text) {
  const box = control.closest(".field, .cap-field");
  if (!box) return;
  const id = control.id || (control.id = nextId("f"));
  box.classList.add("is-invalid");
  control.setAttribute("aria-invalid", "true");
  const help = box.querySelector(":scope > .help");
  if (help) help.hidden = true;
  let error = box.querySelector(":scope > .error");
  if (!error) { error = h("p", { class: "error", id: `${id}-err` }); box.append(error); }
  error.textContent = text;
  control.setAttribute("aria-describedby", error.id);
}
function clearFieldError(box) {
  box.classList.remove("is-invalid");
  const error = box.querySelector(":scope > .error");
  if (error) error.remove();
  const help = box.querySelector(":scope > .help");
  if (help) help.hidden = false;
  for (const control of box.querySelectorAll('[aria-invalid="true"]')) {
    control.removeAttribute("aria-invalid");
    if (help && help.id) control.setAttribute("aria-describedby", help.id); else control.removeAttribute("aria-describedby");
  }
}
export function clearFieldErrors(root) {
  for (const box of root.querySelectorAll(".is-invalid")) clearFieldError(box);
}
// clearOnEdit(form): a field's error goes away as soon as the customer changes that field.
export function clearOnEdit(root) {
  const onEdit = (event) => {
    const box = event.target.closest && event.target.closest(".is-invalid");
    if (box && root.contains(box)) clearFieldError(box);
  };
  root.addEventListener("input", onEdit);
  root.addEventListener("change", onEdit);
  return root;
}

// segmented([{ label, value }], current, onChange, { label: "Period", class: "seg-stretch" })
//   -> <div class="seg" role="group">; el.set(value) changes the pressed segment silently.
export function segmented(options, value, onChange, { label, class: cls } = {}) {
  const press = (v) => buttons.forEach((b, i) => b.setAttribute("aria-pressed", String(options[i].value === v)));
  const buttons = options.map((opt) => h("button", {
    type: "button", "aria-pressed": String(opt.value === value),
    onclick: () => { if (opt.value === wrap.value) return; wrap.value = opt.value; press(opt.value); onChange(opt.value); },
  }, opt.label));
  const wrap = h("div", { class: `seg${cls ? ` ${cls}` : ""}`, role: "group", "aria-label": label || null }, buttons);
  wrap.value = value;
  wrap.set = (v) => { wrap.value = v; press(v); };
  return wrap;
}

// ---- the cap field (spec 5.2): the largest control of its dialog -----------------------------

// capField({
//   value: 100000,        the cap in the display currency; 0 or undefined leaves it empty
//   spent: 0,             USD already spent by the key (drawn as the preview's fill)
//   presets: [...],       display amounts; default config.console.capPresets
//   increments: false,    true: the chips add to `value` ("+ Rp 25.000")
//   help: "sentence",     under the preview
//   note: node,           an extra line under the preview ("Rp 48.200 of this cap is already spent.")
//   onInput: (amount) => {},
//   preview: true,        false: no meter and no "Stops at" highlighter. For an amount that is not
//                         a cap (the payment amount on Billing): the highlighter is for caps only
//   name: "cap", tag: "Required", presetsLabel, maxPresets: 4,   wording of a non-cap use
// }) -> { el, input, read() -> amount in the display currency, set(amount) }
//
// The digits are regrouped while typing ("100000" -> "100.000") and the caret is kept. In a
// currency without decimals a decimal part is never read as more rupiah: a pasted
// "Rp 100.000,00" is 100.000, and a typed "," followed by one or two digits adds nothing.
// The preview is the meter the key will have, with a tick scale; "Stops at" carries the
// view's one highlighter.
export function capField({
  value = 0, spent = 0, presets, increments = false, help, note, label = "Spend cap", onInput,
  preview: withPreview = true, name = "cap", tag = "Required", presetsLabel, maxPresets = 4,
} = {}) {
  const id = nextId("cap");
  const whole = config.currency.decimals === 0;
  const base = Number(value) || 0;
  const list = (presets || config.console.capPresets || []).slice(0, increments ? 3 : maxPresets);
  const input = h("input", {
    class: "num", id, name, type: "text", inputmode: whole ? "numeric" : "decimal", autocomplete: "off",
    "aria-describedby": `${id}-help`, value: base > 0 ? formatAmount(base) : "",
  });
  const chips = list.map((amount) => h("button", { class: "chip num", type: "button", "aria-pressed": "false" },
    increments ? `+\u00A0${moneyDisplay(amount)}` : moneyDisplay(amount)));
  const zero = h("span", { class: "cap-zero num" }, `${money(spent)} spent`);
  const flag = h("span", { class: "cap-flag" });
  const preview = withPreview ? h("div", { class: "cap-preview" }, zero, flag) : null;
  const helpEl = h("p", { class: "help", id: `${id}-help` },
    help || "Checked before every request. When it is spent, this key stops answering. You can change it later.");
  const el = h("div", { class: "cap-field cap-console" },
    h("div", { class: "cap-head" }, h("label", { for: id }, label), tag ? h("span", { class: "quiet" }, tag) : null),
    h("div", { class: "cap-input" }, h("span", { class: "cap-rp", "aria-hidden": "true" }, currencyMark()), input),
    list.length ? h("div", { class: "presets", role: "group", "aria-label": presetsLabel || (increments ? "Raise the cap by" : "Common caps") }, chips) : null,
    preview, note ? h("p", { class: "cap-note" }, note) : null, helpEl);

  const read = () => parseAmount(input.value);
  let drawn = null;
  const draw = () => {
    const amount = read();
    chips.forEach((chip, i) => chip.setAttribute("aria-pressed", String(amount > 0 && amount === (increments ? base + list[i] : list[i]))));
    if (!withPreview) return;
    fill(flag, amount > 0 ? ["Stops at ", highlightDisplay(amount)] : null);
    flag.hidden = !(amount > 0);
    const capUsd = fromDisplay(amount);
    const ratio = capUsd > 0 ? spent / capUsd : 0;
    // Without an amount there is no cap to draw: the whole track is hatched, with no tick.
    const state = !(capUsd > 0) ? "nocap" : spent >= capUsd ? "reached" : ratio >= 0.8 ? "near" : "within";
    const next = meter({ size: "row", scale: amount > 0, spent, cap: capUsd, state, label: "Preview of the cap" });
    if (drawn) drawn.replaceWith(next); else preview.append(next);
    drawn = next;
  };

  // Regroup the digits and keep the caret after the same digit it was after. `loose`: the
  // value did not come from a key press (autofill, a script), so it may carry a decimal part.
  const regroup = (loose) => {
    if (!whole) return;
    const caret = input.selectionStart ?? input.value.length;
    const all = loose ? wholeDigits(input.value) : input.value.replace(/\D+/g, "");
    const digits = all.replace(/^0+(?=\d)/, "");
    const text = digits ? formatAmount(Number(digits)) : "";
    if (text === input.value) return;
    const digitsBefore = Math.max(0, input.value.slice(0, caret).replace(/\D+/g, "").length - (all.length - digits.length));
    input.value = text;
    let pos = 0;
    for (let seen = 0; pos < text.length && seen < digitsBefore; pos += 1) if (/\d/.test(text[pos])) seen += 1;
    try { input.setSelectionRange(pos, pos); } catch { /* not focused */ }
  };
  const changed = (loose = false) => {
    regroup(loose);
    if (el.classList.contains("is-invalid")) clearFieldError(el);
    draw();
    if (onInput) onInput(read());
  };
  // Text that arrives in one piece (a paste, a drop, a replacement): its whole units go in.
  const insert = (text) => {
    const digits = wholeDigits(text);
    const start = input.selectionStart ?? input.value.length;
    if (digits) input.setRangeText(digits, start, input.selectionEnd ?? start, "end");
    changed();
  };
  // Digits typed after a decimal separator at the end of the amount wait here: one or two
  // are a decimal part and are dropped; a third makes them a group ("1,500") and they go in.
  let tail = null;
  const atEnd = () => input.selectionStart === input.value.length && input.selectionEnd === input.value.length;
  input.addEventListener("beforeinput", (event) => {
    const text = event.data;
    if (!whole || !event.cancelable || typeof text !== "string" || !/^insert(Text|ReplacementText|FromPaste|FromDrop)$/.test(event.inputType)) { tail = null; return; }
    if (text.length > 1) {
      tail = null;
      if (/^\d+$/.test(text)) return;                       // plain digits go in as they are
      event.preventDefault();
      insert(text);
    } else if (!/\d/.test(text)) {
      // a typed separator is never part of the amount; the field groups the digits itself
      event.preventDefault();
      tail = text === decimalSeparator() && input.value && atEnd() ? "" : null;
    } else if (tail !== null && atEnd()) {
      event.preventDefault();
      tail += text;
      if (tail.length === 3) { const group = tail; tail = null; insert(group); }
    } else tail = null;
  });
  input.addEventListener("paste", (event) => {
    if (!whole || !event.clipboardData) return;
    event.preventDefault();
    tail = null;
    insert(event.clipboardData.getData("text"));
  });
  input.addEventListener("input", (event) => {
    const typed = /^(insert(Text|CompositionText|FromComposition)|delete|history)/.test(event.inputType || "");
    const piece = event.data;
    if (whole && typed && typeof piece === "string" && piece.length > 1 && /\D/.test(piece)) {
      // text put in as one piece with no "beforeinput" before it (an input method, a script)
      const end = input.selectionStart ?? input.value.length;
      const start = end - piece.length;
      if (start >= 0 && input.value.slice(start, end) === piece) { input.setRangeText(wholeDigits(piece), start, end, "end"); changed(); return; }
      changed(true);
      return;
    }
    changed(!typed);
  });
  input.addEventListener("blur", () => { tail = null; if (!whole && read() > 0) input.value = formatAmount(read()); });
  chips.forEach((chip, i) => chip.addEventListener("click", () => {
    tail = null;
    input.value = formatAmount(increments ? base + list[i] : list[i]);
    if (el.classList.contains("is-invalid")) clearFieldError(el);
    draw();
    if (onInput) onInput(read());
  }));
  draw();
  return {
    el, input, read,
    set(amount) { tail = null; input.value = amount > 0 ? formatAmount(amount) : ""; draw(); },
  };
}

// The reveal component (spec 8.5): one secret in mono on the code surface, wrapping, with
// its copy action as a primary button beside it.
export function revealBlock(secret, copyLabel = "Copy key") {
  return h("div", { class: "reveal" },
    codeLine(secret, { copyLabel: "", strong: true }),
    siteCopyButton(() => secret, copyLabel, { class: "btn btn-primary" }));
}

// ---- empty, loading, error --------------------------------------------------------------------

// emptyState({ title: "No keys yet", text: "A key needs a name and a cap.", action: buttonOrLink })
// No illustration, no icon.
export function emptyState(opts = {}) {
  return h("div", { class: "empty" },
    h(`h${opts.level || 2}`, null, opts.title), opts.text ? h("p", null, opts.text) : null, opts.action || null);
}

// skeleton("rows", 3) | skeleton("figure") | skeleton("lines") | skeleton("page")
// Blocks in the shape of the content, with one visually hidden "Loading" status.
export function skeleton(kind = "rows", n = 3) {
  const parts = [];
  if (kind === "figure" || kind === "page") parts.push(h("span", { class: "skel skel-fig" }));
  if (kind === "lines" || kind === "page") parts.push(h("span", { class: "skel skel-w70" }), h("span", { class: "skel skel-w50" }));
  if (kind === "rows" || kind === "page") for (let i = 0; i < n; i += 1) parts.push(h("div", { class: "skel skel-row" }));
  return h("div", { class: `skel-group skel-${kind}`, role: "status" }, h("span", { class: "sr-only" }, "Loading"), parts);
}
// errorBox(err, retry, fallback) -> <div class="errbox" role="alert">: one sentence in our
// words, the request ID when there is one, and "Try again".
export function errorBox(err, retry, fallback) {
  const generic = !err?.friendly;
  return h("div", { class: "errbox", role: "alert" },
    h("p", null, errorText(err, fallback)),
    generic && err?.requestId ? h("p", { class: "note" }, "Request ID ", h("span", { class: "mono" }, err.requestId)) : null,
    retry ? h("button", { class: "btn btn-sm", type: "button", onclick: retry }, "Try again") : null);
}

const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

// loadRegion(region, load, render, { skeleton: node, fallback }) fills one data region in the
// order of spec 5.17:
//   - first load: nothing for 200 ms, then the skeleton, held for at least 400 ms
//   - refetch (the region already has content): the old content at 50% with aria-busy
//   - failure: an error box with "Try again" inside the region
//   - success: render(data) returns the node(s) that replace the region's content
// Returns a promise of true (rendered) or false (failed, or overtaken by a newer call).
const regionRuns = new WeakMap();
export async function loadRegion(region, load, render, { skeleton: skel, fallback } = {}) {
  const runId = (regionRuns.get(region) || 0) + 1;
  regionRuns.set(region, runId);
  const current = () => regionRuns.get(region) === runId;
  const refetch = region.childElementCount > 0 && !region.querySelector(":scope > .skel-group, :scope > .errbox");
  let shownAt = 0;
  let timer = 0;
  region.setAttribute("aria-busy", "true");
  if (refetch) region.classList.add("is-refetching");
  else {
    region.replaceChildren();
    timer = setTimeout(() => { if (current()) { region.replaceChildren(skel || skeleton("rows", 3)); shownAt = Date.now(); } }, 200);
  }
  const done = () => { clearTimeout(timer); region.classList.remove("is-refetching"); region.removeAttribute("aria-busy"); };
  try {
    const data = await load();
    if (shownAt) await wait(Math.max(0, 400 - (Date.now() - shownAt)));
    if (!current()) return false;
    done();
    const out = render(data);
    region.replaceChildren(...[out].flat().filter(Boolean));
    return true;
  } catch (err) {
    if (!current()) return false;
    done();
    if (isSessionError(err)) return false;
    if (!(err && (err.friendly || err.status !== undefined || err.code !== undefined))) console.error(err);
    region.replaceChildren(errorBox(err, () => loadRegion(region, load, render, { skeleton: skel, fallback }), fallback));
    return false;
  }
}

// ---- small shared parts -------------------------------------------------------------------------

// selectBox(selectElement) -> <span class="select-wrap"> : the select with its chevron
// (base.css 4.4). Use it as field(label, select, help, { wrap: selectBox(select) }).
export function selectBox(select) {
  return h("span", { class: "select-wrap" }, select,
    h("svg", { class: "select-chev", viewBox: "0 0 10 10", width: "10", height: "10", "aria-hidden": "true", focusable: "false" },
      h("path", { d: "M1 3.5l4 4 4-4" })));
}
