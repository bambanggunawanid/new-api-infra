// Billing (spec 8.7): the balance and how long it lasts, how to buy credit, the top-up code
// field, a four-line statement of the period and the ledger of credit added.
//
// What the gateway can and cannot tell us:
//   - "Spent" is the gateway's usage summary of the period (the same figure as Overview).
//   - "Credit added" is read from log entries whose amounts are text. When an entry of the
//     period cannot be read, the statement shows "Spent" and "Balance" only.
//   - There is no running balance per request anywhere.
import { config, contactHref, count, figure, fmtDate, fromDisplay, h, money, moneyDisplay, plural, signed } from "/assets/js/site.js";
import * as api from "../api.js";
import * as store from "../store.js";
import { runway } from "../chart.js";
import {
  clearFieldErrors, clearOnEdit, emptyState, errorText, field, fill, loadRegion, pageHead, pager, quotaPerUnit, quotaToUsd, run, sectionHead,
  segmented, setFieldError, skeleton,
} from "../ui.js";

const LEDGER_PAGE = 20;
const LOG_TOPUP = 1;      // top-up (a redeemed code, an online payment)
const LOG_MANAGE = 3;     // support changed the balance
const LOG_SYSTEM = 4;     // credit granted by the gateway itself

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

// One log row -> { at, kind: "code" | "credit", usd } or null when the row is not about credit.
// usd is null when the amount cannot be read, negative when credit was taken away.
function creditEntry(row) {
  let other = {};
  try { other = JSON.parse(row.other || "{}") || {}; } catch { other = {}; }
  const parts = Array.isArray(other.content_parts) ? other.content_parts : [];
  const words = `${row.content || ""} ${parts.map((p) => (p && p.key) || "").join(" ")}`;
  let amounts = amountsIn(row.content);
  if (!amounts.length) amounts = parts.flatMap((p) => Object.values((p && p.params) || {}).flatMap((v) => amountsIn(v)));

  if (row.type === LOG_TOPUP) {
    return { at: row.created_at, kind: /redemption|redeem|兑换/i.test(words) ? "code" : "credit", usd: amounts.length ? amounts[0] : null };
  }
  if (!amounts.length) return null;                                   // a note that carries no amount
  let usd = null;
  if (amounts.length === 1) usd = /减少|扣除|subtract|decrease|reduce|deduct|remove/i.test(words) ? -amounts[0] : amounts[0];
  else if (amounts.length === 2 && row.type === LOG_MANAGE) usd = amounts[1] - amounts[0];      // "from X to Y"
  return { at: row.created_at, kind: "credit", usd };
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

// ---- the page ---------------------------------------------------------------------------------

export async function billingView(ctx) {
  let days = ctx.query.get("days") === "30" ? 30 : 7;
  let [user, info] = await Promise.all([
    ctx.refreshUser(),
    api.topupInfo().catch(() => ({})),
    store.loadSpend().catch(() => null),
  ]);
  info = info || {};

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
  // The one place a figure may count up (spec 5.16): the balance after a redeemed code.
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

  // --- panel 1, right: how to buy credit, and the top-up code
  const contact = config.links.salesUrl || safeLink(info.topup_link) || contactHref();
  const packs = (config.billing.packs || []).filter((p) => p && safeLink(p.url));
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
    const value = code.value.replace(/[\s -]+/g, "");
    if (!value) { setFieldError(code, "Enter a top-up code."); code.focus(); return; }
    run(redeem, async () => {
      const before = quotaToUsd(user.quota);
      const quota = await api.redeem(value);
      code.value = "";
      user = await ctx.refreshUser();
      const gained = Number(quota) > 0 ? quotaToUsd(quota) : quotaToUsd(user.quota) - before;
      fill(added, h("span", { class: "num" }, money(gained)), " added to your balance.");
      added.hidden = false;
      countTo(before, quotaToUsd(user.quota));
      drawRunway();
      credit = null;
      loadStatement();
      loadLedger();
    }, { onError: (err) => { setFieldError(code, errorText(err, "This code is not valid or was already used.")); code.focus(); } });
  });

  const buyCell = h("section", { class: "ov-cell bill-buy" },
    h("h2", null, "Contact us to buy credit."),
    contact || config.links.supportEmail ? h("div", { class: "bill-contact" },
      contact ? h("a", { class: "btn btn-primary", ...externalAttrs(contact) }, "Contact us") : null,
      config.links.supportEmail ? h("a", { class: "link link-solo", href: `mailto:${config.links.supportEmail}` }, config.links.supportEmail) : null) : null,
    packs.length ? h("ul", { class: "bill-packs" }, packs.map((p) => h("li", null,
      h("a", { class: "bill-pack", ...externalAttrs(safeLink(p.url)) },
        h("span", { class: "link" }, p.label || "Credit"),
        Number(p.amount) > 0 ? h("span", { class: "num" }, moneyDisplay(p.amount)) : null)))) : null,
    config.billing.note ? h("p", { class: "bill-note" }, config.billing.note) : null,
    info.enable_redemption === false ? null : codeForm);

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
    const added_ = inPeriod.reduce((sum, entry) => sum + (entry.usd || 0), 0);
    // The spend summary can trail the balance by a few gateway units. A remainder under the
    // smallest amount the site shows (Rp 1, or one cent) is that lag, not an opening balance.
    const smallest = fromDisplay(config.currency.decimals === 0 ? 1 : 0.01);
    const implied = balance - added_ + spent;
    const opening = Math.abs(implied) < smallest ? 0 : implied;
    // All four lines appear when they can be trusted, and only then: every entry of the period was
    // read, none took credit away, and the opening balance they imply is not below zero.
    const readable = (data.complete || data.oldest < from) && inPeriod.every((entry) => entry.usd !== null && entry.usd >= 0)
      && opening > -1 / quotaPerUnit();
    const toLedger = h("a", { class: "link link-solo", href: "#/billing", onclick: (event) => {
      event.preventDefault();
      ledgerTitle.scrollIntoView({ block: "start" });
      ledgerTitle.focus({ preventScroll: true });
    } }, "Credit added");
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
          readable ? h("tr", null, h("th", { scope: "row" }, toLedger), h("td", { class: "r" }, signed(added_))) : null,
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

  // --- panel 3: the ledger of credit added
  const ledgerRegion = h("div", { class: "bill-ledger", tabindex: "-1" });
  let ledgerPage = 1;
  function ledger(data) {
    const list = data.entries.filter((entry) => entry.usd === null || entry.usd > 0);
    if (!list.length) {
      return emptyState({
        title: "No credit added yet", level: 3,
        action: contact ? h("a", { class: "btn", ...externalAttrs(contact) }, "Contact us to buy credit") : null,
      });
    }
    const pages = Math.max(1, Math.ceil(list.length / LEDGER_PAGE));
    ledgerPage = Math.min(ledgerPage, pages);
    const rows = list.slice((ledgerPage - 1) * LEDGER_PAGE, ledgerPage * LEDGER_PAGE);
    const th = (label, cls) => h("th", { role: "columnheader", scope: "col", class: cls || null }, label);
    return [
      h("table", { class: "ledger credits", role: "table", "aria-labelledby": "bill-credit" },
        h("thead", { role: "rowgroup" }, h("tr", { role: "row" }, th("Date"), th("Entry"), th("Amount", "r"))),
        h("tbody", { role: "rowgroup" }, rows.map((entry) => h("tr", { role: "row" },
          h("td", { role: "cell", class: "d" }, h("span", { class: "num" }, fmtDate(entry.at, "day")), " ", h("span", { class: "mono quiet" }, fmtDate(entry.at, "time"))),
          h("td", { role: "cell", class: "e" }, entry.kind === "code" ? "Top-up code redeemed" : "Credit added"),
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
    if (next === days) return;
    days = next;
    period.set(next);
    loadStatement();
  });

  const view = h("div", { class: "page" },
    pageHead("Billing", "Requests are paid from your prepaid credit."),
    h("div", { class: "ov bill" }, h("div", { class: "ov-top" }, balanceCell, buyCell)),
    h("section", { class: "block bill-block" },
      h("div", { class: "sec-head" }, h("h2", null, "Statement"), statementNote, h("div", { class: "sec-end" }, period)),
      statementRegion),
    h("section", { class: "block bill-block" }, ledgerHead, ledgerRegion));

  await Promise.all([loadStatement(), loadLedger()]);
  return view;
}
