// Billing (spec 8.7): the balance and how long it lasts, how to buy credit, the top-up code
// field, the customer's payments, a statement of the period and the ledger of credit added.
//
// Buying credit has two forms. When our billing service offers online payment for this
// visitor (pay.js), the right-hand panel is "Add credit": an amount, a way to pay, then the
// payment provider's own page. Otherwise it is "Contact us to buy credit", as before.
// #/billing?order=<id> opens one payment above the panels and follows it until it settles;
// the provider sends the customer back there through /pay/return/.
//
// What the gateway can and cannot tell us:
//   - "Spent" is the gateway's usage summary of the period (the same figure as Overview).
//   - "Credit added" is read from the account's log. Credit added or taken back by the
//     billing service (or by support through the same account call) carries its exact units
//     in other.op; older kinds of entry carry their amounts as text. When an entry of the
//     period cannot be read, the statement shows "Spent" and "Balance" only.
//   - A log entry carries no order number: the list of payments comes from the billing service.
//   - There is no running balance per request anywhere.
import { config, contactHref, count, figure, fmtDate, fromDisplay, h, money, moneyDisplay, plural, signed } from "/assets/js/site.js";
import * as api from "../api.js";
import * as store from "../store.js";
import * as pay from "../pay.js";
import { runway } from "../chart.js";
import {
  capField, clearFieldErrors, clearOnEdit, confirmDialog, emptyState, errorBox, errorText, field, fill, loadRegion, messageBox, nextId, pageHead,
  pager, quotaPerUnit, quotaToUsd, run, sectionHead, segmented, setFieldError, skeleton,
} from "../ui.js";

const LEDGER_PAGE = 20;
const PAYMENTS_PAGE = 10;
const LOG_TOPUP = 1;      // top-up (a redeemed code, credit added or taken back through the account call)
const LOG_MANAGE = 3;     // support changed the balance
const LOG_SYSTEM = 4;     // credit granted by the gateway itself
const OP_ADD = "user.quota_add";
const OP_SUBTRACT = "user.quota_subtract";

const POLL_MS = 5000;               // an open payment is asked about every 5 s ...
const POLL_FOR_MS = 10 * 60 * 1000; // ... for 10 minutes, then the customer asks again
const CHANNEL_DELAY_MS = 400;       // typing pause before the ways to pay are asked for again
const EMAIL_RE = /^[^\s@]+@[^\s@]+\.[^\s@]+$/;
const ORDER_ID_RE = /^[A-Za-z0-9-]{1,64}$/;

// ---- reading credit entries from the log ------------------------------------------------

// The gateway writes amounts as "＄5.000000" (US dollars) or "2500000 点额度" (its own units).
// Any other form is left unread.
function amountsIn(text) {
  const found = [];
  const source = String(text || "");
  for (const m of source.matchAll(/[＄$]\s*([0-9][0-9,]*(?:\.[0-9]+)?)/g)) found.push(Number(m[1].replace(/,/g, "")));
  if (!found.length) for (const m of source.matchAll(/([0-9]+)\s*点额度/g)) found.push(Number(m[1]) / quotaPerUnit());
  return found.filter((n) => Number.isFinite(n));
}

// One log row -> { at, kind: "code" | "credit", usd, exact } or null when the row is not about
// credit. usd is null when the amount cannot be read, negative when credit was taken away.
// exact: the amount comes from the gateway's own figures, not from reading a sentence.
function creditEntry(row) {
  let other = {};
  try { other = JSON.parse(row.other || "{}") || {}; } catch { other = {}; }
  // Credit added or taken back through the gateway's account call: our billing service after a
  // payment, a reversal, or support. The sentence carries bare units ("Increased user quota by
  // 1533743"); other.op names the action and the units exactly.
  const op = other && typeof other.op === "object" && other.op ? other.op : null;
  if (row.type === LOG_TOPUP && op && (op.action === OP_ADD || op.action === OP_SUBTRACT)) {
    const units = Number(op.params && op.params.quota);
    const usd = Number.isFinite(units) && units > 0 ? units / quotaPerUnit() : null;
    return { at: row.created_at, kind: "credit", usd: usd === null ? null : op.action === OP_SUBTRACT ? -usd : usd, exact: usd !== null };
  }
  const parts = Array.isArray(other.content_parts) ? other.content_parts : [];
  const words = `${row.content || ""} ${parts.map((p) => (p && p.key) || "").join(" ")}`;
  let amounts = amountsIn(row.content);
  if (!amounts.length) amounts = parts.flatMap((p) => Object.values((p && p.params) || {}).flatMap((v) => amountsIn(v)));

  if (row.type === LOG_TOPUP) {
    return { at: row.created_at, kind: /redemption|redeem|兑换/i.test(words) ? "code" : "credit", usd: amounts.length ? amounts[0] : null, exact: false };
  }
  if (!amounts.length) return null;                                   // a note that carries no amount
  let usd = null;
  if (amounts.length === 1) usd = /减少|扣除|subtract|decrease|reduce|deduct|remove/i.test(words) ? -amounts[0] : amounts[0];
  else if (amounts.length === 2 && row.type === LOG_MANAGE) usd = amounts[1] - amounts[0];      // "from X to Y"
  return { at: row.created_at, kind: "credit", usd, exact: false };
}

function entryWords(entry) {
  if (entry.kind === "code") return "Top-up code redeemed";
  return entry.usd !== null && entry.usd < 0 ? "Credit removed" : "Credit added";
}

// Every credit entry of the account, newest first. `complete` is false when the log holds
// more entries than one request returns.
async function loadCredit() {
  const lists = await Promise.all([LOG_TOPUP, LOG_MANAGE, LOG_SYSTEM].map((type) => api.listLogs({ p: 1, page_size: 100, type })));
  let complete = true;
  let oldest = 0;
  const entries = [];
  for (const list of lists) {
    const items = list?.items || [];
    if ((Number(list?.total) || 0) > items.length) {
      complete = false;
      oldest = Math.max(oldest, items.length ? items[items.length - 1].created_at : 0);
    }
    for (const row of items) { const entry = creditEntry(row); if (entry) entries.push(entry); }
  }
  entries.sort((a, b) => b.at - a.at);
  return { entries, complete, oldest };
}

