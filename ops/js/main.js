// Operator console entry point: session bootstrap, hash router and the shell (sidebar,
// top bar with the "Operator" marker and host name, phone tab bar and "More" sheet).
//
// The router follows the customer console's (web/console/js/main.js): routes are
// "#/<route>?<query>", the query belongs to the page, "dialog" names the open dialog so Back
// closes it. Pages are views that return one element.
import { applyBrand, brand, config, h, themeButton, themeControl } from "/assets/js/site.js";
import {
  closeAllDialogs, dialog, dialogsSettled, errorBox, isSessionError, message, openDialogName, pageHead, setFlash,
  skeleton, withMenu,
} from "/shared/ui.js";
import * as api from "./api.js";
import { applyBillingRate, initCurrency } from "./common.js";
import { authView } from "./views/auth.js";
import { overviewView } from "./views/overview.js";
import { paymentsView } from "./views/payments.js";
import { customersView } from "./views/customers.js";
import { codesView } from "./views/codes.js";
import { providersView } from "./views/providers.js";
import { pricesView } from "./views/prices.js";
import { usageView } from "./views/usage.js";
import { settingsView } from "./views/settings.js";

initCurrency();

const AUTH_ROUTES = new Set(["login"]);

// group: the sidebar group. tab: the label in the phone tab bar (four fit, plus "More").
const PAGES = [
  { route: "", label: "Overview", group: "Business", tab: "Overview", view: overviewView },
  { route: "payments", label: "Payments", group: "Business", tab: "Payments", view: paymentsView },
  { route: "customers", label: "Customers", group: "Business", tab: "Customers", view: customersView },
  { route: "codes", label: "Top-up codes", group: "Business", view: codesView },
  { route: "providers", label: "Providers", group: "Service", tab: "Providers", view: providersView },
  { route: "prices", label: "Models and prices", group: "Service", view: pricesView },
  { route: "usage", label: "Usage", group: "Service", view: usageView },
  { route: "settings", label: "Settings and health", group: "System", view: settingsView },
];
const GROUPS = ["Business", "Service", "System"];

const app = document.getElementById("app");
let shell = null;
let wantedRoute = "";
let rendered = { route: null, key: "", onQuery: null };
let renderSeq = 0;
let booted = false;

