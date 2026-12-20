// Customers: search and list, one customer with balance, usage, requests, credit history
// and payments, and the operator's actions: add or remove credit (with a required note),
// edit details, disable or enable (with a step-up proof). No delete: disabling stops a
// customer at once and can be undone.
import { count, fmtDate, h, signed } from "/assets/js/site.js";
import {
  FieldError, Notice, confirmDialog, field, loadRegion, message, pageHead, pager, run, sectionHead, selectBox,
  skeleton, withMenu,
} from "/shared/ui.js";
import * as api from "../api.js";
import {
  amountField, amountInput, confirmFlow, facts, noteInput, nowSeconds, parseOther, readNote, rupiahToUnits,
  startOfToday, statusMark, table, unitsMoney, unitsToRupiah, unitsToUsd, whenNode, withProof,
} from "../common.js";
import { ordersTable } from "./payments.js";

const DAY = 86400;

function roleWord(role) {
  const r = Number(role) || 0;
  if (r >= api.ROLE_ROOT) return "Root";
  if (r >= api.ROLE_ADMIN) return "Administrator";
  return "";
}
export function userState(u) {
  if (u.DeletedAt) return statusMark("off", "Deleted");
  return Number(u.status) === 1 ? statusMark("on", "Active") : statusMark("stop", "Disabled");
}
function nameCell(u) {
  const role = roleWord(u.role);
  return h("span", { class: "ops-name" },
    h("a", { class: "row-link link-solo", href: `#/customers?id=${encodeURIComponent(u.id)}` }, u.username),
    u.display_name && u.display_name !== u.username ? h("span", { class: "quiet" }, ` ${u.display_name}`) : null,
    role ? h("span", { class: "ops-tag" }, role) : null);
}

// ---- list --------------------------------------------------------------------------------------

const SORTS = [
  { value: "new", label: "Newest first", sort_by: "created_at" },
  { value: "balance", label: "Highest balance", sort_by: "quota" },
  { value: "seen", label: "Signed in most recently", sort_by: "last_login_at" },
];

function listPage(ctx) {
  const q = ctx.query;
  const filters = { q: q.get("q") || "", status: q.get("status") || "", sort: q.get("sort") || "new", page: Number(q.get("p")) || 1 };
  const size = 25;
  const search = h("input", { class: "input", type: "search", placeholder: "Username, name, e-mail or ID", value: filters.q, "aria-label": "Search customers" });
  const statusSelect = h("select", { class: "select", "aria-label": "Status" },
    [["", "Every status"], ["1", "Active"], ["2", "Disabled"]].map(([v, l]) => h("option", { value: v, selected: v === filters.status }, l)));
  const sortSelect = h("select", { class: "select", "aria-label": "Order" },
    SORTS.map((s) => h("option", { value: s.value, selected: s.value === filters.sort }, s.label)));
  const region = h("div", { class: "ops-region" });

  const load = () => {
    ctx.setQuery({ q: filters.q, status: filters.status, sort: filters.sort === "new" ? null : filters.sort, p: filters.page > 1 ? filters.page : null });
    const sort = SORTS.find((s) => s.value === filters.sort) || SORTS[0];
    const query = { p: filters.page, page_size: size, sort_by: sort.sort_by, sort_order: "desc" };
    const call = filters.q || filters.status ? api.searchUsers({ ...query, keyword: filters.q, status: filters.status }) : api.users(query);
    loadRegion(region, () => call, (data) => {
      const items = data.items || [];
      if (!items.length) return h("div", { class: "empty ops-empty" }, h("h2", null, "No customers match"), h("p", null, "Search by username, name, e-mail or the exact ID."));
      return [
        table([
          { label: "Customer", cls: "wrap", cell: nameCell },
          { label: "Balance", align: "right", cls: "amt", cell: (u) => unitsMoney(u.quota) },
          { label: "Spent", align: "right", cls: "ops-hide-phone", cell: (u) => unitsMoney(u.used_quota) },
          { label: "Requests", align: "right", cls: "ops-hide-phone", cell: (u) => count(u.request_count) },
          { label: "Status", cell: userState },
          { label: "Joined", cls: "ops-hide-phone", cell: (u) => h("span", { class: "num" }, fmtDate(u.created_at, "day")) },
        ], items, { caption: "Customers", class: "ops-users" }),
        pager({ page: filters.page, pageSize: size, total: Number(data.total) || items.length, onPage: (p) => { filters.page = p; load(); } }),
      ];
    }, { skeleton: skeleton("rows", 8) });
  };
  statusSelect.addEventListener("change", () => { filters.status = statusSelect.value; filters.page = 1; load(); });
  sortSelect.addEventListener("change", () => { filters.sort = sortSelect.value; filters.page = 1; load(); });
  const form = h("form", { class: "ops-filters", role: "search" }, search, selectBox(statusSelect), selectBox(sortSelect), h("button", { class: "btn", type: "submit" }, "Search"));
  form.addEventListener("submit", (event) => { event.preventDefault(); filters.q = search.value.trim(); filters.page = 1; load(); });
  load();
  return h("div", { class: "page" },
    pageHead("Customers", "Every account on the service. Open one to add credit, read its usage or disable it."),
    form, region);
}

