// Usage (spec 8.6): every request with its tokens, duration and cost. Filters live in the
// URL; a request opens its receipt in place (a sheet on phones), which shows how the cost
// was worked out, but only when the arithmetic adds up.
//
// URL: #/usage?days=1|30|all (default 7) | day=YYYY-MM-DD, key=<key name>, model=<model ID>,
//      p=<page>, open=<request id>
import { config, copyButton, count, duration, figure, fmtDate, h, millis, money, moneyDisplay, plural, toDisplay, zoneLabel } from "/assets/js/site.js";
import * as api from "../api.js";
import * as store from "../store.js";
import {
  dialog, dialogsSettled, emptyState, loadRegion, nextId, pageHead, pager, quotaMoney, quotaPerUnit, quotaToUsd, segmented, skeleton,
} from "../ui.js";

const NBSP = "\u00A0";
const PAGE_SIZE = 25;
const DEFAULT_DAYS = 7;
const phone = window.matchMedia("(max-width:920px)");

// ---- the request row as the gateway gives it -----------------------------------------

function extra(row) {
  try { return JSON.parse(row.other || "{}") || {}; } catch { return {}; }
}
export function isPlayground(row) {
  return !row.token_id && /playground/i.test(String(row.token_name || ""));
}
// The name the gateway logs for playground requests of this account.
export function playgroundKeyName(user) { return `playground-${(user && user.group) || "default"}`; }

// ---- the receipt (spec 5.12) -----------------------------------------------------------

// The current price list, for rows the gateway logged without their prices (store.js keeps
// it until sign-out).
const loadPrices = (user) => store.prices(user);

// The lines that explain a request's cost, in USD, or null when they do not add up to it
// (the honesty rule: cached tokens priced another way, a price change, a surcharge).
// "Add up" means to within one gateway unit, which is all the gateway's own rounding can
// move a cost. A request that misses by more gets no breakdown.
//   [{ label, qty, unit, price, per, amount }]
function receiptLines(row, prices) {
  const other = extra(row);
  const cost = quotaToUsd(row.quota);
  const unit = 1 / quotaPerUnit();
  const fits = (lines) => Math.abs(lines.reduce((sum, l) => sum + l.amount, 0) - cost) <= unit * 1.01;
  const group = Number(other.user_group_ratio) > 0 ? Number(other.user_group_ratio) : (Number(other.group_ratio) || 1);

  let perCall; let input; let output; let cached;
  if (Number(other.model_price) > 0) perCall = Number(other.model_price) * group;
  else if (Number(other.model_ratio) > 0) {
    input = Number(other.model_ratio) * 2 * group;                 // a ratio of 1 is 2 USD per 1M tokens
    output = input * (Number(other.completion_ratio) || 1);
    cached = other.cache_ratio !== undefined && other.cache_ratio !== null ? input * Number(other.cache_ratio) : undefined;
  } else {
    const listed = (prices || []).find((p) => p.name === row.model_name);
    if (!listed) return null;
    if (listed.perRequest) perCall = listed.perCall;
    else { input = listed.input; output = listed.output; cached = listed.cached; }
  }

  if (perCall !== undefined) {
    const lines = [{ label: "Request", qty: 1, unit: "request", price: perCall, per: "per request", amount: perCall }];
    return fits(lines) ? lines : null;
  }
  const tin = Number(row.prompt_tokens) || 0;
  const tout = Number(row.completion_tokens) || 0;
  const hit = Number(other.cache_tokens) || 0;
  const build = (fresh) => [
    { label: "Input", qty: fresh, price: input },
    hit > 0 && cached !== undefined ? { label: "Cached input", qty: hit, price: cached } : null,
    { label: "Output", qty: tout, price: output },
  ].filter(Boolean).map((l) => ({ ...l, unit: "token", per: "per 1M", amount: (l.qty * l.price) / 1e6 }));
  // Some providers count cached tokens inside the input tokens, some beside them.
  const tries = hit > 0 && cached !== undefined ? [build(Math.max(0, tin - hit)), build(tin)] : [build(tin)];
  return tries.find(fits) || null;
}

