// Console entry point: session bootstrap, hash router and the app shell
// (sidebar, top bar with the balance, banner slot, phone tab bar and "More" sheet).
//
// Routes are "#/<route>?<query>". The query belongs to the page (filters, period, the
// open request); the one reserved parameter is "dialog", which names the open dialog so
// the Back button closes it (ui.js). How a page plugs in is described in console-shell.md.
import { applyBrand, brand, config, h, money, plural, themeButton, themeControl } from "/assets/js/site.js";
import * as api from "./api.js";
import * as store from "./store.js";
import * as pay from "./pay.js";
import {
  banner, closeAllDialogs, dialog, dialogsSettled, errorBox, isSessionError, message, openDialogName, pageHead, quotaToUsd,
  setFlash, skeleton, withMenu,
} from "./ui.js";
import { authView } from "./views/auth.js";
import { overviewView } from "./views/overview.js";
import { keysView } from "./views/keys.js";
import { usageView } from "./views/usage.js";
import { billingView } from "./views/billing.js";
import { modelsView } from "./views/models.js";
import { playgroundView } from "./views/playground.js";
import { quickstartView } from "./views/quickstart.js";
import { settingsView } from "./views/settings.js";

const AUTH_ROUTES = new Set(["login", "register", "forgot", "reset"]);

// group: the sidebar group. tab: the label in the phone tab bar; pages without one are
// listed in the "More" sheet.
const PAGES = [
  { route: "", label: "Overview", group: "Operate", tab: "Overview", view: overviewView },
  { route: "keys", label: "API keys", group: "Operate", tab: "Keys", view: keysView },
  { route: "usage", label: "Usage", group: "Operate", tab: "Usage", view: usageView },
  { route: "quickstart", label: "Quickstart", group: "Build", view: quickstartView },
  { route: "playground", label: "Playground", group: "Build", view: playgroundView, feature: "playground" },
  { route: "models", label: "Models and pricing", group: "Build", view: modelsView },
  { route: "billing", label: "Billing", group: "Account", tab: "Billing", view: billingView },
  { route: "settings", label: "Settings", group: "Account", view: settingsView },
].filter((page) => !page.feature || config.features[page.feature]);
const GROUPS = ["Operate", "Build", "Account"];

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

// navigate("keys"), navigate("usage?days=7&model=gpt-4o-mini"), navigate("", { replace: true })
export async function navigate(target = "", { replace = false } = {}) {
  await dialogsSettled();
  const hash = `#/${target}`;
  if (location.hash === hash) { render(true); return; }
  if (replace) { history.replaceState(null, "", `${location.pathname}${location.search}${hash}`); render(); } else location.hash = hash;
}

// Re-reads the signed-in user and refreshes the balance in the top bar.
export async function refreshUser() {
  const user = await api.loadSelf();
  if (shell) shell.update();
  return user;
}

// ---- the shell --------------------------------------------------------------------

