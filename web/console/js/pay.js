// What our billing service offers this visitor, and the words the console uses for payments.
//
// The answer of GET /api/pay/config decides one thing everywhere in the console: whether
// credit is bought here ("Add credit") or by writing to us ("Contact us to buy credit").
// It is asked once when the console starts; Billing asks again for the current answer.
// When the service cannot be asked, payments count as off: the old wording is always true.
import { config, readPayConfig } from "/assets/js/site.js";
import * as api from "./api.js";

export const ADD_LABEL = "Add credit";
export const CONTACT_LABEL = "Contact us to buy credit";

const listeners = new Set();
let current = null;          // the last normalised answer, null until the first one
let pending = null;

// Status words shown to customers (BUILD contract section 4). created and pending read the
// same: for the customer both mean the money has not arrived yet.
export const STATUS_WORDS = {
  created: "Waiting for payment",
  pending: "Waiting for payment",
  paid: "Paid",
  crediting: "Paid",
  credited: "Credit added",
  expired: "Expired",
  cancelled: "Cancelled",
  failed: "Failed",
  needs_review: "Being checked",
  reversed: "Reversed",
  closed: "Closed",          // an operator's decision not to credit (billing service, final)
};
// The states in which the order can still change by itself, so its page keeps asking.
export const OPEN_STATES = new Set(["created", "pending", "paid", "crediting"]);
export function statusWord(status) { return STATUS_WORDS[status] || "Being checked"; }

const METHOD_WORDS = {
  bank: "Bank transfer, e-wallet or QRIS",
  crypto: "Crypto (USDT or USDC)",
};
export function methodWord(id) { return METHOD_WORDS[id] || ""; }

// The service stores the provider's channel code with an order (Tripay: "BRIVA"). Its names
// as Tripay lists them, so a payment says which bank or wallet it is paid with. A code not
// listed here is shown as it is: it still tells the customer more than the method alone.
const CHANNEL_NAMES = {
  BRIVA: "BRI Virtual Account", BNIVA: "BNI Virtual Account", MANDIRIVA: "Mandiri Virtual Account",
  BCAVA: "BCA Virtual Account", PERMATAVA: "Permata Virtual Account", MUAMALATVA: "Muamalat Virtual Account",
  CIMBVA: "CIMB Niaga Virtual Account", BSIVA: "BSI Virtual Account", OCBCVA: "OCBC NISP Virtual Account",
  DANAMONVA: "Danamon Virtual Account", OTHERBANKVA: "Other Bank Virtual Account", BCASVA: "BCA Syariah Virtual Account",
  JATIMVA: "Bank Jatim Virtual Account", ALFAMART: "Alfamart", INDOMARET: "Indomaret", ALFAMIDI: "Alfamidi",
  OVO: "OVO", DANA: "DANA", SHOPEEPAY: "ShopeePay",
  QRIS: "QRIS by ShopeePay", QRIS2: "QRIS", QRISC: "QRIS (Customizable)", QRIS_SHOPEEPAY: "QRIS Custom by ShopeePay",
};
export function channelWord(code) {
  const text = typeof code === "string" ? code.trim() : "";
  if (!text) return "";
  return CHANNEL_NAMES[text.toUpperCase()] || (/^[A-Za-z0-9_]{2,24}$/.test(text) ? text.toUpperCase() : "");
}

// The answer of GET /api/pay/config -> what the console needs (site.js readPayConfig).
export const normalise = readPayConfig;

// reachable: the service answered. Without an answer there is no list of payments to ask for.
const OFF = Object.freeze({ ...normalise({}), reachable: false });

function adopt(next) {
  const changed = !current || current.usable !== next.usable;
  current = next;
  if (changed) for (const fn of listeners) fn(current);
  return current;
}

// Resolves to the normalised answer; never rejects. { fresh: true } asks again even when an
// answer is known (Billing does, so a payment starts from the current settings).
export function loadPayConfig({ fresh = false } = {}) {
  if (config.features.payments === false) return Promise.resolve(adopt(OFF));
  if (current && !fresh) return Promise.resolve(current);
  if (!pending) {
    pending = api.payConfig()
      .then((raw) => adopt({ ...normalise(raw), reachable: true }), () => adopt(OFF))
      .finally(() => { pending = null; });
  }
  return pending;
}

// The last answer without asking (null before the first one).
export function payState() { return current; }
export function canPay() { return Boolean(current && current.usable); }
// The one label for buying credit, on every button, link and banner of the console.
export function buyLabel() { return canPay() ? ADD_LABEL : CONTACT_LABEL; }
// subscribe(fn) -> unsubscribe. fn runs when online payment becomes possible or stops.
export function subscribe(fn) { listeners.add(fn); return () => listeners.delete(fn); }

// Seconds since 1970 from what the service sends: seconds, milliseconds or an ISO string.
export function toSeconds(value) {
  if (value === null || value === undefined || value === "") return 0;
  const n = Number(value);
  if (Number.isFinite(n)) return n > 1e12 ? Math.floor(n / 1000) : Math.floor(n);
  const parsed = Date.parse(String(value));
  return Number.isFinite(parsed) ? Math.floor(parsed / 1000) : 0;
}

const int = (value) => { const n = Number(value); return Number.isFinite(n) && n > 0 ? Math.floor(n) : 0; };

// An order from the service -> the fields the console reads, with checked types.
export function readOrder(raw) {
  const o = raw && typeof raw === "object" ? raw : {};
  return {
    id: String(o.id || o.order_id || ""),
    status: String(o.status || ""),
    amount: int(o.amount_idr),
    method: o.method === "crypto" ? "crypto" : "bank",
    channel: typeof o.channel === "string" ? o.channel : "",
    // the service's own name for the channel when it sends one, else ours for its code
    channelName: typeof o.channel_name === "string" && o.channel_name.trim() ? o.channel_name.trim() : channelWord(o.channel),
    checkoutUrl: typeof o.checkout_url === "string" ? o.checkout_url : "",
    createdAt: toSeconds(o.created_at),
    expiresAt: toSeconds(o.expires_at),
    paidAt: toSeconds(o.paid_at),
    creditedAt: toSeconds(o.credited_at),
    units: Number(o.units) > 0 ? Number(o.units) : 0,
    // why a failed order failed: "start" (the payment could not be started) or "payment"
    // (the provider reported the payment as failed); "" when the service does not say
    failure: o.failure === "payment" || o.failure === "start" ? o.failure : "",
    // the part of a reversed order taken back, in rupiah and in units
    reversedIdr: int(o.reversed_idr),
    reversedUnits: Number(o.reversed_units) > 0 ? Number(o.reversed_units) : 0,
  };
}

// A page of GET /api/pay/orders -> { items, total }. Accepts { items, total } and a bare list.
export function readOrderPage(raw) {
  const list = Array.isArray(raw) ? raw : Array.isArray(raw?.items) ? raw.items : Array.isArray(raw?.orders) ? raw.orders : [];
  const items = list.map(readOrder).filter((o) => o.id);
  const total = Number(raw?.total);
  return { items, total: Number.isFinite(total) && total >= items.length ? total : items.length };
}

// Where the browser may be sent to pay: the provider's https page. Plain http is accepted
// only while the console itself runs on http (the sandbox with its mock providers).
export function checkoutHref(url) {
  const text = String(url || "");
  if (/^https:\/\//i.test(text)) return text;
  if (location.protocol === "http:" && /^http:\/\//i.test(text)) return text;
  return "";
}
