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
  needs_review: ["stop", "Needs review"],
  expired: ["off", "Expired"],
  cancelled: ["off", "Cancelled"],
  failed: ["off", "Failed"],
  reversed: ["off", "Reversed"],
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
  amount_mismatch: "The provider reports a different amount than the order.",
  duplicate_reference: "The provider's reference already belongs to another order.",
  manual_accept: "The amount needs an operator's decision.",
};
// The received amount of a crypto payment, as the provider reported it.
function receivedText(received) {
  if (typeof received !== "object" || !received) return String(received);
  const parts = [];
  if (received.amount !== undefined) parts.push(`${received.amount} ${received.currency || ""}`.trim());
  if (received.value_ratio !== undefined) parts.push(`${Math.round(Number(received.value_ratio) * 1000) / 10}% of the order`);
  return parts.length ? parts.join(", ") : JSON.stringify(received);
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
    { label: "Order", cls: "mono", cell: (o) => h("a", { class: "row-link", href: `#/payments?id=${encodeURIComponent(o.id)}` }, o.id) },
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
  const choice = { value: order.status === "needs_review" || order.status === "paid" ? "credit" : "cancel" };
  const options = [
    { value: "credit", label: "Add the credit" },
    { value: "mark_credited", label: "Already added by hand" },
    { value: "cancel", label: "Cancel the order" },
  ];
  const seg = segmented(options, choice.value, (v) => { choice.value = v; explain(); }, { label: "Decision", class: "seg-stretch" });
  const help = h("p", { class: "help" });
  const explain = () => {
    help.textContent = {
      credit: `The billing service adds ${unitsMoney(order.units)} of credit to ${order.username || "the customer"} once, through the normal credit path.`,
      mark_credited: "Records that the credit was already added by hand. No credit is added now.",
      cancel: "Closes the order without credit. If the customer did pay, settle it with them separately.",
    }[choice.value];
  };
  explain();
  const note = noteInput("Why, for the record. Example: paid in full, checked in the Tripay dashboard");
  confirmFlow({
    name: "resolve", title: `Decide order ${order.id}`,
    body: [h("div", { class: "field" }, h("span", { class: "field-label" }, "Decision"), seg, help), field("Note", note, "Required. Stored with the order's event trail.")],
    review: async () => {
      const text = readNote(note);
      const lines = {
        credit: [`Add ${unitsMoney(order.units)} of credit to ${order.username || `customer ${order.user_id}`} for order ${order.id} (paid ${rupiah(order.amount_idr)})?`],
        mark_credited: [`Record order ${order.id} as credited by hand? No credit is added now.`],
        cancel: [`Cancel order ${order.id} of ${rupiah(order.amount_idr)} for ${order.username || `customer ${order.user_id}`} without credit?`],
      }[choice.value];
      return {
        lines: [...lines, h("p", { class: "dialog-text" }, h("strong", null, "Note: "), text)],
        confirmLabel: { credit: `Add ${unitsMoney(order.units)} of credit`, mark_credited: "Record as credited", cancel: "Cancel the order" }[choice.value],
        danger: choice.value === "cancel",
        note: text,
      };
    },
    commit: async (_c, r) => {
      const after = await api.billingResolve(order.id, choice.value, r.note);
      let text = { mark_credited: "The order is recorded as credited.", cancel: "The order is cancelled." }[choice.value];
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
  const maxUnits = Math.max(0, Math.min(Number(order.units) || 0, balanceUnits));
  const maxRp = Math.floor(unitsToRupiah(maxUnits));
  const amount = amountInput({ value: maxRp });
  const note = noteInput("Why, for the record. Example: provider refunded the payment");
  confirmFlow({
    name: "reverse", title: `Take back credit for ${order.id}`,
    body: [
      h("p", { class: "dialog-text" }, `${customer.username} has ${unitsMoney(balanceUnits)} now. The order added ${unitsMoney(order.units)}. At most ${unitsMoney(maxUnits)} can be taken back.`),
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
    if (["needs_review", "paid", "expired"].includes(order.status)) {
      actions.push(h("button", { class: "btn btn-primary", type: "button", onclick: () => resolveDialog(order, reload) }, "Decide"));
    }
    if (order.status === "credited") {
      const btn = h("button", { class: "btn", type: "button" }, "Take back credit");
      btn.addEventListener("click", () => run(btn, () => reverseDialog(order, reload)));
      actions.push(btn);
    }
    const events = Array.isArray(order.events) ? order.events : [];
    const payloads = Array.isArray(order.payloads) ? order.payloads : [];
    page.replaceChildren(
      pageHead(`Order ${order.id}`, "One payment, what the provider said, and what happened to it.", actions),
      h("p", { class: "ops-back" }, h("a", { class: "link", href: "#/payments" }, "All payments")),
      h("section", { class: "block ops-first" }, sectionHead("Order"), facts([
        ["Status", orderState(order.status)],
        ["Customer", order.user_id ? h("a", { class: "link", href: `#/customers?id=${encodeURIComponent(order.user_id)}` }, order.username || `ID ${order.user_id}`) : (order.username || "")],
        ["Paid amount", h("span", { class: "num strong" }, rupiah(order.amount_idr))],
        ["Credit", h("span", { class: "num" }, unitsMoney(order.units), " ", h("span", { class: "quiet" }, `(${count(order.units)} units)`))],
        order.rate ? ["Rate at order", h("span", { class: "num" }, `${rupiah(order.rate)} per US dollar`)] : null,
        ["Method", methodText(order)],
        ["Provider reference", order.provider_ref ? codeLine(order.provider_ref) : ""],
        ["Created", whenNode(order.created_at)],
        ["Expires", whenNode(order.expires_at)],
        order.paid_at ? ["Paid", whenNode(order.paid_at)] : null,
        order.credited_at ? ["Credit added", whenNode(order.credited_at)] : null,
        order.reversed_units ? ["Taken back", h("span", { class: "num" }, unitsMoney(order.reversed_units), " ", whenNode(order.reversed_at))] : null,
        order.received ? ["Received", receivedText(order.received)] : null,
        order.review_reason ? ["Why it needs review", REVIEW_REASONS[order.review_reason] || order.review_reason] : null,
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
