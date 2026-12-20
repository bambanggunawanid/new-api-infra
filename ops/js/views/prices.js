// Models and prices: every model's price in rupiah per 1M tokens (or per request) and as
// the gateway's ratios, one model's price changed at a time with a markup helper, and the
// group ratios (read-only). Writes go through PATCH /api/option/model_pricing with the
// model's version, so a price changed elsewhere in the meantime is never overwritten; the
// whole-map write and "reset all ratios" are never used.
import { count, h, money, plural } from "/assets/js/site.js";
import {
  FieldError, Notice, field, loadRegion, message, pageHead, pager, segmented, skeleton,
} from "/shared/ui.js";
import * as api from "../api.js";
import {
  confirmFlow, rateInfo, ratio, statusMark, table,
} from "../common.js";

const TOKEN_KEYS = ["ModelRatio", "CompletionRatio", "CacheRatio", "CreateCacheRatio"];

function parseDecimal(text) {
  let t = String(text ?? "").trim().replace(/\s+/g, "");
  if (!t) return NaN;
  // "0,075" and "0.075" both mean 0.075; "1.234,5" is read the Indonesian way
  if (t.includes(",") && t.includes(".")) t = t.replace(/\./g, "").replace(",", ".");
  else if (t.includes(",")) t = t.replace(",", ".");
  if (!/^\d*\.?\d+$/.test(t)) return NaN;
  return Number(t);
}

// A rupiah amount the way the console writes it (id-ID): the dot groups thousands, the comma
// starts the decimals. "1.500" is Rp 1.500, "1,5" is Rp 1,50, "1500" is Rp 1.500. A dot that
// does not group three digits ("1.5") is refused rather than guessed.
export function parseRupiah(text) {
  const t = String(text ?? "").trim().replace(/^Rp\s*/i, "").replace(/\s+/g, "");
  const m = /^(\d{1,3}(?:\.\d{3})+|\d+)(?:,(\d+))?$/.exec(t) || /^()(?:,(\d+))$/.exec(t);
  if (!m) return NaN;
  const whole = m[1].replace(/\./g, "") || "0";
  return Number(`${whole}${m[2] ? `.${m[2]}` : ""}`);
}
// The same form for the field's starting value: "1.630" or "1.630,5".
const rupiahFieldFormat = new Intl.NumberFormat("id-ID", { maximumFractionDigits: 2 });

// One row per model: what is stored, what applies, and the prices for the default group.
function buildRows(pricing, served, groupRatio) {
  const g = Number(groupRatio.default ?? 1) || 1;
  const entries = new Map((pricing.entries || []).map((e) => [e.model_name, e]));
  const names = new Set([...entries.keys(), ...served]);
  const rows = [];
  for (const name of names) {
    const e = entries.get(name) || { model_name: name, configured: {}, effective: {}, version: pricing.empty_version };
    const eff = e.effective || {};
    const tiered = eff["billing_setting.billing_mode"] === "tiered_expr";
    // a fixed price per request replaces token pricing when both exist
    const perCall = "ModelPrice" in eff;
    const hasRatio = "ModelRatio" in eff;
    const priced = tiered || "ModelPrice" in eff || hasRatio;
    const input = hasRatio ? eff.ModelRatio * 2 * g : null;
    const completion = "CompletionRatio" in eff ? eff.CompletionRatio : 1;
    rows.push({
      name, entry: e, served: served.has(name), tiered, priced,
      perCall,
      modelRatio: hasRatio ? eff.ModelRatio : null,
      completion,
      input,
      output: input === null ? null : input * completion,
      cached: input !== null && "CacheRatio" in eff ? input * eff.CacheRatio : null,
      call: "ModelPrice" in eff ? eff.ModelPrice * g : null,
    });
  }
  return rows.sort((a, b) => (b.served - a.served) || a.name.localeCompare(b.name));
}

function priceCell(usd) {
  return usd === null || usd === undefined ? h("span", { class: "quiet" }, "None") : money(usd, { price: true });
}

