// Operator helpers shared by the views: the rupiah rate, units <-> rupiah, step-up proofs,
// confirmations with a note, the amount input, CSV downloads and a few formatters.
//
// Components, tokens and money formatting come from /assets/js/site.js and /shared/ui.js
// (the customer console's toolkit, imported, not copied); this file only adds what an
// operator needs on top.
import { config, count, fmtDate, formatAmount, h, money, moneyDisplay, parseAmount, wholeDigits } from "/assets/js/site.js";
import { FieldError, Notice, dialog, field, nextId, quotaPerUnit, setFieldError, table as uiTable } from "/shared/ui.js";
import * as api from "./api.js";

// ---- the rupiah rate ------------------------------------------------------------------

// The billing service's PAY_IDR_PER_USD is the rate customers pay; the website's config.js
// carries a copy. Money here is shown at the billing rate when the service answers, else at
// the website's rate. site.js reads config.currency at every call, so the rate is set there.
const rateState = { websiteRate: 0, billingRate: 0, source: "website" };

// Runs once at start, before anything is formatted (site.js caches number formats by
// locale on first use). Without /config.js the site falls back to US dollars; the operator
// console always shows rupiah, so the currency is set to rupiah here.
export function initCurrency() {
  const cur = config.currency;
  if (cur.code !== "IDR") {
    console.warn("Operator console: /config.js did not set rupiah. Showing rupiah anyway; amounts use the billing service's rate once it answers.");
    cur.code = "IDR";
    cur.locale = "id-ID";
    cur.decimals = 0;
    cur.symbol = "Rp";
    cur.rate = 0;
    cur.configured = true;
  }
  rateState.websiteRate = Number(cur.rate) || 0;
}

export function applyBillingRate(rate) {
  const value = Number(rate);
  if (!(value > 0)) return;
  rateState.billingRate = value;
  rateState.source = "billing";
  config.currency.rate = value;
}

// { rate, source: "billing" | "website", websiteRate, billingRate, mismatch }
export function rateInfo() {
  const { websiteRate, billingRate, source } = rateState;
  return {
    rate: Number(config.currency.rate) || 0,
    source, websiteRate, billingRate,
    mismatch: Boolean(billingRate && websiteRate && billingRate !== websiteRate),
  };
}

// ---- gateway units <-> rupiah ------------------------------------------------------------

export function unitsToUsd(units) { return (Number(units) || 0) / quotaPerUnit(); }
export function unitsMoney(units, opts) { return money(unitsToUsd(units), opts); }
export function unitsToRupiah(units) { return unitsToUsd(units) * (Number(config.currency.rate) || 0); }

// Rupiah -> units with the billing service's rounding (BUILD.md: computed once, rounded up,
// integer arithmetic), so a credit made here reads back like a paid order of that amount.
export function rupiahToUnits(rupiah) {
  const rate = Math.round(Number(config.currency.rate) || 0);
  const rp = Math.round(Number(rupiah) || 0);
  if (!(rate > 0) || !(rp > 0)) return 0;
  return Math.floor((rp * quotaPerUnit() + rate - 1) / rate);
}

export function rupiah(amount, opts) { return moneyDisplay(amount, opts); }

// ---- small formatters -------------------------------------------------------------------------

// A timestamp in seconds (or an ISO string, which the billing service may send) -> seconds.
export function toUnix(value) {
  if (value === null || value === undefined || value === "") return 0;
  if (typeof value === "number") return value > 1e12 ? Math.floor(value / 1000) : value;
  const n = Number(value);
  if (Number.isFinite(n) && n > 0) return n > 1e12 ? Math.floor(n / 1000) : n;
  const t = Date.parse(String(value));
  return Number.isFinite(t) ? Math.floor(t / 1000) : 0;
}

// "12 Dec 14:32" (date and 24-hour time); "" for none.
export function when(value) {
  const ts = toUnix(value);
  if (!ts) return "";
  return `${fmtDate(ts, "day")} ${fmtDate(ts, "time")}`;
}
export function whenNode(value, empty = "") {
  const ts = toUnix(value);
  if (!ts) return empty ? h("span", { class: "quiet" }, empty) : "";
  return h("span", { class: "nowrap" }, h("span", { class: "num" }, fmtDate(ts, "day")), " ", h("span", { class: "mono" }, fmtDate(ts, "time")));
}