function parseHash() {
  const raw = location.hash.replace(/^#\/?/, "");
  const at = raw.indexOf("?");
  return {
    route: (at < 0 ? raw : raw.slice(0, at)).replace(/\/+$/, ""),
    query: new URLSearchParams(at < 0 ? "" : raw.slice(at + 1)),
  };
}
function hashFor(route, query) {
  const qs = query ? query.toString() : "";
  return `#/${route}${qs ? `?${qs}` : ""}`;
}

export async function navigate(target = "", { replace = false } = {}) {
  await dialogsSettled();
  const hash = `#/${target}`;
  if (location.hash === hash) { render(true); return; }
  if (replace) { history.replaceState(null, "", `${location.pathname}${location.search}${hash}`); render(); } else location.hash = hash;
}

// The billing service's rate is the one customers pay; it is read once per sign-in. When
// the service does not answer, the website's rate from /config.js stays in use.
let billingStatus = null;
export function lastBillingStatus() { return billingStatus; }
async function loadRate() {
  try {
    billingStatus = await Promise.race([
      api.billingStatus(),
      new Promise((_, reject) => { setTimeout(() => reject(new Error("timeout")), 4000); }),
    ]);
    applyBillingRate(billingStatus?.rate);
  } catch {
    billingStatus = null;
  }
}

// ---- the shell ------------------------------------------------------------------------------

function envMarker(cls) {
  return h("p", { class: `ops-env${cls ? ` ${cls}` : ""}` },
    h("strong", null, "Operator"), h("span", { class: "mono" }, location.host));
}

function buildShell() {
  const main = h("main", { class: "main", id: "main", tabindex: "-1" });
  const current = [];

  const groups = GROUPS.map((group, i) => {
    const pages = PAGES.filter((page) => page.group === group);
    const id = `side-g${i}`;
    return h("div", { class: "side-group" },
      h("p", { class: "side-label", id }, group),
      h("ul", { "aria-labelledby": id }, pages.map((page) => {
        const link = h("a", { class: "side-link", href: hashFor(page.route) }, page.label);
        current.push({ route: page.route, el: link });
        return h("li", null, link);
      })));
  });
  const side = h("aside", { class: "side" }, h("div", { class: "side-in" },
    brand("#/", { class: "side-brand" }),
    h("nav", { class: "side-nav", "aria-label": "Operator console" }, groups),
    h("div", { class: "side-foot" },
      h("a", { class: "side-link", href: `${location.protocol}//${location.hostname}/`, target: "_blank", rel: "noopener" }, "Built-in dashboard"),
      h("button", { class: "side-link", type: "button", onclick: signOut }, "Sign out"))));

  const initial = h("i", { "aria-hidden": "true" }, "");
  const userName = h("span", null, "");
  const who = h("button", { class: "who", type: "button", "aria-label": "Account" }, initial, userName);
  const theme = themeButton();
  theme.classList.add("top-theme");
  const top = h("header", { class: "top" },
    brand("#/", { name: false, class: "top-brand" }),
    envMarker(),
    h("div", { class: "top-end" }, theme,
      withMenu(who, { label: "Account", items: [{ label: "Settings and health", href: "#/settings" }, { label: "Sign out", onSelect: signOut }] })));

  const tabs = PAGES.filter((page) => page.tab).map((page) => {
    const link = h("a", { href: hashFor(page.route) }, h("span", null, page.tab));
    current.push({ route: page.route, el: link });
    return link;
  });
  const morePages = PAGES.filter((page) => !page.tab);
  const more = h("button", { type: "button", "aria-haspopup": "dialog", onclick: openMore }, h("span", null, "More"));
  const tabbar = h("nav", { class: "tabbar", "aria-label": "Operator console" }, tabs, more);

  const root = h("div", { class: "shell ops-shell" }, side,
    h("div", { class: "body" }, top, h("div", { class: "content" }, main), tabbar));

  function openMore() {
    const here = parseHash().route;
    const ctl = dialog({
      name: "more", title: "More", cancelLabel: null, class: "more-sheet",
      body: [
        h("nav", { class: "more-list", "aria-label": "More pages" },
          morePages.map((page) => h("a", { class: "more-link", href: hashFor(page.route), "aria-current": page.route === here ? "page" : null }, page.label)),
          h("a", { class: "more-link", href: `${location.protocol}//${location.hostname}/`, target: "_blank", rel: "noopener" }, "Built-in dashboard")),
        h("div", { class: "more-theme" }, h("span", { class: "field-label", id: "more-theme" }, "Theme"), themeControl({ class: "seg-block" })),
        h("button", { class: "btn btn-block", type: "button", onclick: async () => { await ctl.close("cancel"); signOut(); } }, "Sign out"),
      ],
    });
  }

  function update() {
    const user = api.currentUser();
    if (!user) return;
    const name = user.display_name || user.username || "";
    userName.textContent = name;
    initial.textContent = name.slice(0, 1).toUpperCase();
    who.setAttribute("aria-label", name ? `Account: ${name}` : "Account");
  }

  return {
    root, main, update,
    setActive(route) {
      for (const item of current) {
        if (item.route === route) item.el.setAttribute("aria-current", "page"); else item.el.removeAttribute("aria-current");
      }
      if (morePages.some((page) => page.route === route)) more.setAttribute("aria-current", "page"); else more.removeAttribute("aria-current");
    },
  };
}

function dropShell() {
  shell = null;
  rendered = { route: null, key: "", onQuery: null };
  renderSeq += 1;
}

async function signOut() {
  try {
    await api.logout();
  } catch {
    const note = message("You are still signed in. Check the connection and sign out again.", { kind: "error" });
    if (note) note.focus();
    return;
  }
  closeAllDialogs();
  billingStatus = null;
  dropShell();
  navigate("login");
}

// ---- router -------------------------------------------------------------------------------------

const wait = (ms) => new Promise((resolve) => { setTimeout(resolve, ms); });

async function render(force = false) {
  const { route, query } = parseHash();
  if (query.has("dialog") && openDialogName() !== query.get("dialog")) {
    query.delete("dialog");
    history.replaceState(null, "", `${location.pathname}${location.search}${hashFor(route, query)}`);
  }
  const clean = new URLSearchParams(query);
  clean.delete("dialog");
  const key = clean.toString();

  if (AUTH_ROUTES.has(route)) {
    if (api.currentUser()) { navigate("", { replace: true }); return; }
    closeAllDialogs();
    dropShell();
    document.title = `Sign in · Operator · ${config.brand.name}`;
    app.replaceChildren(authView({ onSignedIn, envMarker }));
    const first = app.querySelector("[autofocus]");
    if (first) first.focus();
    window.scrollTo(0, 0);
    return;
  }

  if (!api.currentUser()) {
    wantedRoute = `${route}${key ? `?${key}` : ""}`;
    navigate("login", { replace: true });
    return;
  }

  const page = PAGES.find((p) => p.route === route);
  if (!page) { navigate("", { replace: true }); return; }

  if (!force && shell && rendered.route === route) {
    if (rendered.key === key) return;
    if (rendered.onQuery) { rendered.key = key; rendered.onQuery(clean); return; }
  }

  const firstPaint = !shell;
  if (!shell) {
    shell = buildShell();
    app.replaceChildren(shell.root);
  }
  const routeChanged = rendered.route !== route;
  renderSeq += 1;
  const seq = renderSeq;
  const mine = { route, key, onQuery: null };
  rendered = mine;
  shell.update();
  shell.setActive(page.route);
  document.title = `${page.label} · Operator · ${config.brand.name}`;

  const mount = shell.main;
  const live = () => seq === renderSeq && shell;
  const holder = h("div", { class: "page" }, pageHead(page.label));
  mount.replaceChildren(holder);
  if (routeChanged || force) window.scrollTo(0, 0);
  let shownAt = 0;
  const timer = setTimeout(() => {
    if (!live()) return;
    if (!holder.isConnected) mount.replaceChildren(holder);
    holder.append(skeleton("page"));
    shownAt = Date.now();
  }, 200);

  const ctx = {
    route, query: clean, navigate, user: api.currentUser(), billing: () => billingStatus,
    reloadRate: loadRate,
    setQuery(params, { push = false } = {}) {
      if (rendered !== mine) return;
      const next = new URLSearchParams(mine.key);
      for (const [name, value] of Object.entries(params)) {
        if (value === null || value === undefined || value === "") next.delete(name); else next.set(name, String(value));
      }
      if (next.toString() === mine.key) return;
      mine.key = next.toString();
      const url = `${location.pathname}${location.search}${hashFor(route, next)}`;
      if (push) history.pushState(null, "", url); else history.replaceState(null, "", url);
    },
    onQuery(fn) { mine.onQuery = fn; },
  };

  try {
    const view = await page.view(ctx);
    if (shownAt) await wait(Math.max(0, 400 - (Date.now() - shownAt)));
    if (!live()) return;
    mount.replaceChildren(view);
  } catch (err) {
    if (!live() || isSessionError(err)) return;
    if (!(err && (err.status !== undefined || err.code !== undefined || err.friendly))) console.error(err);
    mount.replaceChildren(h("div", { class: "page" }, pageHead(page.label), errorBox(err, () => render(true))));
  } finally {
    clearTimeout(timer);
  }
  if (routeChanged && !firstPaint) {
    const heading = mount.querySelector("h1");
    if (heading && !document.querySelector("dialog[open]")) heading.focus({ preventScroll: true });
  }
}

async function onSignedIn() {
  await loadRate();
  const target = AUTH_ROUTES.has(wantedRoute.split("?")[0]) ? "" : wantedRoute;
  wantedRoute = "";
  navigate(target, { replace: true });
}

api.setSessionLostHandler(() => {
  const { route, query } = parseHash();
  if (AUTH_ROUTES.has(route) || !booted || !shell) return;
  query.delete("dialog");
  closeAllDialogs();
  dropShell();
  wantedRoute = `${route}${query.toString() ? `?${query}` : ""}`;
  setFlash({ text: "Your session has ended. Sign in again." });
  navigate("login", { replace: true });
});

async function start() {
  const timer = setTimeout(() => app.replaceChildren(h("div", { class: "boot" }, skeleton("page"))), 200);
  try {
    await api.loadStatus();
    if (await api.refresh()) await loadRate();
  } catch (err) {
    app.replaceChildren(h("main", { class: "boot boot-error", id: "main", tabindex: "-1" },
      envMarker(), errorBox(err, start, "The console could not reach the server. Try again.")));
    return;
  } finally {
    clearTimeout(timer);
  }
  if (!booted) {
    booted = true;
    window.addEventListener("hashchange", () => render());
  }
  if (!location.hash) history.replaceState(null, "", `${location.pathname}${location.search}#/`);
  render();
}

function boot() {
  applyBrand();
  const skip = document.querySelector("[data-skip]");
  if (skip) {
    skip.addEventListener("click", (event) => {
      event.preventDefault();
      const main = document.getElementById("main");
      const target = main && (main.querySelector("h1[tabindex]") || main);
      if (target) { target.focus(); target.scrollIntoView({ block: "nearest" }); }
    });
  }
  start();
}

boot();
