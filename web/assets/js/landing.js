import { applyBrand, apiBase, codeBlock, config, h, icon, perMillion, priceRows, quickstartSamples } from "/assets/js/site.js";

applyBrand();
document.title = document.title.replace(/BlanceAI/g, config.brand.name);

// ---- copy overrides from config.js ---------------------------------------
for (const el of document.querySelectorAll("[data-cfg]")) {
  const value = config.landing[el.dataset.cfg];
  if (typeof value === "string" && value.trim()) el.textContent = value;
}

for (const el of document.querySelectorAll("[data-icon]")) el.replaceChildren(icon(el.dataset.icon, 20));

// ---- links -----------------------------------------------------------------
const contactHref = config.links.salesUrl
  || (config.links.supportEmail ? `mailto:${config.links.supportEmail}` : "");
for (const el of document.querySelectorAll("[data-contact]")) {
  if (contactHref) el.setAttribute("href", contactHref);
  else el.hidden = true;
}
for (const el of document.querySelectorAll("[data-link]")) {
  const key = el.dataset.link === "status" ? "statusUrl" : el.dataset.link;
  const href = config.links[key];
  if (href) { el.setAttribute("href", href); el.hidden = false; } else if (key === "statusUrl") el.hidden = true;
}
if (!config.features.signup) {
  for (const el of document.querySelectorAll("[data-signup]")) {
    el.setAttribute("href", "/console/#/login");
    el.textContent = "Open the console";
  }
}

// ---- code samples ----------------------------------------------------------
const samples = quickstartSamples();
document.getElementById("hero-code").replaceChildren(codeBlock(samples.slice(0, 3), { label: "Request example" }));
document.getElementById("quickstart-code").replaceChildren(codeBlock(samples, { label: "Quickstart code" }));

// ---- FAQ override ----------------------------------------------------------
if (Array.isArray(config.landing.faq) && config.landing.faq.length) {
  document.getElementById("faq-list").replaceChildren(
    ...config.landing.faq.map((item) => h("details", null, h("summary", null, item.q), h("p", null, item.a))),
  );
}

// ---- live pricing ----------------------------------------------------------
const tbody = document.querySelector("#price-table tbody");
const search = document.getElementById("price-search");
const count = document.getElementById("price-count");
let rows = [];

function renderPrices() {
  const q = search.value.trim().toLowerCase();
  const shown = rows.filter((r) => !q || r.name.toLowerCase().includes(q));
  count.textContent = rows.length ? `${shown.length} of ${rows.length} models` : "";
  if (!shown.length) {
    tbody.replaceChildren(h("tr", null, h("td", { colspan: "3", class: "table-empty" },
      rows.length ? "No model matches that search." : "Prices are shown in the console after you sign in.")));
    return;
  }
  tbody.replaceChildren(...shown.map((r) => h("tr", null,
    h("td", null, r.name),
    r.perCall !== undefined
      ? h("td", { class: "r", colspan: "2" }, `${perMillion(r.perCall)} per request`)
      : [h("td", { class: "r" }, perMillion(r.input)), h("td", { class: "r" }, perMillion(r.output))],
  )));
}

search.addEventListener("input", renderPrices);

fetch("/api/pricing", { headers: { Accept: "application/json" } })
  .then((res) => (res.ok ? res.json() : Promise.reject(new Error(String(res.status)))))
  .then((body) => { rows = body && body.success ? priceRows(body) : []; })
  .catch(() => { rows = []; })
  .finally(renderPrices);

// Keep the sample base URL in static fallbacks in sync with config.
for (const el of document.querySelectorAll("[data-api-base]")) el.textContent = apiBase();
