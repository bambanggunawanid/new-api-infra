// Payments: the billing service's orders, a filtered list and one order with its event
// trail, the stored provider payloads, and the operator's actions (recheck, resolve,
// reverse). Gateway credit for these orders is made by the billing service; this page
// never calls the gateway's credit endpoint itself.
import { codeLine, count, h } from "/assets/js/site.js";
import {
  FieldError, Notice, field, loadRegion, message, pageHead, pager, run, sectionHead, segmented, selectBox, skeleton,
} from "/shared/ui.js";
import * as api from "../api.js";
import {
  amountField, amountInput, confirmFlow, facts, noteInput, readNote, rupiah, rupiahToUnits, statusMark, table, toUnix,
  unitsMoney, unitsToRupiah, whenNode,
} from "../common.js";

export const ORDER_STATES = {
  created: ["off", "Created"],
  pending: ["off", "Waiting for payment"],
  paid: ["warn", "Paid, credit not added yet"],
  crediting: ["warn", "Adding credit"],
  credited: ["on", "Credit added"],
  needs_review: ["warn", "Needs review"],
  expired: ["off", "Expired"],
  cancelled: ["off", "Cancelled"],
  failed: ["off", "Failed"],
  reversed: ["off", "Reversed"],
  closed: ["off", "Closed without credit"],
};
export function orderState(status) {
  const [kind, label] = ORDER_STATES[status] || ["off", status || "Unknown"];
  return statusMark(kind, label);
}
const PROVIDERS = { tripay: "Tripay", duitku: "Duitku", oxapay: "OxaPay" };
const REVIEW_REASONS = {
  credit_unknown: "The credit call to the gateway timed out and no matching credit was found. Check the customer's credit history before you add credit.",
  user_missing: "The customer's account no longer exists.",
  underpaid: "Less than the order amount arrived.",
  overpaid: "More than the order amount arrived.",
  amount_mismatch: "The provider reports a different amount than the order.",
  duplicate_reference: "The provider's reference already belongs to another order.",
  manual_accept: "The amount needs an operator's decision.",
};
// The billing service credits an order in full when at least this share arrived (BUILD.md
// 3.3 rule 5: a shortfall of up to 1 %); below it the order waits for an operator.
const FULL_SHARE = 0.99;

// What arrived for an order, from the order's own fields: the billing service stores the
// provider's report in `received` ({txs:[{amount, currency, network}], stable_total,
// value_ratio} for crypto). Money is shown in rupiah: the received share of the order.
//   { share: 0.9 | null, rupiah: 45000 | null, provider: "2.4422 USDT" | "", none: bool, short: bool, over: bool }
export function paymentFacts(order) {
  const received = order.received && typeof order.received === "object" ? order.received : null;
  const share = received && received.value_ratio !== undefined && received.value_ratio !== null && Number.isFinite(Number(received.value_ratio))
    ? Number(received.value_ratio) : null;
  const txs = Array.isArray(received?.txs) ? received.txs : [];
  const units = new Set(txs.map((t) => t.currency).filter(Boolean));
  let provider = "";
  if (received?.stable_total !== undefined && received.stable_total !== null && Number(received.stable_total) > 0) {
    provider = `${received.stable_total}${units.size === 1 ? ` ${[...units][0]}` : " in stablecoins"}`;
  } else if (txs.length) {
    provider = txs.map((t) => `${t.amount ?? "?"} ${t.currency || ""}`.trim()).join(" + ");
  }
  const arrived = share !== null ? share > 0 : Boolean(provider);
  return {
    share,
    rupiah: share !== null ? Math.round((Number(order.amount_idr) || 0) * share) : null,
    provider,
    // no money is known to have arrived: never marked paid, the provider reported nothing, and
    // no review reason says it did (an amount mismatch on a bank order stores no `received`)
    none: !order.paid_at && !arrived && !order.review_reason,
    short: share !== null && share > 0 && share < FULL_SHARE,
    over: share !== null && share > 2 - FULL_SHARE,
  };
}
function percent(share) { return `${Math.round(share * 1000) / 10}%`; }
function receivedNode(order, pay) {
  const parts = [];
  if (pay.rupiah !== null) parts.push(h("span", { class: "num strong" }, `About ${rupiah(pay.rupiah)}`), ` (${percent(pay.share)} of the order)`);
  if (pay.provider) parts.push(parts.length ? ". " : "", h("span", { class: "quiet" }, `The provider reports ${pay.provider}.`));
  return parts.length ? h("span", null, parts) : h("span", { class: "quiet" }, "No details from the provider");
}
// Why an order waits for review. An amount mismatch on a crypto order is a shortfall or an
// overpayment: say which, from the received share.
function reviewReason(order, pay) {
  if (order.review_reason === "amount_mismatch" && pay.short) return REVIEW_REASONS.underpaid;
  if (order.review_reason === "amount_mismatch" && pay.over) return REVIEW_REASONS.overpaid;
  return REVIEW_REASONS[order.review_reason] || order.review_reason;
}
export function methodText(order) {
  const provider = PROVIDERS[order.provider] || order.provider || "";
  const method = order.method === "crypto" ? "Crypto" : order.method === "bank" ? "Bank or e-wallet" : (order.method || "");
  const channel = order.channel ? ` (${order.channel})` : "";
  return provider ? `${method}${channel}, ${provider}` : `${method}${channel}`;
}

