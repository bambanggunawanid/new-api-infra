// Overview (spec 8.3): what is left and how long it lasts, daily spend, keys by share of
// cap used on one limit line, spend by model, the latest requests. A new account sees the
// three-step checklist instead.
import { count, duration, figure, fillOnce, fmtDate, h, meter, money, pct, plural, stateMark } from "/assets/js/site.js";
import * as api from "../api.js";
import * as store from "../store.js";
import { buyLabel } from "../pay.js";
import { dailyChart, runway, shareBar } from "../chart.js";
import { emptyState, loadRegion, pageHead, quotaMoney, quotaToUsd, sectionHead, segmented, skeleton, table } from "../ui.js";
import { isPlayground } from "./usage.js";

// Hourly buckets from the gateway -> one point per local day, zero-filled, oldest first.
function byDay(rows, days) {
  const points = [];
  const index = new Map();
  for (let back = days - 1; back >= 0; back -= 1) {
    const point = { ts: store.dayStart(back), value: 0, requests: 0 };
    index.set(point.ts, point);
    points.push(point);
  }
  for (const row of rows) {
    const point = index.get(store.startOfLocalDay(row.created_at));
    if (point) { point.value += quotaToUsd(row.quota); point.requests += Number(row.count) || 0; }
  }
  return points;
}

// Top five models by spend, then every other model as one row.
function byModel(rows, from) {
  const totals = new Map();
  for (const row of rows) {
    if (row.created_at < from) continue;
    totals.set(row.model_name, (totals.get(row.model_name) || 0) + quotaToUsd(row.quota));
  }
  const sorted = [...totals.entries()].map(([name, value]) => ({ name, value })).filter((m) => m.value > 0).sort((a, b) => b.value - a.value);
  if (sorted.length <= 6) return sorted;
  const rest = sorted.slice(5);
  return [...sorted.slice(0, 5), { name: "", others: rest.length, value: rest.reduce((sum, m) => sum + m.value, 0) }];
}

function isoDay(ts) {
  const d = new Date(ts * 1000);
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
}

// ---- new account: the checklist ------------------------------------------------------

function checklist(user, keys) {
  const balance = quotaToUsd(user.quota);
  const steps = [
    {
      done: balance > 0, title: "Add credit.",
      text: balance > 0 ? ["Your balance is ", h("span", { class: "num" }, money(balance)), "."]
        : ["Your balance is ", h("span", { class: "num" }, money(0)), ". Requests are refused until you add credit."],
      label: buyLabel(), href: "#/billing",
    },
    { done: keys.length > 0, title: "Create a key and set its cap.", text: "One key per app. The cap is the most that key can spend.", label: "Create key", href: "#/keys?create=1" },
    { done: (user.request_count || 0) > 0, title: "Send a first request.", text: "Change the base URL and the key in the code you already have.", label: "Open the quickstart", href: "#/quickstart" },
  ];
  const open = steps.findIndex((step) => !step.done);
  // "ov-steps": while this list is shown the shell's empty-balance banner is not (console.css);
  // step 1 already says it and carries the button.
  return h("ol", { class: "steps ov-steps" }, steps.map((step, i) => h("li", { class: step.done ? "is-done" : null },
    h("span", { class: "step-n num", "aria-hidden": "true" }, String(i + 1)),
    h("p", { class: "step-text" }, h("strong", null, step.title), " ", step.text),
    step.done ? h("span", { class: "step-done" }, "Done")
      : h("a", { class: `btn${i === open ? " btn-primary" : ""}`, href: step.href }, step.label))));
}

// ---- panel 1: balance ------------------------------------------------------------------

function balanceCell(user) {
  const balance = quotaToUsd(user.quota);
  const way = store.runway(balance);
  const facts = [h("div", null, h("dt", null, "Average per day"),
    h("dd", null, figure(way.avg, "fig-s"), h("small", null, "over the last 7 days")))];
  if (way.state === "ok" || way.state === "low") {
    const beyond = way.exact > 30;
    facts.push(h("div", null, h("dt", null, "Lasts about"),
      h("dd", null, h("span", { class: "fact num" }, beyond ? "More than 30 days" : plural(way.days, "day")),
        h("small", null, beyond ? "at this rate" : ["to ", h("span", { class: "num" }, fmtDate(way.date, "day")), ", at this rate"]))));
  }
  return h("div", { class: "ov-cell ov-balance band fig-box" },
    h("div", { class: "stat" }, h("span", { class: "stat-label" }, "Balance"), figure(balance, "fig-xl")),
    runway({ balance, avg: way.avg }),
    h("dl", { class: "bal-facts" }, facts),
    h("div", { class: "bal-cta" },
      h("a", { class: "btn btn-primary", href: "#/billing" }, buyLabel()),
      h("a", { class: "link link-solo", href: "#/billing" }, "Have a top-up code?")));
}

// ---- panel 2: keys by share of cap used, on the limit line -------------------------------

