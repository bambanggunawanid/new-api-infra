// Shared helpers for the landing page and the console. No dependencies, no build step.
//
// This file is the contract between the design system, the landing page and the console:
// every amount, number, date, meter, state mark, logo and code block on the site is
// built here, so the two surfaces cannot drift apart.
//
// Conventions
//   - Money arguments are USD (what the gateway stores) unless the function name ends in
//     "Display", which takes an amount already in the display currency (config.currency).
//   - Nothing here uses innerHTML. Text only ever enters the DOM as text nodes, so data
//     from the API cannot inject markup.
//   - Nothing here writes a style attribute in markup; where a style is needed it is set
//     with element.style.setProperty(), which the site's Content-Security-Policy allows.

// ---- config -------------------------------------------------------------------

const RAW = window.BLANCE || {};

const ZERO_DECIMAL = new Set(["IDR", "JPY", "KRW", "VND", "CLP", "PYG", "UGX", "XAF", "XOF"]);
const DEFAULT_LOCALE = { IDR: "id-ID", USD: "en-US" };

// New style: { code: "IDR", locale: "id-ID", rate: 16300 }.
// Old style: { symbol: "Rp", rate: 16000, decimals: 0 } is read as IDR when the symbol is
// "Rp", otherwise as USD. Unset: USD.
function readCurrency(raw) {
  let code = "USD";
  let locale = "";
  let rate = 1;
  let configured = false;          // false: nothing readable was set, so the site fell back to USD
  if (raw && typeof raw === "object") {
    if (typeof raw.code === "string" && /^[A-Za-z]{3}$/.test(raw.code.trim())) {
      code = raw.code.trim().toUpperCase();
      locale = typeof raw.locale === "string" ? raw.locale.trim() : "";
      rate = Number(raw.rate) > 0 ? Number(raw.rate) : 1;
      configured = true;
    } else if (typeof raw.symbol === "string" && /^rp\.?$/i.test(raw.symbol.trim())) {
      code = "IDR";
      rate = Number(raw.rate) > 0 ? Number(raw.rate) : 1;
      configured = true;
    }
  }
  if (!locale) locale = DEFAULT_LOCALE[code] || "en-US";
  try {
    new Intl.NumberFormat(locale, { style: "currency", currency: code });
  } catch {
    code = "USD"; locale = "en-US"; rate = 1; configured = false;
  }
  const decimals = ZERO_DECIMAL.has(code) ? 0 : 2;
  const symbolPart = new Intl.NumberFormat(locale, { style: "currency", currency: code })
    .formatToParts(1).find((p) => p.type === "currency");
  return { code, locale, rate, decimals, symbol: symbolPart ? symbolPart.value : code, configured };
}

function positive(value) { const n = Number(value); return Number.isFinite(n) && n > 0 ? n : 0; }

function readConsole(raw, currency) {
  const src = raw && typeof raw === "object" ? raw : {};
  const whole = currency.decimals === 0;
  const fallbackCap = whole ? 100000 : 5;
  const fallbackPresets = whole ? [25000, 50000, 100000, 250000] : [1, 5, 10, 25];
  // defaultKeyCapUsd is the old setting (USD); defaultKeyCap is in the display currency.
  let cap = positive(src.defaultKeyCap);
  if (!cap && positive(src.defaultKeyCapUsd)) {
    cap = positive(src.defaultKeyCapUsd) * currency.rate;
    cap = whole ? Math.round(cap) : Math.round(cap * 100) / 100;
  }
  if (!cap) cap = fallbackCap;
  let presets = Array.isArray(src.capPresets) ? src.capPresets.map(positive).filter(Boolean) : [];
  if (!presets.length) presets = fallbackPresets;
  // The currency line was removed but the caps were left in rupiah: a default cap of
  // $100,000 would be no cap at all. Amounts that size are not dollars; use the defaults.
  if (!currency.configured && [cap, ...presets].some((amount) => amount >= 1000)) {
    console.warn("config.js: console.defaultKeyCap and capPresets look like rupiah, but no currency is set. Using the built-in US dollar caps. Set the caps in dollars, or set currency.");
    cap = fallbackCap;
    presets = fallbackPresets;
  }
  const days = positive(src.lowBalanceDays) || 3;
  return { ...src, defaultKeyCap: cap, capPresets: presets, lowBalanceDays: days };
}

function readBilling(raw, currency) {
  const src = raw && typeof raw === "object" ? raw : {};
  const packs = (Array.isArray(src.packs) ? src.packs : [])
    .filter((p) => p && typeof p === "object" && typeof p.url === "string" && p.url)
    .map((p) => {
      // amount is in the display currency; the old amountUsd is converted.
      const amount = positive(p.amount) || positive(p.amountUsd) * currency.rate;
      return { label: String(p.label || ""), url: p.url, amount };
    });
  return { ...src, note: typeof src.note === "string" ? src.note.trim() : "", packs };
}

// payments is "auto" (the payment service decides) or false (never offer online payment);
// any other value is read as "auto", so a typo cannot switch payments off by accident.
function readFeatures(raw) {
  const src = raw && typeof raw === "object" ? raw : {};
  return { signup: true, playground: true, passwordReset: true, ...src, payments: src.payments === false ? false : "auto" };
}

const CURRENCY = readCurrency(RAW.currency);

// The normalised site configuration. Read settings from here, never from window.BLANCE.
//   config.brand    { name, logoUrl }
//   config.links    { apiBaseUrl, supportEmail, salesUrl, statusUrl, terms, privacy }
//   config.theme    { accent, accentDark, defaultMode }
//   config.currency { code, locale, rate, decimals, symbol, configured }   e.g. IDR, id-ID, 16300, 0, "Rp", true
//   config.features { signup, playground, passwordReset, payments }   payments: "auto" | false
//   config.billing  { note, packs: [{ label, url, amount (display currency) }] }
//   config.console  { defaultKeyCap, capPresets, lowBalanceDays } in the display currency
//   config.landing  { heroTitle, heroSubtitle, faq: [{ q, a }] }
export const config = {
  brand: { name: "BlanceAI", logoUrl: "", ...(RAW.brand || {}) },
  links: {
    apiBaseUrl: "", supportEmail: "", salesUrl: "", statusUrl: "",
    terms: "/terms.html", privacy: "/privacy.html", ...(RAW.links || {}),
  },
  theme: { accent: "", accentDark: "", defaultMode: "auto", ...(RAW.theme || {}) },
  currency: CURRENCY,
  features: readFeatures(RAW.features),
  billing: readBilling(RAW.billing, CURRENCY),
  console: readConsole(RAW.console, CURRENCY),
  landing: { heroTitle: "", heroSubtitle: "", faq: [], ...(RAW.landing || {}) },
};

// The API base shown in code samples, without "/v1" and without a trailing slash.
// Falls back to api.<this host> when config.links.apiBaseUrl is empty.
export function apiBase() {
  const set = String(config.links.apiBaseUrl || "").replace(/\/+$/, "").replace(/\/v1$/, "");
  if (set) return set;
  const host = location.hostname.replace(/^www\./, "");
  return `${location.protocol}//api.${host}`;
}

// Where "Contact us" and "Contact us to buy credit" (the wording while online payment is off) go: config.links.salesUrl, else a mail
// link to the support address, else "" (hide the control).
export function contactHref() {
  if (config.links.salesUrl) return config.links.salesUrl;
  return config.links.supportEmail ? `mailto:${config.links.supportEmail}` : "";
}

// The environment variable name used in samples: "BLANCEAI_API_KEY" for the brand "BlanceAI".
export function envKeyName() {
  const stem = String(config.brand.name || "").toUpperCase().replace(/[^A-Z0-9]+/g, "_").replace(/^_+|_+$/g, "");
  return `${stem || "API"}_API_KEY`;
}

// ---- DOM ----------------------------------------------------------------------

const SVG_NS = "http://www.w3.org/2000/svg";
const SVG_TAGS = new Set(["svg", "path", "circle", "rect", "line", "g", "polyline", "polygon", "text", "tspan", "title", "defs", "clipPath", "pattern"]);