// Line amounts as text, in the receipt's two decimals (six in USD). Each line is its own
// multiplication, rounded. When the rounded lines miss the rounded cost by a hundredth or
// two (the gateway rounds once, on the whole request), a "Rounding" line says so. It never
// carries more than that: receiptLines() has already refused lines that miss by real money.
function lineTexts(lines, cost) {
  const scale = config.currency.decimals === 0 ? 100 : 1e6;
  const units = lines.map((l) => Math.round(toDisplay(l.amount) * scale));
  const diff = Math.round(toDisplay(cost) * scale) - units.reduce((sum, u) => sum + u, 0);
  const texts = lines.map((l, i) => (units[i] === 0 && l.amount > 0 ? money(l.amount, { exact: true }) : moneyDisplay(units[i] / scale, { exact: true })));
  return { texts, rounding: diff !== 0 ? moneyDisplay(diff / scale, { exact: true, sign: true }) : "" };
}

// receipt(row, { prices, sheet }) -> <div class="receipt band">
// sheet: the phone version, which also carries what the two-line row leaves out.
export function receipt(row, { prices = [], sheet = false, id } = {}) {
  const other = extra(row);
  const pg = isPlayground(row);
  const cost = quotaToUsd(row.quota);
  const meta = [];
  const item = (label, value, cls) => meta.push(h("div", null, h("dt", null, label), h("dd", { class: cls || null }, value)));
  if (row.request_id) item("Request ID", [row.request_id, " ", copyButton(row.request_id, "Copy", { ariaLabel: "Copy the request ID" })], "mono");
  if (sheet) {
    item("Key", pg ? "Playground" : row.token_name || "");
    item("Tokens", `${count(row.prompt_tokens || 0)} in, ${count(row.completion_tokens || 0)} out`, "num");
    item("Duration", duration(row.use_time), "num");
  }
  if (!pg && other.request_path) item("Endpoint", String(other.request_path), "mono");
  if (Number(other.frt) > 0) item("First token", `${millis(Math.round(Number(other.frt)))}${row.is_stream ? ", streamed" : ""}`, "num");
  if (row.ip) item("Client IP", String(row.ip), "mono");

  const lines = receiptLines(row, prices);
  const { texts, rounding } = lines ? lineTexts(lines, cost) : { texts: [], rounding: "" };
  const exact = money(cost, { exact: true });
  const listed = quotaMoney(row.quota, { cost: true });
  const notes = [];
  if (!lines) notes.push("This request was not priced by input and output tokens alone, so the breakdown is not shown.");
  if (listed !== exact) notes.push(`Listed as ${listed}.`);
  if (row.request_id) notes.push("Quote the request ID when you contact support.");

  return h("div", { class: "receipt band", id: id || null },
    sheet ? h("p", { class: "receipt-when" }, h("span", { class: "num" }, `${fmtDate(row.created_at, "weekday-day")}, `),
      h("span", { class: "mono" }, fmtDate(row.created_at, "time-s")), ` ${zoneLabel()}`) : null,
    h("dl", { class: "receipt-meta" }, meta),
    h("table", { class: "receipt-lines" },
      h("caption", { class: "sr-only" }, "How the cost was worked out"),
      h("tbody", null,
        (lines || []).map((l, i) => h("tr", null,
          h("th", { scope: "row" }, l.label),
          h("td", { class: "num" }, `${plural(l.qty, l.unit).replace(/ /g, NBSP)} × ${money(l.price, { price: true })}${NBSP}${l.per.replace(/ /g, NBSP)}`),
          h("td", { class: "r num" }, texts[i]))),
        rounding ? h("tr", null, h("th", { scope: "row" }, "Rounding"), h("td"), h("td", { class: "r num" }, rounding)) : null,
        h("tr", { class: "total total-rule" }, h("th", { scope: "row" }, "Cost"), h("td"), h("td", { class: "r num" }, exact)))),
    notes.length ? h("p", { class: "note" }, notes.join(" ")) : null);
}

// ---- filters in the URL ------------------------------------------------------------------

function readQuery(query) {
  const day = /^\d{4}-\d{2}-\d{2}$/.test(query.get("day") || "") ? query.get("day") : "";
  const raw = query.get("days");
  const days = raw === "1" ? 1 : raw === "30" ? 30 : raw === "all" || raw === "0" ? 0 : DEFAULT_DAYS;
  return {
    day, days: day ? DEFAULT_DAYS : days,
    key: query.get("key") || "", model: query.get("model") || "",
    page: Math.max(1, parseInt(query.get("p"), 10) || 1),
    open: query.get("open") || "",
  };
}
function sameFilters(a, b) {
  return a.day === b.day && a.days === b.days && a.key === b.key && a.model === b.model && a.page === b.page;
}

