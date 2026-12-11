// Models & pricing available to the signed-in account.
import { h, perMillion, priceRows } from "/assets/js/site.js";
import * as api from "../api.js";
import { copyButton, emptyState, pageHead, table } from "../ui.js";

export async function modelsView({ user }) {
  const [pricing, usable] = await Promise.all([api.pricing(), api.userModels().catch(() => null)]);
  const allowed = Array.isArray(usable) ? new Set(usable) : null;
  const rows = priceRows(pricing, user.group || "default").filter((r) => !allowed || allowed.has(r.name));
  const body = h("div", { class: "card" });
  const search = h("input", { class: "input", type: "search", placeholder: "Search models", "aria-label": "Search models" });
  const count = h("span", { class: "faint num" });

  function draw() {
    const q = search.value.trim().toLowerCase();
    const shown = rows.filter((r) => !q || r.name.toLowerCase().includes(q));
    count.textContent = `${shown.length} of ${rows.length} models`;
    body.replaceChildren(table([
      { label: "Model", cell: (r) => r.name, cls: "mono" },
      { label: "Input / 1M tokens", align: "right", cell: (r) => (r.perCall !== undefined ? "" : perMillion(r.input)) },
      { label: "Output / 1M tokens", align: "right", cell: (r) => (r.perCall !== undefined ? `${perMillion(r.perCall)} per request` : perMillion(r.output)) },
      { label: "", align: "right", cell: (r) => copyButton(() => r.name, "Copy name") },
    ], shown, { empty: emptyState("cube", "No models found", rows.length ? "Try another search." : "No models are enabled for your account yet.") }));
  }
  search.addEventListener("input", draw);
  draw();

  return h("div", { class: "page" },
    pageHead("Models & pricing", "Prices for your account, per million tokens. Use the model name exactly as shown."),
    h("div", { class: "filters" }, search, count),
    body);
}