// h("div", { class: "x", onclick: fn }, "text", childNode, [more, children])
//   - strings and numbers become text nodes (never markup); null, undefined and false are skipped
//   - "on..." function values become event listeners; dataset: {} sets data-* attributes
//   - style: { "--x": "1px" } is applied with style.setProperty (CSP-safe); never pass a string
//   - SVG tag names (svg, rect, line, text, g, path, circle, ...) create SVG elements
export function h(tag, attrs, ...children) {
  const svg = SVG_TAGS.has(tag);
  const el = svg ? document.createElementNS(SVG_NS, tag) : document.createElement(tag);
  if (attrs) {
    for (const [key, value] of Object.entries(attrs)) {
      if (value === null || value === undefined) continue;
      // spellcheck is an enumerated attribute: false must be written out, and the string
      // "false" must not reach the boolean property (where it would mean true)
      if (key === "spellcheck") { el.setAttribute("spellcheck", value === true || value === "true" ? "true" : "false"); continue; }
      if (value === false) continue;
      if (key.startsWith("on") && typeof value === "function") el.addEventListener(key.slice(2), value);
      else if (key === "class") el.setAttribute("class", value);
      else if (key === "dataset") Object.assign(el.dataset, value);
      else if (key === "style") {
        if (typeof value === "object") for (const [prop, v] of Object.entries(value)) el.style.setProperty(prop, v);
      } else if (!svg && key in el && key !== "list" && key !== "form" && !key.startsWith("aria-")) el[key] = value;
      else el.setAttribute(key, value === true ? "" : value);
    }
  }
  append(el, children);
  return el;
}

function append(el, children) {
  for (const child of children) {
    if (child === null || child === undefined || child === false) continue;
    if (Array.isArray(child)) append(el, child);
    else el.append(child instanceof Node ? child : document.createTextNode(String(child)));
  }
}

let uid = 0;
function nextId(prefix) { uid += 1; return `${prefix}-${uid}`; }

// ---- icons, logo --------------------------------------------------------------

// Icons exist only where there is no room for a word: close, more, theme, chevron.
// 18 px, 1.5 px stroke, square caps, mitre joins, currentColor (class "icon" in base.css).
const ICONS = {
  close: [["path", { d: "M5 5l14 14M19 5L5 19" }]],
  more: [["circle", { class: "f", cx: "5", cy: "12", r: "1.6" }], ["circle", { class: "f", cx: "12", cy: "12", r: "1.6" }], ["circle", { class: "f", cx: "19", cy: "12", r: "1.6" }]],
  theme: [["circle", { cx: "12", cy: "12", r: "8" }], ["path", { class: "f", d: "M12 4a8 8 0 010 16z" }]],
  chevron: [["path", { d: "M5 9l7 7 7-7" }]],
};

// icon("close" | "more" | "theme" | "chevron", size = 18) -> <svg class="icon">.
// Any other name returns an empty svg of the same size.
export function icon(name, size = 18) {
  const svg = h("svg", { class: "icon", viewBox: "0 0 24 24", width: size, height: size, "aria-hidden": "true", focusable: "false" });
  for (const [tag, attrs] of ICONS[name] || []) svg.append(h(tag, attrs));
  return svg;
}

// The logo mark: the meter at icon size (a bar stopped before a tall tick).
// mark() -> <svg class="mark">; mark({ size: 20 }) for another size (16 px minimum).
export function mark({ size = 28 } = {}) {
  return h("svg", { class: "mark", viewBox: "0 0 28 28", width: size, height: size, "aria-hidden": "true", focusable: "false" },
    h("rect", { class: "mark-bar", x: "2", y: "10", width: "13", height: "8" }),
    h("rect", { class: "mark-hl", x: "17", y: "3", width: "9", height: "22" }),
    h("rect", { class: "mark-tick", x: "20", y: "3", width: "3", height: "22" }));
}

// The mark, or config.brand.logoUrl as an image when the owner set one.
export function brandMark(opts) {
  if (config.brand.logoUrl) {
    const size = (opts && opts.size) || 28;
    return h("img", { class: "mark", src: config.brand.logoUrl, alt: "", width: size, height: size });
  }
  return mark(opts);
}

// brand("/") -> <a class="brand" href="/"> mark + <span>BlanceAI</span> </a>
// brand(null) -> <span class="brand">...</span>; { name: false } gives the mark alone.
export function brand(href = "/", { name = true, class: cls = "" } = {}) {
  const kids = [brandMark(), name ? h("span", null, config.brand.name) : h("span", { class: "sr-only" }, config.brand.name)];
  const className = `brand${cls ? ` ${cls}` : ""}`;
  return href ? h("a", { class: className, href }, kids) : h("span", { class: className }, kids);
}

// Fills static HTML from config.js. Safe to call more than once and on a sub-tree.
//   [data-brand]          -> mark + <span>name</span>
//   [data-brand-name]     -> the brand name as text
//   [data-year]           -> the current year
//   [data-api-base]       -> apiBase(); [data-api-base="v1"] -> apiBase() + "/v1"
//   [data-env-key]        -> envKeyName()
//   [data-support-email]  -> the support address as text; on <a> also sets the mail link
//   [data-contact]        -> href = contactHref(); the element is hidden when there is none
//   [data-theme-toggle]   -> an icon button that switches between light and dark (un-hides it)
export function applyBrand(root = document) {
  for (const el of root.querySelectorAll("[data-brand]")) {
    el.replaceChildren(brandMark(), h("span", null, config.brand.name));
  }
  for (const el of root.querySelectorAll("[data-brand-name]")) el.textContent = config.brand.name;
  for (const el of root.querySelectorAll("[data-year]")) el.textContent = String(new Date().getFullYear());
  for (const el of root.querySelectorAll("[data-api-base]")) {
    el.textContent = el.dataset.apiBase === "v1" ? `${apiBase()}/v1` : apiBase();
  }
  for (const el of root.querySelectorAll("[data-env-key]")) el.textContent = envKeyName();
  for (const el of root.querySelectorAll("[data-support-email]")) {
    if (!config.links.supportEmail) continue;
    el.textContent = config.links.supportEmail;
    if (el.tagName === "A") el.setAttribute("href", `mailto:${config.links.supportEmail}`);
  }
  for (const el of root.querySelectorAll("[data-contact]")) {
    const href = contactHref();
    if (href) el.setAttribute("href", href); else el.hidden = true;
  }
  for (const el of root.querySelectorAll("[data-theme-toggle]")) wireThemeToggle(el);
}

// ---- theme: Light, Dark, System -------------------------------------------------

// /assets/js/theme-init.js (a plain script in <head>) owns the logic and the accent
// override; these wrap it. The fallback covers a page that forgot to load it.
function themeApi() {
  if (window.BlanceTheme) return window.BlanceTheme;
  const root = document.documentElement;
  return {
    get: () => root.getAttribute("data-theme") || "system",
    active: () => root.getAttribute("data-theme")
      || (window.matchMedia && window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light"),
    set: (mode) => {
      if (mode === "light" || mode === "dark") root.setAttribute("data-theme", mode); else root.removeAttribute("data-theme");
      document.dispatchEvent(new CustomEvent("blance:theme", { detail: { mode, active: themeApi().active() } }));
    },
  };
}

// The visitor's preference: "light", "dark" or "system".
export function getTheme() { return themeApi().get(); }
// The theme on screen right now: "light" or "dark".
export function activeTheme() { return themeApi().active(); }
// setTheme("light" | "dark" | "system"). Takes effect at once; "system" removes the stored
// choice. Fires "blance:theme" on document with detail { mode, active }.
export function setTheme(mode) { themeApi().set(mode === "light" || mode === "dark" ? mode : "system"); }
// Flips between light and dark (for the icon button). Returns the new active theme.
export function toggleTheme() {
  const next = activeTheme() === "dark" ? "light" : "dark";
  setTheme(next);
  return next;
}

const wiredToggles = new WeakSet();
function wireThemeToggle(el) {
  el.hidden = false;      // static HTML ships the switch hidden: without JS the page follows the system
  if (!el.querySelector("svg")) el.replaceChildren(icon("theme"));
  if (!el.getAttribute("aria-label")) el.setAttribute("aria-label", "Switch between light and dark theme");
  if (wiredToggles.has(el)) return;
  wiredToggles.add(el);
  el.addEventListener("click", toggleTheme);
}

// themeButton() -> <button class="icon-btn" aria-label="Switch between light and dark theme">
export function themeButton() {
  const btn = h("button", { class: "icon-btn", type: "button", "aria-label": "Switch between light and dark theme" }, icon("theme"));
  wireThemeToggle(btn);
  return btn;
}

// themeControl() -> <div class="seg" role="group" aria-label="Theme"> Light | Dark | System.
// It follows changes made elsewhere (another control, the icon button).
export function themeControl({ label = "Theme", class: cls = "" } = {}) {
  const modes = [["light", "Light"], ["dark", "Dark"], ["system", "System"]];
  const buttons = modes.map(([mode, text]) => h("button", { type: "button", dataset: { mode }, onclick: () => setTheme(mode) }, text));
  const group = h("div", { class: `seg${cls ? ` ${cls}` : ""}`, role: "group", "aria-label": label }, buttons);
  let placed = false;
  const sync = () => {
    // a control that was on the page and has left it stops listening
    if (group.isConnected) placed = true;
    else if (placed) { document.removeEventListener("blance:theme", sync); return; }
    const current = getTheme();
    for (const b of buttons) b.setAttribute("aria-pressed", b.dataset.mode === current ? "true" : "false");
  };
  sync();
  document.addEventListener("blance:theme", sync);
  return group;
}

// ---- copy -----------------------------------------------------------------------

export async function copyText(text) {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    const area = h("textarea", { class: "sr-only", readOnly: true, "aria-hidden": "true", tabIndex: -1 });
    area.value = text;
    document.body.append(area);
    area.select();
    let ok = false;
    try { ok = document.execCommand("copy"); } catch { ok = false; }
    area.remove();
    return ok;
  }
}