// ---- credit -------------------------------------------------------------------------------------

function creditDialog(u, mode, reload) {
  const add = mode === "add";
  const balance = Number(u.quota) || 0;
  const amount = amountInput();
  const note = noteInput(add ? "Why, for the record. Example: bank transfer of 18 Dec, receipt 0042" : "Why, for the record. Example: duplicate credit on 18 Dec");
  const maxRp = Math.max(0, Math.floor(unitsToRupiah(balance)));
  const whole = add ? null : h("button", { class: "link-btn", type: "button", onclick: () => amount.set(maxRp) }, "Whole balance");
  confirmFlow({
    name: add ? "add-credit" : "remove-credit",
    title: add ? `Add credit to ${u.username}` : `Remove credit from ${u.username}`,
    body: [
      h("p", { class: "dialog-text" }, `Balance now: ${unitsMoney(balance)}.`),
      amountField("Amount", amount, add ? "In rupiah, at today's rate." : `At most ${unitsMoney(Math.max(0, balance))}: the server does not stop at zero.`),
      whole ? h("p", { class: "ops-under" }, whole) : null,
      field("Note", note, "Required. It is shown in the confirmation and the result. The server's log keeps the amount and who made the change, not the note: keep your own record too."),
    ],
    review: async () => {
      const rp = amount.read();
      if (!(rp > 0)) throw new FieldError(amount.input, "Enter an amount.");
      let units = rupiahToUnits(rp);
      if (!(units > 0)) throw new FieldError(amount.input, "The rate is not known, so the amount cannot be converted. Reload the page.");
      if (!add) {
        if (balance <= 0) throw new FieldError(amount.input, "The balance is empty: there is nothing to remove.");
        if (rp > maxRp + 1) throw new FieldError(amount.input, `At most ${unitsMoney(balance)} can be removed.`);
        // the whole balance as shown (rounded down to the rupiah) takes the last units too
        units = rp >= maxRp ? balance : Math.min(units, balance);
      }
      const text = readNote(note);
      const after = add ? balance + units : balance - units;
      return {
        lines: [
          add ? `Add ${unitsMoney(units)} of credit to ${u.username}?` : `Remove ${unitsMoney(units)} of credit from ${u.username}?`,
          `Balance goes from ${unitsMoney(balance)} to ${unitsMoney(after)}.`,
          h("p", { class: "dialog-text" }, h("strong", null, "Note: "), text),
        ],
        confirmLabel: add ? `Add ${unitsMoney(units)}` : `Remove ${unitsMoney(units)}`,
        danger: !add, units, note: text,
      };
    },
    commit: async (_c, r) => {
      await api.adjustCredit(u.id, add ? "add" : "subtract", r.units);
      return add ? `${unitsMoney(r.units)} of credit added to ${u.username}. Note: ${r.note}` : `${unitsMoney(r.units)} of credit removed from ${u.username}. Note: ${r.note}`;
    },
    onDone: async (text) => { await reload(); message(text); },
  });
}

// ---- edit details ----------------------------------------------------------------------------------