function buildShell() {
  const main = h("main", { class: "main", id: "main", tabindex: "-1" });
  const current = [];          // { route, el } for every link that can be "the current page"

  // sidebar: text only, three groups
  const keyCount = h("span", { class: "count is-stop num", hidden: true });
  const groups = GROUPS.map((group, i) => {
    const pages = PAGES.filter((page) => page.group === group);
    if (!pages.length) return null;
    const id = `side-g${i}`;
    return h("div", { class: "side-group" },
      h("p", { class: "side-label", id }, group),
      h("ul", { "aria-labelledby": id }, pages.map((page) => {
        const link = h("a", { class: "side-link", href: hashFor(page.route) }, page.label, page.route === "keys" ? [" ", keyCount] : null);
        current.push({ route: page.route, el: link });
        return h("li", null, link);
      })));
  });
  const side = h("aside", { class: "side" }, h("div", { class: "side-in" },
    brand("/", { class: "side-brand" }),
    h("nav", { class: "side-nav", "aria-label": "Console" }, groups),
    h("div", { class: "side-foot" },
      h("a", { class: "side-link", href: "/docs/" }, "Docs"),
      config.links.supportEmail ? h("a", { class: "side-link", href: `mailto:${config.links.supportEmail}` }, "Support") : null,
      h("button", { class: "side-link", type: "button", onclick: signOut }, "Sign out"))));

  // top bar: the balance is always visible and links to Billing
  const balance = h("b", { class: "num" }, "");
  const balanceLink = h("a", { class: "top-bal", href: "#/billing" }, h("span", null, "Balance"), " ", balance);
  const initial = h("i", { "aria-hidden": "true" }, "");
  const userName = h("span", null, "");
  const who = h("button", { class: "who", type: "button", "aria-label": "Account" }, initial, userName);
  const theme = themeButton();
  theme.classList.add("top-theme");
  const top = h("header", { class: "top" },
    brand("#/", { name: false, class: "top-brand" }),
    h("div", { class: "top-end" }, balanceLink, theme,
      withMenu(who, { label: "Account", items: [{ label: "Settings", href: "#/settings" }, { label: "Sign out", onSelect: signOut }] })));

  // phone tab bar: text only, five cells
  const stopDot = h("span", { class: "tab-stop", hidden: true }, h("span", { class: "sr-only" }, ""));
  const tabs = PAGES.filter((page) => page.tab).map((page) => {
    const link = h("a", { href: hashFor(page.route) }, h("span", null, page.tab), page.route === "keys" ? stopDot : null);
    current.push({ route: page.route, el: link });
    return link;
  });
  const morePages = PAGES.filter((page) => !page.tab);
  const more = h("button", { type: "button", "aria-haspopup": "dialog", onclick: openMore }, h("span", null, "More"));
  const tabbar = h("nav", { class: "tabbar", "aria-label": "Console" }, tabs, more);

  const bannerSlot = h("div", { class: "banner-slot" });
  const root = h("div", { class: "shell" }, side,
    h("div", { class: "body" }, top, h("div", { class: "content" }, bannerSlot, main), tabbar));

  function openMore() {
    const here = parseHash().route;
    const ctl = dialog({
      name: "more", title: "More", cancelLabel: null, class: "more-sheet",
      body: [
        h("nav", { class: "more-list", "aria-label": "More pages" },
          morePages.map((page) => h("a", { class: "more-link", href: hashFor(page.route), "aria-current": page.route === here ? "page" : null }, page.label)),
          h("a", { class: "more-link", href: "/docs/" }, "Docs"),
          config.links.supportEmail ? h("a", { class: "more-link", href: `mailto:${config.links.supportEmail}` }, "Support") : null),
        h("div", { class: "more-theme" }, h("span", { class: "field-label", id: "more-theme" }, "Theme"), themeControl({ class: "seg-block" })),
        h("button", { class: "btn btn-block", type: "button", onclick: async () => { await ctl.close("cancel"); signOut(); } }, "Sign out"),
      ],
    });
  }

  let bannerKey = "";
  function update() {
    const user = api.currentUser();
    if (!user) return;
    const usd = quotaToUsd(user.quota);
    const way = store.runway(usd);
    balance.textContent = money(usd);
    balanceLink.classList.toggle("is-near", way.state === "low");
    balanceLink.classList.toggle("is-stop", way.state === "empty");
    const name = user.display_name || user.username || "";
    userName.textContent = name;
    initial.textContent = name.slice(0, 1).toUpperCase();
    who.setAttribute("aria-label", name ? `Account: ${name}` : "Account");

    const stopped = store.stoppedCount();
    keyCount.hidden = !stopped;
    keyCount.textContent = stopped ? `${stopped} stopped` : "";
    stopDot.hidden = !stopped;
    stopDot.firstChild.textContent = stopped ? `${stopped} stopped` : "";

    // the two account banners (spec 8.12); rebuilt only when their text changes
    let next = null;
    let key = "";
    const action = { label: pay.buyLabel(), href: "#/billing" };
    if (way.state === "empty") {
      key = `empty-${action.label}`;
      next = () => banner("stop", ["Your balance is empty.", "Requests are refused until you add credit."], action);
    } else if (way.state === "low") {
      key = `low-${way.days}-${action.label}`;
      const lead = way.days < 1 ? "Less than a day of credit left" : `About ${plural(way.days, "day")} of credit left`;
      next = () => banner("near", [lead, "at this week's pace."], action);
    }
    if (key !== bannerKey) {
      bannerKey = key;
      bannerSlot.replaceChildren(...(next ? [next()] : []));
    }
  }

  const unsubscribe = store.subscribe(update);
  // the banners' button follows whether credit can be bought online
  const unsubscribePay = pay.subscribe(update);
  return {
    root, main, update,
    destroy() { unsubscribe(); unsubscribePay(); },
    setActive(route) {
      for (const item of current) {
        if (item.route === route) item.el.setAttribute("aria-current", "page"); else item.el.removeAttribute("aria-current");
      }
      if (morePages.some((page) => page.route === route)) more.setAttribute("aria-current", "page"); else more.removeAttribute("aria-current");
    },
  };
}

function dropShell() {
  if (shell) shell.destroy();
  shell = null;
  rendered = { route: null, key: "", onQuery: null };
  renderSeq += 1;
}

async function signOut() {
  try {
    await api.logout();
  } catch {
    // The gateway did not confirm: the browser would still be signed in after a reload.
    const note = message("You are still signed in. Check your connection and sign out again.", { kind: "error" });
    if (note) note.focus();
    return;
  }
  closeAllDialogs();
  store.reset();
  dropShell();
  navigate("login");
}

// ---- router -------------------------------------------------------------------------

const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

