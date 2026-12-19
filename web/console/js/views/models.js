// Models and pricing (spec 8.8): the prices of this account in the display currency per one
// million tokens, a search, model IDs that copy themselves, and the cap estimator.
import { config, copied, copyText, count, figure, fmtDate, h, highlightDisplay, plural, priceGroups, priceRows, toDisplay } from "/assets/js/site.js";
import * as api from "../api.js";
import { emptyState, field, fill, pageHead, sectionHead, selectBox } from "../ui.js";

const CURRENCY_WORDS = { IDR: "rupiah", USD: "US dollars" };

// ---- the price table ------------------------------------------------------------------------

function priceTable(shown, withCached) {
  const cols = withCached ? 4 : 3;
  const price = (label, text) => h("td", { role: "cell", class: "r num", dataset: { l: label } }, text);
  const row = (r) => {
    const id = h("button", { class: "row-btn mono model-id", type: "button", title: "Copy the model ID" }, r.name);
    id.addEventListener("click", async () => copied(id, await copyText(r.name)));
    return h("tr", { role: "row" },
      h("td", { role: "cell", class: "m" }, id),
      r.perRequest
        ? h("td", { role: "cell", class: "r num per", colspan: String(cols - 1) }, `${r.perCallText} per request`)
        : [price("Input", r.inputText), withCached ? price("Cached", r.cachedText) : null, price("Output", r.outputText)]);
  };
  const groups = priceGroups(shown);
  const body = h("tbody", { role: "rowgroup" });
  if (groups) {
    for (const group of groups) {
      body.append(h("tr", { role: "row", class: "group" }, h("th", { role: "columnheader", scope: "colgroup", colspan: String(cols) }, group.vendor || "Other")));
      body.append(...group.rows.map(row));
    }
  } else body.append(...shown.map(row));
  const th = (label, cls) => h("th", { role: "columnheader", scope: "col", class: cls || null }, label);
  return h("table", { class: "ledger prices", role: "table" },
    h("caption", { class: "sr-only" }, `Prices per one million tokens. Select a model ID to copy it.`),
    h("thead", { role: "rowgroup" }, h("tr", { role: "row" },
      th("Model"), th("Input", "r"), withCached ? th("Cached input", "r") : null, th("Output", "r"))),
    body);
}

// ---- the estimator ----------------------------------------------------------------------------

// A whole number typed with or without grouping; regrouped when the field is left.
function numberInput(name, value) {
  const input = h("input", { class: "input num", name, type: "text", inputmode: "numeric", autocomplete: "off", value: count(value) });
  input.read = () => { const digits = input.value.replace(/\D+/g, ""); return digits ? Number(digits) : 0; };
  input.addEventListener("blur", () => { input.value = count(input.read()); });
  return input;
}

// The 30-day cost rounded up to two significant figures, in the display currency.
function suggestedCap(usd) {
  const amount = toDisplay(usd);
  if (!(amount > 0)) return 0;
  const step = 10 ** (Math.floor(Math.log10(amount)) - 1);
  const rounded = Math.ceil(amount / step - 1e-9) * step;
  const unit = config.currency.decimals === 0 ? 1 : 0.01;
  return Math.max(unit, Math.ceil(rounded / unit - 1e-9) * unit);
}