// Small table of orders for the customer page and the list.
export function ordersTable(rows, { caption = "Payments", showCustomer = true } = {}) {
  return table([
    { label: "Order", cls: "mono", cell: (o) => h("a", { class: "row-link link-solo", href: `#/payments?id=${encodeURIComponent(o.id)}` }, o.id) },
    showCustomer ? { label: "Customer", cls: "wrap", cell: (o) => o.username || (o.user_id ? `ID ${o.user_id}` : "") } : null,
    { label: "Amount", align: "right", cls: "amt", cell: (o) => rupiah(o.amount_idr) },
    { label: "Method", cls: "wrap ops-hide-phone", cell: (o) => methodText(o) },
    { label: "Status", cell: (o) => orderState(o.status) },
    { label: "Created", cell: (o) => whenNode(o.created_at) },
  ].filter(Boolean), rows, { caption, class: "ops-orders" });
}

function listItems(data) {
  if (Array.isArray(data)) return { items: data, total: data.length };
  return { items: data?.items || data?.orders || [], total: Number(data?.total) || (data?.items || data?.orders || []).length };
}

// ---- list ----------------------------------------------------------------------------------

function listPage(ctx) {
  const q = ctx.query;
  const filters = { status: q.get("status") || "", provider: q.get("provider") || "", q: q.get("q") || "", page: Number(q.get("p")) || 1 };
  const size = 25;

  const statusSelect = h("select", { class: "select", "aria-label": "Status" },
    h("option", { value: "" }, "Every status"),
    Object.entries(ORDER_STATES).map(([value, [, label]]) => h("option", { value, selected: value === filters.status }, label)),
    h("option", { value: "alert", selected: filters.status === "alert" }, "Has an alert"));
  const providerSelect = h("select", { class: "select", "aria-label": "Provider" },
    h("option", { value: "" }, "Every provider"),
    Object.entries(PROVIDERS).map(([value, label]) => h("option", { value, selected: value === filters.provider }, label)));
  const search = h("input", { class: "input", type: "search", placeholder: "Order, customer or provider reference", value: filters.q, "aria-label": "Search payments" });
  const region = h("div", { class: "ops-region" });

  const load = () => {
    ctx.setQuery({ status: filters.status, provider: filters.provider, q: filters.q, p: filters.page > 1 ? filters.page : null });
    loadRegion(region, () => api.billingOrders({ status: filters.status, provider: filters.provider, q: filters.q, page: filters.page, size }), (data) => {
      const { items, total } = listItems(data);
      if (!items.length) {
        return h("div", { class: "empty ops-empty" }, h("h2", null, filters.status || filters.q || filters.provider ? "No payments match" : "No payments yet"),
          h("p", null, filters.status || filters.q || filters.provider ? "Change the filters to see more." : "Payments appear here as soon as a customer starts one."));
      }
      return [ordersTable(items), pager({ page: filters.page, pageSize: size, total, onPage: (p) => { filters.page = p; load(); } })];
    }, { skeleton: skeleton("rows", 6), fallback: "The billing service did not answer." });
  };
  statusSelect.addEventListener("change", () => { filters.status = statusSelect.value; filters.page = 1; load(); });
  providerSelect.addEventListener("change", () => { filters.provider = providerSelect.value; filters.page = 1; load(); });
  const form = h("form", { class: "ops-filters", role: "search" },
    selectBox(statusSelect), selectBox(providerSelect), search, h("button", { class: "btn", type: "submit" }, "Search"));
  form.addEventListener("submit", (event) => { event.preventDefault(); filters.q = search.value.trim(); filters.page = 1; load(); });
  load();
  return h("div", { class: "page" },
    pageHead("Payments", "Orders from the payment page. Credit is added by the billing service once the provider confirms the payment."),
    form, region);
}

// ---- one order -------------------------------------------------------------------------------

