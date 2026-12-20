// The developer docs (/docs/). Every page is complete without this file; it adds:
//   - code tabs (curl, Python, Node.js, Anthropic SDK) with one remembered choice for every
//     block on every page, and Copy;
//   - model IDs in the samples taken from the live price list, so a sample never names a
//     model this site does not offer;
//   - the live price table (Models and pricing) and the worked cost example (Billing), both in
//     the display currency through the money helpers of site.js;
//   - the payment settings of our billing service (Billing), or "Contact us to buy credit"
//     when online payment is off for this visitor;
//   - search over /docs/search-index.json (written by web/docs/make-search-index.js);
//   - the highlight of the current section in the "On this page" lists.
// No innerHTML: text enters the page as text nodes only. No style attributes.
import "/assets/js/page.js";
import * as site from "/assets/js/site.js";
import { count, fmtDate, h, money, moneyDisplay, plural, priceGroups, priceRows, toDisplay, wireCode, wireTabs, config } from "/assets/js/site.js";

const $ = (selector, root = document) => root.querySelector(selector);
const $$ = (selector, root = document) => [...root.querySelectorAll(selector)];

// ---- code tabs with a remembered language -------------------------------------------
// The choice is a language ("curl", "python", "node", "anthropic"), not a tab position, so
// it carries over between pages whose blocks list different tabs. Blocks without a tab of
// that language keep their first tab; "anthropic" falls back to Python.
const LANG_KEY = "blance-docs-lang";
const FALLBACK = { anthropic: "python" };

function storedLang() {
  try { return localStorage.getItem(LANG_KEY) || ""; } catch { return ""; }
}
function storeLang(lang) {
  try { localStorage.setItem(LANG_KEY, lang); } catch { /* private mode: the choice lasts for this page only */ }
}

const blocks = [];          // [{ el, tabs, select }]
let syncing = false;

function tabIndexFor(block, lang) {
  let at = block.tabs.findIndex((tab) => tab.dataset.lang === lang);
  if (at < 0 && FALLBACK[lang]) at = block.tabs.findIndex((tab) => tab.dataset.lang === FALLBACK[lang]);
  return at;
}

function chooseLang(lang, origin) {
  storeLang(lang);
  // Switching the blocks above the one that was clicked changes their height; keep the
  // clicked block where it was on screen.
  const before = origin ? origin.getBoundingClientRect().top : 0;
  syncing = true;
  for (const block of blocks) {
    if (block.el === origin) continue;
    const at = tabIndexFor(block, lang);
    if (at >= 0) block.select(at);
  }
  syncing = false;
  if (origin) {
    const shift = origin.getBoundingClientRect().top - before;
    if (Math.abs(shift) > 1) window.scrollBy(0, shift);
  }
}

function wireBlocks() {
  const preferred = storedLang();
  for (const el of $$(".docs-body .code[data-tabs]")) {
    const list = $("[role=tablist]", el);
    if (!list) continue;
    const tabs = $$("[role=tab]", list);
    const block = { el, tabs, select: () => {} };
    const control = wireTabs(el, {
      onSelect: (tab) => {
        if (!syncing && tab.dataset.lang) chooseLang(tab.dataset.lang, el);
      },
    });
    block.select = control.select;
    list.hidden = false;
    el.classList.add("is-tabbed");
    blocks.push(block);
    wireCode(el);
    syncing = true;
    const at = preferred ? tabIndexFor(block, preferred) : -1;
    control.select(at >= 0 ? at : 0);
    syncing = false;
  }
}

// ---- the live price list ------------------------------------------------------------------
let pricing = null;
function loadPricing() {
  if (!pricing) {
    pricing = fetch("/api/pricing", { headers: { Accept: "application/json" } })
      .then((response) => (response.ok ? response.json() : Promise.reject(new Error(String(response.status)))))
      .then((body) => (body && body.success ? priceRows(body) : []));
  }
  return pricing;
}

