// Providers (the gateway's "channels"): the upstream model services requests are sent to.
// List, test, read a balance, add, edit, replace a key, refresh the model list, switch on or
// off, delete one. Keys are write-only here: the console never asks the server for a stored
// key and never shows one. Never offered: "update all balances" (it switches off every
// provider whose balance reads zero) and "delete all disabled providers".
import { count, h, money, plural } from "/assets/js/site.js";
import {
  FieldError, Notice, confirmDialog, dialog, field, loadRegion, message, pageHead, pager, run, segmented, selectBox,
  skeleton, withMenu,
} from "/shared/ui.js";
import * as api from "../api.js";
import {
  confirmFlow, ratio, statusMark, table, typedConfirm, whenNode,
} from "../common.js";

// Provider types by the gateway's number. Only the first group can be added here; the rest
// need settings this console does not offer (Azure API version, Vertex regions, AWS keys).
const ADDABLE = [
  [1, "OpenAI or compatible"], [14, "Anthropic"], [24, "Google Gemini"], [20, "OpenRouter"], [43, "DeepSeek"],
  [48, "xAI"], [42, "Mistral"], [34, "Cohere"], [25, "Moonshot"], [40, "SiliconFlow"], [62, "vLLM"], [4, "Ollama"],
];
const OTHER_TYPES = {
  2: "Midjourney", 3: "Azure OpenAI", 5: "Midjourney Plus", 8: "Custom", 15: "Baidu", 16: "Zhipu", 17: "Alibaba", 18: "Xunfei",
  23: "Tencent", 26: "Zhipu v4", 27: "Perplexity", 31: "Yi", 33: "AWS Bedrock", 35: "MiniMax", 36: "Suno", 37: "Dify", 38: "Jina",
  39: "Cloudflare", 41: "Vertex AI", 44: "Moka", 45: "Volcengine", 46: "Baidu v2", 47: "Xinference", 49: "Coze", 50: "Kling",
  51: "Jimeng", 52: "Vidu", 53: "Submodel", 54: "Doubao video", 55: "Sora", 56: "Replicate", 57: "Codex", 58: "Advanced custom",
  59: "Sub2API", 60: "Another gateway", 61: "Task plugin", 63: "SGLang",
};
const TYPE_NAMES = { ...OTHER_TYPES, ...Object.fromEntries(ADDABLE) };
export function typeName(type) { return TYPE_NAMES[type] || `Type ${type}`; }

function providerState(c) {
  if (Number(c.status) === 1) return statusMark("on", "On");
  if (Number(c.status) === 3) return statusMark("warn", "Off after errors");
  return statusMark("off", "Off");
}
function modelList(text) {
  return String(text || "").split(",").map((m) => m.trim()).filter(Boolean);
}

// A pasted provider key must not go into the search: the server answers "found" for an
// exact key match, which would confirm a key to anyone who can see this screen.
function looksLikeKey(text) {
  const t = text.trim();
  if (/^(sk-|nap_|AIza|xai-|gsk_|pk-|rk-)/.test(t)) return true;
  return t.length >= 28 && !/\s/.test(t) && /\d/.test(t) && /[A-Za-z]/.test(t) && !/^https?:/.test(t);
}

function parseMapping(text, control) {
  const t = text.trim();
  if (!t) return "";
  let obj;
  try { obj = JSON.parse(t); } catch { throw new FieldError(control, "This is not valid JSON. Example: {\"gpt-4o\": \"gpt-4o-2024-08-06\"}"); }
  if (!obj || typeof obj !== "object" || Array.isArray(obj) || Object.values(obj).some((v) => typeof v !== "string")) {
    throw new FieldError(control, "Use pairs of model IDs: {\"name customers send\": \"name the provider knows\"}.");
  }
  return JSON.stringify(obj);
}

function intField(value, control, { min = 0, max = 1e6, label }) {
  const t = String(value).trim();
  if (t === "") return 0;
  if (!/^-?\d+$/.test(t)) throw new FieldError(control, `${label} must be a whole number.`);
  const n = Number(t);
  if (n < min || n > max) throw new FieldError(control, `${label} must be from ${min} to ${max}.`);
  return n;
}