function eventsTable(events) {
  if (!events.length) return h("p", { class: "quiet" }, "No events recorded.");
  return table([
    { label: "Time", cell: (e) => whenNode(e.at ?? e.created_at) },
    { label: "From", cell: (e) => ((e.from_status ?? e.from) ? orderState(e.from_status ?? e.from) : h("span", { class: "quiet" }, "New")) },
    { label: "To", cell: (e) => orderState(e.to_status ?? e.to) },
    { label: "By", cls: "wrap", cell: (e) => e.actor || "" },
    { label: "Note", cls: "wrap", cell: (e) => e.note || "" },
  ], events, { caption: "Event trail", class: "ops-events" });
}

function payloadList(payloads) {
  if (!payloads.length) return h("p", { class: "quiet" }, "No provider messages stored.");
  return h("div", { class: "ops-payloads" }, payloads.map((p) => {
    let text = p.body ?? p.payload ?? p.data ?? "";
    if (typeof text !== "string") text = JSON.stringify(text, null, 2);
    else { try { text = JSON.stringify(JSON.parse(text), null, 2); } catch { /* not JSON: as stored */ } }
    return h("details", { class: "fold ops-payload" },
      h("summary", null, p.kind || p.type || "Message", h("span", { class: "fold-now" }, whenNode(p.at ?? p.created_at))),
      h("pre", { class: "ops-pre", tabindex: "0" }, h("code", null, text)));
  }));
}

function resolveDialog(order, reload) {
  const pay = paymentFacts(order);
  const who = order.username || `customer ${order.user_id}`;
  const full = unitsMoney(order.units);
  const choice = { value: order.status === "needs_review" || order.status === "paid" ? "credit" : "cancel" };
  // a closed order can be reopened (credit, or credited by hand), not closed again
  const options = [
    { value: "credit", label: "Add the credit" },
    { value: "mark_credited", label: "Already added by hand" },
    order.status === "closed" ? null : { value: "cancel", label: "Close without credit" },
  ].filter(Boolean);
  if (!options.some((o) => o.value === choice.value)) choice.value = options[0].value;
  const seg = segmented(options, choice.value, (v) => { choice.value = v; explain(); }, { label: "Decision", class: "seg-stretch" });
  const help = h("p", { class: "help" });
  const explain = () => {
    let credit = `The billing service adds ${full} of credit, the whole order, to ${order.username || "the customer"} once, through the normal credit path.`;
    if (pay.short) {
      credit = `Only about ${rupiah(pay.rupiah)} (${percent(pay.share)}) of the ${rupiah(order.amount_idr)} order arrived. This adds the whole order, ${full}, to ${order.username || "the customer"} once. To add only what arrived, cancel the order and add ${rupiah(pay.rupiah)} on the customer's page.`;
    } else if (pay.none) {
      credit = `No payment is recorded for this order. This adds the whole order, ${full}, to ${order.username || "the customer"} once. Choose it only if you saw the money arrive in the provider's dashboard.`;
    }
    help.textContent = {
      credit,
      mark_credited: "Records that the credit was already added by hand. No credit is added now.",
      cancel: "Closes the order for good, without credit. A payment the provider reports later only raises an alert. If the customer did pay, settle it with them separately.",
    }[choice.value];
  };
  explain();
  const note = noteInput("Why, for the record. Example: paid in full, checked in the Tripay dashboard");
  confirmFlow({
    name: "resolve", title: `Decide order ${order.id}`,
    body: [h("div", { class: "field" }, h("span", { class: "field-label" }, "Decision"), seg, help), field("Note", note, "Required. Stored with the order's event trail.")],
    review: async () => {
      const text = readNote(note);
      let paidLine = order.paid_at ? `The provider confirmed the payment of ${rupiah(order.amount_idr)}.` : null;
      if (pay.short) paidLine = `Only about ${rupiah(pay.rupiah)} (${percent(pay.share)}) of it arrived. The whole order is added anyway.`;
      else if (pay.none) paidLine = "No payment is recorded for this order. The whole order is added anyway.";
      else if (pay.share !== null) paidLine = `About ${rupiah(pay.rupiah)} (${percent(pay.share)}) of it arrived.`;
      const lines = {
        credit: [`Add ${full} of credit to ${who} for order ${order.id} (order of ${rupiah(order.amount_idr)})?`, paidLine].filter(Boolean),
        mark_credited: [`Record order ${order.id} as credited by hand? No credit is added now.`],
        cancel: [`Close order ${order.id} of ${rupiah(order.amount_idr)} for ${who} without credit?`],
      }[choice.value];
      return {
        lines: [...lines, h("p", { class: "dialog-text" }, h("strong", null, "Note: "), text)],
        confirmLabel: { credit: pay.short || pay.none ? `Add the whole ${full} of credit` : `Add ${full} of credit`, mark_credited: "Record as credited", cancel: "Close without credit" }[choice.value],
        danger: choice.value === "cancel",
        note: text,
      };
    },
    commit: async (_c, r) => {
      const after = await api.billingResolve(order.id, choice.value, r.note);
      let text = { mark_credited: "The order is recorded as credited.", cancel: "The order is closed without credit." }[choice.value];
      if (choice.value === "credit") {
        // the service waits up to 20 s for its credit worker before it answers
        text = after?.status === "credited" ? `${unitsMoney(order.units)} of credit added to ${order.username || "the customer"}.`
          : "The credit is queued; the status below shows how far it got.";
      }
      return `${text} Note: ${r.note}`;
    },
    onDone: async (text) => { await reload(); message(text); },
  });
}

