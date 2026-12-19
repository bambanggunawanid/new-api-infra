// The console's drawings, built by hand as SVG (spec section 9). No chart library.
//
//   dailyChart  one column per day (Overview). Percentage x positions and pixel y
//               positions, so text and line weights never scale. One tab stop with a
//               roving focus over the columns, a tooltip on hover and focus, and a table
//               view so no value depends on hovering.
//   runway      how long the balance lasts, drawn with the meter's parts (Overview, Billing).
//   shareBar    the 6 px bar of a ranked table (spend by model).
//
// Colours are CSS tokens (console.css), so the theme switch needs no redraw. No style
// attributes: geometry is SVG attributes; the tooltip is placed with style.setProperty.
import { axisMoneyDisplay, config, count, fmtDate, h, money, plural, toDisplay } from "/assets/js/site.js";

const AXIS_W = 44;
const TABLE_KEY = "blance-chart-table";

// One breakpoint listener redraws the newest chart, so a new chart (every visit, every
// change of period) adds none. liveChart: { root, draw } or null.
const phoneQuery = window.matchMedia("(max-width:920px)");
let liveChart = null;
phoneQuery.addEventListener("change", () => {
  if (liveChart && liveChart.root.isConnected) liveChart.draw(); else liveChart = null;
});

// Three or four grid lines on round amounts of the display currency.
function scaleFor(max) {
  if (!(max > 0)) return { step: 1, top: 1 };
  const raw = max / 4;
  const pow = 10 ** Math.floor(Math.log10(raw));
  const factor = [1, 2, 2.5, 5, 10].find((k) => k * pow >= raw * 0.999999);
  const step = factor * pow;
  return { step, top: Math.max(step, Math.ceil(max / step - 1e-9) * step) };
}

function remembered() { try { return sessionStorage.getItem(TABLE_KEY) === "1"; } catch { return false; } }
function remember(on) { try { sessionStorage.setItem(TABLE_KEY, on ? "1" : "0"); } catch { /* private mode */ } }