function editDialog(row, emptyVersion, groupRatio, reload) {
  if (row.tiered) throw new Notice(`${row.name} is priced by an expression. Change it in the built-in dashboard.`);
  const rate = rateInfo().rate;
  const g = Number(groupRatio.default ?? 1) || 1;
  const configured = { ...(row.entry.configured || {}) };
  const eff = row.entry.effective || {};
  const mode = { value: row.perCall ? "call" : "token" };

  const mr = h("input", { class: "input num", type: "text", inputmode: "decimal", value: "ModelRatio" in eff ? ratio(eff.ModelRatio) : "" });
  const cr = h("input", { class: "input num", type: "text", inputmode: "decimal", value: ratio("CompletionRatio" in eff ? eff.CompletionRatio : 1) });
  const cache = h("input", { class: "input num", type: "text", inputmode: "decimal", value: "CacheRatio" in configured ? ratio(configured.CacheRatio) : "" });
  const cacheWrite = h("input", { class: "input num", type: "text", inputmode: "decimal", value: "CreateCacheRatio" in configured ? ratio(configured.CreateCacheRatio) : "" });
  const callRp = h("input", { class: "input num", type: "text", inputmode: "decimal", value: "ModelPrice" in eff ? rupiahFieldFormat.format(Math.round(eff.ModelPrice * rate * 100) / 100) : "" });
  const preview = h("p", { class: "ops-preview", role: "status" });

  // markup helper
  const costIn = h("input", { class: "input num", type: "text", inputmode: "decimal" });
  const costOut = h("input", { class: "input num", type: "text", inputmode: "decimal" });
  const markup = h("input", { class: "input num", type: "text", inputmode: "decimal", value: "30" });
  const applyHelper = h("button", { class: "btn btn-sm", type: "button" }, "Use these ratios");
  applyHelper.addEventListener("click", () => {
    const a = parseDecimal(costIn.value);
    const b = parseDecimal(costOut.value);
    const m = parseDecimal(markup.value);
    if (!(a > 0)) { costIn.focus(); return; }
    const up = 1 + (Number.isFinite(m) ? m : 0) / 100;
    mr.value = ratio(Math.round((a * up / 2) * 1e6) / 1e6);
    cr.value = ratio(b > 0 ? Math.round((b / a) * 1e6) / 1e6 : 1);
    draw();
  });

  const tokenPart = h("div", null,
    h("div", { class: "ops-pair" },
      field("Model ratio", mr, "1 means US$ 2 per 1M input tokens."),
      field("Output ratio", cr, "Output tokens cost this many times input.")),
    h("div", { class: "ops-pair" },
      field("Cached input ratio", cache, "Optional. Share of the input price."),
      field("Cache write ratio", cacheWrite, "Optional. Share of the input price.")),
    h("details", { class: "fold" },
      h("summary", null, "Markup helper"),
      h("div", { class: "fold-body" },
        h("p", { class: "help" }, "From the provider's own price in US dollars per 1M tokens, plus your markup."),
        h("div", { class: "ops-pair" }, field("Provider input price (US$)", costIn), field("Provider output price (US$)", costOut)),
        field("Markup (%)", markup, g !== 1 ? `The default group's ratio of ${ratio(g)} applies on top.` : null),
        applyHelper)));
  const callPart = h("div", { hidden: true }, field("Price per request (Rp)", callRp, "Charged for every request, whatever its size. Write thousands with a dot and decimals with a comma: 1.500 or 0,5."));
  const seg = segmented([{ value: "token", label: "Per token" }, { value: "call", label: "Per request" }], mode.value, (v) => {
    mode.value = v; tokenPart.hidden = v !== "token"; callPart.hidden = v !== "call"; draw();
  }, { label: "How it is priced", class: "seg-stretch" });
  tokenPart.hidden = mode.value !== "token";
  callPart.hidden = mode.value !== "call";

  // Reads the form -> the model's full new configuration, or throws a FieldError.
  function read(strict) {
    const next = { ...configured };
    if (mode.value === "token") {
      const a = parseDecimal(mr.value);
      const b = parseDecimal(cr.value);
      if (!(a >= 0)) { if (strict) throw new FieldError(mr, "Enter the model ratio, for example 0,075."); return null; }
      if (!(b >= 0)) { if (strict) throw new FieldError(cr, "Enter the output ratio, for example 4."); return null; }
      delete next.ModelPrice;
      next.ModelRatio = a;
      next.CompletionRatio = b;
      for (const [control, key] of [[cache, "CacheRatio"], [cacheWrite, "CreateCacheRatio"]]) {
        if (!control.value.trim()) { delete next[key]; continue; }
        const v = parseDecimal(control.value);
        if (!(v >= 0)) { if (strict) throw new FieldError(control, "Enter a number, or leave it empty."); return null; }
        next[key] = v;
      }
    } else {
      const rp = parseRupiah(callRp.value);
      if (!(rp > 0)) { if (strict) throw new FieldError(callRp, "Enter the price per request in rupiah, for example 1.500 or 0,5."); return null; }
      if (!(rate > 0)) { if (strict) throw new FieldError(callRp, "The rate is not known. Reload the page."); return null; }
      for (const key of TOKEN_KEYS) delete next[key];
      next.ModelPrice = Math.round((rp / rate) * 1e9) / 1e9;
    }
    return next;
  }
  function sentence(cfg) {
    if (!cfg) return "";
    if ("ModelPrice" in cfg && !("ModelRatio" in cfg)) return `${money(cfg.ModelPrice * g, { price: true })} per request`;
    const input = cfg.ModelRatio * 2 * g;
    return `${money(input, { price: true })} per 1M input tokens and ${money(input * cfg.CompletionRatio, { price: true })} per 1M output tokens`;
  }
  function draw() {
    const cfg = read(false);
    preview.textContent = cfg ? `Customers in the default group pay ${sentence(cfg)}.` : "";
  }
  for (const control of [mr, cr, cache, cacheWrite, callRp]) control.addEventListener("input", draw);
  draw();

  confirmFlow({
    name: "edit-price", title: `Price of ${row.name}`, wide: true,
    body: [
      h("div", { class: "field" }, h("span", { class: "field-label" }, "How it is priced"), seg),
      tokenPart, callPart, preview,
    ],
    review: async () => {
      const cfg = read(true);
      await api.previewPricing(row.name, cfg);
      const before = row.priced ? sentence(row.perCall ? { ModelPrice: row.entry.effective.ModelPrice } : { ModelRatio: row.modelRatio, CompletionRatio: row.completion }) : "nothing (requests are refused)";
      // a per-request price ten times off the current one is usually a misplaced dot or comma
      const oldCall = row.perCall ? Number(row.entry.effective.ModelPrice) : 0;
      const factor = oldCall > 0 && "ModelPrice" in cfg ? cfg.ModelPrice / oldCall : 1;
      const far = factor >= 10 || factor <= 0.1;
      const warning = far ? h("p", { class: "dialog-text" }, h("strong", null, `The new price is ${factor >= 10 ? `${count(Math.round(factor))} times higher` : `${count(Math.round(1 / factor))} times lower`} than now.`),
        " Check the dot and the comma before you save.") : null;
      return {
        lines: [`Change the price of ${row.name}?`, `Now: ${before}.`, `New: ${sentence(cfg)}.`, warning, "Customers pay the new price from their next request."].filter(Boolean),
        confirmLabel: "Save new price", cfg,
      };
    },
    commit: async (_c, r) => {
      try {
        await api.patchPricing([{ model_name: row.name, expected_version: row.entry.version || emptyVersion, pricing: r.cfg }]);
      } catch (err) {
        if (err.status === 409) throw new Notice(`The price of ${row.name} was changed elsewhere a moment ago. Close this, check the new price, and try again.`);
        throw err;
      }
      return `New price for ${row.name}: ${sentence(r.cfg)}.`;
    },
    onDone: async (text) => { await reload(); message(text); },
  });
}

