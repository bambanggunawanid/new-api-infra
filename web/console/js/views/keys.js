// API keys: list, create (shown once), edit limits, pause, delete.
import { config, h, icon } from "/assets/js/site.js";
import * as api from "../api.js";
import { confirmDialog, copyButton, dateOnly, emptyState, field, modal, pageHead, quotaMoney, quotaToUsd, run, table, toast, usdToQuota } from "../ui.js";

const STATUS = {
  1: { label: "Active", cls: "pill-good" },
  2: { label: "Paused", cls: "" },
  3: { label: "Expired", cls: "pill-warn" },
  4: { label: "Cap reached", cls: "pill-bad" },
};

function statusPill(key) {
  const s = STATUS[key.status] || { label: "Unknown", cls: "" };
  return h("span", { class: `pill ${s.cls}` }, h("span", { class: "dot" }), s.label);
}

function budgetCell(key) {
  if (key.unlimited_quota) return h("div", null, h("div", { class: "num" }, `${quotaMoney(key.used_quota, { precise: true })} used`), h("div", { class: "faint small" }, "No cap (limited by your balance)"));
  const used = Number(key.used_quota) || 0;
  const left = Math.max(0, Number(key.remain_quota) || 0);
  const cap = used + left;
  const ratio = cap > 0 ? used / cap : 0;
  const level = ratio >= 0.95 ? "bad" : ratio >= 0.8 ? "warn" : "ok";
  return h("div", { class: "budget" },
    h("div", { class: `meter meter-${level}`, role: "img", "aria-label": `${Math.round(ratio * 100)}% of the cap used` },
      h("span", { class: "meter-fill", style: { width: `${Math.min(100, ratio * 100)}%` } })),
    h("div", { class: "small num" }, `${quotaMoney(used, { precise: true })} of ${quotaMoney(cap)}`));
}

function toDateInput(unix) {
  if (!unix || unix < 0) return "";
  const d = new Date(unix * 1000);
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
}
function fromDateInput(value) {
  if (!value) return -1;
  const d = new Date(`${value}T23:59:59`);
  return Math.floor(d.getTime() / 1000);
}

function keyForm(key, models) {
  const editing = Boolean(key);
  const name = h("input", { class: "input", required: true, maxLength: 50, value: key?.name || "", placeholder: "e.g. production-backend" });
  const capped = h("input", { type: "checkbox", checked: key ? !key.unlimited_quota : true });
  const amount = h("input", {
    class: "input num", type: "number", min: "0", step: "0.01", inputMode: "decimal", required: true,
    value: key ? quotaToUsd(key.remain_quota).toFixed(2) : Number(config.console.defaultKeyCapUsd || 5).toFixed(2),
  });
  const amountField = field(editing ? "Budget left (USD)" : "Spend cap (USD)", amount,
    editing ? "What this key may still spend. Raise it to top the key up." : "The key stops answering once it has spent this much.");
  const syncCap = () => { amountField.hidden = !capped.checked; amount.required = capped.checked; };
  capped.addEventListener("change", syncCap);
  syncCap();

  const expiry = h("input", { class: "input", type: "date", value: toDateInput(key?.expired_time) });
  const limitModels = h("input", { type: "checkbox", checked: Boolean(key?.model_limits_enabled) });
  const chosen = new Set((key?.model_limits || "").split(",").map((m) => m.trim()).filter(Boolean));
  const modelList = h("div", { class: "checklist-box" }, models.length
    ? models.map((m) => h("label", { class: "check" }, h("input", { type: "checkbox", value: m, checked: chosen.has(m) }), h("span", { class: "mono small" }, m)))
    : h("p", { class: "muted small" }, "No models are available to your account yet."));
  const modelsField = h("div", { class: "field" }, modelList);
  const syncModels = () => { modelsField.hidden = !limitModels.checked; };
  limitModels.addEventListener("change", syncModels);
  syncModels();
  const ips = h("textarea", { class: "textarea input-mono", rows: 3, placeholder: "203.0.113.10\n198.51.100.0/24", value: key?.allow_ips || "" });

  const body = h("div", { class: "form-grid" },
    field("Name", name, "Only you see this. Use one key per app or environment."),
    h("label", { class: "check" }, capped, h("span", null, "Limit what this key can spend (recommended)")),
    amountField,
    field("Expires on", expiry, "Leave empty for a key that does not expire."),
    h("label", { class: "check" }, limitModels, h("span", null, "Allow only certain models")),
    modelsField,
    field("Allowed IP addresses", ips, "One address or CIDR range per line. Leave empty to allow any address."));

  function read() {
    const selected = [...modelList.querySelectorAll("input:checked")].map((i) => i.value);
    if (limitModels.checked && selected.length === 0) throw new Error("Pick at least one model, or switch the model limit off.");
    const usd = Number(amount.value);
    if (capped.checked && !(usd >= 0)) throw new Error("Enter the amount in USD.");
    return {
      ...(editing ? { id: key.id } : {}),
      name: name.value.trim(),
      unlimited_quota: !capped.checked,
      remain_quota: capped.checked ? usdToQuota(usd) : 0,
      expired_time: fromDateInput(expiry.value),
      model_limits_enabled: limitModels.checked,
      model_limits: limitModels.checked ? selected.join(",") : "",
      allow_ips: ips.value.trim(),
      group: key?.group || "",
    };
  }
  return { body, read, name };
}