async function editDialog(u, reload) {
  let groups = [];
  try { groups = await api.groups(); } catch { groups = []; }
  if (!groups.includes(u.group)) groups = [u.group, ...groups].filter(Boolean);
  const username = h("input", { class: "input", type: "text", value: u.username, autocomplete: "off", spellcheck: false });
  const display = h("input", { class: "input", type: "text", value: u.display_name || "", autocomplete: "off" });
  const group = h("select", { class: "select" }, groups.map((g) => h("option", { value: g, selected: g === u.group }, g)));
  const remark = h("textarea", { class: "input", rows: 2, maxlength: 255 }, u.remark || "");
  confirmFlow({
    name: "edit-customer", title: `Edit ${u.username}`,
    body: [
      field("Username", username, "Up to 20 characters. The customer signs in with it."),
      field("Display name", display, "Up to 20 characters."),
      field("Group", group, "Prices can differ by group. Changing it signs the customer out everywhere; their keys keep working.", { wrap: selectBox(group) }),
      field("Remark", remark, "Only operators see this."),
    ],
    review: async () => {
      const next = { username: username.value.trim(), display_name: display.value.trim(), group: group.value, remark: remark.value.trim() };
      if (!next.username) throw new FieldError(username, "Enter a username.");
      if (next.username.length > 20) throw new FieldError(username, "Use at most 20 characters.");
      if (next.display_name.length > 20) throw new FieldError(display, "Use at most 20 characters.");
      const changes = [];
      if (next.username !== u.username) changes.push(`Username: ${u.username} to ${next.username}.`);
      if (next.display_name !== (u.display_name || "")) changes.push(`Display name: ${next.display_name || "none"}.`);
      if (next.group !== u.group) changes.push(`Group: ${u.group} to ${next.group}. The customer is signed out everywhere.`);
      if (next.remark !== (u.remark || "")) changes.push("Remark changed.");
      if (!changes.length) throw new Notice("Nothing changed.");
      return { lines: [`Save these changes to ${u.username}?`, ...changes], confirmLabel: "Save changes", next };
    },
    commit: async (_c, r) => {
      await api.updateUser({ id: u.id, ...r.next });
      return `${r.next.username} saved.`;
    },
    onDone: async (text) => { await reload(); message(text); },
  });
}

async function toggleStatus(u, reload) {
  const disable = Number(u.status) === 1;
  const action = disable ? "disable" : "enable";
  const ok = await confirmDialog({
    title: disable ? `Disable ${u.username}?` : `Enable ${u.username}?`,
    message: disable
      ? `${u.username} can no longer sign in and every key of theirs is refused at once. The balance of ${unitsMoney(u.quota)} stays. You can enable the account again.`
      : `${u.username} can sign in again and their keys work again.`,
    confirmLabel: disable ? `Disable ${u.username}` : `Enable ${u.username}`,
    danger: disable,
  });
  if (!ok) return;
  const done = await withProof({
    scope: "admin.user.manage", context: { user_id: Number(u.id), action },
    title: disable ? `Confirm: disable ${u.username}` : `Confirm: enable ${u.username}`,
    actionLabel: disable ? "Disable" : "Enable",
  }, (proof) => api.manageUser(u.id, action, proof));
  if (done === undefined) return;
  await reload();
  message(disable ? `${u.username} is disabled.` : `${u.username} is enabled again.`);
}

// ---- one customer ------------------------------------------------------------------------------------

