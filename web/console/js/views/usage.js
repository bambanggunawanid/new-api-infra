// Usage log: every request with tokens, latency and exact cost.
import { compact, h } from "/assets/js/site.js";
import * as api from "../api.js";
import { copyButton, dateTime, emptyState, modal, pageHead, pager, quotaMoney, segmented, spinner, table, toastError } from "../ui.js";

const DAY = 86400;
const PAGE_SIZE = 25;

function detail(row) {
  let other = {};
  try { other = JSON.parse(row.other || "{}"); } catch { other = {}; }
  const items = [
    ["Time", dateTime(row.created_at)],
    ["Model", row.model_name],
    ["Key", row.token_name || ""],
    ["Input tokens", (row.prompt_tokens || 0).toLocaleString()],
    ["Output tokens", (row.completion_tokens || 0).toLocaleString()],
    ["Cost", quotaMoney(row.quota, { precise: true })],
    ["Duration", `${row.use_time || 0} s`],
    other.frt ? ["Time to first token", `${Math.round(other.frt)} ms`] : null,
    ["Streamed", row.is_stream ? "Yes" : "No"],
    other.request_path ? ["Endpoint", other.request_path] : null,
    row.ip ? ["Client IP", row.ip] : null,
    ["Request ID", row.request_id || ""],
  ].filter(Boolean);
  modal({
    title: "Request details",
    body: h("div", null,
      h("dl", { class: "details" }, items.map(([k, v]) => [h("dt", null, k), h("dd", { class: k === "Request ID" || k === "Model" ? "mono" : null }, v)])),
      h("p", { class: "hint" }, "Quote the request ID when you contact support about this call.")),
    actions: [{ label: "Close", onClick: (close) => close() }],
  }).el.querySelector(".modal-foot").prepend(copyButton(() => row.request_id || "", "Copy request ID"));
}

export async function usageView() {
  const models = await api.userModels().catch(() => []);
  const state = { days: 7, model: "", key: "", page: 1 };
  const results = h("div", { class: "card" }, spinner());
  const summary = h("span", { class: "faint num" });

  async function load() {
    results.classList.add("refetch");
    const now = Math.floor(Date.now() / 1000);
    try {
      const data = await api.listLogs({
        p: state.page, page_size: PAGE_SIZE, type: 2,
        model_name: state.model, token_name: state.key,
        start_timestamp: state.days ? now - state.days * DAY : undefined, end_timestamp: now + 60,
      });
      const rows = data?.items || [];
      summary.textContent = `${(data?.total || 0).toLocaleString()} requests`;
      results.replaceChildren(
        table([
          { label: "Time", cell: (r) => dateTime(r.created_at) },
          { label: "Model", cell: (r) => r.model_name, cls: "mono" },
          { label: "Key", cell: (r) => r.token_name || "" },
          { label: "Input", align: "right", cell: (r) => compact(r.prompt_tokens || 0) },
          { label: "Output", align: "right", cell: (r) => compact(r.completion_tokens || 0) },
          { label: "Duration", align: "right", cell: (r) => `${r.use_time || 0} s` },
          { label: "Cost", align: "right", cell: (r) => quotaMoney(r.quota, { precise: true }) },
        ], rows, {
          onRow: detail,
          empty: emptyState("list", "No requests match", "Change the filters, or send a request with one of your keys."),
        }),
        pager({ page: state.page, pageSize: PAGE_SIZE, total: data?.total || 0, onPage: (p) => { state.page = p; load(); } }) || "");
    } catch (err) {
      toastError(err);
    } finally {
      results.classList.remove("refetch");
    }
  }

  const modelSelect = h("select", { class: "select", "aria-label": "Model" },
    h("option", { value: "" }, "All models"), (models || []).map((m) => h("option", { value: m }, m)));
  modelSelect.addEventListener("change", () => { state.model = modelSelect.value; state.page = 1; load(); });
  const keyInput = h("input", { class: "input", type: "search", placeholder: "Key name", "aria-label": "Key name" });
  let timer = 0;
  keyInput.addEventListener("input", () => {
    clearTimeout(timer);
    timer = setTimeout(() => { state.key = keyInput.value.trim(); state.page = 1; load(); }, 350);
  });

  const view = h("div", { class: "page" },
    pageHead("Usage", "Every request made with your keys. Select a row for its details."),
    h("div", { class: "filters" },
      segmented([{ label: "Today", value: 1 }, { label: "7 days", value: 7 }, { label: "30 days", value: 30 }, { label: "All time", value: 0 }], state.days,
        (value) => { state.days = value; state.page = 1; load(); }),
      modelSelect, keyInput, summary),
    results);
  await load();
  return view;
}