let liveRegion = null;
// announce("Copied"): says a short message to screen readers through one visually hidden
// role="status" region. It shows nothing on screen.
export function announce(text) {
  if (!liveRegion) {
    liveRegion = h("div", { class: "sr-only", role: "status", "aria-live": "polite" });
    document.body.append(liveRegion);
  }
  liveRegion.textContent = "";
  setTimeout(() => { liveRegion.textContent = text; }, 30);
}

const copyTimers = new WeakMap();
// copied(control, ok = true): the control's label becomes "Copied" for 1.6 s, then returns.
// The control keeps its width, so nothing around it moves. For controls you built yourself
// (a model ID button, a static "Copy setup prompt" button).
export function copied(control, ok = true) {
  const pending = copyTimers.get(control);
  const original = pending ? pending.text : control.textContent;
  if (pending) clearTimeout(pending.timer);
  else control.style.setProperty("min-width", `${Math.ceil(control.getBoundingClientRect().width)}px`);
  control.textContent = ok ? "Copied" : "Copy failed";
  announce(ok ? "Copied" : "Copy failed. Select the text and copy it yourself.");
  const timer = setTimeout(() => {
    control.textContent = original;
    control.style.removeProperty("min-width");
    copyTimers.delete(control);
  }, 1600);
  copyTimers.set(control, { text: original, timer });
}

// copyButton(getText, label = "Copy", { class = "link-btn", ariaLabel }) -> <button>
// getText: a string, or a function returning a string or a promise of one (read at click).
// The label answers "Copied" in place; there is no toast.
export function copyButton(getText, label = "Copy", { class: cls = "link-btn", ariaLabel } = {}) {
  const btn = h("button", { class: cls, type: "button", "aria-label": ariaLabel || null }, label);
  btn.addEventListener("click", async () => {
    let text = "";
    try { text = typeof getText === "function" ? await getText() : getText; } catch { text = ""; }
    copied(btn, text ? await copyText(String(text)) : false);
  });
  return btn;
}

// ---- money --------------------------------------------------------------------

const NBSP = " ";
const MINUS = "−";
const formatters = new Map();
function numberFormat(options) {
  const key = JSON.stringify(options);
  let f = formatters.get(key);
  if (!f) { f = new Intl.NumberFormat(CURRENCY.locale, options); formatters.set(key, f); }
  return f;
}
function currencyFormat(min, max) {
  return numberFormat({ style: "currency", currency: CURRENCY.code, minimumFractionDigits: min, maximumFractionDigits: max });
}

// USD (gateway) -> amount in the display currency, and back. Exact, not rounded.
export function toDisplay(usd) { return (Number(usd) || 0) * CURRENCY.rate; }
export function fromDisplay(amount) { return (Number(amount) || 0) / CURRENCY.rate; }

// The same as money(), for an amount that is already in the display currency
// (config.console.defaultKeyCap, capPresets, billing pack amounts, what a customer typed).
export function moneyDisplay(amount, { sign = false, exact = false, price = false, cost = false } = {}) {
  const value = Number(amount) || 0;
  const abs = Math.abs(value);
  let min; let max; let floor;
  if (CURRENCY.decimals === 0) {
    // rupiah: whole amounts; receipt lines and prices under 100 get two decimals
    if (exact || (price && abs > 0 && abs < 99.995)) { min = 2; max = 2; floor = 0.01; } else { min = 0; max = 0; floor = 1; }
  } else if (exact || cost) {
    min = 6; max = 6; floor = 0.000001;         // per-request cost column and receipt lines
  } else if (price && abs > 0 && abs < 0.00995) {
    min = 2; max = 4; floor = 0.0001;           // price per 1M tokens under one cent
  } else { min = 2; max = 2; floor = 0.01; }
  // A positive amount under the smallest unit is never shown as zero.
  const text = abs > 0 && abs < floor
    ? `<${NBSP}${currencyFormat(min, min).format(floor)}`
    : currencyFormat(min, max).format(abs);
  if (value < 0) return `${MINUS}${NBSP}${text}`;
  if (sign && value > 0) return `+${NBSP}${text}`;
  return text;
}

// money(usd, options) -> string. The ONLY way an amount becomes text.
//   money(9.9693)                -> "Rp 162.500"     whole rupiah, half rounds up
//   money(0)                     -> "Rp 0"
//   money(0.00003)               -> "< Rp 1"         never "Rp 0" for a positive amount
//   money(0.02822, { exact: 1 }) -> "Rp 459,95"      receipt lines: two decimals
//   money(15.34, { sign: 1 })    -> "+ Rp 250.000";  money(-4.83, { sign: 1 }) -> "− Rp 78.680"
//   money(3, { price: 1 })       -> "Rp 48.900"      per 1M tokens; under Rp 100: "Rp 81,50"
//   money(x, { cost: 1 })        -> the per-request cost column: same as plain in rupiah,
//                                   six decimals in USD mode ("$0.000102") so the column aligns
// USD mode (no currency configured): "$12.50", "< $0.01", exact and cost six decimals,
// price two decimals (up to four under one cent), sign "+ $250.00" / "− $78.68".
// The space after "Rp" and after a sign is a no-break space.
export function money(usd, options) { return moneyDisplay(toDisplay(usd), options); }

// The currency mark alone ("Rp", "$"), for the cap input's prefix.
export function currencyMark() { return CURRENCY.symbol; }

function figureParts(text) {
  const at = text.indexOf(CURRENCY.symbol);
  if (at < 0) return { before: text, rp: "", after: "" };
  let start = at;
  let end = at + CURRENCY.symbol.length;
  if (/\s/.test(text[end] || "")) end += 1;                 // "Rp " : the space belongs to the mark
  else if (end >= text.length && /\s/.test(text[start - 1] || "")) start -= 1;   // "12,50 €"
  return { before: text.slice(0, start), rp: text.slice(start, end), after: text.slice(end) };
}

// figureDisplay(amount, sizeClass, options): figure() for an amount in the display currency.
export function figureDisplay(amount, sizeClass = "", options) {
  const text = moneyDisplay(amount, options);
  const { before, rp, after } = figureParts(text);
  const el = h("span", { class: `fig num${sizeClass ? ` ${sizeClass}` : ""}` }, before, rp ? h("span", { class: "fig-rp" }, rp) : null, after);
  if (text.length >= 16) el.dataset.len = "xl";
  else if (text.length >= 13) el.dataset.len = "l";
  return el;
}

// figure(usd, sizeClass, options) -> <span class="fig num fig-xl"><span class="fig-rp">Rp </span>202.300</span>
// The display figure: small muted currency mark, large digits. sizeClass is one of
// "fig-xl" (balance; its cell needs class "fig-box"), "fig-l", "fig-m", "fig-s", "fig-cap".
// Sets data-len ("l" from 13 characters, "xl" from 16) so long amounts step down in size.
// options are money()'s. Copied text reads "Rp 202.300".
export function figure(usd, sizeClass = "", options) { return figureDisplay(toDisplay(usd), sizeClass, options); }

// highlightDisplay / highlight: the yellow highlighter around a cap amount.
//   highlight(usd)                 -> <mark class="hl num">Rp 100.000</mark>
//   highlight(usd, { fig: true })  -> <mark class="hl num"><span class="fig-rp">Rp </span>150.000</mark>
// Only behind a cap amount the customer set or is setting. At most one per view.
export function highlightDisplay(amount, { fig = false } = {}) {
  const text = moneyDisplay(amount);
  if (!fig) return h("mark", { class: "hl num" }, text);
  const { before, rp, after } = figureParts(text);
  return h("mark", { class: "hl num" }, before, rp ? h("span", { class: "fig-rp" }, rp) : null, after);
}
export function highlight(usd, options) { return highlightDisplay(toDisplay(usd), options); }