// ---- add ----------------------------------------------------------------------------------------

async function addDialog(reload) {
  let bases = {};
  try { bases = await api.defaultBaseUrls(); } catch { bases = {}; }
  let groups = ["default"];
  try { const g = await api.groups(); if (Array.isArray(g) && g.length) groups = g; } catch { /* keep default */ }
  const name = h("input", { class: "input", type: "text", autocomplete: "off", spellcheck: false });
  const type = h("select", { class: "select" }, ADDABLE.map(([v, l]) => h("option", { value: String(v) }, l)));
  const base = h("input", { class: "input", type: "url", autocomplete: "off", spellcheck: false, placeholder: bases["1"] || "" });
  const key = h("textarea", { class: "input mono", rows: 3, autocomplete: "off", spellcheck: false, autocapitalize: "none" });
  const models = h("textarea", { class: "input mono", rows: 3, spellcheck: false, autocapitalize: "none", placeholder: "gpt-4o-mini, gpt-4o" });
  const group = h("select", { class: "select" }, groups.map((g) => h("option", { value: g, selected: g === "default" }, g)));
  const priority = h("input", { class: "input num", type: "text", inputmode: "numeric", value: "0" });
  const weight = h("input", { class: "input num", type: "text", inputmode: "numeric", value: "0" });
  const fetchBtn = h("button", { class: "btn btn-sm", type: "button" }, "Fetch models from the provider");
  type.addEventListener("change", () => { base.placeholder = bases[type.value] || ""; });
  fetchBtn.addEventListener("click", () => run(fetchBtn, async () => {
    if (!key.value.trim()) throw new FieldError(key, "Enter the key first: the provider is asked with it.");
    const list = await api.fetchModels({ baseUrl: base.value.trim(), type: Number(type.value), key: key.value.trim().split("\n")[0].trim() });
    const names = (Array.isArray(list) ? list : []).map(String).filter(Boolean);
    if (!names.length) throw new Notice("The provider returned no models. Type the model IDs yourself.");
    models.value = names.join(", ");
  }, { fallback: "The provider could not be asked for its models." }));

  dialog({
    name: "add-provider", title: "Add provider", wide: true,
    body: [
      h("p", { class: "dialog-text" }, "New providers start switched off. Test one, then switch it on, so customers never reach a provider that does not work."),
      field("Name", name, "Only operators see it."),
      field("Type", type, "How the gateway talks to it. For Azure, Vertex AI, AWS Bedrock and others, use the built-in dashboard.", { wrap: selectBox(type) }),
      field("Base URL", base, "Empty uses the type's usual address shown in the box."),
      field("Key", key, "Write-only: the console never shows it again. Several keys, one per line, are used in turn by one provider."),
      field("Models", models, "Model IDs this provider serves, separated by commas.", { labelEnd: fetchBtn }),
      field("Group", group, "Customers in this group can use it.", { wrap: selectBox(group) }),
      h("div", { class: "ops-pair" },
        field("Priority", priority, "Higher is tried first."),
        field("Weight", weight, "Share among equal priority.")),
    ],
    submitLabel: "Add provider",
    onSubmit: async (ctl) => {
      const label = name.value.trim();
      if (!label) throw new FieldError(name, "Give the provider a name.");
      const keys = key.value.split("\n").map((k) => k.trim()).filter(Boolean);
      if (!keys.length) throw new FieldError(key, "Enter the provider's key.");
      const list = modelList(models.value.replace(/\n/g, ","));
      if (!list.length) throw new FieldError(models, "Enter at least one model ID.");
      const url = base.value.trim();
      if (url && !/^https?:\/\/\S+$/.test(url)) throw new FieldError(base, "Enter a full address starting with https:// or http://.");
      const body = {
        mode: keys.length > 1 ? "multi_to_single" : "single",
        ...(keys.length > 1 ? { multi_key_mode: "random" } : {}),
        channel: {
          name: label, type: Number(type.value), key: keys.join("\n"), base_url: url, models: list.join(","),
          group: group.value, priority: intField(priority.value, priority, { min: -1000, max: 1000, label: "Priority" }),
          weight: intField(weight.value, weight, { min: 0, max: 1000, label: "Weight" }),
          test_model: list[0], auto_ban: 1, status: 2,
        },
      };
      await api.createChannel(body);
      key.value = "";
      await ctl.close("submit");
      await reload();
      message(`${label} was added and is switched off. Test it from its actions, then switch it on.`);
    },
  });
}

