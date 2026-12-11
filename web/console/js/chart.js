// Two small SVG charts for the console, built by hand (no library).
//
//   columnChart: one series over time (daily spend). Thin columns with a rounded
//                data-end on one shared baseline, hairline grid, hover/focus tooltip
//                per column, and a table view so no value depends on hovering.
//   barList:     ranked magnitudes (spend per model) as horizontal bars with the value
//                at the tip.
//
// One series means one colour (--series-1) and no legend; labels and values always
// use text colours, never the series colour.
import { h } from "/assets/js/site.js";

function niceMax(value) {
  if (!(value > 0)) return 1;
  const pow = 10 ** Math.floor(Math.log10(value));
  for (const step of [1, 2, 2.5, 5, 10]) if (step * pow >= value) return step * pow;
  return 10 * pow;
}

// points: [{ label, longLabel, value }]; format(value) -> string
export function columnChart(points, { format, height = 220, valueLabel = "Value", categoryLabel = "Day" }) {
  const root = h("div", { class: "chart" });
  // A narrower drawing on phones keeps axis text readable when the SVG scales down.
  const narrow = window.innerWidth < 640;
  const width = narrow ? 380 : 720;
  const pad = { top: 12, right: 8, bottom: 26, left: narrow ? 48 : 56 };
  const plotW = width - pad.left - pad.right;
  const plotH = height - pad.top - pad.bottom;
  const max = niceMax(Math.max(...points.map((p) => p.value), 0));
  const band = plotW / Math.max(points.length, 1);
  const barW = Math.max(3, Math.min(24, band - 2));
  const y = (v) => pad.top + plotH - (v / max) * plotH;

  const svg = h("svg", { viewBox: `0 0 ${width} ${height}`, class: "chart-svg", role: "img", "aria-label": `${valueLabel} per ${categoryLabel.toLowerCase()}` });

  for (const tick of [0, 0.5, 1]) {
    const ty = y(max * tick);
    svg.append(
      h("line", { x1: pad.left, x2: width - pad.right, y1: ty, y2: ty, class: "chart-grid" }),
      h("text", { x: pad.left - 8, y: ty + 4, class: "chart-tick", "text-anchor": "end" }, format(max * tick)));
  }

  const tip = h("div", { class: "chart-tip", hidden: true });
  const everyNth = Math.max(1, Math.ceil(points.length / (narrow ? 5 : 8)));

  points.forEach((point, i) => {
    const cx = pad.left + band * i + band / 2;
    const top = y(point.value);
    const barH = Math.max(point.value > 0 ? 1.5 : 0, pad.top + plotH - top);
    const r = Math.min(4, barW / 2, barH);
    const x0 = cx - barW / 2;
    const base = pad.top + plotH;
    // Rounded at the data end, square at the baseline.
    const d = `M${x0},${base} V${base - barH + r} Q${x0},${base - barH} ${x0 + r},${base - barH} H${x0 + barW - r} Q${x0 + barW},${base - barH} ${x0 + barW},${base - barH + r} V${base} Z`;
    const bar = h("path", { d, class: "chart-bar" });
    // The hit target is the whole band, not just the painted column.
    const hit = h("rect", {
      x: pad.left + band * i, y: pad.top, width: band, height: plotH, class: "chart-hit", tabindex: "0",
      "aria-label": `${point.longLabel || point.label}: ${format(point.value)}`,
    });
    const show = () => {
      bar.classList.add("on");
      tip.replaceChildren(h("strong", null, format(point.value)), h("span", null, point.longLabel || point.label));
      tip.hidden = false;
      tip.style.left = `${(cx / width) * 100}%`;
      tip.style.top = `${(top / height) * 100}%`;
    };
    const hide = () => { bar.classList.remove("on"); tip.hidden = true; };
    hit.addEventListener("pointerenter", show);
    hit.addEventListener("pointerleave", hide);
    hit.addEventListener("focus", show);
    hit.addEventListener("blur", hide);
    svg.append(bar, hit);
    if (i % everyNth === 0 || i === points.length - 1) {
      svg.append(h("text", { x: cx, y: height - 8, class: "chart-tick", "text-anchor": "middle" }, point.label));
    }
  });

  const tableView = h("div", { class: "table-wrap chart-table", hidden: true },
    h("table", { class: "table" },
      h("thead", null, h("tr", null, h("th", { scope: "col" }, categoryLabel), h("th", { scope: "col", class: "r" }, valueLabel))),
      h("tbody", null, points.map((p) => h("tr", null, h("td", null, p.longLabel || p.label), h("td", { class: "r num" }, format(p.value)))))));

  const plot = h("div", { class: "chart-plot" }, svg, tip);
  const toggle = h("button", { class: "btn btn-ghost btn-sm chart-toggle", type: "button", "aria-pressed": "false" }, "View as table");
  toggle.addEventListener("click", () => {
    const asTable = tableView.hidden;
    tableView.hidden = !asTable;
    plot.hidden = asTable;
    toggle.setAttribute("aria-pressed", String(asTable));
    toggle.textContent = asTable ? "View as chart" : "View as table";
  });
  root.append(plot, tableView, toggle);
  return root;
}

// items: [{ label, value }] sorted by the caller; format(value) -> string
export function barList(items, { format }) {
  const max = Math.max(...items.map((i) => i.value), 0) || 1;
  return h("ul", { class: "barlist" }, items.map((item) => h("li", { title: `${item.label}: ${format(item.value)}` },
    h("span", { class: "barlist-label" }, item.label),
    h("span", { class: "barlist-value num" }, format(item.value)),
    h("span", { class: "barlist-track" },
      h("span", { class: "barlist-bar", style: { width: `${Math.max(1.5, (item.value / max) * 100)}%` } })))));
}