// signed(usd) -> <span class="num"><span class="sign">+ </span>Rp 250.000</span> for statement
// and ledger cells, where the sign is set in a quieter ink than the amount.
export function signed(usd, options) {
  const text = money(usd, { ...options, sign: true });
  const first = text[0];
  if (first !== "+" && first !== MINUS) return h("span", { class: "num" }, text);
  return h("span", { class: "num" }, h("span", { class: "sign" }, text.slice(0, 2)), text.slice(2));
}

// Text for the cap input, without the currency mark: formatAmount(100000) -> "100.000".
// In a currency with decimals a whole amount stays whole ("12") and any other amount gets
// both decimals ("12.50", never "12.5").
export function formatAmount(amount) {
  const value = Number(amount) || 0;
  const max = CURRENCY.decimals;
  const min = max > 0 && Math.round(value * 10 ** max) % 10 ** max !== 0 ? max : 0;
  return numberFormat({ minimumFractionDigits: min, maximumFractionDigits: max }).format(value);
}

// The locale's decimal separator: "," in id-ID, "." in en-US.
export function decimalSeparator() {
  const part = numberFormat({ minimumFractionDigits: 1 }).formatToParts(1.5).find((p) => p.type === "decimal");
  return part ? part.value : ".";
}

// wholeDigits("Rp 100.000,00") -> "100000". The digits of an amount in a currency without
// decimals. A decimal tail is cut before the separators go, so a figure copied from a bank
// statement or an invoice ("Rp 100.000,00", "100000.00") is not read a hundred times too
// large: a separator followed by one or two digits at the end is a decimal part; three
// digits after a separator are a group and stay.
export function wholeDigits(text) {
  return String(text ?? "").replace(/[.,]\d{1,2}\s*$/, "").replace(/\D+/g, "");
}

// parseAmount("Rp 100.000") -> 100000; parseAmount("") -> 0. Reads what a customer typed or
// pasted into the cap input, in the display currency. Rupiah: whole rupiah (see
// wholeDigits). A currency with decimals: the locale's decimal separator is honoured
// ("12.50" -> 12.5 in en-US).
export function parseAmount(text) {
  const raw = String(text ?? "");
  if (CURRENCY.decimals === 0) {
    const digits = wholeDigits(raw);
    return digits ? Number(digits) : 0;
  }
  const sep = decimalSeparator();
  const cleaned = raw.split(sep).map((part) => part.replace(/\D+/g, ""));
  if (!cleaned.join("")) return 0;
  const number = Number(`${cleaned[0] || "0"}.${cleaned.slice(1).join("") || "0"}`);
  return Number.isFinite(number) ? number : 0;
}

// ---- online payment ---------------------------------------------------------------

// Our billing service answers GET /api/pay/config (also signed out). readPayConfig(answer)
// says what this visitor can pay with, so the landing page, the docs and the console use one
// rule for "Add credit" versus "Contact us to buy credit".
//   usable    the service is on, one method can be used by this visitor, config.js allows it
//             (features.payments) and the two rupiah rates are equal
//   enabled   the service is on (it may still be unusable here, for example a rate mismatch)
//   rateOk    config.js currency.rate equals the service's PAY_IDR_PER_USD
//   methods   [{ id: "bank" | "crypto", provider, picker, min }] usable by this visitor;
//             crypto only when the service allows it for this visitor's country
//   packs, min, max, dailyMax: whole rupiah; ttlMin: minutes an order stays open
//   dailyLeft  whole rupiah this customer can still start in the next 24 hours (orders still
//              waiting count); null when unknown (signed out, or the service did not say)
// The rate check: the console shows balances at config.js's rate and the service credits at
// its own. If the two differed a customer would pay one amount and see another, so no
// payment starts; the owner is told once in the browser console.
let payRateWarned = false;
function payInt(value, fallback = 0) {
  const n = Number(value);
  return Number.isFinite(n) && n > 0 ? Math.floor(n) : fallback;
}
export function readPayConfig(raw) {
  const src = raw && typeof raw === "object" ? raw : {};
  const min = payInt(src.min_idr, 20000);
  const max = Math.max(min, payInt(src.max_idr, 5000000));
  const methods = (Array.isArray(src.methods) ? src.methods : [])
    .filter((m) => m && (m.id === "bank" || (m.id === "crypto" && m.allowed === true)))
    .map((m) => ({ id: m.id, provider: String(m.provider || ""), picker: m.id === "bank" && m.picker === true, min: Math.max(min, payInt(m.min_idr, min)) }))
    .filter((m) => m.min <= max);
  const packs = (Array.isArray(src.packs) ? src.packs : []).map((p) => payInt(p)).filter((p) => p >= min && p <= max);
  const enabled = src.enabled === true && config.features.payments !== false;
  let rateOk = false;
  if (enabled && methods.length) {
    rateOk = CURRENCY.code === "IDR" && String(src.currency || "IDR").toUpperCase() === "IDR"
      && Number(src.rate) > 0 && Number(src.rate) === CURRENCY.rate;
    if (!rateOk && !payRateWarned) {
      payRateWarned = true;
      console.warn(`Online payment is off on this page: config.js currency (${CURRENCY.code} at ${CURRENCY.rate}) differs from the `
        + `billing service (IDR at ${src.rate}). Set currency.rate in web/config.js to PAY_IDR_PER_USD in .env.`);
    }
  }
  return {
    enabled, rateOk, usable: enabled && methods.length > 0 && rateOk,
    rate: Number(src.rate) || 0,
    packs: [...new Set(packs)].sort((a, b) => a - b).slice(0, 6),
    min, max, dailyMax: payInt(src.daily_max_idr, 0), ttlMin: payInt(src.order_ttl_min, 60),
    dailyLeft: Number.isFinite(Number(src.daily_left_idr)) && src.daily_left_idr !== null && src.daily_left_idr !== ""
      ? Math.max(0, Math.floor(Number(src.daily_left_idr))) : null,
    methods, needsEmail: src.needs_email === true, termsVersion: String(src.terms_version || ""),
  };
}

// The ways to pay in one phrase: "bank transfer, e-wallet or QRIS, or crypto".
export function payMethodsPhrase(methods) {
  const ids = (methods || []).map((m) => m.id);
  const bank = ids.includes("bank");
  const crypto = ids.includes("crypto");
  if (bank && crypto) return "bank transfer, e-wallet or QRIS, or crypto";
  if (crypto) return "crypto";
  return "bank transfer, e-wallet or QRIS";
}

// ---- numbers ------------------------------------------------------------------

// count(6214300) -> "6.214.300". A whole number, grouped in the display locale. Never "6,2 jt".
export function count(n) {
  return numberFormat({ maximumFractionDigits: 0 }).format(Math.round(Number(n) || 0));
}

// pct(0.3213) -> "32%"; pct(0.004) -> "< 1%"; pct(0.998) -> "99%" (100% only when reached);
// pct(1.3) -> "130%" (clamp the ratio yourself where an over-run must read "100%").
export function pct(ratio) {
  const value = (Number(ratio) || 0) * 100;
  if (value > 0 && value < 1) return `<${NBSP}1%`;
  if (value > 99 && value < 100) return "99%";
  return `${Math.round(value)}%`;
}

// Chart axis labels only. axisMoneyDisplay(15000) -> "15 rb"; 1200000 -> "1,2 jt"; 500 -> "500".
// USD mode: "$5", "$1.2K". Never use these short forms anywhere else.
export function axisMoneyDisplay(amount) {
  const value = Number(amount) || 0;
  const abs = Math.abs(value);
  if (CURRENCY.locale.toLowerCase().startsWith("id")) {
    const short = (n, unit) => `${numberFormat({ maximumFractionDigits: 1 }).format(n)}${NBSP}${unit}`;
    if (abs < 1000) return count(value);
    if (abs < 1e6) return short(value / 1e3, "rb");
    if (abs < 1e9) return short(value / 1e6, "jt");
    if (abs < 1e12) return short(value / 1e9, "M");
    return short(value / 1e12, "T");
  }
  if (abs > 0 && abs < 1) {
    return numberFormat({ style: "currency", currency: CURRENCY.code, maximumSignificantDigits: 2 }).format(value);
  }
  return numberFormat({
    style: "currency", currency: CURRENCY.code, notation: "compact", minimumFractionDigits: 0, maximumFractionDigits: 1,
  }).format(value);
}