// Models that are not for chat. A chat sample must not name one of these.
const NOT_CHAT = /embed|rerank|moderation|whisper|tts|dall-e|image|audio|transcri|speech|realtime/i;
const SAMPLE_DEFAULTS = { chat: "gpt-4o-mini", claude: "claude-sonnet-4-20250514", embedding: "text-embedding-3-small" };
const SAMPLE_PLACEHOLDERS = { chat: "MODEL_ID", claude: "MODEL_ID", embedding: "EMBEDDING_MODEL_ID" };

function pickModels(rows) {
  const names = rows.map((row) => row.name);
  const has = (name) => names.includes(name);
  const chatRows = rows.filter((row) => !row.perRequest && !NOT_CHAT.test(row.name));
  const chat = has(SAMPLE_DEFAULTS.chat) ? SAMPLE_DEFAULTS.chat : (chatRows[0] && chatRows[0].name) || "";
  const claudeRow = chatRows.find((row) => /^claude/i.test(row.name));
  const claude = has(SAMPLE_DEFAULTS.claude) ? SAMPLE_DEFAULTS.claude : (claudeRow && claudeRow.name) || chat;
  const embedRow = rows.find((row) => /embed/i.test(row.name));
  const embedding = has(SAMPLE_DEFAULTS.embedding) ? SAMPLE_DEFAULTS.embedding : (embedRow && embedRow.name) || "";
  return { chat, claude, embedding };
}

function applySampleModels(rows) {
  if (!rows.length) return;
  const picked = pickModels(rows);
  for (const el of $$("[data-sample-model]")) {
    const kind = el.dataset.sampleModel;
    el.textContent = picked[kind] || SAMPLE_PLACEHOLDERS[kind] || "MODEL_ID";
  }
}

// The table on Models and pricing: the same layout as the landing page's.
const OTHER_VENDOR = "Other";
function wirePriceTable(rows) {
  const table = $("#price-table");
  const search = $("#price-search");
  const countLabel = $("#price-count");
  if (!table || !search || !countLabel) return;
  const message = (text) => table.tBodies[0].replaceChildren(h("tr", { role: "row", class: "none" },
    h("td", { role: "cell", colspan: String(table.tHead.rows[0].cells.length) }, text)));
  if (!rows.length) {
    message("No models are listed yet.");
    return;
  }
  const withCached = rows.some((row) => !row.perRequest && row.cached !== undefined);
  // writing to the prompt cache has its own price on some models (Claude): shown when any has one
  const withWrite = rows.some((row) => !row.perRequest && row.cacheWrite !== undefined);
  const columns = 3 + (withCached ? 1 : 0) + (withWrite ? 1 : 0);
  const head = (text, right) => h("th", { role: "columnheader", scope: "col", class: right ? "r" : null }, text);
  table.tHead.rows[0].replaceChildren(head("Model"), head("Input", true), withCached ? head("Cached input", true) : null,
    withWrite ? head("Cache write", true) : null, head("Output", true));
  const price = (label, text) => h("td", { role: "cell", class: "r num", dataset: { l: label } }, text);
  const line = (row) => h("tr", { role: "row" },
    h("td", { role: "cell", class: "m mono" }, row.name),
    row.perRequest
      ? h("td", { role: "cell", class: "r num per", colspan: String(columns - 1) }, `${row.perCallText} per request`)
      : [price("Input", row.inputText), withCached ? price("Cached", row.cachedText) : null,
        withWrite ? price("Cache write", row.cacheWriteText) : null, price("Output", row.outputText)]);

  const render = () => {
    const query = search.value.trim().toLowerCase();
    const shown = rows.filter((row) => !query || row.name.toLowerCase().includes(query) || row.vendor.toLowerCase().includes(query));
    const body = [];
    const groups = priceGroups(shown);
    if (!shown.length) {
      body.push(h("tr", { role: "row", class: "none" }, h("td", { role: "cell", colspan: String(columns) }, "No models match. Try another search.")));
    } else if (groups) {
      for (const group of groups) {
        body.push(h("tr", { role: "row", class: "group" },
          h("th", { role: "columnheader", scope: "colgroup", colspan: String(columns) }, group.vendor || OTHER_VENDOR)));
        body.push(...group.rows.map(line));
      }
    } else body.push(...shown.map(line));
    table.tBodies[0].replaceChildren(...body);
    countLabel.textContent = `${count(shown.length)} of ${plural(rows.length, "model")}`;
  };
  search.addEventListener("input", render);
  $("#price-bar").hidden = false;
  const date = $("#price-date");
  if (date) date.textContent = fmtDate(new Date(), "day-year");
  const note = $("#price-note");
  if (note) note.hidden = false;
  render();
}