// ---- edit ------------------------------------------------------------------------------------------

function editDialog(c, reload) {
  const name = h("input", { class: "input", type: "text", value: c.name || "", autocomplete: "off", spellcheck: false });
  const base = h("input", { class: "input", type: "url", value: c.base_url || "", autocomplete: "off", spellcheck: false });
  const models = h("textarea", { class: "input mono", rows: 4, spellcheck: false, autocapitalize: "none" }, modelList(c.models).join(", "));
  const mapping = h("textarea", { class: "input mono", rows: 3, spellcheck: false, autocapitalize: "none", placeholder: "{\"gpt-4o\": \"gpt-4o-2024-08-06\"}" }, c.model_mapping || "");
  const group = h("input", { class: "input", type: "text", value: c.group || "default", spellcheck: false, autocapitalize: "none" });
  const priority = h("input", { class: "input num", type: "text", inputmode: "numeric", value: String(c.priority ?? 0) });
  const weight = h("input", { class: "input num", type: "text", inputmode: "numeric", value: String(c.weight ?? 0) });
  const testModel = h("input", { class: "input mono", type: "text", value: c.test_model || "", spellcheck: false, autocapitalize: "none" });
  const tag = h("input", { class: "input", type: "text", value: c.tag || "", spellcheck: false });
  const remark = h("textarea", { class: "input", rows: 2 }, c.remark || "");
  const autoBan = h("input", { type: "checkbox", checked: Number(c.auto_ban) === 1 });
  dialog({
    name: "edit-provider", title: `Edit ${c.name}`, wide: true,
    body: [
      field("Name", name),
      field("Base URL", base, "Changing it needs the root account."),
      field("Models", models, "Model IDs, separated by commas."),
      field("Model mapping", mapping, "Optional JSON: the name customers send, then the name this provider knows."),
      field("Groups", group, "Comma-separated customer groups that may use it."),
      h("div", { class: "ops-pair" }, field("Priority", priority, "Higher is tried first."), field("Weight", weight, "Share among equal priority.")),
      field("Test model", testModel, "Used by Test. Empty: the first model."),
      field("Tag", tag, "Optional label."),
      field("Remark", remark, "Only operators see this."),
      h("label", { class: "check" }, autoBan, h("span", null, "Switch it off automatically after errors that mean a dead key")),
    ],
    submitLabel: "Save changes",
    onSubmit: async (ctl) => {
      const next = {
        name: name.value.trim(),
        base_url: base.value.trim(),
        models: modelList(models.value.replace(/\n/g, ",")).join(","),
        model_mapping: parseMapping(mapping.value, mapping),
        group: group.value.split(",").map((g) => g.trim()).filter(Boolean).join(","),
        priority: intField(priority.value, priority, { min: -1000, max: 1000, label: "Priority" }),
        weight: intField(weight.value, weight, { min: 0, max: 1000, label: "Weight" }),
        test_model: testModel.value.trim(),
        tag: tag.value.trim(),
        remark: remark.value.trim(),
        auto_ban: autoBan.checked ? 1 : 0,
      };
      if (!next.name) throw new FieldError(name, "Enter a name.");
      if (!next.models) throw new FieldError(models, "Enter at least one model ID.");
      if (!next.group) throw new FieldError(group, "Enter at least one group.");
      if (next.base_url && !/^https?:\/\/\S+$/.test(next.base_url)) throw new FieldError(base, "Enter a full address starting with https:// or http://.");
      const before = {
        name: c.name || "", base_url: c.base_url || "", models: modelList(c.models).join(","), model_mapping: c.model_mapping || "",
        group: c.group || "", priority: Number(c.priority) || 0, weight: Number(c.weight) || 0, test_model: c.test_model || "",
        tag: c.tag || "", remark: c.remark || "", auto_ban: Number(c.auto_ban) || 0,
      };
      // The server writes only what is sent; send what changed.
      const body = { id: c.id };
      for (const [k, v] of Object.entries(next)) if (v !== before[k]) body[k] = v;
      if (Object.keys(body).length === 1) throw new Notice("Nothing changed.");
      await api.updateChannel(body);
      await ctl.close("submit");
      await reload();
      message(`${next.name} saved.`);
    },
  });
}