// duration(4) -> "4 s"; duration(0) -> "< 1 s"; duration(72) -> "1 min 12 s". Whole seconds.
export function duration(seconds) {
  const s = Math.round(Number(seconds) || 0);
  if (s < 1) return `<${NBSP}1${NBSP}s`;
  if (s < 60) return `${s}${NBSP}s`;
  const m = Math.floor(s / 60);
  const rest = s % 60;
  if (m < 60) return rest ? `${m}${NBSP}min ${rest}${NBSP}s` : `${m}${NBSP}min`;
  const hours = Math.floor(m / 60);
  return m % 60 ? `${hours}${NBSP}h ${m % 60}${NBSP}min` : `${hours}${NBSP}h`;
}

// millis(412) -> "412 ms" (time to first token).
export function millis(ms) { return `${count(ms)}${NBSP}ms`; }

// plural(1, "model") -> "1 model"; plural(3, "model") -> "3 models";
// plural(2, "IP address", "IP addresses") -> "2 IP addresses". The number is count()-formatted.
export function plural(n, one, many) {
  const value = Math.round(Number(n) || 0);
  return `${count(value)} ${value === 1 ? one : (many || `${one}s`)}`;
}

// ---- dates and times ------------------------------------------------------------

function toDate(value) {
  if (value instanceof Date) return Number.isNaN(value.getTime()) ? null : value;
  const n = Number(value);
  if (!Number.isFinite(n) || n <= 0) return null;
  return new Date(n * 1000);
}
const dateFormats = new Map();
function dateParts(date, options) {
  const key = JSON.stringify(options);
  let f = dateFormats.get(key);
  if (!f) { f = new Intl.DateTimeFormat("en-GB", options); dateFormats.set(key, f); }
  const out = {};
  for (const part of f.formatToParts(date)) out[part.type] = part.value;
  if (out.month) out.month = out.month.replace(/^Sept$/, "Sep");
  return out;
}
function dayNumber(date) { return Math.floor((date.getTime() - date.getTimezoneOffset() * 60000) / 86400000); }

// fmtDate(unixSeconds | Date, form) -> string, in the browser's time zone. "" for no date.
//   "day"       "12 Dec"             (adds the year when it is not the current year)
//   "day-year"  "12 Dec 2026"
//   "time"      "14:32"              24-hour; set it in .mono
//   "time-s"    "14:32:07"
//   "heading"   "Today, Sat 12 Dec"; other days "Fri 11 Dec"
//   "relative"  "today" | "yesterday" | "8 Dec"     (the only relative words allowed)
//   "weekday"   "Sun 6"              chart axis
//   "dom"       "6"                  chart axis on phones
//   "weekday-day" "Thu 10 Dec"       chart tooltip
//   "long"      "Thursday 10 Dec"    aria-label
export function fmtDate(value, form = "day") {
  const date = toDate(value);
  if (!date) return "";
  const now = new Date();
  const sameYear = date.getFullYear() === now.getFullYear();
  const diff = dayNumber(now) - dayNumber(date);
  const dm = () => { const p = dateParts(date, { day: "numeric", month: "short" }); return `${p.day} ${p.month}`; };
  const withYear = (text) => (sameYear ? text : `${text} ${date.getFullYear()}`);
  switch (form) {
    case "day-year": return `${dm()} ${date.getFullYear()}`;
    case "time": { const p = dateParts(date, { hour: "2-digit", minute: "2-digit", hourCycle: "h23" }); return `${p.hour}:${p.minute}`; }
    case "time-s": { const p = dateParts(date, { hour: "2-digit", minute: "2-digit", second: "2-digit", hourCycle: "h23" }); return `${p.hour}:${p.minute}:${p.second}`; }
    case "heading": {
      const p = dateParts(date, { weekday: "short" });
      const text = withYear(`${p.weekday} ${dm()}`);
      return diff === 0 ? `Today, ${text}` : text;
    }
    case "relative": return diff === 0 ? "today" : diff === 1 ? "yesterday" : withYear(dm());
    case "weekday": { const p = dateParts(date, { weekday: "short", day: "numeric" }); return `${p.weekday} ${p.day}`; }
    case "dom": return String(date.getDate());
    case "weekday-day": { const p = dateParts(date, { weekday: "short" }); return `${p.weekday} ${dm()}`; }
    case "long": { const p = dateParts(date, { weekday: "long" }); return `${p.weekday} ${dm()}`; }
    default: return withYear(dm());
  }
}

// zoneLabel() -> "WIB", "WITA" or "WIT" for Indonesian zones, otherwise "GMT+8" style.
// Show it once per view ("Times in WIB."), not on every row.
export function zoneLabel() {
  let zone = "";
  try { zone = Intl.DateTimeFormat().resolvedOptions().timeZone || ""; } catch { zone = ""; }
  if (zone === "Asia/Jakarta" || zone === "Asia/Pontianak") return "WIB";
  if (zone === "Asia/Makassar" || zone === "Asia/Ujung_Pandang") return "WITA";
  if (zone === "Asia/Jayapura") return "WIT";
  const offset = -new Date().getTimezoneOffset();
  if (!offset) return "GMT";
  const abs = Math.abs(offset);
  const minutes = abs % 60;
  return `GMT${offset > 0 ? "+" : MINUS}${Math.floor(abs / 60)}${minutes ? `:${String(minutes).padStart(2, "0")}` : ""}`;
}

// ---- budget states --------------------------------------------------------------

export const STATE_WORDS = {
  within: "Within cap", near: "Near cap", reached: "Cap reached",
  paused: "Paused", expired: "Expired", nocap: "No cap set",
};
const STATES = Object.keys(STATE_WORDS);

// keyBudget(key, { quotaPerUnit = 500000, now = Date.now() }) -> the budget of a gateway key, in USD.
//   key           a row of GET /api/token/ (status, used_quota, remain_quota, unlimited_quota, expired_time)
//   quotaPerUnit  gateway quota units per USD: pass siteStatus().quota_per_unit
// Returns { state, spent, cap, left, pct, over, nocap }
//   state  "within" | "near" | "reached" | "paused" | "expired" | "nocap"
//          (paused and expired win over the budget; then no cap; then reached; near from 80%)
//   spent  USD used so far; cap = spent + what is left (0 when the key has no cap)
//   left   USD left under the cap, never negative
//   pct    spent / cap, clamped to 0..1 (0 without a cap)
//   over   USD the last request finished over the cap (0 normally)
//   nocap  true for a key made before caps were required, whatever its state
export function keyBudget(key, { quotaPerUnit = 500000, now = Date.now() } = {}) {
  const unit = Number(quotaPerUnit) > 0 ? Number(quotaPerUnit) : 500000;
  const used = Math.max(0, Number(key?.used_quota) || 0);
  const remain = Number(key?.remain_quota) || 0;
  const nocap = Boolean(key?.unlimited_quota);
  const status = Number(key?.status) || 1;
  const expiry = Number(key?.expired_time) || 0;
  const capUnits = nocap ? 0 : Math.max(0, used + remain);
  const spent = used / unit;
  const cap = capUnits / unit;
  const left = nocap ? 0 : Math.max(0, remain) / unit;
  const over = !nocap && remain < 0 ? -remain / unit : 0;
  const ratio = capUnits > 0 ? Math.min(1, used / capUnits) : 0;
  let state;
  if (status === 2) state = "paused";
  else if (status === 3 || (expiry > 0 && expiry * 1000 <= now)) state = "expired";
  else if (nocap) state = "nocap";
  else if (status === 4 || remain <= 0) state = "reached";
  else if (ratio >= 0.8) state = "near";
  else state = "within";
  return { state, spent, cap, left, pct: ratio, over, nocap };
}

// stateMark("near") -> <span class="state state-near"><i></i>Near cap</span>
// States: within, near, reached (the stamp), paused, expired, nocap. Shape first, word second.
export function stateMark(state, { label } = {}) {
  const name = STATES.includes(state) ? state : "within";
  return h("span", { class: `state state-${name}` }, h("i", { "aria-hidden": "true" }), label || STATE_WORDS[name]);
}

// ---- the budget meter -----------------------------------------------------------

// One hatch pattern per document. Static HTML writes it directly after <body>; pages built
// in JS get it from here (meter() calls it).
export function ensureHatch() {
  if (document.getElementById("hatch")) return;
  const svg = h("svg", { class: "sr-only", width: "0", height: "0", "aria-hidden": "true", focusable: "false" },
    h("defs", null,
      h("pattern", { id: "hatch", width: "6", height: "6", patternUnits: "userSpaceOnUse", patternTransform: "rotate(-45)" },
        h("line", { class: "hatch-line", x1: "0", y1: "0", x2: "0", y2: "6" }))));
  document.body.prepend(svg);
}

const pc = (value) => `${Math.round(value * 100) / 100}%`;

function scaleSteps(cap) {
  const target = cap / 7;
  const pow = 10 ** Math.floor(Math.log10(target));
  const factor = [1, 2, 2.5, 5, 10].find((k) => k * pow >= target * 0.999999);
  const major = factor * pow;
  return { major, minor: major / 5 };
}

