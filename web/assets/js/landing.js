// Landing page enhancements. The page in /index.html is complete without this file
// (static first); everything here only adds to it:
//   - the settings from /config.js (page.js: brand, links, sign-up, currency words)
//   - copy overrides: landing.heroTitle, landing.heroSubtitle, landing.faq
//   - the hero state switch, "Copy setup prompt", code tabs and Copy
//   - the price list from GET /api/pricing (never written into the HTML), with a search field;
//     the "what it buys" estimates and the sample costs are recalculated from those prices
// API data is untrusted: it only ever enters the page as text (h() and textContent).
import { EXAMPLES_AS_WRITTEN, exampleAmount } from "/assets/js/page.js";
import {
  config, contactHref, copied, copyText, count, figureDisplay, fillOnce, fmtDate, fromDisplay, h, highlightDisplay,
  meter, money, moneyDisplay, payMethodsPhrase, plural, priceGroups, priceRows, readPayConfig, setupPrompt, toDisplay, wireCode,
} from "/assets/js/site.js";

const $ = (selector, root = document) => root.querySelector(selector);
const $$ = (selector, root = document) => [...root.querySelectorAll(selector)];

// ---- copy overrides from config.js ------------------------------------------------
for (const el of $$("[data-cfg]")) {
  const value = config.landing[el.dataset.cfg];
  if (typeof value === "string" && value.trim()) el.textContent = value.trim();
}

const questions = (Array.isArray(config.landing.faq) ? config.landing.faq : []).filter((item) => item && item.q && item.a);
if (questions.length && $("#faq-list")) {
  const half = Math.ceil(questions.length / 2);
  const column = (items, first) => h("div", { class: "faq-col" }, items.map((item, i) => h("details", { open: first && i === 0 },
    h("summary", null, String(item.q)), h("p", { class: "faq-a" }, String(item.a)))));
  const columns = [column(questions.slice(0, half), true)];
  if (questions.length > half) columns.push(column(questions.slice(half), false));
  $("#faq-list").replaceChildren(...columns);
}

// With sign-up switched off, the first quickstart step cannot say "create an account".
if (!config.features.signup) {
  const title = $("[data-step-title]");
  const text = $("[data-step-text]");
  if (title) title.textContent = "Get an account.";
  if (text) text.textContent = "Contact us for an account, then sign in to the console.";
}

// ---- how credit is bought ---------------------------------------------------------
// The HTML says it in words that are true either way. The billing service then tells us
// whether this visitor can pay online: "Add credit" in the console, or "Contact us to buy
// credit". When it cannot be asked, the second is shown: writing to us always works.
function buyWording(offer) {
  const set = (selector, text) => { const el = $(selector); if (el) el.textContent = text; };
  const link = $("[data-buy-link]");
  const action = $("[data-buy-action]");
  if (offer.usable) {
    const ways = payMethodsPhrase(offer.methods);
    if (link) { link.textContent = "Add credit"; link.setAttribute("href", "/console/#/billing"); }
    set("[data-buy-title]", "Add credit in the console.");
    set("[data-buy-text]", `Pay by ${ways}. Requests are paid from the credit on your account.`);
    if (action) { action.textContent = "Add credit"; action.setAttribute("href", "/console/#/billing"); action.hidden = false; }
    set("[data-buy-step]", `Add credit in the console by ${ways}.`);
    set("[data-buy-faq]", `Add credit on the Billing page of the console, by ${ways}.`);
    return;
  }
  if (link) { link.textContent = "Contact us to buy credit"; link.setAttribute("href", "#credit"); }
  set("[data-buy-title]", "Contact us to buy credit.");
  set("[data-buy-text]", "Requests are paid from the credit on your account.");
  if (action && contactHref()) { action.textContent = "Contact us"; action.setAttribute("href", contactHref()); }
  set("[data-buy-step]", "Contact us to buy credit.");
  set("[data-buy-faq]", "Contact us to buy credit.");
}
if ($("[data-buy-link], [data-buy-title], [data-buy-step], [data-buy-faq]")) {
  (async () => {
    let raw = null;
    if (config.features.payments !== false) {
      try {
        const res = await fetch("/api/pay/config", { headers: { Accept: "application/json" }, credentials: "same-origin" });
        const body = res.ok ? await res.json() : null;
        if (body && body.success !== false) raw = body.data !== undefined ? body.data : body;
      } catch {
        raw = null;                       // no answer: the contact wording below
      }
    }
    buyWording(readPayConfig(raw));
  })();
}