export function startOfToday() {
  const d = new Date();
  d.setHours(0, 0, 0, 0);
  return Math.floor(d.getTime() / 1000);
}
export function nowSeconds() { return Math.floor(Date.now() / 1000); }

export function num(n) { return h("span", { class: "num" }, count(n)); }

// The gateway's `other` column is a JSON string.
export function parseOther(value) {
  if (!value) return {};
  if (typeof value === "object") return value;
  try { return JSON.parse(value) || {}; } catch { return {}; }
}

// "0,075" style for ratios (up to six decimals, no trailing zeros), in the display locale.
const ratioFormat = new Intl.NumberFormat("id-ID", { maximumFractionDigits: 6 });
export function ratio(value) {
  const n = Number(value);
  return Number.isFinite(n) ? ratioFormat.format(n) : "";
}

// A state word with its shape, built from base.css's state marks without the key glossary.
//   kind: "on" (filled dot), "off" (hollow dot, quiet), "warn" (diamond, amber), "stop" (red stamp)
export function statusMark(kind, label) {
  const cls = { on: "state-within", off: "state-paused", warn: "state-near", stop: "state-reached" }[kind] || "state-paused";
  return h("span", { class: `state ${cls}` }, h("i", { "aria-hidden": "true" }), label);
}

// ---- the amount field (rupiah) ------------------------------------------------------------------

// amountInput({ value, onInput }) -> { input, read(), set(amount) }. Groups the digits while
// typing ("100000" -> "100.000"); a pasted "Rp 100.000,00" reads as 100.000, never 10.000.000.
export function amountInput({ value = 0, onInput, id } = {}) {
  const input = h("input", {
    class: "input num", type: "text", inputmode: "numeric", autocomplete: "off", spellcheck: false,
    id: id || nextId("amt"), value: value > 0 ? formatAmount(value) : "",
  });
  const regroup = () => {
    const caret = input.selectionStart ?? input.value.length;
    const digitsBefore = input.value.slice(0, caret).replace(/\D+/g, "").length;
    const digits = input.value.replace(/\D+/g, "").replace(/^0+(?=\d)/, "");
    const text = digits ? formatAmount(Number(digits)) : "";
    if (text !== input.value) {
      input.value = text;
      let pos = 0;
      for (let seen = 0; pos < text.length && seen < digitsBefore; pos += 1) if (/\d/.test(text[pos])) seen += 1;
      try { input.setSelectionRange(pos, pos); } catch { /* not focused */ }
    }
    if (onInput) onInput(parseAmount(input.value));
  };
  input.addEventListener("paste", (event) => {
    if (!event.clipboardData) return;
    event.preventDefault();
    const digits = wholeDigits(event.clipboardData.getData("text"));
    input.setRangeText(digits, input.selectionStart ?? input.value.length, input.selectionEnd ?? input.value.length, "end");
    regroup();
  });
  input.addEventListener("input", regroup);
  return {
    input,
    read: () => parseAmount(input.value),
    set(amount) { input.value = amount > 0 ? formatAmount(amount) : ""; if (onInput) onInput(parseAmount(input.value)); },
  };
}

// A rupiah field with the "Rp" mark before the input.
export function amountField(label, amount, help) {
  const wrap = h("div", { class: "ops-amount" }, h("span", { class: "ops-amount-rp", "aria-hidden": "true" }, "Rp"), amount.input);
  return field(label, amount.input, help, { wrap });
}

// A required note for money and status changes.
export function noteInput(placeholder = "Why, for the record. Example: refund for order TU-20261220-7K3QF9") {
  return h("textarea", { class: "input ops-note", rows: 2, maxlength: 500, placeholder, spellcheck: true });
}
export function readNote(control, what = "Write a short note: it is shown with the result.") {
  const note = control.value.trim().replace(/\s+/g, " ");
  if (note.length < 3) throw new FieldError(control, what);
  return note;
}

// ---- two-step dialogs: fill in, then confirm in the same dialog ----------------------------------