// meter(options) -> <div class="k-meter is-within" role="meter" ...><svg class="meter meter-row">...</svg></div>
//
//   size        "row" (28 px, bar 8) | "compact" (16 px, bar 6, no hatch) | "hero" (104 px, bar 24)
//   state       "within" | "near" | "reached" | "paused" | "expired" | "nocap"   (default "within")
//   spent, cap  USD. The usual way to call it: everything else is worked out from these.
//   pct, min, max, now, valuetext
//               Overrides. pct is the fill as a ratio 0..1; max and now are whole amounts in the
//               display currency; valuetext is the full sentence for screen readers.
//   labelledby  id of the element that names the meter (the key name); or
//   label       an aria-label string. Give one of the two.
//   scale       true draws the tick scale with amount labels under the bar (default: true for
//               "hero", false for "row"; not available on "compact"). Needs a cap.
//   bracket     true draws the dimension line with "Rp 101.800 left" above the bar
//               (default: true for "hero", false otherwise; not available on "compact").
//   class       extra classes for the wrapper.
//
// States: "reached" fills to the cap in red whatever the numbers say; a positive spend never
// draws less than 1% of the track; the fill never passes the tick (an over-run is told in
// words by the caller). "nocap" has no fill and no tick: the whole track is hatched.
// The cap tick stands at 88% of the width (84% in the hero), so in a list every tick is on
// one vertical line. The wrapper carries role="meter", aria-valuemin/max/now and a sentence in
// aria-valuetext ("Rp 48.200 spent of a Rp 150.000 cap. Rp 101.800 left. Within cap.").
// Always print the three facts next to it yourself: amount left, cap, state word.
export function meter(options = {}) {
  ensureHatch();
  const size = options.size === "compact" || options.size === "hero" ? options.size : "row";
  const state = STATES.includes(options.state) ? options.state : "within";
  const nocap = state === "nocap";
  const hasMoney = options.spent !== undefined || options.cap !== undefined;
  const spent = Math.max(0, toDisplay(options.spent));
  const cap = nocap ? 0 : Math.max(0, toDisplay(options.cap));
  const left = Math.max(0, cap - spent);
  let ratio = options.pct !== undefined ? Number(options.pct) || 0 : (cap > 0 ? spent / cap : 0);
  ratio = Math.max(0, Math.min(1, ratio));

  // ---- accessibility
  const round = (v) => (CURRENCY.decimals === 0 ? Math.round(v) : Math.round(v * 100) / 100);
  let max; let now; let valuetext;
  if (hasMoney) {
    max = nocap ? round(spent) : round(cap);
    now = nocap ? round(spent) : Math.min(round(spent), round(cap));
    valuetext = nocap
      ? `${moneyDisplay(spent)} spent. ${STATE_WORDS.nocap}.`
      : `${moneyDisplay(spent)} spent of a ${moneyDisplay(cap)} cap. ${moneyDisplay(left)} left. ${STATE_WORDS[state]}.`;
  } else {
    max = 100;
    now = Math.round(ratio * 100);
    valuetext = nocap ? `${STATE_WORDS.nocap}.` : `${pct(ratio)} of the cap spent. ${STATE_WORDS[state]}.`;
  }
  if (options.max !== undefined) max = options.max;
  if (options.now !== undefined) now = Math.min(Number(options.now) || 0, Number(max) || 0);
  if (options.valuetext) valuetext = options.valuetext;

  // ---- geometry (pixels down, percentages across)
  const hero = size === "hero";
  const compact = size === "compact";
  const C = hero ? 84 : 88;                                   // the cap's x, percent
  const wantBracket = !compact && !nocap && (options.bracket !== undefined ? Boolean(options.bracket) : hero);
  const wantScale = !compact && !nocap && cap > 0 && (options.scale !== undefined ? Boolean(options.scale) : hero);
  const barH = hero ? 24 : compact ? 6 : 8;
  const barY = hero || wantBracket ? 30 : compact ? 5 : 10;
  const majorH = hero ? 12 : 8;
  const minorH = hero ? 5 : 4;
  const scaleY = barY + barH + 4;
  const labelY = scaleY + majorH + 18;
  let height;
  if (compact) height = 16;
  else if (wantScale) height = labelY + 16;
  else if (hero) height = 76;
  else height = barY + 18;

  let fillW = state === "reached" ? C : ratio * C;
  if ((ratio > 0 || spent > 0) && fillW < C * 0.01) fillW = C * 0.01;
  if (nocap) fillW = 0;

  const svg = h("svg", { class: `meter meter-${size}`, width: "100%", height, "aria-hidden": "true", focusable: "false" });
  if (nocap) {
    // compact meters have no stub past the cap, so the hatch stops at the limit line too
    svg.append(h("rect", { class: "m-hatch", x: "0", y: barY, width: compact ? pc(C) : "100%", height: barH, fill: "url(#hatch)" }));
  } else {
    svg.append(h("rect", { class: "m-track", x: "0", y: barY, width: pc(C), height: barH }));
    if (!compact) svg.append(h("rect", { class: "m-hatch", x: pc(C), y: barY, width: pc(100 - C), height: barH, fill: "url(#hatch)" }));
    if (fillW > 0) svg.append(h("rect", { class: "m-fill", x: "0", y: barY, width: pc(fillW), height: barH }));
  }

  if (wantBracket) {
    const dimY = barY - 16;
    const textY = barY - 11.5;
    const leftText = `${moneyDisplay(left)} left`;
    if (state === "reached" || (hasMoney && left <= 0)) {
      svg.append(h("svg", { x: pc(C), overflow: "visible" },
        h("text", { class: "m-dim-label m-dim-stop", x: "-12", y: textY, "text-anchor": "end" }, hasMoney ? `${moneyDisplay(0)} left` : "Nothing left")));
    } else if (hasMoney) {
      svg.append(
        h("line", { class: "m-dim", x1: pc(fillW), y1: dimY, x2: pc(C), y2: dimY }),
        h("line", { class: "m-dim", x1: pc(fillW), y1: barY - 22, x2: pc(fillW), y2: barY }));
      const gap = C - fillW;
      const endLabel = (cls) => h("svg", { class: cls || null, x: pc(fillW), overflow: "visible" },
        h("text", { class: "m-dim-label", x: "-10", y: textY, "text-anchor": "end" }, leftText));
      if (gap <= 16) svg.append(endLabel());
      else {
        // On a phone a centred label needs more room than 16% of the width gives it, so a
        // second copy, set before the fill end, takes over at 640 px and below (base.css).
        const tight = gap < 36 && fillW > 36;
        svg.append(h("text", { class: `m-dim-label${tight ? " m-dim-wide" : ""}`, x: pc((fillW + C) / 2), y: textY, "text-anchor": "middle" }, leftText));
        if (tight) svg.append(endLabel("m-dim-narrow"));
      }
    }
  }

  if (wantScale) {
    const { major, minor } = scaleSteps(cap);
    const xOf = (amount) => (amount / cap) * C;
    const ticks = Math.floor((100 / C) * cap / minor + 1e-6);
    for (let i = 0; i <= ticks; i += 1) {
      const isMajor = i % 5 === 0;
      svg.append(h("rect", { class: isMajor ? "m-tick-major" : "m-tick", x: pc(xOf(i * minor)), y: scaleY, width: "1", height: isMajor ? majorH : minorH }));
    }
    const label = (amount) => numberFormat({ maximumFractionDigits: 2 }).format(amount);
    const capIndex = Math.abs(cap / major - Math.round(cap / major)) < 1e-6 ? Math.round(cap / major) : -1;
    const majors = Math.floor(ticks / 5);
    // A very long cap figure ("999.999.999.999") centred on the tick would run past the right
    // edge of a narrow meter: it ends at the edge instead, and stands alone beside the zero.
    const capText = label(cap);
    const longCap = capText.length >= 11;
    const capLabel = () => h("text", { class: "m-label m-label-cap", x: longCap ? "100%" : pc(C), y: labelY, "text-anchor": longCap ? "end" : "middle" }, capText);
    for (let j = 0; j <= majors; j += 1) {
      const x = xOf(j * major);
      if (j === capIndex) { svg.append(capLabel()); continue; }
      if (longCap && j > 0) continue;
      if (capIndex < 0 && Math.abs(x - C) < 15) continue;            // too close to the cap's own label
      let cls = "m-label";
      // every second label is dropped on phones; never the zero or the cap
      if (j > 0 && (capIndex >= 0 ? (j - capIndex) % 2 !== 0 : j % 2 !== 0)) cls += " g-odd";
      // the last label would hang past the right edge if centred on its tick: it ends at the edge
      const atEdge = j === majors && x > 92;
      svg.append(h("text", { class: cls, x: atEdge ? "100%" : pc(x), y: labelY, "text-anchor": j === 0 ? "start" : atEdge ? "end" : "middle" }, label(j * major)));
    }
    if (capIndex < 0) svg.append(capLabel());
  }

  if (!nocap) {
    const tick = h("svg", { x: pc(C), overflow: "visible" });
    if (hero) {
      tick.append(
        h("rect", { class: "m-gap", x: "-4.5", y: "22", width: "9", height: "40" }),
        h("rect", { class: "m-cap", x: "-1.5", y: "0", width: "3", height: "74" }));
    } else if (compact) {
      tick.append(
        h("rect", { class: "m-gap", x: "-3", y: "0", width: "6", height: "16" }),
        h("rect", { class: "m-cap", x: "-1", y: "0", width: "2", height: "16" }));
    } else {
      const top = wantBracket ? 0 : barY - 8;
      tick.append(
        h("rect", { class: "m-gap", x: "-3", y: barY - 10, width: "6", height: "28" }),
        h("rect", { class: "m-cap", x: "-1", y: top, width: "2", height: barY + 16 - top }));
    }
    svg.append(tick);
  }

  return h("div", {
    class: `k-meter k-meter-${size} is-${state}${options.class ? ` ${options.class}` : ""}`,
    role: "meter",
    "aria-labelledby": options.labelledby || null,
    "aria-label": options.labelledby ? null : (options.label || "Spend against the cap"),
    "aria-valuemin": String(options.min !== undefined ? options.min : 0),
    "aria-valuemax": String(max),
    "aria-valuenow": String(now),
    "aria-valuetext": valuetext,
  }, svg);
}