// The period as unix seconds. start is undefined for "All time".
function rangeOf(state) {
  const now = Math.floor(Date.now() / 1000);
  if (state.day) {
    const [y, m, d] = state.day.split("-").map(Number);
    const start = Math.floor(new Date(y, m - 1, d).getTime() / 1000);
    const end = Math.floor(new Date(y, m - 1, d + 1).getTime() / 1000) - 1;
    return { start, end, last: Math.min(end, now) };
  }
  if (!state.days) return { start: undefined, end: now + 60, last: now };
  return { start: store.dayStart(state.days - 1), end: now + 60, last: now };
}

// "6 to 12 Dec 2026", "27 Nov to 12 Dec 2026", "12 Dec 2026"
function rangeLabel(start, end) {
  const a = new Date(start * 1000);
  const b = new Date(end * 1000);
  const full = (ts) => fmtDate(ts, "day-year");
  if (a.toDateString() === b.toDateString()) return full(end);
  if (a.getFullYear() !== b.getFullYear()) return `${full(start)} to ${full(end)}`;
  if (a.getMonth() === b.getMonth()) return `${a.getDate()} to ${full(end)}`;
  return `${full(start).replace(/ \d{4}$/, "")} to ${full(end)}`;
}

// ---- totals --------------------------------------------------------------------------------

// Cost and tokens of the period.
//   Without a key filter, for periods of days: the gateway's hourly usage summary (the
//   same figures as Overview and Billing), which also gives a total for each day.
//   All time without any filter: what the account has spent in all (its own counter).
//   With a key filter, or a model over all time: the cost from the log's own total.
//   There is no token total in the last two cases.
async function periodSummary(state, range, fresh, user) {
  const out = { cost: null, tokens: null, byDay: null };
  if (!state.key && !state.model && range.start === undefined && user && Number(user.used_quota) >= 0) {
    out.cost = quotaToUsd(user.used_quota);
    if (Number(user.request_count) > 0) out.requests = Number(user.request_count);
    return out;
  }
  if (!state.key && range.start !== undefined) {
    try {
      const rows = state.day ? await api.usageData(range.start, range.end) : await store.usage(state.days, { fresh });
      const mine = (rows || []).filter((r) => r.created_at >= range.start && r.created_at <= range.end && (!state.model || r.model_name === state.model));
      if (mine.length) {
        out.cost = 0; out.tokens = 0; out.byDay = new Map();
        for (const r of mine) {
          const usd = quotaToUsd(r.quota);
          out.cost += usd;
          out.tokens += Number(r.token_used) || 0;
          const day = store.startOfLocalDay(r.created_at);
          out.byDay.set(day, (out.byDay.get(day) || 0) + usd);
        }
        return out;
      }
    } catch { /* fall through to the log's total */ }
  }
  try {
    const stat = await api.logStat({ type: 2, model_name: state.model, token_name: state.key, start_timestamp: range.start, end_timestamp: range.end });
    out.cost = quotaToUsd(stat?.quota);
  } catch { /* the totals show requests only */ }
  return out;
}

// ---- the page ----------------------------------------------------------------------------------