const ORDER = { reached: 0, near: 1, nocap: 2, within: 3, paused: 4, expired: 5 };

function ranking(keys) {
  const rows = keys.map((key) => ({ key, b: store.budget(key) }))
    .sort((x, y) => ORDER[x.b.state] - ORDER[y.b.state] || y.b.pct - x.b.pct)
    .slice(0, 5);
  const raise = (key, label = "Raise cap") => h("a", { class: "link", href: `#/keys?raise=${key.id}` }, label);
  const body = [];
  for (const { key, b } of rows) {
    const id = `rank-${key.id}`;
    let left;
    if (b.state === "reached") left = [stateMark("reached"), " ", raise(key)];
    else if (b.nocap) left = [stateMark("nocap"), " ", raise(key, "Set cap")];
    else left = h("span", { class: "num" }, money(b.left));
    body.push(h("tr", { class: `is-${b.state}` },
      h("td", { class: "k" }, h("a", { class: "row-link rank-name link-solo", id, href: `#/keys?show=${key.id}` }, key.name)),
      h("td", { class: "limit-line rank-meter" }, meter({ size: "compact", spent: b.spent, cap: b.cap, state: b.state, labelledby: id })),
      h("td", { class: "r num rank-used" }, b.nocap ? "" : b.state === "reached" ? "100%" : pct(b.pct)),
      h("td", { class: "r rank-left" }, left)));
    // From 95% the consequence is written out under the row.
    let note = null;
    if (b.state === "reached") note = ["Returns 401 until you raise its cap. ", raise(key)];
    else if (b.state === "near" && b.pct >= 0.95) note = ["A request whose input alone costs more than ", h("span", { class: "num" }, money(b.left)), " is refused. ", raise(key)];
    else if (b.state === "nocap") note = ["Created before caps were required. ", raise(key, "Set cap")];
    if (note) body.push(h("tr", { class: `rank-note${b.state === "near" ? "" : " rank-note-phone"}` }, h("td", { colspan: "4" }, note)));
  }
  const tableEl = h("table", { class: "ledger rank" },
    h("caption", { class: "sr-only" }, "Keys by share of cap used, most used first"),
    h("thead", null, h("tr", null,
      h("th", { scope: "col" }, "Key"),
      h("th", { scope: "col", class: "limit-line rank-cap" }, h("span", null, "Cap")),
      h("th", { scope: "col", class: "r rank-used" }, "Used"),
      h("th", { scope: "col", class: "r rank-left" }, "Left"))),
    h("tbody", null, body));
  fillOnce(tableEl);
  return tableEl;
}

// ---- panel 2: spend by model -----------------------------------------------------------------

function modelTable(models, total, days) {
  const max = Math.max(...models.map((m) => m.value), 0) || 1;
  return h("table", { class: "ledger share-table" },
    h("caption", { class: "sr-only" }, `Spend by model, last ${days} days`),
    h("thead", null, h("tr", null,
      h("th", { scope: "col" }, "Model"), h("th", { class: "share-col", "aria-hidden": "true" }),
      h("th", { scope: "col", class: "r" }, "Share"), h("th", { scope: "col", class: "r" }, "Spent"))),
    h("tbody", null, models.map((m) => h("tr", null,
      m.others ? h("td", { class: "k num" }, plural(m.others, "other model"))
        : h("td", { class: "m mono" }, h("a", { class: "row-link link-solo", href: `#/usage?days=${days}&model=${encodeURIComponent(m.name)}` }, m.name)),
      h("td", { class: "share-col" }, shareBar(m.value / max)),
      h("td", { class: "r num" }, pct(total > 0 ? m.value / total : 0)),
      h("td", { class: "r num amt" }, money(m.value))))),
    h("tfoot", null, h("tr", { class: "total" },
      h("td", null, "Total"), h("td", { class: "share-col" }), h("td", { class: "r num" }, "100%"), h("td", { class: "r num" }, money(total)))));
}

// ---- panel 3: latest requests ---------------------------------------------------------------

// The usage table's row (spec 8.6) without the open state. Class "reqs" gives the two-line
// phone layout (console.css); each row links to Usage with that request open.
export function requestsTable(rows, { caption = "Latest requests, newest first", link = (row) => `#/usage?open=${encodeURIComponent(row.request_id || "")}` } = {}) {
  const el = table([
    {
      label: "Time", cls: "t", cell: (r) => h("a", { class: "row-link", href: link(r) },
        h("span", { class: "t-day num" }, `${fmtDate(r.created_at, "relative")}, `),
        h("span", { class: "mono" }, fmtDate(r.created_at, "time"), h("span", { class: "t-sec" }, fmtDate(r.created_at, "time-s").slice(5)))),
    },
    { label: "Model", cls: "m mono", cell: (r) => r.model_name },
    { label: "Key", cls: "k", cell: (r) => (isPlayground(r) ? h("span", { class: "quiet" }, "Playground") : r.token_name || "") },
    { label: "Tokens in", align: "right", cls: "tin", cell: (r) => [count(r.prompt_tokens || 0), h("span", { class: "unit" }, " in,")] },
    { label: "Tokens out", align: "right", cls: "tout", cell: (r) => [count(r.completion_tokens || 0), h("span", { class: "unit" }, " out")] },
    { label: "Duration", align: "right", cls: "dur", cell: (r) => duration(r.use_time) },
    { label: "Cost", align: "right", cls: "cost", cell: (r) => quotaMoney(r.quota, { cost: true }) },
  ], rows, { caption, class: "reqs" });
  for (const tr of el.querySelectorAll("tbody > tr")) {
    tr.classList.add("is-clickable");
    tr.addEventListener("click", (event) => { if (!event.target.closest("a, button")) tr.querySelector("a.row-link").click(); });
  }
  return el;
}