function showSecret(secret, name) {
  modal({
    title: "Copy your API key",
    body: h("div", { class: "form-grid" },
      h("p", { class: "muted" }, `This is the key "${name}". Store it in your secret manager now. You can reveal it again later from the key list.`),
      h("div", { class: "secret mono" }, secret),
      h("div", { class: "row" }, copyButton(() => secret, "Copy key"), h("a", { class: "btn", href: "#/quickstart" }, "Open the quickstart"))),
    actions: [{ label: "Done", kind: "primary", onClick: (close) => close() }],
  });
}

export async function keysView() {
  const [list, models] = await Promise.all([api.listKeys(1, 100), api.userModels().catch(() => [])]);
  let keys = list?.items || [];
  const body = h("div", { class: "card" });

  async function reload() {
    keys = (await api.listKeys(1, 100))?.items || [];
    draw();
  }

  function openCreate() {
    const form = keyForm(null, models || []);
    modal({
      title: "Create an API key",
      body: form.body,
      actions: [
        { label: "Cancel", onClick: (close) => close() },
        {
          label: "Create key", kind: "primary", submit: true,
          onClick: async (close) => {
            const payload = form.read();
            const before = new Set(keys.map((k) => k.id));
            await api.createKey(payload);
            await reload();
            close();
            // The create call does not return the key; find the new row and reveal it.
            const created = keys.filter((k) => !before.has(k.id) && k.name === payload.name).sort((a, b) => b.id - a.id)[0];
            if (created) showSecret(await api.revealKey(created.id), created.name);
            else toast("Key created");
          },
        },
      ],
    });
  }

  function openEdit(key) {
    const form = keyForm(key, models || []);
    modal({
      title: `Edit "${key.name}"`,
      body: form.body,
      actions: [
        { label: "Cancel", onClick: (close) => close() },
        { label: "Save changes", kind: "primary", submit: true, onClick: async (close) => { await api.updateKey(form.read()); await reload(); close(); toast("Key updated"); } },
      ],
    });
  }

  async function toggle(key, button) {
    await run(button, async () => {
      await api.setKeyStatus(key.id, key.status === 1 ? 2 : 1);
      await reload();
      toast(key.status === 1 ? "Key paused" : "Key active again");
    });
  }

  async function remove(key) {
    const ok = await confirmDialog({
      title: `Delete "${key.name}"?`,
      message: "Apps using this key stop working immediately. This cannot be undone.",
      confirmLabel: "Delete key", danger: true,
    });
    if (!ok) return;
    try { await api.deleteKey(key.id); await reload(); toast("Key deleted"); } catch (err) { toast(err.message, "error"); }
  }

  function draw() {
    body.replaceChildren(table([
      { label: "Name", cell: (k) => h("div", null, h("div", { class: "strong" }, k.name), h("div", { class: "faint small mono" }, `sk-${k.key}`)) },
      { label: "Status", cell: statusPill },
      { label: "Spend", cell: budgetCell },
      { label: "Limits", cell: (k) => h("div", { class: "small muted" },
        [k.model_limits_enabled ? `${k.model_limits.split(",").filter(Boolean).length} models` : "All models",
          k.allow_ips ? "IP allow-list" : null,
          k.expired_time > 0 ? `Expires ${dateOnly(k.expired_time)}` : null].filter(Boolean).join(" · ")) },
      { label: "Last used", cell: (k) => (k.accessed_time > k.created_time ? dateOnly(k.accessed_time) : "Never") },
      {
        label: "", align: "right", cell: (k) => {
          const pause = h("button", { class: "btn btn-ghost btn-icon btn-sm", type: "button", title: k.status === 1 ? "Pause key" : "Activate key", "aria-label": k.status === 1 ? `Pause ${k.name}` : `Activate ${k.name}` }, icon(k.status === 1 ? "pause" : "play", 15));
          pause.addEventListener("click", () => toggle(k, pause));
          const reveal = h("button", { class: "btn btn-ghost btn-icon btn-sm", type: "button", title: "Reveal key", "aria-label": `Reveal ${k.name}` }, icon("eye", 15));
          reveal.addEventListener("click", () => run(reveal, async () => showSecret(await api.revealKey(k.id), k.name)));
          return h("div", { class: "row-actions" },
            reveal, k.status === 1 || k.status === 2 ? pause : null,
            h("button", { class: "btn btn-ghost btn-icon btn-sm", type: "button", title: "Edit key", "aria-label": `Edit ${k.name}`, onclick: () => openEdit(k) }, icon("edit", 15)),
            h("button", { class: "btn btn-ghost btn-icon btn-sm btn-danger", type: "button", title: "Delete key", "aria-label": `Delete ${k.name}`, onclick: () => remove(k) }, icon("trash", 15)));
        },
      },
    ], keys, {
      empty: emptyState("key", "No API keys yet", "Create a key, give it a spend cap, and use it in your app.",
        h("button", { class: "btn btn-primary", type: "button", onclick: openCreate }, icon("plus", 16), "Create a key")),
    }));
  }

  draw();
  return h("div", { class: "page" },
    pageHead("API keys", "One key per app. Each key can have its own spend cap, model list and IP allow-list.",
      h("button", { class: "btn btn-primary", type: "button", onclick: openCreate }, icon("plus", 16), "Create key")),
    body);
}