// dailyChart(points, { days, onOpen }) -> <div class="chart">
//   points  [{ ts, value, requests }] oldest first; ts = first second of the local day,
//           value in USD. The last point is today.
//   onOpen  (point) => {} when a column is selected (pointer, Enter or Space)
export function dailyChart(points, { days = points.length, onOpen } = {}) {
  const n = points.length;
  const total = points.reduce((sum, p) => sum + p.value, 0);
  const requests = points.reduce((sum, p) => sum + p.requests, 0);
  const average = n ? total / n : 0;
  const display = points.map((p) => toDisplay(p.value));
  const { step, top } = scaleFor(Math.max(...display, toDisplay(average), 0));
  let highest = -1;
  points.forEach((p, i) => { if (p.value > 0 && (highest < 0 || p.value > points[highest].value)) highest = i; });

  const view = h("div", { class: "chart-view" });
  let relayout = () => {};

  function draw() {
    const phone = phoneQuery.matches;
    const H = phone ? 160 : 200;
    const padTop = 22;
    const base = H - 26;
    const plotH = base - padTop;
    const y = (amount) => base - (amount / top) * plotH;
    const band = 100 / n;

    const axis = h("svg", { class: "chart-axis", width: AXIS_W, height: H, "aria-hidden": "true", focusable: "false" });
    const svg = h("svg", { class: "chart-svg", width: "100%", height: H, role: "group", "aria-label": `Daily spend, last ${days} days` });
    const tip = h("div", { class: "tip chart-tip", hidden: true });
    const plot = h("div", { class: "chart-plot" }, svg, tip);

    const hits = points.map((p, i) => h("rect", {
      class: "c-hit", x: `${i * band}%`, y: "0", width: `${band}%`, height: H, role: "link", tabindex: i === n - 1 ? "0" : "-1",
      "aria-label": `${fmtDate(p.ts, "long")}: ${money(p.value)}, ${plural(p.requests, "request")}`,
    }));
    svg.append(...hits);

    for (let amount = 0; amount <= top + step / 2; amount += step) {
      const ty = Math.round(y(amount)) + 0.5;
      if (amount > 0) svg.append(h("line", { class: "c-grid", x1: "0", x2: "100%", y1: ty, y2: ty }));
      axis.append(h("text", { class: "c-axis", x: AXIS_W - 8, y: ty + 4, "text-anchor": "end" }, axisMoneyDisplay(amount)));
    }

    const cols = points.map((p, i) => {
      const today = i === n - 1;
      const col = h("svg", { class: "c-col", x: `${(i + 0.5) * band}%`, overflow: "visible" });
      let barTop = base;
      if (p.value > 0) {
        const height = Math.max(2, Math.round((display[i] / top) * plotH));
        barTop = base - height;
        col.append(h("rect", { class: today ? "c-bar c-today" : "c-bar", x: "-12", y: barTop, width: "24", height }));
      }
      let value = null;
      if (p.value > 0 && (i === highest || today)) {
        value = h("text", { class: "c-val", x: "0", y: barTop - 6, "text-anchor": "middle" }, money(p.value));
        col.append(value);
      }
      // x labels: every day for a week; every fifth day and today for a month
      let label = null;
      if (today || (n <= 10 ? true : (n - 1 - i) % 5 === 0)) {
        const text = today ? "Today" : phone ? fmtDate(p.ts, "dom") : n <= 10 ? fmtDate(p.ts, "weekday") : fmtDate(p.ts, "day");
        label = h("text", { class: today ? "c-axis c-axis-today" : "c-axis", x: "0", y: H - 8, "text-anchor": "middle" }, text);
        col.append(label);
      }
      svg.append(col);
      return { col, bar: col.querySelector(".c-bar"), value, label, barTop };
    });

    const baseY = Math.round(base) + 0.5;
    svg.append(h("line", { class: "c-base", x1: "0", x2: "100%", y1: baseY, y2: baseY }));
    if (average > 0) {
      const ay = Math.round(y(toDisplay(average))) + 0.5;
      svg.append(h("line", { class: "c-avg", x1: "0", x2: "100%", y1: ay, y2: ay }));
    }

    // Column width and edge labels depend on the drawn width.
    relayout = () => {
      const width = plot.clientWidth;
      if (!width) return;
      const bandPx = width / n;
      const w = Math.max(2, Math.min(24, Math.floor(bandPx * 0.62)));
      cols.forEach((c, i) => {
        if (c.bar) { c.bar.setAttribute("x", String(-w / 2)); c.bar.setAttribute("width", String(w)); }
        // a label wider than its band is tucked in at the plot's edges
        const tight = bandPx < 72;
        for (const text of [c.value, c.label]) {
          if (!text) continue;
          const edge = tight && i === n - 1 ? "end" : tight && i === 0 ? "start" : "middle";
          text.setAttribute("text-anchor", edge);
          text.setAttribute("x", String(edge === "end" ? w / 2 : edge === "start" ? -w / 2 : 0));
        }
      });
      // x labels must not touch ("15Today" on a 320 px phone): from today leftwards, a label
      // that comes within 6 px of the last one kept is dropped
      let keptLeft = Infinity;
      for (let i = n - 1; i >= 0; i -= 1) {
        const text = cols[i].label;
        if (!text) continue;
        text.removeAttribute("visibility");
        const box = text.getBoundingClientRect();
        if (box.right + 6 > keptLeft) text.setAttribute("visibility", "hidden"); else keptLeft = box.left;
      }
      // two value labels (the highest day and today) must not run into each other
      const last = cols[n - 1].value;
      const peak = highest >= 0 && highest !== n - 1 ? cols[highest].value : null;
      if (last) {
        last.removeAttribute("visibility");
        if (peak) {
          const a = last.getBoundingClientRect();
          const b = peak.getBoundingClientRect();
          if (a.left < b.right + 4 && b.left < a.right + 4 && a.top < b.bottom && b.top < a.bottom) last.setAttribute("visibility", "hidden");
        }
      }
    };

    const show = (i) => {
      const p = points[i];
      tip.replaceChildren(fmtDate(p.ts, "weekday-day"), h("b", { class: "num" }, money(p.value)), h("span", { class: "num" }, plural(p.requests, "request")));
      tip.hidden = false;
      const width = plot.clientWidth;
      const centre = ((i + 0.5) / n) * width;
      const left = Math.max(0, Math.min(centre - tip.offsetWidth / 2, width - tip.offsetWidth));
      tip.style.setProperty("left", `${Math.round(left)}px`);
      tip.style.setProperty("top", `${Math.max(0, Math.round(cols[i].barTop - tip.offsetHeight - 10))}px`);
    };
    const hide = () => { tip.hidden = true; };
    const focusAt = (i) => {
      hits.forEach((hit, j) => hit.setAttribute("tabindex", j === i ? "0" : "-1"));
      hits[i].focus();
    };
    hits.forEach((hit, i) => {
      hit.addEventListener("pointerenter", () => show(i));
      hit.addEventListener("pointerleave", hide);
      hit.addEventListener("focus", () => show(i));
      hit.addEventListener("blur", hide);
      hit.addEventListener("click", () => { if (onOpen) onOpen(points[i]); });
      hit.addEventListener("keydown", (event) => {
        let next = -1;
        if (event.key === "ArrowRight") next = Math.min(n - 1, i + 1);
        else if (event.key === "ArrowLeft") next = Math.max(0, i - 1);
        else if (event.key === "Home") next = 0;
        else if (event.key === "End") next = n - 1;
        else if (event.key === "Enter" || event.key === " ") { event.preventDefault(); if (onOpen) onOpen(points[i]); return; }
        if (next >= 0) { event.preventDefault(); focusAt(next); }
      });
    });

    view.replaceChildren(h("div", { class: "chart-row" }, axis, plot));
    relayout();
  }

  const tableView = h("table", { class: "ledger chart-table", hidden: true },
    h("caption", { class: "sr-only" }, `Daily spend, last ${days} days`),
    h("thead", null, h("tr", null, h("th", { scope: "col" }, "Day"), h("th", { scope: "col", class: "r" }, "Requests"), h("th", { scope: "col", class: "r" }, "Spend"))),
    h("tbody", null, [...points].reverse().map((p) => h("tr", null,
      h("td", { class: "num" }, fmtDate(p.ts, "heading")), h("td", { class: "r num" }, count(p.requests)), h("td", { class: "r num amt" }, money(p.value))))),
    h("tfoot", null, h("tr", { class: "total" }, h("td", null, "Total"), h("td", { class: "r num" }, count(requests)), h("td", { class: "r num" }, money(total)))));

  const hint = h("span", null, "Each column opens that day in Usage.");
  const toggle = h("button", { class: "link-btn", type: "button", "aria-pressed": "false" }, "View as table");
  const setTable = (on) => {
    tableView.hidden = !on;
    view.hidden = on;
    hint.hidden = on;
    toggle.setAttribute("aria-pressed", String(on));
    if (!on) relayout();
  };
  toggle.addEventListener("click", () => { const on = tableView.hidden; remember(on); setTable(on); });

  const root = h("div", { class: "chart" }, view, tableView, h("div", { class: "chart-foot" }, hint, toggle));
  draw();
  setTable(remembered());

  if (window.ResizeObserver) new ResizeObserver(() => relayout()).observe(view);
  liveChart = { root, draw };
  return root;
}