// ---- the page ---------------------------------------------------------------------------------

export async function overviewView(ctx) {
  let days = ctx.query.get("days") === "30" ? 30 : 7;
  const [user, keys, recent] = await Promise.all([
    ctx.refreshUser(),
    store.loadKeys(),
    api.listLogs({ p: 1, page_size: 5, type: 2 }).catch(() => null),
    store.usage(days).catch(() => null),
    store.loadSpend().catch(() => null),
  ]);

  if (!keys.length || !(user.request_count > 0)) {
    return h("div", { class: "page" }, pageHead("Overview", "Three steps to a first request."), checklist(user, keys));
  }

  const chartRegion = h("div", { class: "ov-cell ov-chart" });
  const modelRegion = h("div", { class: "ov-region" });
  const modelNote = h("span", { class: "sec-note" });

  function loadPeriod() {
    const wanted = days;
    const load = () => store.usage(wanted);          // one request: the store shares it
    modelNote.textContent = `Last ${wanted} days`;
    const chart = loadRegion(chartRegion, load, (rows) => {
      const points = byDay(rows || [], wanted);
      const total = points.reduce((sum, p) => sum + p.value, 0);
      return [
        h("div", { class: "cell-head" },
          h("div", { class: "stat" }, h("span", { class: "stat-label" }, `Spend, last ${wanted} days`), figure(total, "fig-l")),
          total > 0 ? h("span", { class: "legend" }, h("i", { "aria-hidden": "true" }), h("span", null, "Average ", h("span", { class: "num" }, money(total / wanted)), " a day")) : null),
        total > 0
          ? dailyChart(points, {
            days: wanted,
            onOpen: (p) => ctx.navigate(p === points[points.length - 1] ? "usage?days=1" : `usage?day=${isoDay(p.ts)}`),
          })
          : emptyState({ title: "No spend in this period", text: "Spend appears a few minutes after your first request.", level: 3 }),
      ];
    }, { skeleton: skeleton("page", 3), fallback: "The spend chart could not be loaded. Try again." });
    const models = loadRegion(modelRegion, load, (rows) => {
      const list = byModel(rows || [], store.dayStart(wanted - 1));
      const total = list.reduce((sum, m) => sum + m.value, 0);
      return list.length ? modelTable(list, total, wanted) : emptyState({ title: "No spend in this period", level: 3 });
    }, { fallback: "Spend by model could not be loaded. Try again." });
    return Promise.all([chart, models]);
  }

  const period = segmented([{ label: "7 days", value: 7 }, { label: "30 days", value: 30 }], days, (value) => {
    days = value;
    ctx.setQuery({ days: value === 30 ? 30 : null });
    loadPeriod();
  }, { label: "Period", class: "seg-stretch" });
  ctx.onQuery((query) => {
    const next = query.get("days") === "30" ? 30 : 7;
    if (next === days) return;
    days = next;
    period.set(next);
    loadPeriod();
  });

  const recentRows = recent?.items || [];
  const view = h("div", { class: "page" },
    pageHead("Overview", null, period),
    h("div", { class: "ov" },
      h("div", { class: "ov-top" }, balanceCell(user), chartRegion),
      h("p", { class: "ov-alltime" }, "All time: ", h("span", { class: "num" }, quotaMoney(user.used_quota)), " spent in ",
        h("span", { class: "num" }, plural(user.request_count || 0, "request")), "."),
      h("div", { class: "ov-mid" },
        h("section", { class: "ov-cell" },
          sectionHead("Keys by share of cap used", { end: h("a", { class: "link link-solo", href: "#/keys" }, keys.length === 1 ? "1 key" : `All ${plural(keys.length, "key")}`) }),
          ranking(keys)),
        h("section", { class: "ov-cell" },
          h("div", { class: "sec-head" }, h("h2", null, "Spend by model"), modelNote),
          modelRegion)),
      h("section", { class: "ov-last" },
        sectionHead("Latest requests", { end: h("a", { class: "link link-solo", href: "#/usage" }, "All usage") }),
        recentRows.length ? requestsTable(recentRows)
          : emptyState({ title: "No requests yet", text: "Requests appear here a few seconds after you send them.", level: 3 }))));

  await loadPeriod();
  return view;
}