export async function usageView(ctx) {
  const user = ctx.user;
  const pgName = playgroundKeyName(user);
  let state = readQuery(ctx.query);
  const [models, keys] = await Promise.all([
    api.userModels().catch(() => []),
    store.keysLoaded() ? store.keys() : store.loadKeys().catch(() => []),
  ]);
  loadPrices(user);

  // --- filters
  const period = segmented(
    [{ label: "Today", value: 1 }, { label: "7 days", value: 7 }, { label: "30 days", value: 30 }, { label: "All time", value: 0 }],
    state.day ? -1 : state.days,
    (value) => apply({ days: value, day: "" }),
    { label: "Period" });
  const dayChip = h("button", { class: "chip num", type: "button", "aria-pressed": "true", hidden: true, onclick: () => apply({ day: "", days: DEFAULT_DAYS }) });
  const option = (value, label) => h("option", { value }, label);
  const keyNames = [...new Set((keys || []).map((k) => String(k.name || "")).filter(Boolean))].sort((a, b) => a.localeCompare(b));
  const keySelect = h("select", { "aria-label": "Key" }, option("", "All keys"), keyNames.filter((n) => n !== pgName).map((n) => option(n, n)), option(pgName, "Playground"));
  const modelSelect = h("select", { "aria-label": "Model" }, option("", "All models"), (models || []).map((m) => option(m, m)));
  keySelect.addEventListener("change", () => apply({ key: keySelect.value }));
  modelSelect.addEventListener("change", () => apply({ model: modelSelect.value }));
  const clear = h("button", { class: "link-btn", type: "button", hidden: true, onclick: () => clearFilters() }, "Clear filters");
  const stamp = h("span", { class: "mono" }, "");
  const updated = h("span", { class: "quiet", hidden: true }, "Updated ", stamp, ` ${zoneLabel()}`);
  const refresh = h("button", { class: "btn btn-sm", type: "button", onclick: () => load({ fresh: true }) }, "Refresh");
  const filters = h("div", { class: "filters", role: "group", "aria-label": "Filters" },
    period, dayChip,
    h("label", { class: "chip chip-select" }, h("span", { class: "quiet" }, "Key"), keySelect),
    h("label", { class: "chip chip-select" }, h("span", { class: "quiet" }, "Model"), modelSelect),
    clear,
    h("div", { class: "filters-end" }, updated, refresh));

  // A value from the URL that the lists do not know (a deleted key) still gets its option.
  function ensureOption(select, value) {
    if (value && ![...select.options].some((o) => o.value === value)) select.append(option(value, value));
    select.value = value;
  }
  function syncControls() {
    period.set(state.day ? -1 : state.days);
    dayChip.hidden = !state.day;
    if (state.day) {
      const label = fmtDate(rangeOf(state).start, "day-year");
      dayChip.textContent = label;
      dayChip.setAttribute("aria-label", `${label}. Show the last 7 days instead`);
    }
    ensureOption(keySelect, state.key);
    ensureOption(modelSelect, state.model);
    clear.hidden = !(state.key || state.model || state.day);
  }
  function writeQuery(push) {
    ctx.setQuery({
      days: state.day || state.days === DEFAULT_DAYS ? null : state.days === 0 ? "all" : state.days,
      day: state.day || null, key: state.key || null, model: state.model || null,
      p: state.page > 1 ? state.page : null, open: state.open || null,
    }, { push });
  }
  // A filter or period change: back to page 1, nothing open, one history step.
  function apply(change) {
    state = { ...state, page: 1, open: "", ...change };
    writeQuery(true);
    syncControls();
    return load();
  }
  function clearFilters() { return apply({ key: "", model: "", day: "" }); }

  // --- the data region: totals, table, pager
  const region = h("div", { class: "usage-region", tabindex: "-1" });
  let shown = [];                 // the rows on screen
  let opened = null;              // { id, close() } of the open receipt

  function closeOpened() {
    const was = opened;
    opened = null;
    if (was) was.close();
  }
  function forget(id) {
    if (state.open !== id) return;
    state.open = "";
    writeQuery(false);
  }

  // The receipt as a dialog: on phones, and for a request that is not on this page.
  async function openSheet(row, button) {
    const prices = await loadPrices(user);
    const id = row.request_id || "";
    if (!region.isConnected || state.open !== id) return;          // closed, or the page was left
    const ctl = dialog({
      name: "request", title: row.model_name || "Request", cancelLabel: null, class: "request-sheet",
      body: receipt(row, { prices, sheet: true }), returnFocus: button || undefined,
    });
    if (button) button.setAttribute("aria-expanded", "true");
    opened = { id, close: () => ctl.close("cancel") };
    ctl.closed.then(() => dialogsSettled()).then(() => {
      if (button) button.setAttribute("aria-expanded", "false");
      if (opened && opened.id === id) opened = null;
      forget(id);
    });
  }

  // The receipt in place, in a row under the request (desktop).
  async function openInline(row, tr, button) {
    const prices = await loadPrices(user);
    if (!region.isConnected || !region.contains(tr) || state.open !== (row.request_id || "")) return;
    const id = row.request_id || "";
    const detailId = nextId("receipt");
    const detail = h("tr", { role: "row", class: "detail" },
      h("td", { role: "cell", colspan: "7" }, receipt(row, { prices, id: detailId })));
    tr.classList.add("is-open");
    tr.after(detail);
    button.setAttribute("aria-expanded", "true");
    button.setAttribute("aria-controls", detailId);
    opened = {
      id,
      close: () => {
        detail.remove();
        tr.classList.remove("is-open");
        button.setAttribute("aria-expanded", "false");
        button.removeAttribute("aria-controls");
      },
    };
  }

  function toggle(row, tr, button) {
    const id = row.request_id || "";
    if (opened && opened.id === id && tr.classList.contains("is-open")) { closeOpened(); forget(id); return; }
    closeOpened();
    state.open = id;
    writeQuery(false);
    if (phone.matches) openSheet(row, button); else openInline(row, tr, button);
  }

  // Opens the request named in the URL: in place when it is on this page, otherwise
  // looked up by its ID and shown as a dialog.
  async function openFromState({ scroll = false } = {}) {
    const id = state.open;
    if (!id) { closeOpened(); return; }
    if (opened && opened.id === id) return;
    closeOpened();
    const at = shown.findIndex((r) => r.request_id === id);
    if (at >= 0) {
      const tr = region.querySelector(`tr[data-i="${at}"]`);
      const button = tr && tr.querySelector(".row-btn");
      if (!tr) return;
      if (phone.matches) { await openSheet(shown[at], button); return; }
      await openInline(shown[at], tr, button);
      if (opened && opened.id === id && scroll) tr.scrollIntoView({ block: "center" });
      return;
    }
    try {
      const found = await api.listLogs({ p: 1, page_size: 1, type: 2, request_id: id });
      const row = (found?.items || []).find((r) => r.request_id === id);
      if (!region.isConnected) return;                              // the page was left while looking it up
      if (row && state.open === id) await openSheet(row, null); else forget(id);
    } catch { forget(id); }
  }

  function totals(total, sum, range) {
    const fig = (label, node) => h("div", null, h("dt", null, label), h("dd", null, node));
    const words = [
      range.start === undefined ? "All time" : rangeLabel(range.start, range.last),
      state.key ? (state.key === pgName ? "Playground" : `key ${state.key}`) : "all keys",
      state.model ? `model ${state.model}` : "all models",
    ].join(", ");
    let missing = null;
    if (sum.cost === null) missing = state.key ? "Totals for one key are not available. Costs are listed on each row." : "The cost total could not be loaded. Costs are listed on each row.";
    else if (sum.tokens === null) missing = state.key ? "Token totals for one key are not available. Tokens are listed on each row." : range.start === undefined ? "Token totals for all time are not available. Tokens are listed on each row." : null;
    return h("div", { class: "totals" },
      h("dl", null,
        fig("Requests", h("span", { class: "fig num fig-l" }, count(Math.max(total, sum.requests || 0)))),
        sum.tokens !== null ? fig("Tokens", h("span", { class: "fig num fig-l" }, count(sum.tokens))) : null,
        sum.cost !== null ? fig("Cost", figure(sum.cost, "fig-l")) : null),
      h("p", { class: "totals-note" }, h("span", { class: "wrap-any" }, `${words}.`), " ", h("span", { class: "nowrap" }, `Times in ${zoneLabel()}.`), missing ? [h("br"), missing] : null));
  }

  function requestTable(rows, sum) {
    const body = h("tbody", { role: "rowgroup" });
    let day = null;
    rows.forEach((r, i) => {
      const start = store.startOfLocalDay(r.created_at);
      if (start !== day) {
        day = start;
        const dayCost = sum.byDay ? sum.byDay.get(start) : undefined;
        body.append(h("tr", { role: "row", class: "group" },
          h("th", { role: "columnheader", scope: "colgroup", colspan: "7" },
            h("span", { class: "num" }, fmtDate(r.created_at, "heading")),
            dayCost !== undefined ? h("span", { class: "group-total num" }, money(dayCost)) : null)));
      }
      const time = fmtDate(r.created_at, "time-s");
      const button = h("button", { class: "row-btn mono", type: "button", "aria-expanded": "false", "aria-label": `Request at ${time}, ${r.model_name}. Show the receipt` },
        time.slice(0, 5), h("span", { class: "t-sec" }, time.slice(5)));
      const tr = h("tr", { role: "row", class: "is-clickable", dataset: { i: String(i) } },
        h("td", { role: "cell", class: "t" }, button),
        h("td", { role: "cell", class: "m mono" }, r.model_name),
        h("td", { role: "cell", class: "k" }, isPlayground(r) ? h("span", { class: "quiet" }, "Playground") : r.token_name || ""),
        h("td", { role: "cell", class: "r num tin" }, count(r.prompt_tokens || 0), h("span", { class: "unit" }, " in,")),
        h("td", { role: "cell", class: "r num tout" }, count(r.completion_tokens || 0), h("span", { class: "unit" }, " out")),
        h("td", { role: "cell", class: "r num dur" }, duration(r.use_time)),
        h("td", { role: "cell", class: "r num cost" }, quotaMoney(r.quota, { cost: true })));
      tr.addEventListener("click", (event) => {
        if (event.target.closest("a, button") && !event.target.closest(".row-btn")) return;
        const picked = window.getSelection();                       // selecting text in a row is not a click
        if (picked && !picked.isCollapsed && tr.contains(picked.anchorNode) && !event.target.closest(".row-btn")) return;
        toggle(r, tr, button);
      });
      body.append(tr);
    });
    const th = (label, cls) => h("th", { role: "columnheader", scope: "col", class: cls || null }, label);
    return h("table", { class: "ledger reqs usage", role: "table" },
      h("caption", { class: "sr-only" }, "Requests, newest first"),
      h("thead", { role: "rowgroup" }, h("tr", { role: "row" },
        th("Time"), th("Model"), th("Key"), th("Tokens in", "r"), th("Tokens out", "r"), th("Duration", "r"), th("Cost", "r"))),
      body);
  }

  function emptyView() {
    if (!(user.request_count > 0) && !state.key && !state.model) {
      return emptyState({
        title: "No requests yet", text: "Requests appear here a few seconds after you send them.",
        action: h("a", { class: "btn btn-primary", href: "#/quickstart" }, "Open the quickstart"),
      });
    }
    if (state.key || state.model || state.day) {
      return emptyState({ title: "No requests match these filters", action: h("button", { class: "btn", type: "button", onclick: () => clearFilters() }, "Clear filters") });
    }
    if (!state.days) {
      return emptyState({ title: "No requests yet", text: "Requests appear here a few seconds after you send them.",
        action: h("a", { class: "btn btn-primary", href: "#/quickstart" }, "Open the quickstart") });
    }
    return emptyState({
      title: state.days === 1 ? "No requests today" : `No requests in the last ${state.days} days`,
      action: h("button", { class: "btn", type: "button", onclick: () => apply({ days: 0 }) }, "Show all time"),
    });
  }

  async function load({ fresh = false, focus = false } = {}) {
    const wanted = { ...state };
    const range = rangeOf(wanted);
    closeOpened();
    const ok = await loadRegion(region, async () => {
      const [logs, sum] = await Promise.all([
        api.listLogs({ p: wanted.page, page_size: PAGE_SIZE, type: 2, model_name: wanted.model, token_name: wanted.key, start_timestamp: range.start, end_timestamp: range.end }),
        periodSummary(wanted, range, fresh, fresh ? await ctx.refreshUser().catch(() => api.currentUser()) : api.currentUser()),
      ]);
      return { logs, sum };
    }, ({ logs, sum }) => {
      const rows = logs?.items || [];
      const total = Number(logs?.total) || 0;
      shown = rows;
      if (!total) return h("div", { class: "usage-empty" }, emptyView());
      if (!rows.length) {
        // a page past the end (an old link): go to the last page
        state.page = Math.max(1, Math.ceil(total / PAGE_SIZE));
        writeQuery(false);
        queueMicrotask(() => load());
        return null;
      }
      return [
        totals(total, sum, range),
        requestTable(rows, sum),
        pager({
          page: wanted.page, pageSize: PAGE_SIZE, total,
          onPage: (p) => { state = { ...state, page: p, open: "" }; writeQuery(true); load({ focus: true }); },
        }),
      ];
    }, { skeleton: skeleton("page", 6), fallback: "The requests could not be loaded. Try again." });
    if (!ok) return;
    stamp.textContent = fmtDate(Date.now() / 1000, "time");
    updated.hidden = false;
    if (focus && region.isConnected) { region.focus({ preventScroll: true }); region.scrollIntoView({ block: "nearest" }); }
    whenMounted(() => openFromState({ scroll: !focus }));
  }
  // The first load finishes before the router has put the page in the document.
  function whenMounted(fn, tries = 180) {
    if (region.isConnected) fn();
    else if (tries > 0) requestAnimationFrame(() => whenMounted(fn, tries - 1));
  }

  ctx.onQuery((query) => {
    const next = readQuery(query);
    const reload = !sameFilters(next, state);
    state = next;
    syncControls();
    if (reload) load(); else openFromState({ scroll: true });
  });

  syncControls();
  await load();
  return h("div", { class: "page" },
    pageHead("Usage", "Every request with its tokens, duration and cost. Open a request to see how the cost was worked out."),
    filters, region);
}