// Credit log rows -> { at, change, after, what, by, order }. The billing service adds and takes
// back payment credit with its own account (`service`, from /api/billing/status), so those rows
// are payments, not operator changes; each is matched to the customer's order with the same
// units, credited (or taken back) within two minutes of the log row.
function creditRows(items, { service = "", orders = [] } = {}) {
  const near = (a, b) => Math.abs((Number(a) || 0) - (Number(b) || 0)) <= 120;
  const used = new Set();
  const findOrder = (units, at, taken) => {
    const o = orders.find((x) => !used.has(x.id) && (taken
      ? Number(x.reversed_units) >= units && near(x.reversed_at, at)
      : Number(x.units) === units && near(x.credited_at, at)));
    if (o) used.add(o.id);
    return o || null;
  };
  return items.map((row) => {
    const other = parseOther(row.other);
    const op = other.op || {};
    const params = op.params || {};
    const by = other.admin_info?.admin_username || "";
    const payment = Boolean(service) && by === service;
    let change = null;
    let what = row.content || "";
    let order = null;
    if (op.action === "user.quota_add") {
      change = Number(params.quota) || 0;
      if (payment) { what = "Payment"; order = findOrder(change, row.created_at, false); } else what = "Credit added by an operator";
    } else if (op.action === "user.quota_subtract") {
      change = -(Number(params.quota) || 0);
      if (payment) { what = "Payment credit taken back"; order = findOrder(-change, row.created_at, true); } else what = "Credit removed by an operator";
    } else if (op.action === "user.quota_override") { what = "Balance set by an operator"; }
    else if (/redemption|redeem/i.test(what)) what = "Top-up code redeemed";
    return { at: row.created_at, change, after: params.to, what, by, order };
  });
}
function creditWhat(r) {
  if (!r.order) return r.what;
  return h("span", null, `${r.what} `, h("a", { class: "link link-solo mono", href: `#/payments?id=${encodeURIComponent(r.order.id)}` }, r.order.id));
}

