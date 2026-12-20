// Overview: money in, credit added, customers, requests and spend, provider health and
// the things that need the operator. The gateway has no "business overview" endpoint, so
// the numbers are computed from paged lists and statistics (admin-api.md 7.4).
import { count, h, plural } from "/assets/js/site.js";
import {
  banner, loadRegion, pageHead, sectionHead, skeleton,
} from "/shared/ui.js";
import * as api from "../api.js";
import {
  nowSeconds, num, rateInfo, rupiah, startOfToday, statusMark, table, unitsMoney,
} from "../common.js";

const DAY = 86400;

// Money in from the billing service, for today, 7 and 30 days. by_day rows carry the paid
// day ("YYYY-MM-DD" in WIB, as the service groups them) with paid_count, rupiah, units (what
// was paid for), credited_units (credit customers hold from it: added less taken back) and
// uncredited_units (paid but not added yet).
function moneyRows(summary) {
  const days = Array.isArray(summary?.by_day) ? summary.by_day : [];
  const today = startOfToday();
  const dayStart = (row) => {
    const day = row.day || row.date;
    if (!day) return 0;
    return Math.floor(new Date(`${day}T00:00:00`).getTime() / 1000);
  };
  const sum = (since) => days.filter((row) => dayStart(row) >= since).reduce((acc, row) => ({
    count: acc.count + (Number(row.paid_count) || 0),
    idr: acc.idr + (Number(row.rupiah ?? row.amount_idr) || 0),
    units: acc.units + (Number(row.units) || 0),
    credited: acc.credited + (Number(row.credited_units) || 0),
    uncredited: acc.uncredited + (Number(row.uncredited_units) || 0),
  }), { count: 0, idr: 0, units: 0, credited: 0, uncredited: 0 });
  return [
    { label: "Today", ...sum(today) },
    { label: "Last 7 days", ...sum(today - 6 * DAY) },
    { label: "Last 30 days", ...sum(today - 29 * DAY) },
  ];
}

function moneyTable(summary) {
  return table([
    { label: "Period", cell: (r) => r.label },
    { label: "Payments", align: "right", cell: (r) => count(r.count) },
    { label: "Paid", align: "right", cls: "amt", cell: (r) => rupiah(r.idr) },
    { label: "Credit added", align: "right", cell: (r) => unitsMoney(r.credited) },
    { label: "Not added yet", align: "right", cell: (r) => unitsMoney(r.uncredited) },
  ], moneyRows(summary), { caption: "Money in" });
}

async function customerNumbers() {
  const [all, recent] = await Promise.all([
    api.users({ p: 1, page_size: 1 }),
    api.users({ p: 1, page_size: 100, sort_by: "created_at", sort_order: "desc" }),
  ]);
  const since7 = startOfToday() - 6 * DAY;
  const today = startOfToday();
  let items = recent.items || [];
  let page = 1;
  // page further only while the oldest row of the page is still inside the 7 days
  while (items.length && (Number(items[items.length - 1].created_at) || 0) >= since7 && items.length < (recent.total || 0) && page < 5) {
    page += 1;
    const more = await api.users({ p: page, page_size: 100, sort_by: "created_at", sort_order: "desc" });
    if (!(more.items || []).length) break;
    items = items.concat(more.items);
  }
  const customers = items.filter((u) => (Number(u.role) || 0) < api.ROLE_ADMIN && !u.DeletedAt);
  return {
    total: Number(all.total) || 0,
    week: customers.filter((u) => (Number(u.created_at) || 0) >= since7).length,
    today: customers.filter((u) => (Number(u.created_at) || 0) >= today).length,
  };
}

async function trafficNumbers() {
  const now = nowSeconds();
  const today = startOfToday();
  const week = today - 6 * DAY;
  const [statToday, statWeek, data] = await Promise.all([
    api.logStat({ type: 2, start_timestamp: today, end_timestamp: now }),
    api.logStat({ type: 2, start_timestamp: week, end_timestamp: now }),
    api.usageData({ start_timestamp: week, end_timestamp: now }).catch(() => []),
  ]);
  const rows = Array.isArray(data) ? data : [];
  const add = (since) => rows.filter((r) => (Number(r.created_at) || 0) >= since)
    .reduce((acc, r) => ({ requests: acc.requests + (Number(r.count) || 0), tokens: acc.tokens + (Number(r.token_used) || 0) }), { requests: 0, tokens: 0 });
  return {
    rpm: Number(statToday.rpm) || 0,
    tpm: Number(statToday.tpm) || 0,
    rows: [
      { label: "Today", spend: Number(statToday.quota) || 0, ...add(today) },
      { label: "Last 7 days", spend: Number(statWeek.quota) || 0, ...add(week) },
    ],
  };
}

