// Account data that more than one part of the console needs: the key list (sidebar count,
// Overview ranking, API keys page) and the spend of recent days (runway, banner, chart).
//
//   import * as store from "../store.js";
//   await store.loadKeys();           // fetch (all pages) and notify subscribers
//   store.keys();                     // the cached rows of GET /api/token/
//   store.stoppedCount();             // keys at their cap
//   await store.usage(7);             // hourly usage rows of the last 7 local days (cached 60 s)
//   await store.prices(user);         // the account's price list (cached until sign-out)
//   store.runway(balanceUsd);         // { state, avg, days, date } at the 7-day average
//   store.subscribe(fn);              // fn() after any change; returns unsubscribe
import { config, keyBudget, priceRows } from "/assets/js/site.js";
import * as api from "./api.js";

const state = { keys: null, avg: null, usage: new Map(), prices: null };
const listeners = new Set();

export function subscribe(fn) { listeners.add(fn); return () => listeners.delete(fn); }
function emit() { for (const fn of [...listeners]) { try { fn(); } catch { /* a listener must not break the others */ } } }

export function reset() {
  state.keys = null;
  state.avg = null;
  state.usage.clear();
  state.prices = null;
}

// Gateway quota units per USD (500,000 by default).
export function quotaPerUnit() { return Number(api.siteStatus().quota_per_unit) || 500000; }

// ---- keys ---------------------------------------------------------------------

export function keys() { return state.keys || []; }
export function keysLoaded() { return state.keys !== null; }

// The budget of one key row, in USD: { state, spent, cap, left, pct, over, nocap }.
export function budget(key) { return keyBudget(key, { quotaPerUnit: quotaPerUnit() }); }

// Concurrent callers share one request.
let keysInFlight = null;
export function loadKeys() {
  if (!keysInFlight) keysInFlight = fetchKeys().finally(() => { keysInFlight = null; });
  return keysInFlight;
}
async function fetchKeys() {
  const size = 100;
  const items = [];
  for (let page = 1; page <= 20; page += 1) {
    const data = await api.listKeys(page, size);
    const rows = data?.items || [];
    items.push(...rows);
    if (rows.length < size || items.length >= (data?.total || 0)) break;
  }
  state.keys = items;
  emit();
  return items;
}

export function stoppedCount() {
  return keys().filter((key) => budget(key).state === "reached").length;
}

// ---- prices ---------------------------------------------------------------------

// prices(user) -> promise of the account's price list (priceRows() of GET /api/pricing), for
// receipts of rows the gateway logged without their prices. Loaded once per sign-in; [] when
// it cannot be loaded (the next call asks again).
export function prices(user) {
  if (!state.prices) {
    const mine = api.pricing().then((body) => priceRows(body, (user && user.group) || "default"))
      .catch(() => { if (state.prices === mine) state.prices = null; return []; });
    state.prices = mine;
  }
  return state.prices;
}

// ---- usage of recent days -------------------------------------------------------

export function startOfLocalDay(ts = Date.now() / 1000) {
  const d = new Date(ts * 1000);
  d.setHours(0, 0, 0, 0);
  return Math.floor(d.getTime() / 1000);
}

// The first second of the local day `back` days before today (DST-safe).
export function dayStart(back = 0) {
  const d = new Date();
  d.setHours(0, 0, 0, 0);
  d.setDate(d.getDate() - back);
  return Math.floor(d.getTime() / 1000);
}

// usage(days) -> rows { created_at, model_name, quota, count, token_used } for today and
// the (days - 1) local days before it. The gateway aggregates usage every few minutes;
// until it has, the same picture is built from the request log when that fits in one page.
const usageInFlight = new Map();
export function usage(days, { fresh = false } = {}) {
  const cached = state.usage.get(days);
  if (!fresh && cached && Date.now() - cached.at < 60000) return Promise.resolve(cached.rows);
  if (!usageInFlight.has(days)) usageInFlight.set(days, fetchUsage(days).finally(() => usageInFlight.delete(days)));
  return usageInFlight.get(days);
}
async function fetchUsage(days) {
  const now = Math.floor(Date.now() / 1000);
  const start = dayStart(days - 1);
  let rows = await api.usageData(start, now + 3600);
  if (!rows || !rows.length) {
    const logs = await api.listLogs({ p: 1, page_size: 100, type: 2, start_timestamp: start, end_timestamp: now + 60 });
    const items = logs?.items || [];
    rows = (logs?.total || 0) <= items.length
      ? items.map((r) => ({ created_at: r.created_at, model_name: r.model_name, quota: r.quota, count: 1, token_used: (r.prompt_tokens || 0) + (r.completion_tokens || 0) }))
      : [];
  }
  state.usage.set(days, { at: Date.now(), rows });
  if (days >= 7) setAverage(rows);
  return rows;
}

function setAverage(rows) {
  const from = dayStart(6);
  let quota = 0;
  for (const row of rows) if (row.created_at >= from) quota += Number(row.quota) || 0;
  const avg = quota / quotaPerUnit() / 7;
  if (avg !== state.avg) { state.avg = avg; emit(); }
}

// Loads what the runway needs (the last 7 days). Safe to call often.
export async function loadSpend(opts) { await usage(7, opts); return state.avg; }

// Average spend per day over the last 7 days, in USD. null until loaded.
export function average() { return state.avg; }

// runway(balanceUsd) -> how long the balance lasts at the 7-day average.
//   state  "empty"   balance at or below zero
//          "unknown" the average is not loaded yet
//          "idle"    no spend in the last 7 days
//          "low"     fewer days left than config.console.lowBalanceDays
//          "ok"
//   avg    USD per day;  days  whole days left (null when idle or unknown)
//   date   Date the credit runs out at this rate (null when idle or unknown)
export function runway(balanceUsd) {
  const balance = Number(balanceUsd) || 0;
  const avg = state.avg;
  if (balance <= 0) return { state: "empty", avg: avg || 0, days: 0, date: null };
  if (avg === null) return { state: "unknown", avg: 0, days: null, date: null };
  if (!(avg > 0)) return { state: "idle", avg: 0, days: null, date: null };
  const exact = balance / avg;
  const days = Math.floor(exact);
  const date = new Date();
  date.setHours(12, 0, 0, 0);
  date.setDate(date.getDate() + days);
  return { state: exact < config.console.lowBalanceDays ? "low" : "ok", avg, days, exact, date };
}