async function reverseDialog(order, reload) {
  if (!order.user_id) throw new Notice("This order has no customer ID, so the balance cannot be read.");
  const customer = await api.user(order.user_id);
  const balanceUnits = Number(customer.quota) || 0;
  const already = Number(order.reversed_units) || 0;
  const leftUnits = Math.max(0, (Number(order.units) || 0) - already);
  const maxUnits = Math.max(0, Math.min(leftUnits, balanceUnits));
  const maxRp = Math.floor(unitsToRupiah(maxUnits));
  const amount = amountInput({ value: maxRp });
  const note = noteInput("Why, for the record. Example: provider refunded the payment");
  confirmFlow({
    name: "reverse", title: `Take back credit for ${order.id}`,
    body: [
      h("p", { class: "dialog-text" }, `${customer.username} has ${unitsMoney(balanceUnits)} now. The order added ${unitsMoney(order.units)}${already ? `, and ${unitsMoney(already)} of it was already taken back` : ""}. At most ${unitsMoney(maxUnits)} can be taken back.`),
      amountField("Amount to take back", amount, "Never more than the balance: the server does not stop at zero."),
      field("Note", note, "Required. Stored with the order's event trail."),
    ],
    review: async () => {
      const rp = amount.read();
      if (!(rp > 0)) throw new FieldError(amount.input, "Enter an amount.");
      if (maxUnits <= 0) throw new FieldError(amount.input, "The balance is empty: there is nothing to take back.");
      // the full amount as shown (rounded down to the rupiah) takes the last units too
      const units = rp >= maxRp ? maxUnits : Math.min(rupiahToUnits(rp), maxUnits);
      if (rp > maxRp + 1) throw new FieldError(amount.input, `At most ${unitsMoney(maxUnits)} can be taken back.`);
      const text = readNote(note);
      return {
        lines: [
          `Take ${unitsMoney(units)} of credit back from ${customer.username} for order ${order.id}?`,
          `Their balance goes from ${unitsMoney(balanceUnits)} to ${unitsMoney(balanceUnits - units)}.`,
          h("p", { class: "dialog-text" }, h("strong", null, "Note: "), text),
        ],
        confirmLabel: `Take back ${unitsMoney(units)}`, danger: true, units, note: text,
      };
    },
    commit: async (_c, r) => {
      const after = await api.billingReverse(order.id, { units: r.units, currentBalanceUnits: balanceUnits, note: r.note });
      if (after && after.status && after.status !== "reversed") {
        return `The gateway did not confirm taking back the credit. Read the event trail and the customer's balance before trying again. Note: ${r.note}`;
      }
      return `${unitsMoney(after?.reversed_units || r.units)} taken back from ${customer.username}. Note: ${r.note}`;
    },
    onDone: async (text) => { await reload(); message(text); },
  });
}

function clearAlertDialog(order, reload) {
  const note = noteInput("What you did about it, for the record. Example: refunded the customer by bank transfer");
  confirmFlow({
    name: "clear-alert", title: `Clear the alert of ${order.id}`,
    body: [h("p", { class: "dialog-text" }, order.alert), field("Note", note, "Required. Stored with the order's event trail.")],
    review: async () => {
      const text = readNote(note);
      return {
        lines: [`Clear the alert of order ${order.id}? The order's status stays as it is.`, h("p", { class: "dialog-text" }, h("strong", null, "Note: "), text)],
        confirmLabel: "Clear the alert", note: text,
      };
    },
    commit: async (_c, r) => {
      await api.billingClearAlert(order.id, r.note);
      return `The alert is cleared. Note: ${r.note}`;
    },
    onDone: async (text) => { await reload(); message(text); },
  });
}