// fillOnce(el): the signature motion. Adds .fill-once to a list (or one meter) so every fill
// inside wipes from zero to its value, then removes the class so a re-render does not
// replay it. Call it once, on the first paint of the hero, the Overview ranking and the
// API keys list. Does nothing under reduced motion (base.css).
export function fillOnce(el) {
  if (!el) return;
  el.classList.add("fill-once");
  const done = () => el.classList.remove("fill-once");
  el.addEventListener("animationend", done, { once: true });
  setTimeout(done, 900);
}

// ---- tabs and the code surface --------------------------------------------------

// wireTabs(root): makes a role="tablist" inside root work. Tabs are buttons with role="tab",
// aria-selected and aria-controls; panels are role="tabpanel" elements with matching ids.
// Left and right arrows move, Home and End jump, selection follows focus, roving tabindex.
// onSelect(tabEl, index) is called after each change. Returns { select(index) }.
export function wireTabs(root, { onSelect } = {}) {
  const list = root.matches("[role=tablist]") ? root : root.querySelector("[role=tablist]");
  if (!list) return { select() {} };
  const tabs = [...list.querySelectorAll("[role=tab]")];
  const panelOf = (tab) => document.getElementById(tab.getAttribute("aria-controls") || "") || null;
  const select = (index, focus = false) => {
    const target = tabs[(index + tabs.length) % tabs.length];
    if (!target) return;
    for (const tab of tabs) {
      const on = tab === target;
      tab.setAttribute("aria-selected", on ? "true" : "false");
      tab.tabIndex = on ? 0 : -1;
      const panel = panelOf(tab);
      if (panel) panel.hidden = !on;
    }
    if (focus) { target.focus(); target.scrollIntoView({ block: "nearest", inline: "nearest" }); }
    if (onSelect) onSelect(target, tabs.indexOf(target));
  };
  if (!list.dataset.wired) {
    list.dataset.wired = "1";
    list.addEventListener("click", (event) => {
      const tab = event.target.closest("[role=tab]");
      if (tab && list.contains(tab)) select(tabs.indexOf(tab));
    });
    list.addEventListener("keydown", (event) => {
      const at = tabs.indexOf(document.activeElement);
      if (at < 0) return;
      let next = -1;
      if (event.key === "ArrowRight") next = at + 1;
      else if (event.key === "ArrowLeft") next = at - 1;
      else if (event.key === "Home") next = 0;
      else if (event.key === "End") next = tabs.length - 1;
      if (next < 0 && event.key !== "ArrowLeft") return;
      event.preventDefault();
      select(next, true);
    });
  }
  return { select: (index) => select(index) };
}

// The text a visitor wants from a code panel: removed lines are skipped, the "+ " markers
// and screen-reader prefixes are dropped.
function panelText(panel) {
  const lines = [...panel.querySelectorAll(".l")];
  if (!lines.length) return panel.textContent || "";
  return lines.filter((line) => !line.classList.contains("del")).map((line) => {
    const copy = line.cloneNode(true);
    for (const extra of copy.querySelectorAll(".sr-only,[aria-hidden=true]")) extra.remove();
    return copy.textContent.replace(/\s+$/, "");
  }).join("\n").replace(/^\n+|\n+$/g, "");
}

// wireCode(root = document): makes every static ".code[data-tabs]" block inside root work
// (tabs and the "Copy" control). The landing page calls it once; codeBlock() calls it for
// the blocks it builds. Safe to call again.
export function wireCode(root = document) {
  const blocks = root.matches && root.matches(".code[data-tabs]") ? [root] : [...root.querySelectorAll(".code[data-tabs]")];
  for (const block of blocks) {
    if (block.dataset.wired) continue;
    block.dataset.wired = "1";
    wireTabs(block);
    const copy = block.querySelector(".code-copy");
    if (!copy) continue;
    copy.hidden = false;
    copy.addEventListener("click", async () => {
      const panel = [...block.querySelectorAll("[role=tabpanel]")].find((p) => !p.hidden) || block.querySelector("pre");
      copied(copy, panel ? await copyText(panelText(panel)) : false);
    });
  }
}