// ---- key -----------------------------------------------------------------------------------------

function keyDialog(c, reload) {
  const multi = Boolean(c.channel_info?.is_multi_key);
  const key = h("textarea", { class: "input mono", rows: 3, autocomplete: "off", spellcheck: false, autocapitalize: "none" });
  const mode = { value: multi ? "append" : "replace" };
  const seg = multi ? segmented([{ value: "append", label: "Add keys" }, { value: "replace", label: "Replace all keys" }], mode.value, (v) => { mode.value = v; }, { label: "What to do", class: "seg-stretch" }) : null;
  confirmFlow({
    name: "provider-key", title: `Replace key of ${c.name}`,
    body: [
      multi ? h("div", { class: "field" }, h("span", { class: "field-label" }, `This provider holds ${plural(c.channel_info.multi_key_size || 0, "key")}`), seg) : null,
      field(multi ? "Keys" : "New key", key, multi ? "One key per line." : "The old key is removed from the server. The console never shows keys."),
    ],
    review: async () => {
      const keys = key.value.split("\n").map((k) => k.trim()).filter(Boolean);
      if (!keys.length) throw new FieldError(key, "Enter the key.");
      if (!multi && keys.length > 1) throw new FieldError(key, "Enter one key. For several keys, add a new provider with one key per line.");
      const lines = multi && mode.value === "append"
        ? [`Add ${plural(keys.length, "key")} to ${c.name}? Duplicates are skipped.`]
        : [`Replace ${multi ? "every key" : "the key"} of ${c.name}? Requests use the new ${plural(keys.length, "key")} at once and the old ${multi ? "keys are" : "key is"} removed.`];
      return { lines, confirmLabel: multi && mode.value === "append" ? "Add keys" : "Replace key", danger: !(multi && mode.value === "append"), keys };
    },
    commit: async (_c, r) => {
      await api.updateChannel({ id: c.id, key: r.keys.join("\n"), ...(multi && mode.value === "append" ? { key_mode: "append" } : {}) });
      key.value = "";
      return `The key of ${c.name} was changed. Test it now.`;
    },
    onDone: async (text) => { await reload(); message(text); },
  });
}

// ---- models from the provider -----------------------------------------------------------------------

async function fetchModelsDialog(c, reload) {
  const fetched = (await api.fetchStoredModels(c.id) || []).map(String).filter(Boolean);
  const current = modelList(c.models);
  const all = [...new Set([...current, ...fetched])].sort();
  if (!all.length) throw new Notice(`${c.name} returned no models.`);
  const boxes = all.map((m) => {
    const input = h("input", { type: "checkbox", checked: current.includes(m), value: m });
    return h("label", { class: "check" }, input, h("span", { class: "mono" }, m, fetched.includes(m) ? null : h("span", { class: "quiet" }, " not offered by the provider")));
  });
  const fresh = fetched.filter((m) => !current.includes(m));
  const selectAll = h("button", { class: "link-btn", type: "button", onclick: () => boxes.forEach((b) => { b.querySelector("input").checked = true; }) }, "Select all");
  dialog({
    name: "provider-models", title: `Models of ${c.name}`, wide: true,
    body: [
      h("p", { class: "dialog-text" }, `The provider offers ${plural(fetched.length, "model")}; ${count(fresh.length)} of them ${fresh.length === 1 ? "is" : "are"} not in the list yet. Checked models are served.`),
      h("div", { class: "checklist-head" }, h("span", null, `${count(all.length)} models`), selectAll),
      h("div", { class: "checklist ops-checklist" }, boxes),
    ],
    submitLabel: "Save model list",
    onSubmit: async (ctl) => {
      const chosen = boxes.map((b) => b.querySelector("input")).filter((i) => i.checked).map((i) => i.value);
      if (!chosen.length) throw new Notice("Check at least one model.");
      await api.updateChannel({ id: c.id, models: chosen.join(",") });
      await ctl.close("submit");
      await reload();
      message(`${c.name} now serves ${plural(chosen.length, "model")}.`);
    },
  });
}