async function providerNumbers() {
  const list = await api.channels({ p: 1, page_size: 100 });
  const items = list.items || [];
  return {
    total: Number(list.total) || items.length,
    enabled: items.filter((c) => c.status === 1).length,
    stopped: items.filter((c) => c.status !== 1),
  };
}

// Served models that have no price: customers who call them are refused.
async function unpricedModels() {
  const [served, pricing] = await Promise.all([api.enabledModels(), api.modelPricing()]);
  const names = (Array.isArray(served) ? served : (served?.data || [])).map((m) => (typeof m === "string" ? m : m.id)).filter(Boolean);
  const byName = new Map((pricing.entries || []).map((e) => [e.model_name, e.effective || {}]));
  return names.filter((name) => {
    const eff = byName.get(name);
    if (!eff) return true;
    return !("ModelRatio" in eff) && !("ModelPrice" in eff) && eff["billing_setting.billing_mode"] !== "tiered_expr";
  });
}

export async function overviewView(ctx) {
  const root = api.isRoot();
  const page = h("div", { class: "page" }, pageHead("Overview", "Money, customers, traffic and providers at a glance."));

  // ---- alerts ----
  const alerts = h("div", { class: "ops-alerts", "aria-live": "polite" });
  page.append(alerts);
  const alertList = [];
  const addAlert = (kind, lead, rest, action) => {
    alertList.push({ kind, lead, rest, action });
    alerts.replaceChildren(...alertList.map((a) => banner(a.kind, [a.lead, a.rest], a.action)));
  };

  const billing = ctx.billing();
  const rate = rateInfo();
  if (!billing) {
    addAlert("stop", "The billing service is not answering.", `Payments cannot be read or credited. Amounts here use the website's rate (${rupiah(rate.rate)} per US dollar).`, { label: "Check health", href: "#/settings" });
  } else {
    if (rate.mismatch) {
      addAlert("stop", "The website's rate and the billing rate differ.", `Website ${rupiah(rate.websiteRate)}, billing ${rupiah(rate.billingRate)} per US dollar. Customers cannot pay until they match. Fix PAY_IDR_PER_USD or web/config.js.`, null);
    }
    const gw = billing.gateway_token || {};
    if (gw.configured === false) addAlert("stop", "The billing service has no gateway token.", "Paid orders cannot be credited. Set up the service account.", { label: "Open setup", href: "#/settings" });
    else if (gw.ok === false) addAlert("stop", "The billing service cannot add credit.", "Its gateway token was refused. Set up the service account again.", { label: "Open setup", href: "#/settings" });
    const review = Number(billing.queue?.needs_review) || 0;
    if (review > 0) addAlert("near", `${plural(review, "payment")} ${review === 1 ? "needs" : "need"} a decision.`, "The credit was not added automatically.", { label: "Review", href: "#/payments?status=needs_review" });
    const pollAge = billing.last_poll ? nowSeconds() - Number(billing.last_poll) : 0;
    if (pollAge > 600) addAlert("near", "The billing service has not checked open payments for over 10 minutes.", "Late payments are not picked up while it is stopped.", { label: "Check health", href: "#/settings" });
    const sandbox = billing.sandbox_overrides || {};
    if (sandbox.test_base_urls || sandbox.skip_readback) addAlert("near", "The billing service runs with sandbox test settings.", "Never take real payments like this.", { label: "Check health", href: "#/settings" });
    for (const warning of (billing.warnings || []).slice(0, 3)) addAlert("near", "Billing service:", String(warning), null);
  }
  const status = api.siteStatus();
  if (status.self_use_mode_enabled) addAlert("stop", "Self-use mode is on.", "Models without a price are served at a default price. Turn it off in the built-in dashboard.", null);
  if (root) {
    api.twoFactorStatus().then((tf) => {
      if (tf && tf.enabled === false) addAlert("near", "Two-factor sign-in is off for root.", "Anyone with the password can sign in, and provider keys cannot be revealed. Turn it on in the built-in dashboard.", null);
    }).catch(() => {});
    api.topupInfo().then((info) => {
      if (info && info.payment_compliance_confirmed === false) addAlert("near", "Payment terms are not confirmed.", "Top-up codes cannot be created or redeemed until you confirm them.", { label: "Confirm", href: "#/settings" });
    }).catch(() => {});
    unpricedModels().then((names) => {
      if (names.length) addAlert("stop", `${plural(names.length, "served model")} ${names.length === 1 ? "has" : "have"} no price.`, `Requests for ${names.slice(0, 3).join(", ")}${names.length > 3 ? " and others" : ""} are refused.`, { label: "Set prices", href: "#/prices?show=unpriced" });
    }).catch(() => {});
  }

  // ---- money in ----
  const money = h("div", { class: "ops-region" });
  page.append(h("section", { class: "block" },
    sectionHead("Money in", { note: "Payments through the billing service", end: h("a", { class: "link", href: "#/payments" }, "All payments") }), money));
  loadRegion(money, () => api.billingSummary(30), (summary) => {
    const alertCount = Number(summary?.alerts) || 0;
    if (alertCount) addAlert("stop", `${plural(alertCount, "payment")} ${alertCount === 1 ? "has" : "have"} an alert.`, "A provider reported a refund, or a reversal did not finish. Check the customer's balance.", { label: "Open", href: "#/payments?status=alert" });
    return [moneyTable(summary), h("p", { class: "note ops-after" }, "Paid days are counted in WIB. Credit added is shown at today's rate.")];
  },
  { skeleton: skeleton("rows", 3), fallback: "The billing service did not answer." });

  // ---- customers ----
  const customers = h("div", { class: "ops-region" });
  page.append(h("section", { class: "block" },
    sectionHead("Customers", { end: h("a", { class: "link", href: "#/customers" }, "All customers") }), customers));
  loadRegion(customers, customerNumbers, (n) => h("dl", { class: "ops-figs" },
    h("div", null, h("dt", null, "Accounts, with administrators"), h("dd", null, num(n.total))),
    h("div", null, h("dt", null, "New today"), h("dd", null, num(n.today))),
    h("div", null, h("dt", null, "New in 7 days"), h("dd", null, num(n.week)))), { skeleton: skeleton("lines") });

  // ---- traffic ----
  const traffic = h("div", { class: "ops-region" });
  page.append(h("section", { class: "block" },
    sectionHead("Requests and spend", { end: h("a", { class: "link", href: "#/usage" }, "Usage") }), traffic));
  loadRegion(traffic, trafficNumbers, (t) => [
    table([
      { label: "Period", cell: (r) => r.label },
      { label: "Requests", align: "right", cell: (r) => count(r.requests) },
      { label: "Tokens", align: "right", cell: (r) => count(r.tokens) },
      { label: "Customer spend", align: "right", cls: "amt", cell: (r) => unitsMoney(r.spend) },
    ], t.rows, { caption: "Requests and spend" }),
    h("p", { class: "note ops-after" }, `Right now: ${plural(t.rpm, "request")} and ${plural(t.tpm, "token")} per minute. Request counts are grouped by the hour and can lag by a few minutes.`),
  ], { skeleton: skeleton("rows", 2) });

  // ---- providers ----
  const providers = h("div", { class: "ops-region" });
  page.append(h("section", { class: "block" },
    sectionHead("Provider health", { end: h("a", { class: "link", href: "#/providers" }, "All providers") }), providers));
  loadRegion(providers, providerNumbers, (p) => {
    const auto = p.stopped.filter((c) => c.status === 3).length;
    if (auto) addAlert("near", `${plural(auto, "provider")} ${auto === 1 ? "was" : "were"} switched off after errors.`, "Test them, then switch them on again.", { label: "Providers", href: "#/providers?status=disabled" });
    if (p.enabled === 0) addAlert("stop", "No provider is switched on.", "Every customer request fails.", { label: "Providers", href: "#/providers" });
    return [
      h("p", { class: "ops-line" }, `${count(p.enabled)} of ${plural(p.total, "provider")} switched on.`),
      p.stopped.length ? table([
        { label: "Provider", cls: "wrap", cell: (c) => h("a", { class: "row-link link-solo", href: `#/providers?q=${encodeURIComponent(c.name)}` }, c.name) },
        { label: "State", cell: (c) => (c.status === 3 ? statusMark("warn", "Off after errors") : statusMark("off", "Switched off")) },
      ], p.stopped, { caption: "Providers that are off" }) : null,
    ];
  }, { skeleton: skeleton("rows", 2) });

  return page;
}