// runway({ balance, avg }) -> the 30-day scale of spec 9.3, or a sentence when there is
// nothing to draw. balance and avg (per day, the 7-day average) are USD.
export function runway({ balance, avg }) {
  if (balance > 0 && !(avg > 0)) return h("p", { class: "runway-none" }, "No spend in the last 7 days.");
  const exact = balance > 0 && avg > 0 ? balance / avg : 0;
  const beyond = exact > 30;
  const days = Math.floor(exact);
  const share = Math.max(0, Math.min(1, exact / 30)) * 100;
  const low = exact > 0 && exact < config.console.lowBalanceDays;
  const today = new Date();
  today.setHours(12, 0, 0, 0);
  const plus = (d) => { const date = new Date(today); date.setDate(date.getDate() + d); return date; };
  const longDay = (date) => new Intl.DateTimeFormat("en-GB", { day: "numeric", month: "long" }).format(date);

  let sentence;
  if (!(balance > 0)) sentence = "The balance is empty.";
  else if (beyond) sentence = `At ${money(avg)} a day, the balance lasts more than 30 days.`;
  else sentence = `At ${money(avg)} a day, the balance lasts about ${plural(days, "day")}, to ${longDay(plus(days))}.`;

  const svg = h("svg", { class: "meter runway-svg", width: "100%", height: "22", "aria-hidden": "true", focusable: "false" },
    h("rect", { class: "m-track", x: "0", y: "0", width: "100%", height: "8" }));
  if (share > 0) svg.append(h("rect", { class: "m-fill", x: "0", y: "0", width: `${Math.max(1, Math.round(share * 100) / 100)}%`, height: "8" }));
  for (let i = 0; i <= 30; i += 1) {
    const major = i % 5 === 0;
    const tick = h("rect", { class: major ? "m-tick-major" : "m-tick", x: i === 30 ? "-1" : "0", y: "12", width: "1", height: major ? "8" : "4" });
    svg.append(h("svg", { x: `${Math.round((i / 30) * 10000) / 100}%`, overflow: "visible" }, tick));
  }

  const out = h("span", { class: "rw-out num" }, beyond ? "More than 30 days" : balance > 0 ? fmtDate(plus(days), "day") : "");
  const end = h("span", { class: "rw-end num" }, fmtDate(plus(30), "day"));
  if (beyond) { out.classList.add("is-mid"); out.style.setProperty("left", "50%"); }
  else if (share <= 22) { out.classList.add("is-start"); out.style.setProperty("left", `max(${share}%, 56px)`); }
  else if (share >= 78) { out.classList.add("is-end"); out.style.setProperty("right", `${Math.max(0, 100 - share)}%`); end.hidden = share > 84; }
  else { out.classList.add("is-mid"); out.style.setProperty("left", `${share}%`); }

  return h("div", { class: `runway${low ? " is-near" : ""}`, role: "img", "aria-label": sentence },
    svg,
    h("div", { class: "runway-labels", "aria-hidden": "true" }, h("span", { class: "rw-start" }, "Today"), balance > 0 ? out : null, end));
}

// shareBar(0.52) -> a 6 px square-ended bar filling that share of its cell.
export function shareBar(ratio) {
  const share = Math.max(0, Math.min(1, Number(ratio) || 0));
  return h("svg", { class: "share", width: "100%", height: "6", "aria-hidden": "true", focusable: "false" },
    h("rect", { class: "share-bar", x: "0", y: "0", width: `${share > 0 ? Math.max(1, Math.round(share * 10000) / 100) : 0}%`, height: "6" }));
}