function priceTableFailed() {
  const table = $("#price-table");
  if (!table) return;
  table.tBodies[0].replaceChildren(h("tr", { role: "row", class: "none" },
    h("td", { role: "cell", colspan: String(table.tHead.rows[0].cells.length) },
      "The price list could not be loaded. Reload the page to try again. Prices are also listed in the console, under Models and pricing.")));
}

// ---- the worked cost example (Billing and credit) -------------------------------------------
// 1.000 tokens in and 200 out. The example prices written in the page (Rp 2.445 and Rp 9.780
// per 1M tokens at the shipped rate) are US$0.15 and US$0.60; they are used when the price
// list has no suitable model, so the example is always in the display currency.
const EXAMPLE = { tokensIn: 1000, tokensOut: 200, input: 0.15, output: 0.6 };

function renderCost(rows) {
  const intro = $("[data-cost-intro]");
  if (!intro) return;
  const picked = pickModels(rows);
  const row = rows.find((r) => r.name === picked.chat && !r.perRequest && r.input > 0);
  const input = row ? row.input : EXAMPLE.input;
  const output = row ? row.output : EXAMPLE.output;
  const priceText = (usd) => money(usd, { price: true });
  for (const el of $$('[data-cost="pin"]')) el.textContent = priceText(input);
  for (const el of $$('[data-cost="pout"]')) el.textContent = priceText(output);
  const inUsd = (EXAMPLE.tokensIn * input) / 1e6;
  const outUsd = (EXAMPLE.tokensOut * output) / 1e6;
  // A receipt adds up as printed: its total is the sum of its lines after rounding.
  const scale = config.currency.decimals === 0 ? 100 : 1e6;
  const rounded = (usd) => Math.round(toDisplay(usd) * scale) / scale;
  for (const el of $$('[data-cost="in"]')) el.textContent = moneyDisplay(rounded(inUsd), { exact: true });
  for (const el of $$('[data-cost="out"]')) el.textContent = moneyDisplay(rounded(outUsd), { exact: true });
  for (const el of $$('[data-cost="total"]')) el.textContent = moneyDisplay(rounded(inUsd) + rounded(outUsd), { exact: true });
  if (row) {
    intro.replaceChildren("An example with ", h("code", null, row.name), " at today's prices: ",
      h("span", { class: "num" }, priceText(input)), " per one million input tokens and ",
      h("span", { class: "num" }, priceText(output)), " per one million output tokens.");
  } else {
    intro.replaceChildren("An example: a model priced at ", h("span", { class: "num" }, priceText(input)),
      " per one million input tokens and ", h("span", { class: "num" }, priceText(output)),
      " per one million output tokens. These are example prices.");
  }
}

// ---- payment settings (Billing and credit) ----------------------------------------------------
// site.js readPayConfig() is the one rule the landing page, the console and the docs share for
// "Add credit" versus "Contact us to buy credit". It is read through the namespace so that a
// site.js without it leaves the docs working: payments then count as off.
function readPay(raw) {
  return typeof site.readPayConfig === "function" ? site.readPayConfig(raw) : { usable: false };
}

function rupiah(amount) { return h("span", { class: "num" }, moneyDisplay(amount)); }

function joinOr(nodes) {
  const out = [];
  nodes.forEach((node, i) => {
    if (i > 0) out.push(i === nodes.length - 1 ? " or " : ", ");
    out.push(node);
  });
  return out;
}

