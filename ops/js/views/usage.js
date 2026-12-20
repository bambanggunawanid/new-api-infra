// Usage: every customer's requests, filtered by period, customer, key name, model and
// kind, with the period's spend and one request's details.
import { codeLine, count, duration, h, plural, zoneLabel } from "/assets/js/site.js";
import {
  dialog, field, loadRegion, pageHead, pager, segmented, selectBox, skeleton,
} from "/shared/ui.js";
import * as api from "../api.js";
import {
  facts, nowSeconds, parseOther, ratio, startOfToday, table, unitsMoney, whenNode,
} from "../common.js";

const KINDS = [["2", "Requests"], ["5", "Errors"], ["1", "Credit changes"], ["0", "Everything"]];
const KIND_WORD = { 1: "Credit", 2: "Request", 3: "Account change", 4: "System", 5: "Error", 6: "Refund", 7: "Sign-in" };

function details(row) {
  const other = parseOther(row.other);
  const isError = row.type === 5;
  dialog({
    name: "request", title: row.model_name || KIND_WORD[row.type] || "Log entry", wide: true, cancelLabel: "Close",
    body: [
      facts([
        ["Time", whenNode(row.created_at)],
        ["Customer", row.user_id ? h("a", { class: "link", href: `#/customers?id=${encodeURIComponent(row.user_id)}` }, row.username || `ID ${row.user_id}`) : (row.username || "")],
        ["Kind", KIND_WORD[row.type] || String(row.type)],
        row.token_name ? ["Key", row.token_name] : null,
        row.model_name ? ["Model", h("span", { class: "mono" }, row.model_name)] : null,
        row.channel_name || row.channel ? ["Provider", `${row.channel_name || ""}${row.channel ? ` (ID ${row.channel})` : ""}`.trim()] : null,
        row.type === 2 ? ["Tokens", `${count(row.prompt_tokens)} in, ${count(row.completion_tokens)} out`] : null,
        row.type === 2 ? ["Cost", h("span", { class: "num strong" }, unitsMoney(row.quota, { exact: true }))] : null,
        row.use_time ? ["Duration", duration(row.use_time)] : null,
        row.type === 2 ? ["Streamed", row.is_stream ? "Yes" : "No"] : null,
        row.group ? ["Group", row.group] : null,
        other.request_path ? ["Path", h("span", { class: "mono" }, other.request_path)] : null,
        row.type === 2 && other.model_ratio !== undefined ? ["Ratios", `model ${ratio(other.model_ratio)}, output ${ratio(other.completion_ratio)}, group ${ratio(other.group_ratio)}${Number(other.model_price) > 0 ? `, price per request ${ratio(other.model_price)}` : ""}`] : null,
        isError && other.status_code ? ["Status", String(other.status_code)] : null,
        row.content ? [isError ? "Error" : "Text", h("span", { class: "wrap-any" }, row.content)] : null,
        row.request_id ? ["Request ID", codeLine(row.request_id)] : null,
      ]),
    ],
  });
}