function codeLines(sample) {
  const lines = String(sample.code || "").replace(/\n+$/, "").split("\n");
  return lines.map((raw) => {
    if (sample.diff) {
      const signChar = raw[0] === "+" || raw[0] === "-" ? raw[0] : " ";
      const text = raw.slice(2);
      if (signChar === " ") return h("span", { class: "l" }, h("span", { class: "c", "aria-hidden": "true" }, "  "), text);
      return h("span", { class: `l ${signChar === "+" ? "add" : "del"}` },
        h("span", { class: "sr-only" }, signChar === "+" ? "added: " : "removed: "),
        h("span", { class: "c", "aria-hidden": "true" }, `${signChar} `), text);
    }
    const comment = /^\s*(#|\/\/)/.test(raw);
    return h("span", { class: "l" }, comment ? h("span", { class: "c" }, raw) : raw);
  });
}

// codeBlock(samples, { label = "Code sample", copyLabel = "Copy" }) -> <div class="code" data-tabs>
//   samples: [{ id, label, short, code, diff }]
//     short the start of the label that stays on phones ("Anthropic" of "Anthropic SDK"); the
//           rest is hidden at 640 px and below and the tab keeps the full name in aria-label.
//     code  the text, lines separated by "\n". Whole-line comments (# or //) are dimmed.
//     diff  true when every line starts with two characters: "+ " added, "- " removed, "  " kept.
//           "Copy" then gives the code after the change (added and kept lines, no markers).
// One sample still gets its label as a single tab. Dark in both themes; long lines scroll
// inside the block. "Copy" answers "Copied" in place.
export function codeBlock(samples, { label = "Code sample", copyLabel = "Copy" } = {}) {
  const list = Array.isArray(samples) ? samples.filter(Boolean) : [];
  const base = nextId("code");
  const tabs = h("div", { class: "code-tabs", role: "tablist", "aria-label": label });
  const block = h("div", { class: "code", dataset: { tabs: "" } }, tabs);
  list.forEach((sample, i) => {
    const key = `${base}-${String(sample.id || i).replace(/[^\w-]+/g, "")}`;
    const name = String(sample.label || sample.id || "Code");
    const short = sample.short && name.startsWith(sample.short) && name.length > sample.short.length ? String(sample.short) : "";
    tabs.append(h("button", {
      class: "code-tab", role: "tab", type: "button", id: `${key}-tab`, "aria-label": short ? name : null,
      "aria-selected": i === 0 ? "true" : "false", "aria-controls": `${key}-panel`, tabindex: i === 0 ? "0" : "-1",
    }, short ? [short, h("span", { class: "tab-more" }, name.slice(short.length))] : name));
    block.append(h("div", { role: "tabpanel", id: `${key}-panel`, "aria-labelledby": `${key}-tab`, hidden: i !== 0 },
      h("pre", { tabindex: "0" }, h("code", null, codeLines(sample)))));
  });
  tabs.append(h("button", { class: "code-tab code-copy", type: "button" }, copyLabel));
  wireCode(block);
  return block;
}

// codeLine(text, { copyLabel = "Copy", strong = false, ariaLabel }) -> <div class="code-line">
// One machine string on the code surface with its own copy control: a revealed key
// (strong: true sets it in mono 500), an environment line, a base URL.
export function codeLine(text, { copyLabel = "Copy", strong = false, ariaLabel } = {}) {
  const value = String(text ?? "");
  return h("div", { class: "code-line" },
    h("code", null, strong ? h("strong", null, value) : value),
    copyLabel ? copyButton(value, copyLabel, { ariaLabel }) : null);
}

// quickstartSamples(key, model) -> [{ id, label, code }] for curl, Python, Node.js and the
// Anthropic SDK: a first streaming request against this site's API base. OpenAI-style
// samples use the base URL with /v1; the Anthropic SDK takes it without.
export function quickstartSamples(key = "YOUR_API_KEY", model = "MODEL_ID") {
  const base = apiBase();
  return [
    {
      id: "curl", label: "curl",
      code: `curl ${base}/v1/chat/completions \\
  -H "Authorization: Bearer ${key}" \\
  -H "Content-Type: application/json" \\
  -d '{
    "model": "${model}",
    "stream": true,
    "messages": [{"role": "user", "content": "Hello"}]
  }'`,
    },
    {
      id: "python", label: "Python",
      code: `from openai import OpenAI

client = OpenAI(
    base_url="${base}/v1",
    api_key="${key}",
)

stream = client.chat.completions.create(
    model="${model}",
    messages=[{"role": "user", "content": "Hello"}],
    stream=True,
)
for chunk in stream:
    print(chunk.choices[0].delta.content or "", end="")`,
    },
    {
      id: "node", label: "Node.js",
      code: `import OpenAI from "openai";

const client = new OpenAI({
  baseURL: "${base}/v1",
  apiKey: "${key}",
});

const stream = await client.chat.completions.create({
  model: "${model}",
  messages: [{ role: "user", content: "Hello" }],
  stream: true,
});
for await (const chunk of stream) {
  process.stdout.write(chunk.choices[0]?.delta?.content ?? "");
}`,
    },
    {
      id: "anthropic", label: "Anthropic SDK", short: "Anthropic",
      code: `import anthropic

client = anthropic.Anthropic(
    base_url="${base}",
    api_key="${key}",
)

message = client.messages.create(
    model="${model}",
    max_tokens=1024,
    messages=[{"role": "user", "content": "Hello"}],
)
print(message.content[0].text)`,
    },
  ];
}

// diffSamples(key, model) -> [{ id, label, code, diff: true }] for Python, Node.js, curl and
// the Anthropic SDK: "keep your code, change two lines". Pass straight to codeBlock().
export function diffSamples(key = "sk-9f2c...a41d", model = "gpt-4o-mini") {
  const base = apiBase();
  const env = envKeyName();
  return [
    {
      id: "python", label: "Python", diff: true,
      code: [
        "  from openai import OpenAI",
        "  ",
        "  client = OpenAI(",
        '-     base_url="https://api.openai.com/v1",',
        `+     base_url="${base}/v1",`,
        '-     api_key="sk-proj-...",',
        `+     api_key="${key}",`,
        "  )",
      ].join("\n"),
    },
    {
      id: "node", label: "Node.js", diff: true,
      code: [
        '  import OpenAI from "openai";',
        "  ",
        "  const client = new OpenAI({",
        '-   baseURL: "https://api.openai.com/v1",',
        `+   baseURL: "${base}/v1",`,
        "-   apiKey: process.env.OPENAI_API_KEY,",
        `+   apiKey: process.env.${env},`,
        "  });",
      ].join("\n"),
    },
    {
      id: "curl", label: "curl", diff: true,
      code: [
        "- curl https://api.openai.com/v1/chat/completions \\",
        `+ curl ${base}/v1/chat/completions \\`,
        '-   -H "Authorization: Bearer $OPENAI_API_KEY" \\',
        `+   -H "Authorization: Bearer $${env}" \\`,
        '    -H "Content-Type: application/json" \\',
        `    -d '{"model": "${model}",`,
        '         "messages": [{"role": "user", "content": "Hello"}]}\'',
      ].join("\n"),
    },
    {
      id: "anthropic", label: "Anthropic SDK", short: "Anthropic", diff: true,
      code: [
        "  import anthropic",
        "  ",
        "  client = anthropic.Anthropic(",
        `+     base_url="${base}",`,
        '-     api_key="sk-ant-...",',
        `+     api_key="${key}",`,
        "  )",
      ].join("\n"),
    },
  ];
}

// The text copied by "Copy setup prompt" on the landing page.
export function setupPrompt() {
  const base = apiBase();
  return `Use ${config.brand.name} as the API for this project. It follows the OpenAI API format. `
    + `Set the base URL to ${base}/v1 and read the API key from the environment variable ${envKeyName()}. `
    + `For the Anthropic SDK, set the base URL to ${base} instead. Change nothing else, and keep streaming as it is. `
    + "If a request returns 401, the key is mistyped, paused, expired or has reached its spend cap: tell me and do not retry.";
}

// ---- pricing --------------------------------------------------------------------

// priceRows(pricing, group = "default") -> one row per model the group may use, A to Z:
//   { name, vendor, perRequest: false, input, output, cached,          USD per 1M tokens (cached may be undefined)
//     cacheWrite,                                                      USD per 1M tokens written to the prompt cache
//                                                                      (5-minute cache; undefined when not priced)
//     inputText, outputText, cachedText, cacheWriteText }              the same in the display currency ("Rp 48.900")
//   { name, vendor, perRequest: true, perCall, perCallText }           USD per request, and "Rp 652"
// pricing is the body of GET /api/pricing. A model ratio of 1 equals 2 USD per 1M input
// tokens. vendor is the provider's name when the gateway gives one, else "".
// Use the *Text fields for display and the USD numbers for arithmetic (estimates, receipts).
export function priceRows(pricing, group = "default") {
  const groupRatio = Number(pricing?.group_ratio?.[group] ?? 1) || 1;
  const vendors = new Map((Array.isArray(pricing?.vendors) ? pricing.vendors : []).map((v) => [v.id, String(v.name || "")]));
  return (Array.isArray(pricing?.data) ? pricing.data : [])
    .filter((m) => m && m.model_name)
    .filter((m) => !Array.isArray(m.enable_groups) || m.enable_groups.length === 0 || m.enable_groups.includes(group))
    .map((m) => {
      const vendor = vendors.get(m.vendor_id) || String(m.owner_by || "");
      if (m.quota_type === 1) {
        const perCall = (Number(m.model_price) || 0) * groupRatio;
        return { name: m.model_name, vendor, perRequest: true, perCall, perCallText: money(perCall, { price: true }) };
      }
      const input = (Number(m.model_ratio) || 0) * 2 * groupRatio;
      const output = input * (Number(m.completion_ratio) || 1);
      const hasCached = m.cache_ratio !== undefined && m.cache_ratio !== null && Number(m.cache_ratio) >= 0;
      const cached = hasCached ? input * Number(m.cache_ratio) : undefined;
      const hasWrite = m.create_cache_ratio !== undefined && m.create_cache_ratio !== null && Number(m.create_cache_ratio) > 0;
      const cacheWrite = hasWrite ? input * Number(m.create_cache_ratio) : undefined;
      return {
        name: m.model_name, vendor, perRequest: false, input, output, cached, cacheWrite,
        inputText: money(input, { price: true }),
        outputText: money(output, { price: true }),
        cachedText: cached === undefined ? "" : money(cached, { price: true }),
        cacheWriteText: cacheWrite === undefined ? "" : money(cacheWrite, { price: true }),
      };
    })
    .sort((a, b) => a.name.localeCompare(b.name));
}

// priceGroups(rows) -> [{ vendor, rows }] in A-to-Z vendor order when at least one row has a
// vendor (rows without one come last under ""); otherwise null: list the rows A to Z.
export function priceGroups(rows) {
  if (!rows.some((r) => r.vendor)) return null;
  const groups = new Map();
  for (const row of rows) {
    if (!groups.has(row.vendor)) groups.set(row.vendor, []);
    groups.get(row.vendor).push(row);
  }
  return [...groups.entries()]
    .sort(([a], [b]) => (a === "" ? 1 : b === "" ? -1 : a.localeCompare(b)))
    .map(([vendor, list]) => ({ vendor, rows: list }));
}