function showPay(pay) {
  const on = $("[data-pay-on]");
  const off = $("[data-pay-off]");
  if (!on || !off) return;
  if (!pay.usable) {
    on.hidden = true;
    off.hidden = false;
    return;
  }
  on.hidden = false;
  off.hidden = true;
  for (const el of $$('[data-pay="amounts"]')) {
    const range = ["any amount from ", rupiah(pay.min), " to ", rupiah(pay.max)];
    el.replaceChildren(...(pay.packs.length ? [...joinOr(pay.packs.map(rupiah)), ", or ", ...range] : range));
  }
  const methods = new Map(pay.methods.map((m) => [m.id, m]));
  const crypto = methods.get("crypto");
  for (const el of $$("[data-pay-crypto]")) {
    if (!crypto) { (el.closest("li") || el).remove(); continue; }
    for (const minEl of $$('[data-pay="crypto_min"]', el)) minEl.textContent = moneyDisplay(crypto.min);
  }
  if (!methods.has("bank")) for (const el of $$("[data-pay-bank]")) (el.closest("li") || el).remove();
  for (const el of $$("[data-pay-daily]")) {
    if (!pay.dailyMax) { (el.closest("li") || el).remove(); continue; }
    for (const amount of $$('[data-pay="daily"]', el)) amount.textContent = moneyDisplay(pay.dailyMax);
  }
  for (const el of $$('[data-pay="ttl"]')) el.textContent = `${count(pay.ttlMin)} ${pay.ttlMin === 1 ? "minute" : "minutes"}`;
}

function loadPay() {
  if (!$("[data-pay-on]")) return;
  if (config.features.payments === false) { showPay({ usable: false }); return; }
  fetch("/api/pay/config", { headers: { Accept: "application/json" } })
    .then((response) => (response.ok ? response.json() : Promise.reject(new Error(String(response.status)))))
    .then((body) => showPay(readPay(body && body.success !== false && body.data ? body.data : null)))
    .catch(() => showPay({ usable: false }));
}

// ---- "On this page": the section being read ----------------------------------------------------
function wireToc() {
  const headings = $$(".docs-body h2[id]");
  const links = $$(".docs-toc a[href^='#']");
  if (!headings.length || !links.length) return;
  let current = "";
  const mark = () => {
    // the last heading that has passed the top of the window (below the 64 px header)
    let id = headings[0].id;
    for (const heading of headings) {
      if (heading.getBoundingClientRect().top <= 120) id = heading.id; else break;
    }
    // at the very end of the page the last section is the one being read
    if (window.innerHeight + window.scrollY >= document.documentElement.scrollHeight - 2) id = headings[headings.length - 1].id;
    if (id === current) return;
    current = id;
    for (const link of links) {
      if (link.getAttribute("href") === `#${id}`) link.setAttribute("aria-current", "true");
      else link.removeAttribute("aria-current");
    }
  };
  let queued = false;
  const schedule = () => {
    if (queued) return;
    queued = true;
    requestAnimationFrame(() => { queued = false; mark(); });
  };
  window.addEventListener("scroll", schedule, { passive: true });
  window.addEventListener("resize", schedule);
  mark();
  // picking a section from the phone list closes the list
  const narrow = $(".docs-toc-narrow");
  if (narrow) narrow.addEventListener("click", (event) => { if (event.target.closest("a")) narrow.open = false; });
}

// ---- search --------------------------------------------------------------------------------------
// The index is small (one entry per page, section and error row) and loaded on first use.
// entry.x is shown under a result; entry.m is searched too but never shown.
let index = null;
function loadIndex() {
  if (!index) {
    index = fetch("/docs/search-index.json", { headers: { Accept: "application/json" } })
      .then((response) => (response.ok ? response.json() : Promise.reject(new Error(String(response.status)))))
      .then((body) => (Array.isArray(body.entries) ? body.entries : []))
      .catch((error) => { index = null; throw error; });
  }
  return index;
}

const fold = (text) => String(text || "").toLowerCase();

