// Overview: balance, spend over time, spend by model, latest requests.
import { compact, h, icon, money } from "/assets/js/site.js";
import * as api from "../api.js";
import { barList, columnChart } from "../chart.js";
import { dateTime, emptyState, pageHead, quotaMoney, quotaToUsd, segmented, statTile, table, toastError } from "../ui.js";

const DAY = 86400;
// Two decimals for real amounts, more digits only for fractions of a cent.
const fmt = (usd) => money(usd, { precise: usd < 0.01 });

function startOfLocalDay(ts) {
  const d = new Date(ts * 1000);
  d.setHours(0, 0, 0, 0);
  return Math.floor(d.getTime() / 1000);
}

// Hourly buckets from the gateway -> one point per local day, zero-filled.
function byDay(rows, days) {
  const today = startOfLocalDay(Date.now() / 1000);
  const points = [];
  const index = new Map();
  for (let i = days - 1; i >= 0; i -= 1) {
    const d = new Date((today - i * DAY) * 1000 + 12 * 3600 * 1000);
    d.setHours(0, 0, 0, 0);
    const key = d.toDateString();
    const point = {
      label: d.toLocaleDateString(undefined, { month: "short", day: "numeric" }),
      longLabel: d.toLocaleDateString(undefined, { weekday: "short", month: "short", day: "numeric" }),
      value: 0, requests: 0,
    };
    index.set(key, point);
    points.push(point);
  }
  for (const row of rows) {
    const point = index.get(new Date(row.created_at * 1000).toDateString());
    if (point) { point.value += quotaToUsd(row.quota); point.requests += Number(row.count) || 0; }
  }
  return points;
}

function byModel(rows) {
  const totals = new Map();
  for (const row of rows) totals.set(row.model_name, (totals.get(row.model_name) || 0) + quotaToUsd(row.quota));
  const sorted = [...totals.entries()].map(([label, value]) => ({ label, value })).sort((a, b) => b.value - a.value);
  if (sorted.length <= 6) return sorted;
  const rest = sorted.slice(5).reduce((sum, item) => sum + item.value, 0);
  return [...sorted.slice(0, 5), { label: `Other (${sorted.length - 5} models)`, value: rest }];
}

export async function overviewView({ refreshUser }) {
  const now = Math.floor(Date.now() / 1000);
  const [user, keys, recent] = await Promise.all([
    refreshUser(),
    api.listKeys(1, 1),
    api.listLogs({ p: 1, page_size: 6, type: 2 }),
  ]);

  let days = 7;
  const spendCard = h("div", { class: "card card-pad" });
  const modelCard = h("div", { class: "card card-pad" });
  const periodTile = h("div");

  async function loadPeriod() {
    spendCard.classList.add("refetch");
    modelCard.classList.add("refetch");
    try {
      const start = startOfLocalDay(now) - (days - 1) * DAY;
      let rows = await api.usageData(start, now + 3600);
      if (!rows || !rows.length) {
        // The gateway aggregates usage every few minutes. Until then, build the same
        // picture from the request log when it fits in one page.
        const logs = await api.listLogs({ p: 1, page_size: 100, type: 2, start_timestamp: start, end_timestamp: now + 60 });
        const items = logs?.items || [];
        rows = (logs?.total || 0) <= items.length
          ? items.map((r) => ({ created_at: r.created_at, model_name: r.model_name, quota: r.quota, count: 1 }))
          : [];
      }
      const points = byDay(rows || [], days);
      const total = points.reduce((sum, p) => sum + p.value, 0);
      const requests = points.reduce((sum, p) => sum + p.requests, 0);
      periodTile.replaceChildren(statTile(`Spend, last ${days} days`, fmt(total), `${compact(requests)} requests`));
      spendCard.replaceChildren(
        h("div", { class: "card-head" }, h("h2", null, "Daily spend"), h("span", { class: "faint" }, `Last ${days} days`)),
        total > 0
          ? columnChart(points, { format: fmt, valueLabel: "Spend", categoryLabel: "Day" })
          : emptyState("chart", "No usage in this period", "Spend appears here a few minutes after your first request."));
      const models = byModel(rows || []);
      modelCard.replaceChildren(
        h("div", { class: "card-head" }, h("h2", null, "Spend by model"), h("span", { class: "faint" }, `Last ${days} days`)),
        models.length
          ? barList(models, { format: fmt })
          : h("p", { class: "muted" }, "Nothing yet."));
    } catch (err) {
      toastError(err);
    } finally {
      spendCard.classList.remove("refetch");
      modelCard.classList.remove("refetch");
    }
  }

  const hasKeys = (keys?.total || 0) > 0;
  const hasUsage = (user.request_count || 0) > 0;
  const onboarding = hasKeys && hasUsage ? null : h("div", { class: "card card-pad onboarding" },
    h("h2", null, "Get your first request through"),
    h("ol", { class: "checklist" },
      h("li", { class: user.quota > 0 ? "done" : "" }, h("a", { href: "#/billing" }, "Add credit"), " to your balance"),
      h("li", { class: hasKeys ? "done" : "" }, h("a", { href: "#/keys" }, "Create an API key"), " and give it a spend cap"),
      h("li", { class: hasUsage ? "done" : "" }, "Follow the ", h("a", { href: "#/quickstart" }, "quickstart"), " and send a request")));

  const recentRows = recent?.items || [];
  const recentCard = h("div", { class: "card" },
    h("div", { class: "card-head card-pad" }, h("h2", null, "Latest requests"), h("a", { class: "btn btn-sm", href: "#/usage" }, "All usage", icon("arrow", 14))),
    table([
      { label: "Time", cell: (r) => dateTime(r.created_at) },
      { label: "Model", cell: (r) => r.model_name, cls: "mono" },
      { label: "Key", cell: (r) => r.token_name || "" },
      { label: "Tokens", align: "right", cell: (r) => compact((r.prompt_tokens || 0) + (r.completion_tokens || 0)) },
      { label: "Cost", align: "right", cell: (r) => quotaMoney(r.quota, { precise: true }) },
    ], recentRows, { empty: h("div", { class: "card-pad" }, h("p", { class: "muted" }, "No requests yet.")) }));

  const view = h("div", { class: "page" },
    pageHead("Overview", "Your balance and what your keys have been doing."),
    onboarding,
    h("div", { class: "filters" }, segmented([{ label: "7 days", value: 7 }, { label: "30 days", value: 30 }], days, (value) => { days = value; loadPeriod(); })),
    h("div", { class: "stats" },
      statTile("Balance", quotaMoney(user.quota), h("a", { href: "#/billing" }, "Add credit")),
      periodTile,
      statTile("Spent, all time", quotaMoney(user.used_quota, { precise: true })),
      statTile("Requests, all time", compact(user.request_count || 0))),
    h("div", { class: "grid-2" }, spendCard, modelCard),
    recentCard);

  await loadPeriod();
  return view;
}