async function orderPage(ctx, id) {
  const page = h("div", { class: "page" });

  const reload = () => draw();
  async function draw() {
    const order = await api.billingOrder(id);
    const actions = [];
    const recheckable = ["created", "pending", "paid", "expired", "cancelled", "needs_review", "failed"].includes(order.status);
    if (recheckable) {
      const btn = h("button", { class: "btn", type: "button" }, "Ask the provider again");
      btn.addEventListener("click", () => run(btn, async () => {
        await api.billingRecheck(order.id);
        await reload();
        message("The provider was asked again. The status below is the current one.");
      }, { fallback: "The provider could not be asked." }));
      actions.push(btn);
    }
    if (["needs_review", "paid", "expired", "closed"].includes(order.status)) {
      actions.push(h("button", { class: "btn btn-primary", type: "button", onclick: () => resolveDialog(order, reload) }, "Decide"));
    }
    if (order.status === "credited" || (order.status === "reversed" && (Number(order.reversed_units) || 0) < (Number(order.units) || 0))) {
      const btn = h("button", { class: "btn", type: "button" }, "Take back credit");
      btn.addEventListener("click", () => run(btn, () => reverseDialog(order, reload)));
      actions.push(btn);
    }
    if (order.alert) actions.push(h("button", { class: "btn", type: "button", onclick: () => clearAlertDialog(order, reload) }, "Clear the alert"));
    const events = Array.isArray(order.events) ? order.events : [];
    const pay = paymentFacts(order);
    const contact = order.contact && typeof order.contact === "object" ? order.contact : null;
    const payloads = Array.isArray(order.payloads) ? order.payloads : [];
    page.replaceChildren(
      pageHead(`Order ${order.id}`, "One payment, what the provider said, and what happened to it.", actions),
      h("p", { class: "ops-back" }, h("a", { class: "link", href: "#/payments" }, "All payments")),
      h("section", { class: "block ops-first" }, sectionHead("Order"), facts([
        ["Status", orderState(order.status)],
        ["Customer", order.user_id ? h("a", { class: "link", href: `#/customers?id=${encodeURIComponent(order.user_id)}` }, order.username || `ID ${order.user_id}`) : (order.username || "")],
        contact ? ["Receipt e-mail", contact.email ? h("a", { class: "link", href: `mailto:${contact.email}` }, contact.email)
          : h("span", { class: "quiet" }, order.method === "crypto" ? "None given: crypto payments do not ask for one" : "None given")] : null,
        ["Order amount", h("span", { class: "num strong" }, rupiah(order.amount_idr))],
        ["Credit", h("span", { class: "num" }, unitsMoney(order.units), " ", h("span", { class: "quiet" }, `(${count(order.units)} units)`))],
        order.rate ? ["Rate at order", h("span", { class: "num" }, `${rupiah(order.rate)} per US dollar`)] : null,
        ["Method", methodText(order)],
        ["Provider reference", order.provider_ref ? codeLine(order.provider_ref) : ""],
        ["Created", whenNode(order.created_at)],
        ["Expires", whenNode(order.expires_at)],
        order.paid_at ? ["Paid", whenNode(order.paid_at)]
          : pay.none ? ["Paid", h("span", { class: "quiet" }, "No payment recorded")] : null,
        order.credited_at ? ["Credit added", whenNode(order.credited_at)] : null,
        order.reversed_units ? ["Taken back", h("span", { class: "num" }, unitsMoney(order.reversed_units), " ", whenNode(order.reversed_at))] : null,
        order.received ? ["Received", receivedNode(order, pay)] : null,
        order.review_reason ? ["Why it needs review", reviewReason(order, pay)] : null,
        order.alert ? ["Alert", h("span", null, statusMark("stop", "Alert"), " ", order.alert)] : null,
        order.provider_status ? ["Provider's status", h("span", { class: "mono" }, order.provider_status)] : null,
        order.last_error ? ["Last problem", order.last_error] : null,
      ])),
      h("section", { class: "block" }, sectionHead("Event trail", { note: "Oldest first" }),
        eventsTable(events.slice().sort((a, b) => toUnix(a.at ?? a.created_at) - toUnix(b.at ?? b.created_at)))),
      h("section", { class: "block" }, sectionHead("Provider messages", { note: "Stored by the billing service, secrets removed" }), payloadList(payloads)));
  }
  await draw();
  return page;
}

export async function paymentsView(ctx) {
  const id = ctx.query.get("id");
  if (id) return orderPage(ctx, id);
  return listPage(ctx);
}