function estimator(rows) {
  const preferred = rows.find((r) => r.name === "gpt-4o-mini") || rows[0];
  const model = h("select", { class: "select mono", name: "model" }, rows.map((r) => h("option", { value: r.name, selected: r === preferred }, r.name)));
  const requests = numberInput("requests", 1000);
  const tokensIn = numberInput("tokens-in", 500);
  const tokensOut = numberInput("tokens-out", 300);
  const result = h("div", { class: "est-result band", role: "status" });

  function draw() {
    const r = rows.find((x) => x.name === model.value) || preferred;
    const each = r.perRequest ? r.perCall : (tokensIn.read() * r.input + tokensOut.read() * r.output) / 1e6;
    const perDay = each * requests.read();
    const cap = suggestedCap(perDay * 30);
    tokensIn.disabled = r.perRequest;
    tokensOut.disabled = r.perRequest;
    fill(result,
      h("dl", { class: "est-figs" },
        h("div", null, h("dt", null, "Cost per day"), h("dd", null, figure(perDay, "fig-s"))),
        h("div", null, h("dt", null, "Cost per 30 days"), h("dd", null, figure(perDay * 30, "fig-s")))),
      h("div", { class: "est-cap" },
        h("p", { class: "est-cap-line" }, h("span", { class: "stat-label" }, "Suggested cap"), " ",
          cap > 0 ? highlightDisplay(cap) : h("span", { class: "quiet" }, "Enter the numbers of your app.")),
        cap > 0 ? h("a", { class: "link link-solo", href: `#/keys?create=1&cap=${encodeURIComponent(cap)}` }, "Create a key with this cap") : null),
      h("p", { class: "note" }, r.perRequest
        ? "This model is priced per request, so token counts do not change the cost. Estimate from the listed prices."
        : "Estimate from the listed prices. Your token counts will differ."));
  }
  const form = h("form", { class: "est-form", novalidate: true },
    field("Model", model, null, { wrap: selectBox(model) }),
    field("Requests per day", requests),
    field("Tokens in per request", tokensIn),
    field("Tokens out per request", tokensOut));
  form.addEventListener("submit", (event) => event.preventDefault());
  form.addEventListener("input", draw);
  form.addEventListener("change", draw);
  draw();
  return h("section", { class: "block est" }, sectionHead("Estimate a cap"), h("div", { class: "est-grid" }, form, result));
}

// ---- the page -----------------------------------------------------------------------------------

export async function modelsView({ user }) {
  const [pricing, usable] = await Promise.all([api.pricing(), api.userModels().catch(() => null)]);
  const allowed = Array.isArray(usable) ? new Set(usable) : null;
  const rows = priceRows(pricing, user.group || "default").filter((r) => !allowed || allowed.has(r.name));
  const head = pageHead("Models and pricing",
    `Prices for your account, in ${CURRENCY_WORDS[config.currency.code] || config.currency.code} per one million tokens. Use the model ID exactly as shown.`);
  if (!rows.length) {
    return h("div", { class: "page" }, head,
      h("div", { class: "prices-empty" }, emptyState({ title: "No models available", text: "No models are enabled for your account yet." })));
  }

  const withCached = rows.some((r) => !r.perRequest && r.cached !== undefined);
  const search = h("input", { class: "input", type: "search", name: "q", autocomplete: "off", spellcheck: "false", placeholder: "Search models", "aria-label": "Search models" });
  const counter = h("span", { class: "price-count quiet num", role: "status" });
  const body = h("div", { class: "prices-body" });

  function draw() {
    const q = search.value.trim().toLowerCase();
    const shown = rows.filter((r) => !q || r.name.toLowerCase().includes(q) || r.vendor.toLowerCase().includes(q));
    counter.textContent = `${count(shown.length)} of ${plural(rows.length, "model")}`;
    fill(body, shown.length ? priceTable(shown, withCached)
      : h("div", { class: "prices-empty" }, emptyState({
        title: "No models match", text: "Try another search.", level: 3,
        action: h("button", { class: "link-btn", type: "button", onclick: () => { search.value = ""; draw(); search.focus(); } }, "Clear the search"),
      })));
  }
  search.addEventListener("input", draw);
  draw();

  return h("div", { class: "page" }, head,
    h("div", { class: "price-bar" }, search, counter),
    body,
    h("p", { class: "note price-date" }, "Prices on ", h("span", { class: "num" }, fmtDate(Date.now() / 1000, "day-year")),
      ". Select a model ID to copy it."),
    estimator(rows));
}
