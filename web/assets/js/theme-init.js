// Runs before first paint so the page never flashes the wrong theme.
(function () {
  var cfg = (window.BLANCE && window.BLANCE.theme) || {};
  var stored = null;
  try { stored = localStorage.getItem("blance-theme"); } catch (e) { /* storage blocked */ }
  var mode = stored || (cfg.defaultMode === "light" || cfg.defaultMode === "dark" ? cfg.defaultMode : null);
  if (!mode) {
    mode = window.matchMedia && window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
  }
  var root = document.documentElement;
  root.setAttribute("data-theme", mode);
  var accent = mode === "dark" ? (cfg.accentDark || cfg.accent) : cfg.accent;
  if (/^#[0-9a-fA-F]{6}$/.test(accent || "")) {
    root.style.setProperty("--accent", accent);
    // Pick black or white text for the accent by its luminance.
    var n = parseInt(accent.slice(1), 16);
    var lum = [n >> 16, (n >> 8) & 255, n & 255].map(function (v) {
      v /= 255; return v <= 0.03928 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4);
    });
    var l = 0.2126 * lum[0] + 0.7152 * lum[1] + 0.0722 * lum[2];
    root.style.setProperty("--accent-ink", l > 0.4 ? "#101214" : "#ffffff");
  }
})();