async function customerPage(ctx, id) {
  const page = h("div", { class: "page" });
  const now = nowSeconds();
  const since30 = startOfToday() - 29 * DAY;

  async function draw() {
    const u = await api.user(id);
    const addBtn = h("button", { class: "btn btn-primary", type: "button", onclick: () => creditDialog(u, "add", draw) }, "Add credit");
    const more = h("button", { class: "btn", type: "button" }, "More actions");
    const actions = [addBtn, withMenu(more, {
      label: `Actions for ${u.username}`,
      items: [
        { label: "Remove credit", onSelect: () => creditDialog(u, "subtract", draw) },
        { label: "Edit details", onSelect: () => run(more, () => editDialog(u, draw)) },
        "hr",
        { label: Number(u.status) === 1 ? "Disable account" : "Enable account", onSelect: () => run(more, () => toggleStatus(u, draw)) },
      ],
    })];
    const role = roleWord(u.role);
    const usage = h("div", { class: "ops-region" });
    const requests = h("div", { class: "ops-region" });
    const credits = h("div", { class: "ops-region" });
    const payments = h("div", { class: "ops-region" });
    page.replaceChildren(
      pageHead(u.display_name && u.display_name !== u.username ? `${u.username} (${u.display_name})` : u.username,
        `Customer since ${fmtDate(u.created_at, "day-year")}. ID ${u.id}.${role ? ` ${role} account.` : ""}`, u.DeletedAt ? null : actions),
      h("p", { class: "ops-back" }, h("a", { class: "link", href: "#/customers" }, "All customers")),
      h("section", { class: "block ops-first" }, sectionHead("Account"), facts([
        ["Balance", h("span", { class: "num strong" }, unitsMoney(u.quota))],
        ["Spent, all time", h("span", { class: "num" }, unitsMoney(u.used_quota))],
        ["Requests, all time", h("span", { class: "num" }, count(u.request_count))],
        ["Status", userState(u)],
        ["Group", u.group || "default"],
        ["Last sign-in", whenNode(u.last_login_at, "Never")],
        ["E-mail", u.email || ""],
        ["Remark", u.remark || ""],
      ])),
      h("section", { class: "block" }, sectionHead("Usage", { note: "Last 30 days, by model", end: h("a", { class: "link", href: `#/usage?user=${encodeURIComponent(u.username)}&days=30` }, "All requests") }), usage),
      h("section", { class: "block" }, sectionHead("Latest requests"), requests),
      h("section", { class: "block" }, sectionHead("Credit history", { note: "Payments, codes and operator changes" }), credits),
      h("section", { class: "block" }, sectionHead("Payments", { end: h("a", { class: "link", href: `#/payments?q=${encodeURIComponent(u.username)}` }, "All payments") }), payments));

    loadRegion(usage, async () => {
      const [data, stat] = await Promise.all([
        api.usageData({ username: u.username, start_timestamp: since30, end_timestamp: now }).catch(() => []),
        api.logStat({ type: 2, username: u.username, start_timestamp: since30, end_timestamp: now }),
      ]);
      const byModel = new Map();
      for (const row of Array.isArray(data) ? data : []) {
        const m = byModel.get(row.model_name) || { model: row.model_name, requests: 0, tokens: 0, quota: 0 };
        m.requests += Number(row.count) || 0;
        m.tokens += Number(row.token_used) || 0;
        m.quota += Number(row.quota) || 0;
        byModel.set(row.model_name, m);
      }
      return { rows: [...byModel.values()].sort((a, b) => b.quota - a.quota), spend: Number(stat.quota) || 0 };
    }, (d) => [
      h("p", { class: "ops-line" }, `Spent ${unitsMoney(d.spend)} in the last 30 days.`),
      d.rows.length ? table([
        { label: "Model", cls: "m mono", cell: (r) => r.model },
        { label: "Requests", align: "right", cell: (r) => count(r.requests) },
        { label: "Tokens", align: "right", cls: "ops-hide-phone", cell: (r) => count(r.tokens) },
        { label: "Spend", align: "right", cls: "amt", cell: (r) => unitsMoney(r.quota) },
      ], d.rows, { caption: "Usage by model" }) : h("p", { class: "quiet" }, "No requests counted in the last 30 days."),
    ], { skeleton: skeleton("rows", 3) });

    // requests and failed requests only: credit changes (type 1) are listed under Credit history
    loadRegion(requests, () => api.logs({ username: u.username, p: 1, page_size: 30 }), (data) => {
      const items = (data.items || []).filter((r) => r.type === 2 || r.type === 5).slice(0, 10);
      if (!items.length) return h("p", { class: "quiet" }, "No requests yet.");
      return table([
        { label: "Time", cell: (r) => whenNode(r.created_at) },
        { label: "Model", cls: "m mono", cell: (r) => r.model_name || "" },
        { label: "Key", cls: "k ops-hide-phone", cell: (r) => r.token_name || "" },
        { label: "Cost", align: "right", cls: "amt", cell: (r) => (r.type === 5 ? h("span", { class: "quiet" }, "Error") : r.type === 2 ? unitsMoney(r.quota, { cost: true }) : "") },
      ], items, { caption: "Latest requests" });
    }, { skeleton: skeleton("rows", 3) });

    loadRegion(credits, async () => {
      const [data, orders] = await Promise.all([
        api.logs({ username: u.username, type: 1, p: 1, page_size: 20 }),
        api.billingOrders({ q: u.username, status: "credited,reversed", page: 1, size: 50 }).catch(() => null),
      ]);
      const list = Array.isArray(orders) ? orders : (orders?.items || []);
      return { data, orders: list.filter((o) => Number(o.user_id) === Number(u.id)) };
    }, ({ data, orders }) => {
      const rows = creditRows(data.items || [], { service: ctx.billing()?.gateway_token?.username || "", orders });
      if (!rows.length) return h("p", { class: "quiet" }, "No credit changes yet.");
      return table([
        { label: "Time", cell: (r) => whenNode(r.at) },
        { label: "What", cls: "wrap", cell: creditWhat },
        { label: "Change", align: "right", cell: (r) => (r.change === null ? "" : signed(unitsToUsd(r.change))) },
        { label: "Balance after", align: "right", cls: "ops-hide-phone", cell: (r) => (r.after === undefined ? "" : unitsMoney(r.after)) },
        { label: "By", cls: "ops-hide-phone", cell: (r) => r.by },
      ], rows, { caption: "Credit history" });
    }, { skeleton: skeleton("rows", 3) });

    loadRegion(payments, () => api.billingOrders({ q: u.username, page: 1, size: 10 }), (data) => {
      const all = Array.isArray(data) ? data : (data.items || data.orders || []);
      const items = all.filter((o) => !o.user_id || Number(o.user_id) === Number(u.id));
      if (!items.length) return h("p", { class: "quiet" }, "No payments.");
      return ordersTable(items, { caption: "Payments", showCustomer: false });
    }, { skeleton: skeleton("rows", 2), fallback: "The billing service did not answer." });
  }

  await draw();
  return page;
}

export async function customersView(ctx) {
  const id = ctx.query.get("id");
  if (id) {
    if (!/^\d+$/.test(id)) throw new Notice("That customer ID is not a number.");
    return customerPage(ctx, id);
  }
  return listPage(ctx);
}