export async function usageView(ctx) {
  const q = ctx.query;
  const f = {
    days: ["1", "7", "30"].includes(q.get("days")) ? q.get("days") : "1",
    user: q.get("user") || "", key: q.get("key") || "", model: q.get("model") || "",
    type: KINDS.some(([v]) => v === q.get("type")) ? q.get("type") : "2",
    page: Number(q.get("p")) || 1,
  };
  const size = 50;
  const user = h("input", { class: "input", type: "text", value: f.user, autocomplete: "off", spellcheck: false, autocapitalize: "none" });
  const key = h("input", { class: "input", type: "text", value: f.key, autocomplete: "off", spellcheck: false });
  const model = h("input", { class: "input mono", type: "text", value: f.model, autocomplete: "off", spellcheck: false, autocapitalize: "none" });
  const kind = h("select", { class: "select" }, KINDS.map(([v, l]) => h("option", { value: v, selected: v === f.type }, l)));
  const period = segmented([{ value: "1", label: "Today" }, { value: "7", label: "7 days" }, { value: "30", label: "30 days" }], f.days, (v) => { f.days = v; f.page = 1; load(); }, { label: "Period" });
  const totals = h("div", { class: "ops-region" });
  const region = h("div", { class: "ops-region" });

  const range = () => {
    const start = f.days === "1" ? startOfToday() : startOfToday() - (Number(f.days) - 1) * 86400;
    return { start_timestamp: start, end_timestamp: nowSeconds() };
  };
  function load() {
    ctx.setQuery({ days: f.days === "1" ? null : f.days, user: f.user, key: f.key, model: f.model, type: f.type === "2" ? null : f.type, p: f.page > 1 ? f.page : null });
    const filters = { ...range(), username: f.user, token_name: f.key, model_name: f.model };
    loadRegion(totals, () => api.logStat(filters), (s) => h("dl", { class: "ops-figs" },
      h("div", null, h("dt", null, "Customer spend in the period"), h("dd", { class: "num" }, unitsMoney(s.quota))),
      h("div", null, h("dt", null, "Requests per minute now"), h("dd", { class: "num" }, count(s.rpm))),
      h("div", null, h("dt", null, "Tokens per minute now"), h("dd", { class: "num" }, count(s.tpm)))), { skeleton: skeleton("lines") });
    loadRegion(region, () => api.logs({ ...filters, type: f.type === "0" ? undefined : f.type, p: f.page, page_size: size }), (data) => {
      const items = data.items || [];
      if (!items.length) return h("div", { class: "empty ops-empty" }, h("h2", null, "Nothing in this period"), h("p", null, "Change the period or the filters."));
      return [
        table([
          { label: "Time", cls: "t", cell: (r) => whenNode(r.created_at) },
          { label: "Customer", cls: "u wrap", cell: (r) => r.username || "" },
          { label: "Key", cls: "k", cell: (r) => r.token_name || "" },
          { label: "Model", cls: "m mono", cell: (r) => r.model_name || h("span", { class: "quiet" }, KIND_WORD[r.type] || "") },
          { label: "In", align: "right", cls: "tin", cell: (r) => (r.type === 2 ? count(r.prompt_tokens) : "") },
          { label: "Out", align: "right", cls: "tout", cell: (r) => (r.type === 2 ? count(r.completion_tokens) : "") },
          { label: "Cost", align: "right", cls: "cost", cell: (r) => (r.type === 2 ? unitsMoney(r.quota, { cost: true }) : r.type === 5 ? h("span", { class: "quiet" }, "Error") : "") },
          { label: "Provider", cls: "p ops-hide-phone", cell: (r) => r.channel_name || "" },
        ], items, { caption: "Requests", class: "ops-reqs", onRow: details }),
        pager({ page: f.page, pageSize: size, total: Number(data.total) || items.length, onPage: (p) => { f.page = p; load(); } }),
        h("p", { class: "note ops-after" }, `${plural(Number(data.total) || items.length, "entry", "entries")} in the period. Times in ${zoneLabel()}. Open one for its details.`),
      ];
    }, { skeleton: skeleton("rows", 8) });
  }

  const form = h("form", { class: "ops-usage-filters" },
    field("Customer", user, "Exact username."), field("Key name", key), field("Model ID", model),
    field("Show", kind, null, { wrap: selectBox(kind) }),
    h("div", { class: "ops-usage-go" }, h("button", { class: "btn btn-primary", type: "submit" }, "Apply")));
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    Object.assign(f, { user: user.value.trim(), key: key.value.trim(), model: model.value.trim(), type: kind.value, page: 1 });
    load();
  });
  load();
  return h("div", { class: "page" },
    pageHead("Usage", "Every customer's requests, newest first.", period),
    form, totals, region);
}