async function render(force = false) {
  const { route, query } = parseHash();
  // "dialog" names an open dialog. After a reload or a step forward there is none: drop it.
  if (query.has("dialog") && openDialogName() !== query.get("dialog")) {
    query.delete("dialog");
    history.replaceState(null, "", `${location.pathname}${location.search}${hashFor(route, query)}`);
  }
  const clean = new URLSearchParams(query);
  clean.delete("dialog");
  const key = clean.toString();
  // The e-mailed reset link carries ?email=&token= before the hash. Away from the reset
  // page they are taken out of the address, so the token does not stay in every console URL.
  if (route !== "reset" && location.search) {
    const search = new URLSearchParams(location.search);
    if (search.has("token") || search.has("email")) {
      search.delete("token");
      search.delete("email");
      const rest = search.toString();
      history.replaceState(null, "", `${location.pathname}${rest ? `?${rest}` : ""}${location.hash}`);
    }
  }

  if (AUTH_ROUTES.has(route)) {
    if (api.currentUser() && route !== "reset") { navigate("", { replace: true }); return; }
    closeAllDialogs();
    dropShell();
    app.replaceChildren(authView(route, { navigate, onSignedIn, query: clean }));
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
    if (rendered.key === key) return;                       // only the dialog parameter changed
    if (rendered.onQuery) { rendered.key = key; rendered.onQuery(clean); return; }
  }

  const firstPaint = !shell;
  if (!shell) {
    shell = buildShell();
    app.replaceChildren(shell.root);
    store.loadKeys().catch(() => {});
    store.loadSpend().catch(() => {});
  }
  const routeChanged = rendered.route !== route;
  renderSeq += 1;
  const seq = renderSeq;
  const mine = { route, key, onQuery: null };
  rendered = mine;
  shell.update();
  shell.setActive(page.route);
  document.title = `${page.label} · ${config.brand.name}`;

  const mount = shell.main;
  const live = () => seq === renderSeq && shell;
  // Loading: the title at once, nothing else for 200 ms, then a skeleton held for 400 ms.
  const holder = h("div", { class: "page" }, pageHead(page.label));
  if (routeChanged || force) { mount.replaceChildren(holder); window.scrollTo(0, 0); }
  let shownAt = 0;
  const timer = setTimeout(() => {
    if (!live()) return;
    if (!holder.isConnected) mount.replaceChildren(holder);
    holder.append(skeleton("page"));
    shownAt = Date.now();
  }, 200);

  const ctx = {
    route, query: clean, navigate, refreshUser, user: api.currentUser(),
    // setQuery({ days: 30, p: null }) merges into the hash query without re-rendering the
    // page. { push: true } adds a history step, so Back returns to the previous filters
    // (the page is told through onQuery).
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
    // onQuery((query) => {}) : called instead of a full re-render when the hash query of
    // this route changes (Back, Forward, a link to the same page with other filters).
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
  if (routeChanged) window.scrollTo(0, 0);
  // After a route change focus moves to the page heading (not on the very first paint).
  if (routeChanged && !firstPaint) {
    const heading = mount.querySelector("h1");
    if (heading && !document.querySelector("dialog[open]")) heading.focus({ preventScroll: true });
  }
}

function onSignedIn() {
  const target = AUTH_ROUTES.has(wantedRoute.split("?")[0]) ? "" : wantedRoute;
  wantedRoute = "";
  navigate(target, { replace: true });
}

api.setSessionLostHandler(() => {
  const { route, query } = parseHash();
  // Every request of a page reports the loss; the first report does the work.
  if (AUTH_ROUTES.has(route) || !booted || !shell) return;
  query.delete("dialog");
  closeAllDialogs();
  store.reset();
  dropShell();
  wantedRoute = `${route}${query.toString() ? `?${query}` : ""}`;
  setFlash({ text: "Your session has ended. Sign in again." });
  navigate("login", { replace: true });
});

// Asks the gateway whether this browser is signed in, then renders the route. When the
// gateway cannot be asked (no connection, restarting) the address is left as it is and an
// error with "Try again" is shown: a session that may be alive is not treated as ended.
async function start() {
  const timer = setTimeout(() => app.replaceChildren(h("div", { class: "boot" }, skeleton("page"))), 200);
  // Whether credit is bought online decides the wording of the banners and the Overview, so
  // it is asked now, beside the session. It never fails; a slow answer does not hold up the
  // console for more than 3 s (the wording switches when it arrives).
  const payments = Promise.race([pay.loadPayConfig(), wait(3000)]);
  try {
    await api.loadStatus();
    await api.refresh();
    await payments;
  } catch (err) {
    app.replaceChildren(h("main", { class: "boot boot-error", id: "main", tabindex: "-1" },
      brand("/"), errorBox(err, start, "The console could not be loaded. Try again.")));
    return;
  } finally {
    clearTimeout(timer);
  }
  booted = true;
  window.addEventListener("hashchange", () => render());
  if (!location.hash) history.replaceState(null, "", `${location.pathname}${location.search}#/`);
  render();
}

function boot() {
  applyBrand();
  // "Skip to content" must not be read as a route.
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
