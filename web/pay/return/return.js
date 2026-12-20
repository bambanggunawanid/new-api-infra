// Back from a payment provider: forward to that payment on the Billing page of the console.
//
// The providers add our order number to this address: ?o=<order> (Tripay, OxaPay) or
// ?merchantOrderId=<order> (Duitku, which also adds resultCode and reference). Nothing here is
// trusted or decided: the number is only checked for its shape and carried to the console,
// which asks the billing service whether the order is really paid. replace() keeps this page
// out of the history, so Back does not land here again.
import "/assets/js/page.js";

const params = new URLSearchParams(location.search);
const raw = params.get("o") || params.get("merchantOrderId") || "";
const order = /^[A-Za-z0-9-]{1,64}$/.test(raw) ? raw : "";
const target = order ? `/console/#/billing?order=${encodeURIComponent(order)}` : "/console/#/billing";

const link = document.querySelector("[data-return]");
if (link) link.setAttribute("href", target);
location.replace(target);