function safeLink(url) { return /^https?:\/\//i.test(String(url || "")) ? String(url) : ""; }
function externalAttrs(href) { return /^mailto:/i.test(href) ? { href } : { href, target: "_blank", rel: "noopener" }; }

// ---- payments: what an error means to the customer ----------------------------------------------

// The billing service answers with a stable code (BUILD section 3.2). Its own message is never
// printed. -> { text, field } where field names the control the error belongs to, if any.
// "Nothing was charged" holds for every case here: no failed request reached the payment page.
function payProblem(err, settings) {
  if (err && err.friendly) return { text: err.message, field: err.field || "" };
  const code = String(err?.code || "").toUpperCase();
  const status = Number(err?.status) || 0;
  if (code === "NETWORK") return { text: "No connection. Nothing was charged. Check your network and try again." };
  if (code === "AUTH_UNAUTHORIZED") return { text: errorText(err) };
  if (status === 429) return { text: "Too many attempts. Wait a few minutes and try again." };
  if (/RATE_(MISMATCH|CHANGED)/.test(code)) return { text: "Online payment is paused while prices are updated. Nothing was charged. Try again later." };
  if (/OPEN_ORDERS|TOO_MANY_ORDERS|ORDER_LIMIT/.test(code) || (status === 409 && !code)) {
    return { text: "You have too many payments waiting. Pay or cancel one of them under Payments, then try again." };
  }
  if (/DAILY/.test(code)) {
    // The service counts the last 24 hours, payments still waiting included, and cancelled
    // ones while their payment page can still be paid; dailyLeft is its own figure for this
    // customer, asked just before the payment was refused.
    const limit = settings.dailyMax ? `the limit of ${moneyDisplay(settings.dailyMax)} in 24 hours` : "the limit for 24 hours";
    const waiting = "Payments waiting under Payments count too, and a cancelled payment still counts until its payment page closes (about an hour).";
    if (settings.dailyLeft === null || settings.dailyLeft === undefined) return { field: "amount", text: `This is over ${limit}. ${waiting}` };
    if (settings.dailyLeft < settings.min) return { field: "amount", text: `You have reached ${limit}. ${waiting} Or try again later.` };
    return { field: "amount", text: `This is over ${limit}. You can add up to ${moneyDisplay(settings.dailyLeft)} now. ${waiting}` };
  }
  if (/AMOUNT_TOO_LOW|BELOW_MIN/.test(code)) return { field: "amount", text: "This amount is below the smallest amount for this way to pay." };
  if (/AMOUNT_TOO_HIGH|ABOVE_MAX/.test(code)) return { field: "amount", text: `The largest amount is ${moneyDisplay(settings.max)}.` };
  if (/AMOUNT/.test(code)) return { field: "amount", text: "Enter a whole amount in rupiah." };
  if (/EMAIL/.test(code)) return { field: "email", text: "Enter a working e-mail address." };
  if (/PHONE/.test(code)) return { field: "phone", text: "Enter a working phone number." };
  if (/CHANNEL/.test(code)) return { field: "channel", text: "This way to pay does not take this amount now. Choose another one." };
  if (/NOTICE/.test(code)) return { field: "consent", text: "Tick the box to confirm you have read the notice." };
  if (/CRYPTO|COUNTRY/.test(code)) return { text: "Crypto is not available for your account. Choose another way to pay." };
  if (/METHOD|DISABLED_PAY|PAY_DISABLED/.test(code) || status === 404) return { text: "Online payment is not available right now. Nothing was charged. Contact us to buy credit." };
  if (status === 403) return { text: "This account cannot add credit right now. Contact us." };
  if (status === 502 || status === 503 || status === 504) return { text: "The payment provider did not answer. Nothing was charged. Try again in a few minutes." };
  if (status >= 500) return { text: "Payments are not responding. Nothing was charged. Try again in a few minutes." };
  if (status === 400) return { text: "This payment could not be started. Check the amount and the way to pay, then try again." };
  return { text: "This payment could not be started. Nothing was charged. Try again." };
}

// An error that is already our own sentence, tied to a control of the payment form.
// A reversed order of which only a part was taken back (the service sends reversed_idr).
function partlyReversed(o) {
  return o.status === "reversed" && o.reversedIdr > 0 && o.reversedIdr < o.amount;
}
const orderWord = (o) => (partlyReversed(o) ? "Partly reversed" : pay.statusWord(o.status));

class PayNotice extends Error {
  constructor(message, fieldName = "") { super(message); this.friendly = true; this.field = fieldName; }
}

// ---- channels of the payment provider (Tripay only) ------------------------------------------------

// GET /api/pay/channels -> [{ code, name, group, icon, min, max, needsPhone }] that take `amount`.
function readChannels(raw, amount) {
  const list = Array.isArray(raw) ? raw : Array.isArray(raw?.items) ? raw.items : [];
  return list
    .filter((c) => c && typeof c.code === "string" && c.code && typeof c.name === "string" && c.name)
    .map((c) => ({
      code: c.code, name: c.name, group: typeof c.group === "string" ? c.group : "",
      icon: /^https:\/\//i.test(String(c.icon_url || "")) ? String(c.icon_url) : "",
      min: Number(c.min_idr) > 0 ? Number(c.min_idr) : 0,
      max: Number(c.max_idr) > 0 ? Number(c.max_idr) : 0,
      needsPhone: c.needs_phone === true,
    }))
    .filter((c) => (!c.min || amount >= c.min) && (!c.max || amount <= c.max));
}

// Tripay's group names, in our words. An unknown group is shown as the provider wrote it.
const GROUP_WORDS = { "virtual account": "Bank transfer (virtual account)", "e-wallet": "E-wallet and QRIS", "convenience store": "Convenience store" };
function groupWords(group) { return GROUP_WORDS[String(group || "").trim().toLowerCase()] || group || "Other"; }

// ---- the page ---------------------------------------------------------------------------------

export async function billingView(ctx) {
  let days = ctx.query.get("days") === "30" ? 30 : 7;
  let [user, info, settings] = await Promise.all([
    ctx.refreshUser(),
    api.topupInfo().catch(() => ({})),
    pay.loadPayConfig({ fresh: true }),
    store.loadSpend().catch(() => null),
  ]);
  info = info || {};
  const contact = config.links.salesUrl || safeLink(info.topup_link) || contactHref();

  // --- panel 1, left: the balance on the band
  const balanceFig = h("span", { class: "bill-fig" }, figure(quotaToUsd(user.quota), "fig-xl"));
  const wayBox = h("div", { class: "bill-way" });
  function drawRunway() {
    const balance = quotaToUsd(user.quota);
    const way = store.runway(balance);
    let sentence = null;
    if (way.state === "ok" || way.state === "low") {
      const rate = ["At ", h("span", { class: "num" }, money(way.avg)), " a day, "];
      if (way.exact > 30) sentence = [...rate, "more than 30 days."];
      else if (way.days < 1) sentence = [...rate, "less than a day."];
      else sentence = [...rate, "about ", h("span", { class: "num" }, plural(way.days, "day")), ", to ", h("span", { class: "num" }, fmtDate(way.date, "day")), "."];
    }
    fill(wayBox,
      way.state === "unknown" ? null : runway({ balance, avg: way.avg }),
      sentence ? h("p", { class: "bill-way-text" }, sentence) : null);
  }
  drawRunway();
  // The one place a figure may count up (spec 5.16): the balance after the customer's own
  // top-up, by code or by payment.
  function countTo(from, to) {
    const still = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    if (still || from === to) { fill(balanceFig, figure(to, "fig-xl")); return; }
    const began = performance.now();
    const step = (now) => {
      const t = Math.min(1, (now - began) / 400);
      fill(balanceFig, figure(from + (to - from) * (1 - (1 - t) ** 3), "fig-xl"));
      if (t < 1) requestAnimationFrame(step);
    };
    requestAnimationFrame(step);
  }
  const balanceCell = h("div", { class: "ov-cell ov-balance band fig-box" },
    h("div", { class: "stat" }, h("span", { class: "stat-label" }, "Balance"), balanceFig),
    wayBox);

  // After anything that added credit: the new balance, counted up, and every list again.
  async function afterCredit() {
    const before = quotaToUsd(user.quota);
    user = await ctx.refreshUser();
    countTo(before, quotaToUsd(user.quota));
    drawRunway();
    credit = null;
    loadStatement();
    loadLedger();
    return quotaToUsd(user.quota) - before;
  }

  // --- the top-up code (both forms of the panel)
  const code = h("input", { class: "input mono", name: "code", type: "text", autocomplete: "off", autocapitalize: "off", spellcheck: "false" });
  const redeem = h("button", { class: "btn", type: "submit" }, "Redeem");
  const added = h("p", { class: "help", role: "status", hidden: true });
  const codeForm = h("form", { class: "bill-code", novalidate: true },
    field("Top-up code", code, null, { wrap: h("div", { class: "input-row" }, code, redeem) }), added);
  clearOnEdit(codeForm);
  codeForm.addEventListener("submit", (event) => {
    event.preventDefault();
    clearFieldErrors(codeForm);
    added.hidden = true;
    // A pasted code may carry spaces or hyphens from the message it came in.
    const value = code.value.replace(/[\s -]+/g, "");
    if (!value) { setFieldError(code, "Enter a top-up code."); code.focus(); return; }
    run(redeem, async () => {
      const quota = await api.redeem(value);
      code.value = "";
      const difference = await afterCredit();
      const gained = Number(quota) > 0 ? quotaToUsd(quota) : difference;
      fill(added, h("span", { class: "num" }, money(gained)), " added to your balance.");
      added.hidden = false;
    }, { onError: (err) => { setFieldError(code, errorText(err, "This code is not valid or was already used.")); code.focus(); } });
  });

  // --- panel 1, right: buying credit
  let amountField = null;            // set when the "Add credit" form is drawn
  // While an unpaid payment is shown above the panels, its "Continue to payment" is the one
  // primary action: the form folds away behind "Start another payment" (set by addCreditCell).
  let setFormWaiting = () => {};
  let openPayForm = null;
  const buyCell = settings.usable ? addCreditCell() : contactCell();

  function contactCell() {
    const packs = (config.billing.packs || []).filter((p) => p && safeLink(p.url));
    // Payments are switched on but this page refuses them (the rate check): say it is a pause.
    const paused = settings.enabled && !settings.rateOk && settings.methods.length > 0;
    return h("section", { class: "ov-cell bill-buy" },
      h("h2", null, "Contact us to buy credit."),
      paused ? h("p", { class: "bill-note" }, "Online payment is paused while prices are updated.") : null,
      contact || config.links.supportEmail ? h("div", { class: "bill-contact" },
        contact ? h("a", { class: "btn btn-primary", ...externalAttrs(contact) }, "Contact us") : null,
        config.links.supportEmail ? h("a", { class: "link link-solo", href: `mailto:${config.links.supportEmail}` }, config.links.supportEmail) : null) : null,
      packs.length ? h("ul", { class: "bill-packs" }, packs.map((p) => h("li", null,
        h("a", { class: "bill-pack", ...externalAttrs(safeLink(p.url)) },
          h("span", { class: "link" }, p.label || "Credit"),
          Number(p.amount) > 0 ? h("span", { class: "num" }, moneyDisplay(p.amount)) : null)))) : null,
      config.billing.note ? h("p", { class: "bill-note" }, config.billing.note) : null,
      info.enable_redemption === false ? null : codeForm);
  }

  // The "Add credit" form: amount, way to pay, the provider's channel (Tripay), e-mail for the
  // receipt, the crypto notice; then the provider's page, in this tab.
  function addCreditCell() {
    const form = h("form", { class: "pay-form", novalidate: true });
    const methods = settings.methods;
    let method = methods[0].id;
    let channels = [];               // the channels drawn last (Tripay)
    let channelFor = 0;              // the amount they were asked for
    let channelTimer = 0;
    let creating = false;
    const methodOf = (id) => methods.find((m) => m.id === id) || methods[0];
    const smallest = () => methodOf(method).min;

    const rangeText = () => (method === "crypto"
      ? `From ${moneyDisplay(smallest())} to ${moneyDisplay(settings.max)} with crypto.`
      : `From ${moneyDisplay(smallest())} to ${moneyDisplay(settings.max)}.`);
    amountField = capField({
      label: "Amount", tag: null, name: "amount", preview: false, presets: settings.packs, maxPresets: 6, presetsLabel: "Packs",
      help: rangeText(), onInput: () => { drawSummary(); queueChannels(); },
    });
    const amountHelp = amountField.el.querySelector(":scope > .help");
    const readAmount = () => amountField.read();

    // way to pay: a choice only when there are two
    let methodBox = null;
    if (methods.length > 1) {
      const name = nextId("method");
      methodBox = h("fieldset", { class: "field pay-methods" },
        h("legend", { class: "field-label" }, "Payment method"),
        methods.map((m) => h("label", { class: "check" },
          h("input", { type: "radio", name, value: m.id, checked: m.id === method, onchange: () => setMethod(m.id) }),
          h("span", null, pay.methodWord(m.id)))));
    } else {
      methodBox = h("p", { class: "pay-one" }, h("span", { class: "field-label" }, "Payment method"), pay.methodWord(method));
    }

    // Tripay: the customer picks the channel here (Tripay needs it to create the payment)
    const channelRegion = h("div", { class: "pay-ch-region" });
    const channelLabelId = nextId("chl");
    const channelGroup = h("div", { class: "pay-channels", role: "radiogroup", "aria-labelledby": channelLabelId, tabindex: "-1" }, channelRegion);
    const channelBox = h("div", { class: "field pay-ch-field" },
      h("span", { class: "field-label", id: channelLabelId }, "Pay with"), channelGroup);
    const channelName = nextId("channel");
    const pickedChannel = () => {
      const input = channelRegion.querySelector("input[type=radio]:checked");
      return input ? channels.find((c) => c.code === input.value) || null : null;
    };

    // e-mail for the receipt, when the billing service has none stored for this account
    const email = h("input", { class: "input", name: "email", type: "email", autocomplete: "email", autocapitalize: "none", spellcheck: false, value: user.email || "" });
    const emailBox = field("E-mail for the receipt", email, "Used only to send your payment receipt from the payment provider.");
    // a phone number, only for a channel that says it needs one
    const phone = h("input", { class: "input", name: "phone", type: "tel", autocomplete: "tel", inputmode: "tel" });
    const phoneBox = field("Phone number", phone, "The payment provider needs it for this way to pay.");

    // crypto: what can go wrong, and the customer's declaration, before the redirect
    const consent = h("input", { type: "checkbox", name: "consent" });
    const consentId = nextId("consent");
    consent.id = consentId;
    const cryptoBox = h("div", { class: "field pay-crypto" },
      h("div", { class: "pay-notice", id: `${consentId}-notice` },
        h("p", null, h("strong", null, "Before you pay with crypto.")),
        h("ul", null,
          h("li", null, "The payment is handled by OxaPay, a company outside Indonesia."),
          h("li", null, "Send the exact amount shown on the payment page, on the network it names, before the time runs out."),
          h("li", null, "A payment on another network, a late payment or a different amount can be lost, or added as credit only after a manual check."),
          h("li", null, "Credit is added after the network confirms the payment. Crypto payments are not paid back in crypto."))),
      h("label", { class: "check pay-consent", for: consentId }, consent,
        h("span", null, "I have read this notice. I do not live in Indonesia, and paying with crypto is allowed where I live.")));
    consent.setAttribute("aria-describedby", `${consentId}-notice`);

    const summary = h("p", { class: "pay-sum", hidden: true });
    const formMsg = h("div", { class: "pay-msg" });
    const submit = h("button", { class: "btn btn-primary", type: "submit" }, "Continue to payment");
    const after = h("p", { class: "note pay-after" }, "You pay on the payment provider's page, then come back here.");

    // An unpaid payment above: the form waits behind one link, so the only "Continue to
    // payment" in sight is the one that pays it. The customer can still open the form.
    let waitingAbove = false;
    const another = h("div", { class: "pay-another", hidden: true },
      h("p", { class: "help" }, "Your payment above is still waiting. Continue it there, or cancel it if you will not pay it."),
      h("button", { class: "link-btn", type: "button", onclick: () => openForm({ focus: true }) }, "Start another payment"));
    function openForm({ focus = false } = {}) {
      form.hidden = false;
      another.hidden = true;
      if (focus) amountField.input.focus();
    }
    openPayForm = openForm;
    setFormWaiting = (on) => {
      if (on === waitingAbove) return;
      waitingAbove = on;
      submit.className = on ? "btn" : "btn btn-primary";
      form.hidden = on;
      another.hidden = !on;
    };

    // Shown only for an amount this way to pay takes, so it never promises a payment the
    // form would refuse (setMethod draws it again when the way to pay changes).
    function drawSummary() {
      const amount = readAmount();
      const payable = amount >= smallest() && amount <= settings.max;
      summary.hidden = !payable;
      if (!payable) { summary.replaceChildren(); return; }
      fill(summary, "You pay ", h("strong", { class: "num" }, moneyDisplay(amount)), method === "crypto" ? " in USDT or USDC. " : ". ",
        h("strong", { class: "num" }, moneyDisplay(amount)), " of credit is added.");
    }

    // The channels are asked for when the amount is one the provider can take, a moment after
    // the customer stops typing. A channel that no longer takes the amount drops out.
    function queueChannels() {
      clearTimeout(channelTimer);
      if (method !== "bank" || !methodOf("bank").picker) return;
      channelTimer = setTimeout(loadChannels, CHANNEL_DELAY_MS);
    }
    function loadChannels() {
      const amount = readAmount();
      if (!(amount >= smallest() && amount <= settings.max)) {
        channels = [];
        channelFor = 0;
        fill(channelRegion, h("p", { class: "help pay-ch-wait" }, "Enter an amount to see the ways to pay."));
        syncPhone();
        return Promise.resolve(false);
      }
      if (amount === channelFor && channels.length) return Promise.resolve(true);
      const keep = pickedChannel()?.code || "";
      return loadRegion(channelRegion, () => api.payChannels(amount), (raw) => {
        channels = readChannels(raw, amount);
        channelFor = amount;
        if (!channels.length) {
          syncPhone();
          return h("p", { class: "help" }, "No way to pay takes this amount right now. Choose another amount.");
        }
        const groups = new Map();
        for (const c of channels) {
          const key = groupWords(c.group);
          if (!groups.has(key)) groups.set(key, []);
          groups.get(key).push(c);
        }
        const out = [...groups.entries()].map(([group, list]) => h("div", { class: "pay-ch-group" },
          groups.size > 1 ? h("p", { class: "pay-ch-head" }, group) : null,
          h("div", { class: "pay-ch-list" }, list.map((c) => {
            const img = c.icon ? h("img", {
              class: "pay-ch-icon", src: c.icon, alt: c.name, width: 64, height: 24, loading: "lazy", decoding: "async",
              referrerpolicy: "no-referrer", "aria-hidden": "true",
            }) : null;
            // a logo that does not load leaves no broken picture: the name is printed beside it
            if (img) img.addEventListener("error", () => { img.hidden = true; });
            return h("label", { class: "pay-ch" },
              h("input", { type: "radio", name: channelName, value: c.code, checked: c.code === keep, onchange: syncPhone }),
              h("span", { class: "pay-ch-logo" }, img),
              h("span", { class: "pay-ch-name" }, c.name));
          }))));
        queueMicrotask(syncPhone);
        return out;
      }, { skeleton: skeleton("rows", 2), fallback: "The ways to pay could not be loaded. Try again." });
    }
    function syncPhone() {
      const show = method === "bank" && Boolean(pickedChannel()?.needsPhone);
      phoneBox.hidden = !show;
    }

    function setMethod(id) {
      method = methodOf(id).id;
      const bank = method === "bank";
      channelBox.hidden = !(bank && methodOf("bank").picker);
      emailBox.hidden = !(bank && settings.needsEmail);
      cryptoBox.hidden = method !== "crypto";
      if (amountHelp) amountHelp.textContent = rangeText();
      clearFieldErrors(form);
      fill(formMsg);
      drawSummary();
      syncPhone();
      if (!channelBox.hidden) loadChannels();
    }

    // The checks of the form, in the order the fields are drawn. -> the first problem or null.
    function check() {
      const amount = readAmount();
      if (!(amount > 0)) return { el: amountField.input, text: "Enter an amount." };
      if (amount < smallest()) {
        return { el: amountField.input, text: method === "crypto" ? `The smallest amount for crypto is ${moneyDisplay(smallest())}.` : `The smallest amount is ${moneyDisplay(smallest())}.` };
      }
      if (amount > settings.max) return { el: amountField.input, text: `The largest amount is ${moneyDisplay(settings.max)}.` };
      if (!channelBox.hidden && !pickedChannel()) return { el: channelGroup, focus: channelRegion.querySelector("input[type=radio]") || channelGroup, text: "Choose how to pay." };
      if (!emailBox.hidden && !EMAIL_RE.test(email.value.trim())) {
        return { el: email, text: email.value.trim() ? "Enter a working e-mail address, such as name@example.com." : "Enter an e-mail address for the receipt." };
      }
      if (!phoneBox.hidden && phone.value.replace(/[^\d]/g, "").length < 8) return { el: phone, text: "Enter a phone number with at least 8 digits." };
      if (!cryptoBox.hidden && !consent.checked) return { el: consent, text: "Tick the box to confirm you have read the notice." };
      return null;
    }
    const controlOf = { amount: () => amountField.input, email: () => email, phone: () => phone, consent: () => consent, channel: () => channelGroup };
    function markField(name, text) {
      const control = controlOf[name] && controlOf[name]();
      if (!control || control.closest("[hidden]")) return false;
      setFieldError(control, text);
      (name === "channel" ? channelRegion.querySelector("input[type=radio]") || channelGroup : control).focus();
      return true;
    }

    clearOnEdit(form);
    // a radio in the channel list clears the list's error
    channelRegion.addEventListener("change", () => {
      const box = channelGroup.closest(".is-invalid");
      if (box) clearFieldErrors(box.parentElement || box);
    });
    form.addEventListener("submit", async (event) => {
      event.preventDefault();
      if (creating) return;
      clearFieldErrors(form);
      fill(formMsg);
      const problem = check();
      if (problem) {
        setFieldError(problem.el, problem.text);
        (problem.focus || problem.el).focus();
        return;
      }
      // One order per click: the button stays off from here until the order failed, and
      // stays off when the browser leaves for the payment page.
      creating = true;
      submit.disabled = true;
      submit.setAttribute("aria-busy", "true");
      const release = () => { creating = false; submit.disabled = false; submit.removeAttribute("aria-busy"); };
      let now = null;
      try {
        // The settings may have changed since the page was drawn (the rate above all).
        now = await pay.loadPayConfig({ fresh: true });
        if (!now.usable) {
          throw new PayNotice(now.enabled && !now.rateOk && now.methods.length
            ? "Online payment is paused while prices are updated. Nothing was charged. Try again later."
            : "Online payment is not available right now. Nothing was charged. Contact us to buy credit.");
        }
        if (!now.methods.some((m) => m.id === method)) throw new PayNotice("This way to pay is not available now. Reload the page and choose another one.");
        const amount = readAmount();
        // The rate the amounts on this page were shown at; the service refuses another one.
        const body = { amount_idr: amount, method, rate: now.rate };
        if (!channelBox.hidden) body.channel = pickedChannel().code;
        if (!emailBox.hidden) body.email = email.value.trim();
        if (!phoneBox.hidden) body.phone = phone.value.trim();
        if (method === "crypto") body.accept_crypto_notice = true;
        const order = pay.readOrder(await api.createOrder(body));
        if (!order.id) throw new PayNotice("This payment could not be started. Nothing was charged. Try again.");
        // Coming back (the provider's return link, or Back) lands on this payment.
        ctx.setQuery({ order: order.id });
        const href = pay.checkoutHref(order.checkoutUrl);
        if (href && pay.OPEN_STATES.has(order.status || "pending")) {
          location.assign(href);
          return;
        }
        release();
        showOrder(order.id, { focus: true });
        loadPayments();
      } catch (err) {
        release();
        if (err?.code === "AUTH_UNAUTHORIZED") return;          // the router is on its way to Sign in
        // the answer asked for just now knows how much of the 24-hour limit is left
        const problem = payProblem(err, now && now.reachable ? now : settings);
        if (problem.field && markField(problem.field, problem.text)) return;
        if (!(err && (err.friendly || err.status !== undefined || err.code !== undefined))) console.error(err);
        fill(formMsg, messageBox(problem.text, { kind: "error" }));
        formMsg.firstChild.focus();
      }
    });

    fill(form,
      amountField.el,
      methodBox,
      channelBox,
      emailBox,
      phoneBox,
      cryptoBox,
      summary,
      formMsg,
      h("div", { class: "pay-submit" }, submit),
      after);
    setMethod(method);

    return h("section", { class: "ov-cell bill-buy", id: "add-credit" },
      h("h2", null, "Add credit"),
      config.billing.note ? h("p", { class: "bill-note" }, config.billing.note) : null,
      another,
      form,
      info.enable_redemption === false ? null : codeForm);
  }

  // "Add credit" from elsewhere on the page: the amount field takes focus.
  function goToForm() {
    if (!amountField) return;
    if (openPayForm) openPayForm();
    amountField.el.scrollIntoView({ block: "center" });
    amountField.input.focus({ preventScroll: true });
  }
  const buyAction = (cls) => (settings.usable
    ? h("button", { class: cls, type: "button", onclick: goToForm }, pay.ADD_LABEL)
    : contact ? h("a", { class: cls, ...externalAttrs(contact) }, pay.CONTACT_LABEL) : null);

  // --- one payment, above the panels: #/billing?order=<id>
  const orderSlot = h("div", { class: "pay-view-slot" });
  // The status word is announced from here when it changes; the panel itself is redrawn.
  const orderLive = h("p", { class: "sr-only", role: "status" });
  let shownId = "";
  let drawnKey = "";
  let drawnStatus = "";
  let watcher = null;
  let everShown = false;
  const live = () => { if (view.isConnected) everShown = true; return !everShown || view.isConnected; };
  const orderHref = (id) => `#/billing?${new URLSearchParams({ ...(days === 30 ? { days: "30" } : {}), order: id })}`;

  function stopWatch() {
    if (watcher) { watcher.stopped = true; clearTimeout(watcher.timer); }
    watcher = null;
  }
  function clearOrder() {
    stopWatch();
    setFormWaiting(false);
    shownId = "";
    drawnKey = "";
    drawnStatus = "";
    orderSlot.replaceChildren();
  }
  function closeOrder() {
    clearOrder();
    ctx.setQuery({ order: null }, { push: true });
  }

  function orderSentence(o, w) {
    const at = (ts) => h("span", { class: "mono" }, fmtDate(ts, "time"));
    switch (o.status) {
      case "created":
      case "pending":
        if (w && w.timedOut) return ["We have not seen the payment yet. If you have paid, it can take a few minutes to arrive. Select Check again."];
        return [o.expiresAt ? ["Pay on the payment page before ", at(o.expiresAt), o.expiresAt - Date.now() / 1000 > 86400 ? [" on ", h("span", { class: "num" }, fmtDate(o.expiresAt, "day"))] : null, ". "] : "Pay on the payment page. ",
          "This page checks every few seconds and shows when the payment arrives."];
      case "paid":
      case "crediting": return ["The payment arrived. The credit is being added to your balance."];
      case "credited": return [h("span", { class: "num" }, moneyDisplay(o.amount)), " was added to your balance."];
      case "needs_review": return ["The payment needs a check by our team before the credit is added. Do not pay again. We add the credit, or contact you about it. Questions: write to support with the order number."];
      case "expired": return ["No payment arrived in time. Nothing was charged. If you paid after the time ran out, the credit is still added when the payment reaches us."];
      case "cancelled": return ["You cancelled this payment. If you paid it anyway, the credit is still added when the payment reaches us."];
      case "failed":
        if (o.failure === "payment") return ["The payment did not go through at the provider. Nothing was charged. If money did leave your account, the credit is still added when the payment reaches us."];
        return ["The payment could not be started. Nothing was charged."];
      case "reversed":
        if (partlyReversed(o)) return [h("span", { class: "num" }, moneyDisplay(o.reversedIdr)), " of the ", h("span", { class: "num" }, moneyDisplay(o.amount)), " from this payment was taken back from your balance. Contact us if you have a question."];
        return ["The credit from this payment was taken back from your balance. Contact us if you have a question."];
      case "closed": return ["Our team checked this payment and closed it. No credit was added from it. Contact us if you have a question."];
      default: return ["We are checking this payment."];
    }
  }

  function drawOrder(o, w, { note } = {}) {
    // Redrawn only when something the customer sees changed, so a control keeps its focus.
    const key = JSON.stringify([o.id, o.status, o.checkoutUrl, o.expiresAt, o.creditedAt, o.reversedIdr, o.failure, Boolean(w && w.timedOut), note || ""]);
    if (key === drawnKey && orderSlot.querySelector(".pay-view")) return null;
    drawnKey = key;
    if (`${o.id} ${o.status}` !== drawnStatus) {
      drawnStatus = `${o.id} ${o.status}`;
      orderLive.textContent = `Payment ${o.id}: ${orderWord(o)}.`;
    }
    const titleId = nextId("payv");
    const open = pay.OPEN_STATES.has(o.status);
    const waiting = o.status === "created" || o.status === "pending";
    const href = waiting ? pay.checkoutHref(o.checkoutUrl) : "";
    // a payment that can be paid from here: the form steps back (one without a page cannot)
    setFormWaiting(Boolean(href));
    const actions = [];
    // the page's one primary action while this payment waits (the form below steps back)
    if (href && !(w && w.timedOut)) actions.push(h("a", { class: "btn btn-primary", href }, "Continue to payment"));
    if (w && w.timedOut && open) {
      actions.push(h("button", { class: waiting ? "btn btn-primary" : "btn", type: "button", onclick: () => { w.timedOut = false; w.started = Date.now(); tick(w); } }, "Check again"));
      if (href) actions.push(h("a", { class: "btn btn-quiet", href }, "Continue to payment"));
    }
    if (waiting) {
      const cancel = h("button", { class: "btn btn-quiet", type: "button" }, "Cancel payment");
      cancel.addEventListener("click", async () => {
        const sure = await confirmDialog({
          title: "Cancel this payment?",
          message: "If you already paid it, the credit is still added when the payment reaches us.",
          confirmLabel: "Cancel payment", cancelLabel: "Keep payment", danger: false, name: "cancel-payment", returnFocus: cancel,
        });
        if (!sure) return;
        run(cancel, async () => {
          const next = pay.readOrder(await api.cancelOrder(o.id));
          stopWatch();
          drawOrder(next.id ? next : { ...o, status: "cancelled" }, null);
          loadPayments();
        }, { onError: (err) => drawOrder(o, w, { note: errorText(err, "The payment was not cancelled. Try again.") }) });
      });
      actions.push(cancel);
    }
    if (["expired", "failed", "cancelled"].includes(o.status) && settings.usable) actions.push(buyAction("btn"));
    const facts = [
      ["Amount", h("span", { class: "num" }, moneyDisplay(o.amount))],
      ["Payment method", o.channelName || pay.methodWord(o.method)],
      o.createdAt ? ["Started", [h("span", { class: "num" }, fmtDate(o.createdAt, "day-year")), " ", h("span", { class: "mono" }, fmtDate(o.createdAt, "time"))]] : null,
      o.status === "credited" && o.creditedAt ? ["Credit added", [h("span", { class: "num" }, fmtDate(o.creditedAt, "day-year")), " ", h("span", { class: "mono" }, fmtDate(o.creditedAt, "time"))]] : null,
    ].filter(Boolean);
    const section = h("section", { class: "block pay-view", "aria-labelledby": titleId },
      h("div", { class: "sec-head" },
        h("h2", { id: titleId, tabindex: "-1" }, "Payment ", h("span", { class: "mono pay-id" }, o.id)),
        h("div", { class: "sec-end" }, h("button", { class: "link-btn", type: "button", onclick: closeOrder }, "Close"))),
      h("div", { class: "pay-state" },
        h("p", null, h("strong", null, `${orderWord(o)}.`), " ", orderSentence(o, w)),
        note ? h("p", { class: "note" }, note) : null),
      h("dl", { class: "pay-facts" }, facts.map(([dt, dd]) => h("div", null, h("dt", null, dt), h("dd", null, dd)))),
      actions.length ? h("div", { class: "pay-actions" }, actions) : null);
    const hadFocus = orderSlot.contains(document.activeElement);
    orderSlot.replaceChildren(section);
    if (hadFocus) section.querySelector("h2").focus({ preventScroll: true });
    return section;
  }

  // Asks for the order now, draws it, and asks again in 5 s while it can still change.
  async function tick(w) {
    clearTimeout(w.timer);
    if (w.stopped) return;
    if (!live()) { stopWatch(); return; }
    const again = (ms) => { if (!w.stopped) w.timer = setTimeout(() => tick(w), ms); };
    if (document.hidden && w.last) { again(POLL_MS); return; }
    let order;
    try {
      order = pay.readOrder(await api.getOrder(w.id));
    } catch (err) {
      if (w.stopped || err?.code === "AUTH_UNAUTHORIZED") return;
      if (err?.status === 404) {
        stopWatch();
        orderSlot.replaceChildren(h("section", { class: "block pay-view" },
          h("div", { class: "sec-head" }, h("h2", { tabindex: "-1" }, "Payment not found"),
            h("div", { class: "sec-end" }, h("button", { class: "link-btn", type: "button", onclick: closeOrder }, "Close"))),
          h("p", { class: "pay-state" }, "This payment is not on your account. Check the link, or find the payment under Payments.")));
        return;
      }
      if (!w.last) {
        orderSlot.replaceChildren(h("section", { class: "block pay-view" },
          h("div", { class: "sec-head" }, h("h2", { tabindex: "-1" }, "Payment ", h("span", { class: "mono pay-id" }, w.id))),
          errorBox(err, () => { orderSlot.replaceChildren(skeleton("lines")); tick(w); }, "This payment could not be loaded. Try again.")));
        return;
      }
      // Keep showing what is known; a later answer replaces the note.
      drawOrder(w.last, w, { note: "The status could not be checked just now. Trying again." });
      again(err?.status === 429 ? POLL_MS * 3 : POLL_MS * 2);
      return;
    }
    if (w.stopped) return;
    const before = w.last;
    w.last = order;
    if (pay.OPEN_STATES.has(order.status) && Date.now() - w.started >= POLL_FOR_MS) w.timedOut = true;
    drawOrder(order, w);
    if (before && before.status !== order.status) {
      loadPayments();
      if (order.status === "credited") afterCredit().catch(() => {});
    }
    if (pay.OPEN_STATES.has(order.status) && !w.timedOut) again(POLL_MS);
  }

  function showOrder(id, { focus = false } = {}) {
    clearOrder();
    if (!id || !ORDER_ID_RE.test(id)) return;
    shownId = id;
    const w = { id, started: Date.now(), timer: 0, stopped: false, last: null, timedOut: false };
    watcher = w;
    orderSlot.replaceChildren(h("section", { class: "block pay-view" }, skeleton("lines")));
    tick(w).then(() => {
      if (!focus || w.stopped) return;
      const heading = orderSlot.querySelector("h2");
      if (heading) { orderSlot.scrollIntoView({ block: "start" }); heading.focus({ preventScroll: true }); }
    });
  }

  // --- the customer's payments (from the billing service)
  const paymentsRegion = h("div", { class: "pay-list", tabindex: "-1" });
  const paymentsBlock = h("section", { class: "block bill-block", hidden: !settings.usable },
    sectionHead("Payments", { id: "bill-pay" }), paymentsRegion);
  let paymentsPage = 1;
  function payments({ items, total }) {
    // With online payment off, the section appears only for customers who paid before.
    paymentsBlock.hidden = !settings.usable && !items.length && paymentsPage === 1;
    if (!items.length) return emptyState({ title: "No payments yet", text: "Payments you make with Add credit appear here.", level: 3 });
    const th = (label, cls) => h("th", { role: "columnheader", scope: "col", class: cls || null }, label);
    return [
      h("table", { class: "ledger pay-table", role: "table", "aria-labelledby": "bill-pay" },
        h("thead", { role: "rowgroup" }, h("tr", { role: "row" }, th("Date"), th("Payment"), th("Amount", "r"), th("Status"))),
        h("tbody", { role: "rowgroup" }, items.map((o) => h("tr", { role: "row", class: `is-${o.status}` },
          h("td", { role: "cell", class: "d" }, h("span", { class: "num" }, fmtDate(o.createdAt, "day")), " ", h("span", { class: "mono quiet" }, fmtDate(o.createdAt, "time"))),
          h("td", { role: "cell", class: "o" }, h("a", { class: "row-link link-solo mono", href: orderHref(o.id) }, o.id)),
          h("td", { role: "cell", class: "r amt num" }, moneyDisplay(o.amount)),
          h("td", { role: "cell", class: `s${pay.OPEN_STATES.has(o.status) || o.status === "needs_review" ? " s-open" : ["expired", "cancelled", "failed", "closed"].includes(o.status) ? " s-done" : ""}` }, orderWord(o)))))),
      pager({
        page: paymentsPage, pageSize: PAYMENTS_PAGE, total, label: "Pages of payments",
        onPage: (p) => { paymentsPage = p; loadPayments().then(() => paymentsRegion.focus({ preventScroll: true })); },
      }),
    ];
  }
  function loadPayments() {
    // the billing service did not answer (or online payment is switched off in config.js)
    if (!settings.reachable) { paymentsBlock.hidden = true; return Promise.resolve(false); }
    const wanted = paymentsPage;
    return loadRegion(paymentsRegion, async () => pay.readOrderPage(await api.listOrders(wanted, PAYMENTS_PAGE)), payments, {
      skeleton: skeleton("rows", 3), fallback: "Your payments could not be loaded. Try again.",
    }).then((ok) => {
      // the billing service cannot be asked and online payment is off: nothing to show
      if (!ok && !settings.usable) paymentsBlock.hidden = true;
      return ok;
    });
  }

  // --- panel 2: the statement of the period
  let credit = null;                       // promise of loadCredit(), shared by statement and ledger
  const creditData = () => { if (!credit) credit = loadCredit(); return credit; };
  const statementRegion = h("div", { class: "bill-statement" });
  const statementNote = h("span", { class: "sec-note num" });
  const ledgerHead = sectionHead("Credit added", { id: "bill-credit" });
  const ledgerTitle = ledgerHead.querySelector("h2");
  ledgerTitle.setAttribute("tabindex", "-1");

  function statement({ rows, data }, wanted) {
    const from = store.dayStart(wanted - 1);
    const balance = quotaToUsd(user.quota);
    let spent = 0;
    let requests = 0;
    for (const row of rows || []) {
      if (row.created_at < from) continue;
      spent += quotaToUsd(row.quota);
      requests += Number(row.count) || 0;
    }
    const inPeriod = data.entries.filter((entry) => entry.at >= from);
    const gained = inPeriod.reduce((sum, entry) => sum + (entry.usd > 0 ? entry.usd : 0), 0);
    const removed = inPeriod.reduce((sum, entry) => sum + (entry.usd < 0 ? entry.usd : 0), 0);
    // The spend summary can trail the balance by a few gateway units. A remainder under the
    // smallest amount the site shows (Rp 1, or one cent) is that lag, not an opening balance.
    const smallest = fromDisplay(config.currency.decimals === 0 ? 1 : 0.01);
    const implied = balance - gained - removed + spent;
    const opening = Math.abs(implied) < smallest ? 0 : implied;
    // All lines appear when they can be trusted, and only then: every entry of the period was
    // read, credit taken away was read from the gateway's own figures (not guessed from a
    // sentence), and the opening balance they imply is not below zero.
    const readable = (data.complete || data.oldest < from)
      && inPeriod.every((entry) => entry.usd !== null && (entry.usd >= 0 || entry.exact))
      && opening > -1 / quotaPerUnit();
    const toLedger = (label) => h("a", { class: "link link-solo", href: "#/billing", onclick: (event) => {
      event.preventDefault();
      ledgerTitle.scrollIntoView({ block: "start" });
      ledgerTitle.focus({ preventScroll: true });
    } }, label);
    const spentRow = h("tr", null,
      h("th", { scope: "row" }, h("a", { class: "link link-solo", href: `#/usage?days=${wanted}` }, "Spent"), " ", h("span", { class: "quiet num" }, plural(requests, "request"))),
      h("td", { class: "r" }, signed(-spent)));
    const totalRow = h("tr", { class: "total total-rule" }, h("th", { scope: "row" }, "Balance"), h("td", { class: "r num" }, money(balance)));
    const now = Math.floor(Date.now() / 1000);
    const a = new Date(from * 1000);
    const period = a.getMonth() === new Date().getMonth() ? `${a.getDate()} to ${fmtDate(now, "day-year")}` : `${fmtDate(from, "day")} to ${fmtDate(now, "day-year")}`;
    statementNote.textContent = period;
    return [
      h("table", { class: "statement" },
        h("caption", { class: "sr-only" }, `Statement, ${period}`),
        h("tbody", null,
          readable ? h("tr", null,
            h("th", { scope: "row" }, "Opening balance ", h("span", { class: "quiet num" }, fmtDate(from, "day"))),
            h("td", { class: "r num" }, money(Math.max(0, opening)))) : null,
          readable ? h("tr", null, h("th", { scope: "row" }, toLedger("Credit added")), h("td", { class: "r" }, signed(gained))) : null,
          readable && removed < 0 ? h("tr", null, h("th", { scope: "row" }, toLedger("Credit removed")), h("td", { class: "r" }, signed(removed))) : null,
          spentRow, totalRow)),
      readable ? null : h("p", { class: "note bill-limit" }, "Not every change to the balance in this period could be read, so the opening balance and the credit added are not shown."),
    ];
  }
  function loadStatement() {
    const wanted = days;
    return loadRegion(statementRegion,
      async () => { const [rows, data] = await Promise.all([store.usage(wanted), creditData()]); return { rows, data }; },
      (loaded) => statement(loaded, wanted),
      { skeleton: skeleton("rows", 4), fallback: "The statement could not be loaded. Try again." });
  }

  // --- panel 3: the ledger of credit added (and taken back)
  const ledgerRegion = h("div", { class: "bill-ledger", tabindex: "-1" });
  let ledgerPage = 1;
  function ledger(data) {
    const list = data.entries.filter((entry) => entry.usd !== 0);
    if (!list.length) return emptyState({ title: "No credit added yet", level: 3, action: buyAction("btn") });
    const pages = Math.max(1, Math.ceil(list.length / LEDGER_PAGE));
    ledgerPage = Math.min(ledgerPage, pages);
    const rows = list.slice((ledgerPage - 1) * LEDGER_PAGE, ledgerPage * LEDGER_PAGE);
    const th = (label, cls) => h("th", { role: "columnheader", scope: "col", class: cls || null }, label);
    return [
      h("table", { class: "ledger credits", role: "table", "aria-labelledby": "bill-credit" },
        h("thead", { role: "rowgroup" }, h("tr", { role: "row" }, th("Date"), th("Entry"), th("Amount", "r"))),
        h("tbody", { role: "rowgroup" }, rows.map((entry) => h("tr", { role: "row" },
          h("td", { role: "cell", class: "d" }, h("span", { class: "num" }, fmtDate(entry.at, "day")), " ", h("span", { class: "mono quiet" }, fmtDate(entry.at, "time"))),
          h("td", { role: "cell", class: "e" }, entryWords(entry)),
          h("td", { role: "cell", class: "r amt" }, entry.usd === null ? null : signed(entry.usd)))))),
      pager({
        page: ledgerPage, pageSize: LEDGER_PAGE, total: list.length, label: "Pages of credit added",
        onPage: (p) => { ledgerPage = p; fill(ledgerRegion, ledger(data)); ledgerRegion.focus({ preventScroll: true }); ledgerRegion.scrollIntoView({ block: "nearest" }); },
      }),
      data.complete ? null : h("p", { class: "note bill-limit" }, `Older entries are not listed. The list holds the latest ${count(list.length)}.`),
    ];
  }
  function loadLedger() {
    return loadRegion(ledgerRegion, creditData, ledger, { skeleton: skeleton("rows", 3), fallback: "The list of credit added could not be loaded. Try again." });
  }

  const period = segmented([{ label: "7 days", value: 7 }, { label: "30 days", value: 30 }], days, (value) => {
    days = value;
    ctx.setQuery({ days: value === 30 ? 30 : null });
    loadStatement();
  }, { label: "Period of the statement", class: "seg-stretch" });
  ctx.onQuery((query) => {
    const next = query.get("days") === "30" ? 30 : 7;
    if (next !== days) {
      days = next;
      period.set(next);
      loadStatement();
    }
    const wanted = query.get("order") || "";
    if (wanted !== shownId) { if (wanted) showOrder(wanted, { focus: true }); else clearOrder(); }
  });

  const view = h("div", { class: "page" },
    pageHead("Billing", "Requests are paid from your prepaid credit."),
    orderSlot,
    orderLive,
    h("div", { class: "ov bill" }, h("div", { class: "ov-top" }, balanceCell, buyCell)),
    paymentsBlock,
    h("section", { class: "block bill-block" },
      h("div", { class: "sec-head" }, h("h2", null, "Statement"), statementNote, h("div", { class: "sec-end" }, period)),
      statementRegion),
    h("section", { class: "block bill-block" }, ledgerHead, ledgerRegion));

  // Back from the payment provider can restore this page from the browser's memory, with the
  // form as it was left (its button off). Draw it again, on the payment that was started.
  const onShow = (event) => {
    if (!view.isConnected) { window.removeEventListener("pageshow", onShow); return; }
    if (!event.persisted) return;
    const at = location.hash.indexOf("?");
    ctx.navigate(at < 0 ? "billing" : `billing${location.hash.slice(at)}`);
  };
  window.addEventListener("pageshow", onShow);

  const first = ctx.query.get("order") || "";
  if (first) showOrder(first);
  await Promise.all([loadStatement(), loadLedger(), loadPayments()]);
  return view;
}