// The public price list (/api/pricing) in the shape of the option endpoint's entries, for
// accounts that may not read the options: quota_type 1 is a price per request.
function publicEntries(pub) {
  return {
    entries: (pub.data || []).map((m) => {
      const eff = Number(m.quota_type) === 1 ? { ModelPrice: Number(m.model_price) || 0 } : {
        ModelRatio: Number(m.model_ratio) || 0,
        CompletionRatio: Number(m.completion_ratio) || 1,
        ...(Number(m.cache_ratio) > 0 ? { CacheRatio: Number(m.cache_ratio) } : {}),
      };
      return { model_name: m.model_name, configured: eff, effective: eff, version: "" };
    }),
  };
}

export async function pricesView(ctx) {
  const root = api.isRoot();
  const q = ctx.query;
  const state = { show: q.get("show") || "served", q: q.get("q") || "", page: 1 };
  const size = 50;
  const page = h("div", { class: "page" },
    pageHead("Models and prices", root ? "What customers pay per model. Prices apply from the next request."
      : "What customers pay per model, from the public price list. Only root can change prices."));
  const search = h("input", { class: "input", type: "search", placeholder: "Model ID", value: state.q, "aria-label": "Search models" });
  const seg = segmented([{ value: "served", label: "Served" }, { value: "unpriced", label: "No price" }, { value: "all", label: "All" }], state.show, (v) => {
    state.show = v; state.page = 1; ctx.setQuery({ show: v === "served" ? null : v }); draw();
  }, { label: "Which models" });
  const tableRegion = h("div", { class: "ops-region" });
  const groupsRegion = h("div", { class: "ops-region" });
  let data = null;

  function rowsView() {
    const term = state.q.toLowerCase();
    let rows = data.rows;
    if (state.show === "served") rows = rows.filter((r) => r.served);
    if (state.show === "unpriced") rows = rows.filter((r) => r.served && !r.priced);
    if (term) rows = rows.filter((r) => r.name.toLowerCase().includes(term));
    const shown = rows.slice((state.page - 1) * size, state.page * size);
    if (!rows.length) {
      return [h("div", { class: "empty ops-empty" },
        h("h2", null, state.show === "unpriced" ? "Every served model has a price" : "No models match"),
        h("p", null, state.show === "unpriced" ? "Customers can call every model a provider serves." : "Change the search or show all models."))];
    }
    return [
      h("p", { class: "note ops-line" }, `${plural(rows.length, "model")}. Prices for the default group, at ${money(1, { price: true })} per US dollar of credit.`),
      table([
        { label: "Model ID", cls: "m mono", cell: (r) => r.name },
        { label: "Served", cls: "ops-hide-phone", cell: (r) => (r.served ? statusMark("on", "Served") : statusMark("off", "Not served")) },
        { label: "Input per 1M", align: "right", cell: (r) => (r.tiered ? h("span", { class: "quiet" }, "Expression") : r.perCall ? h("span", { class: "quiet" }, "Per request") : priceCell(r.input)) },
        { label: "Output per 1M", align: "right", cls: "ops-hide-phone", cell: (r) => (r.perCall || r.tiered ? "" : priceCell(r.output)) },
        { label: "Cached per 1M", align: "right", cls: "ops-hide-phone", cell: (r) => (r.perCall || r.tiered || r.cached === null ? "" : priceCell(r.cached)) },
        { label: "Per request", align: "right", cls: "ops-hide-phone", cell: (r) => (r.perCall ? priceCell(r.call) : "") },
        { label: "Ratios", align: "right", cls: "ops-hide-phone", cell: (r) => (r.modelRatio !== null && !r.perCall ? `${ratio(r.modelRatio)} / ${ratio(r.completion)}` : "") },
        root ? {
          label: "", head: "sr-only", align: "right", cell: (r) => h("button", {
            class: "btn btn-sm", type: "button", "aria-label": `Change the price of ${r.name}`,
            onclick: (event) => { try { editDialog(r, data.emptyVersion, data.groupRatio, load); } catch (err) { message(err, { kind: "error" }); event.currentTarget.focus(); } },
          }, r.priced ? "Change" : "Set price"),
        } : null,
      ].filter(Boolean), shown, { caption: "Model prices", class: "ops-prices" }),
      pager({ page: state.page, pageSize: size, total: rows.length, onPage: (p) => { state.page = p; draw(); tableRegion.scrollIntoView({ block: "start" }); } })];
  }
  function draw() {
    if (data) tableRegion.replaceChildren(...rowsView().filter(Boolean));
  }

  async function load() {
    await loadRegion(tableRegion, async () => {
      if (!root) {
        // the option endpoints are root's; an administrator reads the public price list
        const pub = await api.publicPricing();
        const groupRatio = pub.group_ratio && Object.keys(pub.group_ratio).length ? pub.group_ratio : { default: 1 };
        const served = new Set((pub.data || []).map((m) => m.model_name));
        return { rows: buildRows(publicEntries(pub), served, groupRatio), emptyVersion: "", groupRatio, usable: pub.usable_group || {} };
      }
      const [pricing, pub, opts] = await Promise.all([api.modelPricing(), api.publicPricing(), api.options().catch(() => ({}))]);
      let groupRatio = {};
      try { groupRatio = JSON.parse(opts.GroupRatio || "{}"); } catch { groupRatio = pub.group_ratio || {}; }
      if (!Object.keys(groupRatio).length) groupRatio = pub.group_ratio || { default: 1 };
      let usable = {};
      try { usable = JSON.parse(opts.UserUsableGroups || "{}"); } catch { usable = pub.usable_group || {}; }
      const served = new Set((pub.data || []).map((m) => m.model_name));
      return { rows: buildRows(pricing, served, groupRatio), emptyVersion: pricing.empty_version, groupRatio, usable };
    }, (d) => { data = d; return rowsView(); }, { skeleton: skeleton("rows", 8) });
    if (data) {
      groupsRegion.replaceChildren(table([
        { label: "Group", cell: (r) => r.group },
        { label: "Ratio", align: "right", cell: (r) => ratio(r.ratio) },
        { label: "Offered by the gateway", cell: (r) => (r.usable ? statusMark("on", "Yes") : statusMark("off", "No")) },
      ], Object.entries(data.groupRatio).map(([group, value]) => ({ group, ratio: value, usable: group in data.usable })), { caption: "Group ratios" }),
      h("p", { class: "note ops-after" }, "A group's ratio multiplies every price for customers in it. Keys made on the website always use the default group: the website refuses any other, even one the gateway offers. Change group ratios in the built-in dashboard."));
    }
  }

  const form = h("form", { class: "ops-filters", role: "search" }, seg, search, h("button", { class: "btn", type: "submit" }, "Search"));
  form.addEventListener("submit", (event) => { event.preventDefault(); state.q = search.value.trim(); state.page = 1; ctx.setQuery({ q: state.q }); draw(); });
  page.append(form, tableRegion, h("section", { class: "block" }, h("div", { class: "sec-head" }, h("h2", null, "Group ratios")), groupsRegion));
  load();
  return page;
}