// ---- hero: one example key in three states ----------------------------------------
// Each state is a pre-rendered view with its own readouts, meter and foot. The switch
// ships hidden; it sets "hidden" on the views and aria-pressed on its buttons.
const stateSwitch = $("#inst-switch");
const views = $$(".inst [data-view]");
if (stateSwitch && views.length) {
  const buttons = $$("button[data-show]", stateSwitch);
  fillOnce(views[0]);                       // first paint: the fill wipes in once
  stateSwitch.hidden = false;
  stateSwitch.addEventListener("click", (event) => {
    const pressed = event.target.closest("button[data-show]");
    if (!pressed) return;
    for (const button of buttons) button.setAttribute("aria-pressed", button === pressed ? "true" : "false");
    for (const view of views) {
      const show = view.dataset.view === pressed.dataset.show;
      if (show) { view.classList.remove("fill-once"); view.classList.add("fill-switch"); }
      view.hidden = !show;
    }
  });
}

const promptButton = $("#copy-prompt");
if (promptButton) {
  promptButton.hidden = false;
  promptButton.addEventListener("click", async () => copied(promptButton, await copyText(setupPrompt())));
}

// ---- code blocks ------------------------------------------------------------------
// Without JavaScript only the first tab of each block is offered; the others ship hidden.
for (const tab of $$(".code-tab[hidden]")) tab.hidden = false;
wireCode();

// ---- examples in another display currency -----------------------------------------
// The examples are written in rupiah. With another currency in config.js the figures,
// meters and counts are rebuilt in it (page.js has already restated the plain amounts).
const BUDGET = EXAMPLES_AS_WRITTEN ? 100000 : exampleAmount(100000);      // "What Rp 100.000 buys", display currency
if (!EXAMPLES_AS_WRITTEN) {
  for (const el of $$("[data-fig]")) el.replaceWith(figureDisplay(exampleAmount(el.dataset.fig), "fig-m"));
  for (const el of $$("[data-hl]")) el.replaceChildren(highlightDisplay(exampleAmount(el.dataset.hl), { fig: true }));
  for (const el of $$(".k-meter[data-spent]")) {
    el.replaceWith(meter({
      size: el.classList.contains("k-meter-hero") ? "hero" : "row",
      state: ["within", "near", "reached"].find((state) => el.classList.contains(`is-${state}`)),
      spent: fromDisplay(exampleAmount(el.dataset.spent)),
      cap: fromDisplay(exampleAmount(el.dataset.cap)),
      labelledby: el.getAttribute("aria-labelledby"),
    }));
  }
  for (const el of $$("[data-n]")) el.textContent = count(Number(el.dataset.n));
  for (const el of $$("[data-budget]")) el.textContent = moneyDisplay(BUDGET);
  for (const el of $$("[data-whole-only]")) el.remove();           // sentences about whole rupiah
}

// ---- models and pricing -----------------------------------------------------------
const table = $("#price-table");
const search = $("#price-search");
const countLabel = $("#price-count");
const OTHER = "Other";                      // the group for models the gateway gives no provider for
let rows = [];                              // [{ name, vendor, perRequest, input, output, cached, *Text }] in USD

const priceText = (usd) => money(usd, { price: true });

function renderPrices() {
  const query = search.value.trim().toLowerCase();
  const shown = rows.filter((row) => !query || row.name.toLowerCase().includes(query) || row.vendor.toLowerCase().includes(query));
  // "Cached input" is a column only when the gateway gives a cached price for some model.
  const withCached = rows.some((row) => !row.perRequest && row.cached !== undefined);
  const columns = withCached ? 4 : 3;
  const head = (text, right) => h("th", { role: "columnheader", scope: "col", class: right ? "r" : null }, text);
  table.tHead.rows[0].replaceChildren(head("Model"), head("Input", true), withCached ? head("Cached input", true) : null, head("Output", true));

  const price = (label, text) => h("td", { role: "cell", class: "r num", dataset: { l: label } }, text);
  const line = (row) => h("tr", { role: "row" },
    h("td", { role: "cell", class: "m mono" }, row.name),
    row.perRequest
      ? h("td", { role: "cell", class: "r num per", colspan: String(columns - 1) }, `${row.perCallText} per request`)
      : [price("Input", row.inputText), withCached ? price("Cached", row.cachedText) : null, price("Output", row.outputText)]);

  const body = [];
  const groups = priceGroups(shown);
  if (!shown.length) {
    body.push(h("tr", { role: "row", class: "none" }, h("td", { role: "cell", colspan: String(columns) }, "No models match. Try another search.")));
  } else if (groups) {
    for (const group of groups) {
      body.push(h("tr", { role: "row", class: "group" },
        h("th", { role: "columnheader", scope: "colgroup", colspan: String(columns) }, group.vendor || OTHER)));
      body.push(...group.rows.map(line));
    }
  } else body.push(...shown.map(line));
  table.tBodies[0].replaceChildren(...body);
  countLabel.textContent = `${count(shown.length)} of ${plural(rows.length, "model")}`;
}

