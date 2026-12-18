// Runs before first paint (a plain script in <head>, after /config.js) so the page never
// flashes the wrong theme. It also owns the accent override from config.js, and exposes
// window.BlanceTheme, which /assets/js/site.js wraps (getTheme, setTheme, toggleTheme).
//
// Theme model
//   preference "light" | "dark" | "system"   stored in localStorage "blance-theme"
//                                            ("system" = nothing stored)
//   <html data-theme="light|dark">           set only for an explicit preference; with
//                                            "system" the attribute is absent and
//                                            base.css follows prefers-color-scheme.
(function () {
  var KEY = "blance-theme";
  var root = document.documentElement;
  var cfg = (window.BLANCE && window.BLANCE.theme) || {};
  var forced = cfg.defaultMode === "light" || cfg.defaultMode === "dark" ? cfg.defaultMode : null;
  var media = window.matchMedia ? window.matchMedia("(prefers-color-scheme: dark)") : null;
  var PAPER = { light: "#FBFBFC", dark: "#141A24" };
  var DARK_INK = { light: "#0E1930", dark: "#0F141C" };
  var warned = {};

  function stored() {
    try {
      var v = localStorage.getItem(KEY);
      return v === "light" || v === "dark" || v === "system" ? v : null;
    } catch (e) { return null; }
  }
  // The visitor's preference: "light", "dark" or "system".
  function get() { return stored() || forced || "system"; }
  // The theme actually on screen: "light" or "dark".
  function active() {
    var pref = get();
    if (pref === "light" || pref === "dark") return pref;
    return media && media.matches ? "dark" : "light";
  }

  function rgb(hex) { var n = parseInt(hex.slice(1), 16); return [n >> 16, (n >> 8) & 255, n & 255]; }
  function hex(c) {
    return "#" + c.map(function (v) {
      var s = Math.max(0, Math.min(255, Math.round(v))).toString(16);
      return s.length === 1 ? "0" + s : s;
    }).join("").toUpperCase();
  }
  function lum(c) {
    var l = c.map(function (v) { v /= 255; return v <= 0.03928 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4); });
    return 0.2126 * l[0] + 0.7152 * l[1] + 0.0722 * l[2];
  }
  function contrast(a, b) {
    var la = lum(a), lb = lum(b);
    return (Math.max(la, lb) + 0.05) / (Math.min(la, lb) + 0.05);
  }
  // mix(a, b, t): t = 0 gives a, t = 1 gives b.
  function mix(a, b, t) { return a.map(function (v, i) { return v + (b[i] - v) * t; }); }

  var PROPS = ["--action", "--on-action", "--action-hover", "--action-tint"];

  // Replaces the action hue for the active mode from config.theme.accent / accentDark.
  // Nothing else changes: not the highlighter, the state colours, the ink or the logo.
  function applyAccent() {
    var mode = active();
    var accent = mode === "dark" ? cfg.accentDark : cfg.accent;
    var ok = typeof accent === "string" && /^#[0-9a-fA-F]{6}$/.test(accent);
    if (ok) {
      var a = rgb(accent), paper = rgb(PAPER[mode]);
      if (contrast(a, paper) < 4.5) {
        ok = false;
        if (!warned[mode] && window.console) {
          warned[mode] = true;
          console.warn("config.js: theme." + (mode === "dark" ? "accentDark" : "accent") + " " + accent
            + " is ignored. It needs a contrast of at least 4.5 to 1 against the page (" + PAPER[mode] + ").");
        }
      } else {
        var white = [255, 255, 255], ink = rgb(DARK_INK[mode]);
        root.style.setProperty("--action", hex(a));
        root.style.setProperty("--on-action", contrast(white, a) >= contrast(ink, a) ? "#FFFFFF" : DARK_INK[mode]);
        root.style.setProperty("--action-hover", hex(mode === "dark" ? mix(a, white, 0.25) : mix(a, rgb("#0E1930"), 0.2)));
        root.style.setProperty("--action-tint", hex(mix(a, paper, 0.88)));
      }
    }
    if (!ok) PROPS.forEach(function (p) { root.style.removeProperty(p); });
  }

  function apply() {
    var pref = get();
    if (pref === "light" || pref === "dark") root.setAttribute("data-theme", pref);
    else root.removeAttribute("data-theme");
    applyAccent();
  }

  // set("light" | "dark" | "system"). "system" removes the stored choice.
  function set(mode) {
    try {
      if (mode === "light" || mode === "dark") localStorage.setItem(KEY, mode);
      else if (forced) localStorage.setItem(KEY, "system");
      else localStorage.removeItem(KEY);
    } catch (e) { /* storage blocked: the choice lasts for this page only */ }
    if (mode === "light" || mode === "dark") root.setAttribute("data-theme", mode);
    else root.removeAttribute("data-theme");
    applyAccent();
    try {
      document.dispatchEvent(new CustomEvent("blance:theme", { detail: { mode: get(), active: active() } }));
    } catch (e) { /* very old browser */ }
  }

  apply();
  if (media) {
    var onSystemChange = function () {
      if (get() !== "system") return;
      applyAccent();
      try {
        document.dispatchEvent(new CustomEvent("blance:theme", { detail: { mode: "system", active: active() } }));
      } catch (e) { /* ignore */ }
    };
    if (media.addEventListener) media.addEventListener("change", onSystemChange);
    else if (media.addListener) media.addListener(onSystemChange);
  }

  window.BlanceTheme = { get: get, set: set, active: active, apply: apply };
})();