// confirmFlow({
//   name, title, body,                     the form
//   submitLabel,                           label of the first step ("Review")
//   review: async (ctl) => ({ lines, confirmLabel, danger })   validate; throw FieldError to stop
//   commit: async (ctl, reviewResult) => resultText            the action itself
//   onDone: (resultText) => {}
// })
// The second step replaces the form with a summary that names the target and the amount,
// and a button that repeats verb, object and amount. "Back" returns to the form.
export function confirmFlow({ name, title, body, submitLabel = "Review", review, commit, onDone, wide = false }) {
  let stage = "form";
  let reviewed = null;
  const formPart = h("div", { class: "ops-form" }, body);
  const summary = h("div", { class: "ops-review", hidden: true });
  const ctl = dialog({
    name, title, wide,
    body: [formPart, summary],
    submitLabel,
    onSubmit: async (c) => {
      if (stage === "form") {
        reviewed = await review(c);
        if (!reviewed) return;
        summary.replaceChildren(
          ...reviewed.lines.map((line) => (line instanceof Node ? line : h("p", { class: "dialog-text" }, line))),
        );
        formPart.hidden = true;
        summary.hidden = false;
        stage = "review";
        c.submit.textContent = reviewed.confirmLabel;
        c.submit.className = `btn ${reviewed.danger ? "btn-danger" : "btn-primary"}`;
        if (c.cancel) c.cancel.textContent = "Back";
        c.cancel.focus();
        return;
      }
      const result = await commit(c, reviewed);
      await c.close("submit");
      if (onDone) onDone(result);
    },
  });
  // "Back" on the review step returns to the form instead of closing.
  if (ctl.cancel) {
    ctl.cancel.addEventListener("click", (event) => {
      if (stage !== "review") return;
      event.stopImmediatePropagation();
      stage = "form";
      formPart.hidden = false;
      summary.hidden = true;
      ctl.submit.textContent = submitLabel;
      ctl.submit.className = "btn btn-primary";
      ctl.cancel.textContent = "Cancel";
      ctl.clearErrors();
      const first = formPart.querySelector("input, textarea, select");
      if (first) first.focus();
    }, { capture: true });
  }
  return ctl;
}

// ---- step-up proof ---------------------------------------------------------------------------

// withProof({ scope, context, title, text, actionLabel }, (proof) => promise)
// Asks for the account password or authenticator code (whichever the server accepts for the
// scope), gets a one-minute proof and runs the action with it at once. The proof is never
// kept. Resolves to the action's result, or undefined when the operator cancels.
export function withProof({ scope, context, title = "Confirm with your password", text, actionLabel = "Confirm" }, action) {
  return new Promise((resolve, reject) => {
    (async () => {
      let methods;
      try { methods = await api.verifyMethods(scope); } catch (err) { reject(err); return; }
      if (!methods.length) {
        reject(new Notice("This action needs an authenticator code, and this account has no two-factor sign-in. Turn it on in the built-in dashboard first."));
        return;
      }
      const method = methods.includes("2fa") ? "2fa" : methods[0];
      const isCode = method === "2fa";
      if (method !== "password" && !isCode) {
        reject(new Notice("This account confirms with a passkey, which this console does not support. Use the built-in dashboard for this action."));
        return;
      }
      const input = h("input", isCode
        ? { class: "input num", type: "text", inputmode: "numeric", autocomplete: "one-time-code", spellcheck: false }
        : { class: "input", type: "password", autocomplete: "current-password", spellcheck: false });
      let result;
      let done = false;
      dialog({
        name: "proof", title,
        body: [
          text ? h("p", { class: "dialog-text" }, text) : null,
          field(isCode ? "Authenticator code" : "Your password", input,
            isCode ? "The 6-digit code from your authenticator app, or a backup code." : "The password of the account you are signed in with."),
        ],
        submitLabel: actionLabel,
        onSubmit: async (ctl) => {
          const secret = input.value.trim();
          if (!secret) throw new FieldError(input, isCode ? "Enter the code." : "Enter your password.");
          let proof;
          try {
            proof = await api.verify({ scope, context, method, secret });
          } catch (err) {
            if (err.code === "SECURITY_VERIFICATION_FAILED") throw new FieldError(input, err.message);
            throw err;
          }
          result = await action(proof);
          done = true;
          await ctl.close("submit");
        },
        onClose: () => { if (done) resolve(result); else resolve(undefined); },
      });
    })();
  });
}

// ---- typed confirmation -----------------------------------------------------------------------

