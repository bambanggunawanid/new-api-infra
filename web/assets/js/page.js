// Wiring shared by every static page: the landing page, terms, privacy and 404.
// The pages are complete without this file; it applies /config.js to them.
//
// Hooks in the HTML (besides the ones applyBrand() in site.js fills: data-brand,
// data-brand-name, data-year, data-api-base, data-env-key, data-support-email,
// data-contact, data-theme-toggle):
//   [data-link="terms|privacy|status"]  href from config.links; "Status" shows only when set
//   [data-signup]                       a sign-up link; becomes "Sign in" when sign-up is off
//   [data-needs="feature"]              removed when config.features[feature] is false
//   [data-needs-support]                removed when there is no support address
//   [data-cur-name]                     the display currency in words ("rupiah")
//   [data-ex="150000"]                  an example amount, written in rupiah (see the end of this file)
import { applyBrand, config, moneyDisplay } from "/assets/js/site.js";

applyBrand();
document.title = document.title.replace(/BlanceAI/g, config.brand.name);

// ---- links -----------------------------------------------------------------------
for (const el of document.querySelectorAll("[data-link]")) {
  const key = el.dataset.link === "status" ? "statusUrl" : el.dataset.link;
  const href = config.links[key];
  if (href) { el.setAttribute("href", href); el.hidden = false; } else if (key === "statusUrl") el.hidden = true;
}

// Without a support address the default one written in the HTML must not be shown.
if (!config.links.supportEmail) {
  for (const el of document.querySelectorAll("[data-support-email]")) (el.closest("[data-needs-support]") || el).remove();
}

// ---- features --------------------------------------------------------------------
// config.features.signup only hides the sign-up links; the gateway decides whether
// registration really works.
if (!config.features.signup) {
  for (const el of document.querySelectorAll("[data-signup]")) {
    el.setAttribute("href", "/console/#/login");
    el.textContent = "Sign in";
  }
  // the nav would otherwise offer "Sign in" twice
  for (const el of document.querySelectorAll(".nav-signin")) el.remove();
}
for (const el of document.querySelectorAll("[data-needs]")) {
  if (config.features[el.dataset.needs] === false) el.remove();
}

// ---- currency in words -----------------------------------------------------------
// The pages are written for the shipped setting (rupiah). With another display currency
// the words follow it, so the text never names a currency the amounts are not in.
const CURRENCY_WORDS = { IDR: "rupiah", USD: "US dollars" };
const currencyName = CURRENCY_WORDS[config.currency.code] || config.currency.code;
for (const el of document.querySelectorAll("[data-cur-name]")) el.textContent = currencyName;

// ---- example amounts in another currency -----------------------------------------
// Example amounts are written in rupiah in the HTML ("Rp 150.000") and marked with
// data-ex="150000". When the site shows another currency they are restated in it, so the
// page never mixes two currencies. They are scaled by the default key cap of config.js:
// the examples are written around a default cap of Rp 100.000, so with a default cap of
// $5 the example key's Rp 150.000 cap reads $7.50, the same example the console's sign-in
// page shows. Nothing changes with the shipped rupiah setting.
export const EXAMPLES_AS_WRITTEN = config.currency.code === "IDR";
export function exampleAmount(rupiah) {
  const per = config.currency.decimals === 0 ? 1 : 100;             // cents in a dollar; 1 for whole currencies
  const exact = ((Number(rupiah) || 0) * config.console.defaultKeyCap * per) / 100000;
  const floor = Math.floor(exact);
  // An exact half goes to the even neighbour, so two examples that add up in rupiah (what a
  // key has spent and what it has left) still add up to its cap after rounding.
  const units = Math.abs(exact - floor - 0.5) < 1e-9 ? floor + (floor % 2) : Math.round(exact);
  return units / per;
}
if (!EXAMPLES_AS_WRITTEN) {
  for (const el of document.querySelectorAll("[data-ex]")) el.textContent = moneyDisplay(exampleAmount(el.dataset.ex));
}