// A count rounded down to two significant figures: 24.058 -> 24.000, 766 -> 760.
function roundDown(n) {
  if (!(n >= 1)) return 0;
  if (n < 100) return Math.floor(n);
  const step = 10 ** (Math.floor(Math.log10(n)) - 1);
  return Math.floor(n / step) * step;
}

// "What Rp 100.000 buys": worked from the prices in the table. An example whose model is
// not in the price list is left out; with none left the whole block goes.
function renderEstimates() {
  const block = $("#est-table");
  if (!block) return;
  const byName = new Map(rows.map((row) => [row.name, row]));
  let shown = 0;
  for (const tr of block.tBodies[0].rows) {
    const row = byName.get(tr.dataset.model);
    const each = row && !row.perRequest
      ? (Number(tr.dataset.in) * row.input + Number(tr.dataset.out) * row.output) / 1e6 : 0;
    const times = each > 0 ? roundDown(fromDisplay(BUDGET) / each) : 0;
    tr.hidden = times < 1;
    if (tr.hidden) continue;
    shown += 1;
    const eachText = money(each, { cost: true });
    $("[data-each]", tr).textContent = eachText.startsWith("<") ? eachText : `about ${eachText}`;
    $("[data-result]", tr).textContent = count(times);
  }
  for (const el of [block, $("#est-title"), $("#est-note")]) if (el) el.hidden = shown === 0;
  const words = ["", "One worked example", "Two worked examples", "Three worked examples"];
  if ($("#est-count") && words[shown]) $("#est-count").textContent = words[shown];
}

// The sample requests (hero foot, usage table, receipt) name real models. Their costs are
// worked out from the same price list as the table, so the arithmetic on the page always
// agrees with the prices on the page. data-usd is the fallback for a model that is not listed.
function renderSamples() {
  const byName = new Map(rows.map((row) => [row.name, row]));
  for (const el of $$("[data-calc]")) {
    const row = byName.get(el.dataset.model);
    let usd = Number(el.dataset.usd) || 0;
    if (row && !row.perRequest) {
      const tokensIn = Number(el.dataset.in) || 0;
      const tokensOut = Number(el.dataset.out) || 0;
      switch (el.dataset.calc) {
        case "pin": usd = row.input; break;                          // price of input per 1M tokens
        case "pout": usd = row.output; break;
        case "in": usd = tokensIn * row.input / 1e6; break;          // the input line of a receipt
        case "out": usd = tokensOut * row.output / 1e6; break;
        default: usd = (tokensIn * row.input + tokensOut * row.output) / 1e6;
      }
    }
    const option = el.dataset.opt;
    el.textContent = money(usd, option ? { [option]: true } : undefined);
    el.dataset.now = String(usd);
  }
  // A receipt must add up as printed: its Cost is the sum of its lines after each line was
  // rounded to the receipt's decimals (two in rupiah, six in US dollars).
  const scale = config.currency.decimals === 0 ? 100 : 1e6;
  for (const receipt of $$(".receipt-lines")) {
    const lines = $$('[data-calc="in"], [data-calc="out"]', receipt);
    const total = $('[data-calc="cost"]', receipt);
    if (!lines.length || !total) continue;
    const sum = lines.reduce((units, el) => units + Math.round(toDisplay(Number(el.dataset.now)) * scale), 0);
    total.textContent = moneyDisplay(sum / scale, { exact: true });
  }
}

function renderAll() {
  renderPrices();
  renderEstimates();
  renderSamples();
}

// One sentence in place of the rows, while the list is on its way or when it did not come.
function priceMessage(text) {
  table.tBodies[0].replaceChildren(h("tr", { role: "row", class: "none" },
    h("td", { role: "cell", colspan: String(table.tHead.rows[0].cells.length) }, text)));
}

if (table && search && countLabel) {
  search.addEventListener("input", renderPrices);
  renderSamples();                         // the samples in the display currency, at their written prices
  priceMessage("Loading today's prices.");

  // The price list is never written into the page: it comes from the gateway each time.
  fetch("/api/pricing", { headers: { Accept: "application/json" } })
    .then((response) => (response.ok ? response.json() : Promise.reject(new Error(String(response.status)))))
    .then((body) => {
      const live = body && body.success ? priceRows(body) : [];
      if (!live.length) {
        priceMessage("No models are listed yet.");
        return;
      }
      rows = live;
      $("#price-bar").hidden = false;
      const date = $("#price-date");
      if (date) date.textContent = fmtDate(new Date(), "day-year");
      if ($("#price-note")) $("#price-note").hidden = false;
      // a code sample must not name a model this gateway does not offer
      if (!rows.some((row) => row.name === "gpt-4o-mini")) {
        for (const el of $$("[data-sample-model]")) el.textContent = "MODEL_ID";
      }
      renderAll();
    })
    .catch(() => priceMessage("The price list could not be loaded. Reload the page to try again. Prices are also listed in the console, under Models."));
}