function search(entries, query) {
  const words = fold(query).split(/[^\p{L}\p{N}_./-]+/u).filter(Boolean);
  if (!words.length) return [];
  const hits = [];
  entries.forEach((entry, order) => {
    const head = fold(entry.h);
    const page = fold(entry.p);
    const text = fold(entry.m ? `${entry.x} ${entry.m}` : entry.x);
    let score = 0;
    for (const word of words) {
      if (head.includes(word)) score += head.split(/\s+/).includes(word) ? 12 : 8;
      else if (page.includes(word)) score += 4;
      else if (text.includes(word)) score += 1;
      else return;
    }
    if (entry.k === "page") score += 1;
    // a search for an error code or an anchor name ("insufficient_user_quota") lands on its row
    const anchor = entry.k === "row" ? fold(entry.u.split("#")[1]) : "";
    if (anchor && words.includes(anchor)) score += 40;
    hits.push({ entry, score, order });
  });
  hits.sort((a, b) => b.score - a.score || a.order - b.order);
  return hits.slice(0, 8).map((hit) => hit.entry);
}

function snippet(text, query) {
  const source = String(text || "");
  const words = fold(query).split(/\s+/).filter(Boolean);
  const lower = fold(source);
  let at = -1;
  for (const word of words) { at = lower.indexOf(word); if (at >= 0) break; }
  if (at < 0 || source.length <= 140) return source.slice(0, 140);
  const start = Math.max(0, at - 50);
  return `${start > 0 ? "…" : ""}${source.slice(start, start + 140).trim()}…`;
}

function wireSearch() {
  const box = $("[data-docs-search]");
  if (!box) return;
  const input = $("#docs-q", box);
  const status = $("#docs-q-status", box);
  const list = $("#docs-results", box);
  box.hidden = false;

  const clear = () => { list.replaceChildren(); list.hidden = true; status.textContent = ""; };
  let latest = 0;
  const run = async () => {
    const query = input.value.trim();
    const ticket = ++latest;
    if (!query) { clear(); return; }
    let entries;
    try { entries = await loadIndex(); } catch {
      if (ticket === latest) { list.hidden = true; status.textContent = "Search is not available right now. Use the list of pages."; }
      return;
    }
    if (ticket !== latest) return;
    const found = search(entries, query);
    list.replaceChildren(...found.map((entry) => h("li", null, h("a", { href: entry.u },
      h("span", { class: "r-title" }, entry.h),
      entry.k === "page" ? null : h("span", { class: "r-where" }, entry.p),
      entry.x ? h("span", { class: "r-text" }, snippet(entry.x, query)) : null))));
    list.hidden = found.length === 0;
    status.textContent = found.length ? plural(found.length, "result") : "No results. Try another word.";
  };
  input.addEventListener("focus", () => { loadIndex().catch(() => {}); }, { once: true });
  input.addEventListener("input", run);
  input.addEventListener("keydown", (event) => {
    if (event.key === "Escape" && input.value) { event.preventDefault(); input.value = ""; clear(); }
    if (event.key === "ArrowDown") {
      const first = $("a", list);
      if (first && !list.hidden) { event.preventDefault(); first.focus(); }
    }
    if (event.key === "Enter") {
      const first = $("a", list);
      if (first && !list.hidden) { event.preventDefault(); first.click(); }
    }
  });
  list.addEventListener("keydown", (event) => {
    const links = $$("a", list);
    const at = links.indexOf(document.activeElement);
    if (at < 0) return;
    if (event.key === "ArrowDown" && at < links.length - 1) { event.preventDefault(); links[at + 1].focus(); }
    if (event.key === "ArrowUp") { event.preventDefault(); (at === 0 ? input : links[at - 1]).focus(); }
    if (event.key === "Escape") { event.preventDefault(); input.focus(); }
  });
}

// ---- start ------------------------------------------------------------------------------------------
wireBlocks();
wireToc();
wireSearch();
loadPay();

if ($("[data-sample-model]") || $("#price-table") || $("[data-cost-intro]")) {
  loadPricing()
    .then((rows) => {
      applySampleModels(rows);
      wirePriceTable(rows);
      renderCost(rows);
    })
    .catch(() => {
      priceTableFailed();
      renderCost([]);
    });
}
