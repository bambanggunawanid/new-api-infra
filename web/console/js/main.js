// Console entry point: session bootstrap, hash router and the app shell.
import { applyBrand, brandMark, config, h, icon, toggleTheme } from "/assets/js/site.js";
import * as api from "./api.js";
import { clearToasts, errorBox, quotaMoney, spinner, toast } from "./ui.js";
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

const NAV = [
  { route: "", label: "Overview", icon: "home", view: overviewView },
  { route: "keys", label: "API keys", icon: "key", view: keysView },
  { route: "usage", label: "Usage", icon: "list", view: usageView },
  { route: "billing", label: "Billing", icon: "card", view: billingView },
  { route: "models", label: "Models & pricing", icon: "cube", view: modelsView },
  { route: "playground", label: "Playground", icon: "chat", view: playgroundView, feature: "playground" },
  { route: "quickstart", label: "Quickstart", icon: "book", view: quickstartView },
  { route: "settings", label: "Settings", icon: "gear", view: settingsView },
].filter((item) => !item.feature || config.features[item.feature]);

const app = document.getElementById("app");
let shell = null;
let wantedRoute = "";

function currentRoute() {
  return location.hash.replace(/^#\/?/, "").split("?")[0].replace(/\/+$/, "");
}

export function navigate(route) {
  const target = `#/${route}`;
  if (location.hash === target) render();
  else location.hash = target;
}

// Re-reads the signed-in user and refreshes the balance in the top bar.
export async function refreshUser() {
  const user = await api.loadSelf();
  if (shell) shell.setUser(user);
  return user;
}

function buildShell() {
  const balance = h("span", { class: "num" }, "");
  const userName = h("span", { class: "user-name" }, "");
  const main = h("main", { class: "main", id: "main", tabindex: "-1" });
  const links = NAV.map((item) => h("a", { class: "side-link", href: `#/${item.route}`, dataset: { route: item.route } },
    icon(item.icon, 18), h("span", null, item.label)));

  const sidebar = h("aside", { class: "sidebar" },
    h("a", { class: "brand", href: "/" }, brandMark(), config.brand.name),
    h("nav", { class: "side-nav", "aria-label": "Console" }, links),
    h("div", { class: "side-foot" },
      config.links.supportEmail ? h("a", { class: "side-link", href: `mailto:${config.links.supportEmail}` }, icon("chat", 18), h("span", null, "Support")) : null,
      h("button", { class: "side-link", type: "button", onclick: signOut }, icon("logout", 18), h("span", null, "Sign out"))));

  const menuBtn = h("button", { class: "btn btn-ghost btn-icon menu-btn", type: "button", "aria-label": "Open menu" }, icon("menu", 18));
  const scrim = h("div", { class: "scrim" });
  const closeMenu = () => root.classList.remove("menu-open");
  menuBtn.addEventListener("click", () => root.classList.toggle("menu-open"));
  scrim.addEventListener("click", closeMenu);
  sidebar.addEventListener("click", (event) => { if (event.target.closest("a")) closeMenu(); });

  const moon = icon("moon");
  moon.classList.add("icon-moon");
  const sun = icon("sun");
  sun.classList.add("icon-sun");
  const themeBtn = h("button", { class: "btn btn-ghost btn-icon theme-toggle", type: "button", "aria-label": "Switch colour theme", onclick: toggleTheme }, moon, sun);

  const topbar = h("header", { class: "topbar" },
    menuBtn,
    h("div", { class: "topbar-spacer" }),
    h("a", { class: "balance", href: "#/billing", title: "Balance" }, h("span", { class: "balance-label" }, "Balance"), balance),
    themeBtn,
    h("a", { class: "user-chip", href: "#/settings" }, h("span", { class: "avatar", "aria-hidden": "true" }, ""), userName));

  const root = h("div", { class: "shell" }, sidebar, scrim, h("div", { class: "content" }, topbar, main));

  return {
    root, main,
    setActive(route) {
      for (const link of links) {
        if (link.dataset.route === route) link.setAttribute("aria-current", "page");
        else link.removeAttribute("aria-current");
      }
    },
    setUser(user) {
      if (!user) return;
      balance.textContent = quotaMoney(user.quota);
      const name = user.display_name || user.username || "";
      userName.textContent = name;
      topbar.querySelector(".avatar").textContent = name.slice(0, 1).toUpperCase();
    },
  };
}

async function signOut() {
  await api.logout();
  shell = null;
  toast("Signed out");
  navigate("login");
}

async function render() {
  const route = currentRoute();

  if (AUTH_ROUTES.has(route)) {
    if (api.currentUser() && route !== "reset") { navigate(""); return; }
    shell = null;
    app.replaceChildren(authView(route, { navigate, onSignedIn }));
    return;
  }

  if (!api.currentUser()) {
    wantedRoute = route;
    navigate("login");
    return;
  }

  const item = NAV.find((n) => n.route === route);
  if (!item) { navigate(""); return; }

  if (!shell) {
    shell = buildShell();
    app.replaceChildren(shell.root);
  }
  shell.setUser(api.currentUser());
  shell.setActive(item.route);
  document.title = `${item.label} · ${config.brand.name}`;

  const mount = shell.main;
  mount.replaceChildren(spinner());
  try {
    const view = await item.view({ navigate, refreshUser, user: api.currentUser() });
    // Ignore a view that resolved after the user already moved on.
    if (currentRoute() === route && shell) mount.replaceChildren(view);
  } catch (err) {
    if (currentRoute() === route && shell) mount.replaceChildren(errorBox(err, render));
  }
  window.scrollTo(0, 0);
}

function onSignedIn() {
  clearToasts();
  const target = AUTH_ROUTES.has(wantedRoute) ? "" : wantedRoute;
  wantedRoute = "";
  navigate(target);
}

api.setSessionLostHandler(() => {
  if (!AUTH_ROUTES.has(currentRoute())) {
    shell = null;
    wantedRoute = currentRoute();
    navigate("login");
  }
});

async function boot() {
  applyBrand();
  app.replaceChildren(spinner());
  await api.loadStatus();
  await api.refresh();
  window.addEventListener("hashchange", render);
  if (!location.hash) history.replaceState(null, "", `${location.pathname}${location.search}#/`);
  render();
}

boot();