// ---- row actions -----------------------------------------------------------------------------------------

async function testProvider(c, reload) {
  try {
    const res = await api.testChannel(c.id, c.test_model || undefined);
    await reload();
    const secs = Number(res?.time);
    const took = !Number.isFinite(secs) ? "" : secs < 1 ? ` in ${count(Math.max(1, Math.round(secs * 1000)))} ms` : ` in ${ratio(Math.round(secs * 100) / 100)} s`;
    message(`${c.name} answered${took}.`);
  } catch (err) {
    if (err.code === "AUTH_UNAUTHORIZED") throw err;
    await reload();
    throw new Notice(`${c.name} failed the test: ${err.serverMessage || err.message}`);
  }
}

async function balanceOf(c) {
  const res = await api.channelBalance(c.id);
  if (res && res.raw_response !== undefined && res.balance === undefined) {
    message(`${c.name} answered, but not with a balance this console can read.`);
    return;
  }
  const detail = res?.balance_detail || {};
  if (detail.unlimited) { message(`${c.name} reports no balance limit.`); return; }
  const usd = Number(res?.balance ?? detail.amount);
  if (!Number.isFinite(usd)) { message(`${c.name} did not report a balance.`); return; }
  message(`${c.name} reports a balance of US$ ${usd.toFixed(2)}, about ${money(usd)} at the site's rate. Some providers answer zero when they offer no balance query.`);
}

async function toggle(c, reload) {
  const on = Number(c.status) !== 1;
  if (!on) {
    const ok = await confirmDialog({
      title: `Switch off ${c.name}?`,
      message: `Requests for its ${plural(modelList(c.models).length, "model")} go to other providers, or fail when none is left.`,
      confirmLabel: `Switch off ${c.name}`,
    });
    if (!ok) return;
  }
  await api.setChannelStatus(c.id, on ? 1 : 2);
  await reload();
  message(on ? `${c.name} is switched on. Customers' requests can reach it now.` : `${c.name} is switched off.`);
}

async function remove(c, reload) {
  const ok = await typedConfirm({
    title: `Delete ${c.name}?`,
    text: `The provider and its stored ${c.channel_info?.is_multi_key ? "keys" : "key"} are deleted for good. Requests for its models go to other providers, or fail when none is left. Switching it off keeps it instead.`,
    word: c.name, confirmLabel: `Delete ${c.name}`,
  });
  if (!ok) return;
  await api.deleteChannel(c.id);
  await reload();
  message(`${c.name} is deleted.`);
}

function actionsMenu(c, reload) {
  const btn = h("button", { class: "btn btn-sm", type: "button", "aria-label": `Actions for ${c.name}` }, "Actions");
  const act = (fn, fallback) => () => run(btn, () => fn(c, reload), { fallback });
  const items = [
    { label: "Test", onSelect: act(testProvider, "The test could not run.") },
    c.channel_info?.is_multi_key ? null : { label: "Check balance", onSelect: act(balanceOf, "The balance could not be read.") },
    "hr",
    { label: "Edit", onSelect: () => editDialog(c, reload) },
    { label: c.channel_info?.is_multi_key ? "Add or replace keys" : "Replace key", onSelect: () => keyDialog(c, reload) },
    { label: "Fetch models", onSelect: act(fetchModelsDialog, "The provider could not be asked for its models.") },
    "hr",
    { label: Number(c.status) === 1 ? "Switch off" : "Switch on", onSelect: act(toggle) },
    { label: "Delete", onSelect: act(remove) },
  ];
  return withMenu(btn, { label: `Actions for ${c.name}`, items });
}