// typedConfirm({ title, text, word, confirmLabel }) -> Promise<boolean>. The operator types
// `word` (a provider's name) before the danger button works.
export function typedConfirm({ title, text, word, confirmLabel, name = "typed-confirm" }) {
  return new Promise((resolve) => {
    let ok = false;
    const input = h("input", { class: "input", type: "text", autocomplete: "off", spellcheck: false });
    dialog({
      name, title,
      body: [h("p", { class: "dialog-text" }, text), field(`Type ${word} to confirm`, input)],
      submitLabel: confirmLabel, submitKind: "danger", initialFocus: input,
      onSubmit: async (ctl) => {
        if (input.value.trim() !== word) throw new FieldError(input, `Type ${word} exactly as shown.`);
        ok = true;
        await ctl.close("submit");
      },
      onClose: () => resolve(ok),
    });
  });
}

// ---- downloads ------------------------------------------------------------------------------

function csvCell(value) {
  const text = String(value ?? "");
  // A leading =, +, - or @ would be read as a formula by spreadsheet programs.
  const safe = /^[=+\-@]/.test(text) ? `'${text}` : text;
  return /[",\r\n]/.test(safe) ? `"${safe.replace(/"/g, '""')}"` : safe;
}

// downloadCsv("codes.csv", [["name","code"], ["x","y"]]) through a Blob URL (no data leaves
// the browser). The URL is revoked once the download has started.
export function downloadCsv(filename, rows) {
  const text = `${rows.map((row) => row.map(csvCell).join(",")).join("\r\n")}\r\n`;
  const blob = new Blob([text], { type: "text/csv;charset=utf-8" });
  const url = URL.createObjectURL(blob);
  const link = h("a", { href: url, download: filename, hidden: true });
  document.body.append(link);
  link.click();
  link.remove();
  setTimeout(() => URL.revokeObjectURL(url), 10000);
}

// ---- passwords ------------------------------------------------------------------------------

// A random password from an alphabet without look-alike characters, from the browser's
// cryptographic generator.
export function randomPassword(length = 24) {
  const alphabet = "ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnpqrstuvwxyz23456789";
  const out = [];
  const bytes = new Uint8Array(length * 2);
  while (out.length < length) {
    crypto.getRandomValues(bytes);
    for (const b of bytes) {
      // reject bytes past the largest multiple of the alphabet size: no bias
      if (b < 256 - (256 % alphabet.length)) out.push(alphabet[b % alphabet.length]);
      if (out.length === length) break;
    }
  }
  return out.join("");
}

// ---- tables ---------------------------------------------------------------------------------

// ui.js's table() with two operator additions: a column whose cells carry "ops-hide-phone"
// hides its header too, and every table gets "ops-stack", which base.css's ledger turns
// into two-line rows on phones (ops.css) instead of a table that scrolls sideways.
export function table(columns, rows, options = {}) {
  const cols = columns.filter(Boolean).map((c) => (String(c.cls || "").includes("ops-hide-phone")
    ? { ...c, head: `${c.head || ""} ops-hide-phone`.trim() } : c));
  const el = uiTable(cols, rows, { ...options, class: `ops-stack${options.class ? ` ${options.class}` : ""}` });
  // On phones the heads are hidden; a number cell then reads its column name before it
  // ("Requests 256"), set from data-label in ops.css.
  if (el.tagName === "TABLE") {
    for (const tr of el.tBodies[0]?.rows || []) {
      [...tr.cells].forEach((td, i) => { if (cols[i] && cols[i].label) td.dataset.label = cols[i].label; });
    }
  }
  return el;
}

// ---- page bits ------------------------------------------------------------------------------

// facts([[label, value], ...]) -> <dl class="ops-facts"> two columns of label and value.
export function facts(rows, cls = "") {
  return h("dl", { class: `ops-facts${cls ? ` ${cls}` : ""}` },
    rows.filter(Boolean).map(([label, value]) => h("div", null, h("dt", null, label), h("dd", null, value === "" || value === null || value === undefined ? h("span", { class: "quiet" }, "None") : value))));
}

// A link to the built-in dashboard: same host, default HTTPS port (BUILD.md 0).
export function dashboardUrl(path = "/") {
  return `${location.protocol}//${location.hostname}${path}`;
}
export function dashboardLink(label = "Open the built-in dashboard", path = "/") {
  return h("a", { class: "link", href: dashboardUrl(path), target: "_blank", rel: "noopener" }, label);
}

// Shows an error in the field of a form that is not in a dialog.
export function markField(control, text) { setFieldError(control, text); control.focus(); }

export { Notice, FieldError };