export async function providersView(ctx) {
  const q = ctx.query;
  const filters = { q: q.get("q") || "", status: q.get("status") || "", page: Number(q.get("p")) || 1 };
  const size = 25;
  const search = h("input", { class: "input", type: "search", placeholder: "Name, ID or address", value: filters.q, "aria-label": "Search providers" });
  const statusSelect = h("select", { class: "select", "aria-label": "State" },
    [["", "On and off"], ["enabled", "On"], ["disabled", "Off"]].map(([v, l]) => h("option", { value: v, selected: v === filters.status }, l)));
  const region = h("div", { class: "ops-region" });
  const load = () => {
    ctx.setQuery({ q: filters.q, status: filters.status, p: filters.page > 1 ? filters.page : null });
    const query = { p: filters.page, page_size: size, status: filters.status, sort_by: "priority", sort_order: "desc" };
    const call = filters.q ? api.searchChannels({ ...query, keyword: filters.q }) : api.channels(query);
    return loadRegion(region, () => call, (data) => {
      const items = data.items || [];
      if (!items.length) {
        return h("div", { class: "empty ops-empty" }, h("h2", null, filters.q || filters.status ? "No providers match" : "No providers yet"),
          h("p", null, "Customers' requests need at least one provider that is switched on."));
      }
      return [
        table([
          { label: "Provider", cls: "wrap", cell: (c) => h("span", { class: "ops-name" }, h("strong", null, c.name), h("span", { class: "quiet" }, ` ID ${c.id}`)) },
          { label: "Type", cls: "ops-hide-phone", cell: (c) => typeName(c.type) },
          { label: "State", cell: providerState },
          { label: "Priority", align: "right", cls: "ops-hide-phone", cell: (c) => count(c.priority || 0) },
          { label: "Models", align: "right", cls: "ops-hide-phone", cell: (c) => count(modelList(c.models).length) },
          { label: "Response", align: "right", cls: "ops-hide-phone", cell: (c) => (Number(c.test_time) ? `${count(c.response_time)} ms` : h("span", { class: "quiet" }, "Not tested")) },
          { label: "Last test", cls: "ops-hide-phone", cell: (c) => whenNode(c.test_time, "Never") },
          { label: "", head: "sr-only", align: "right", cell: (c) => actionsMenu(c, load) },
        ], items, { caption: "Providers", class: "ops-providers" }),
        pager({ page: filters.page, pageSize: size, total: Number(data.total) || items.length, onPage: (p) => { filters.page = p; load(); } }),
      ];
    }, { skeleton: skeleton("rows", 5) });
  };
  statusSelect.addEventListener("change", () => { filters.status = statusSelect.value; filters.page = 1; load(); });
  const form = h("form", { class: "ops-filters", role: "search" }, search, selectBox(statusSelect), h("button", { class: "btn", type: "submit" }, "Search"));
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    const text = search.value.trim();
    if (looksLikeKey(text)) {
      search.value = "";
      message("That looks like a key. Search by name, ID or address instead: keys are never searched here.", { kind: "error" });
      return;
    }
    filters.q = text;
    filters.page = 1;
    load();
  });
  const add = h("button", { class: "btn btn-primary", type: "button" }, "Add provider");
  add.addEventListener("click", () => run(add, () => addDialog(load)));
  load();
  return h("div", { class: "page" },
    pageHead("Providers", "The model services that answer customers' requests. Higher priority is tried first.", add),
    form, region,
    h("p", { class: "note ops-after" }, "Provider keys are write-only here. Balances are read one provider at a time; reading all at once can switch providers off."));
}
