// Small UI toolkit for the console: toasts, dialogs, tables, formatters.
import { copyText, h, icon, money } from "/assets/js/site.js";
import { siteStatus } from "./api.js";

// ---- units ------------------------------------------------------------------

// new-api stores money as integer "quota" units (500,000 per USD by default).
export function quotaToUsd(quota) {
  const perUnit = Number(siteStatus().quota_per_unit) || 500000;
  return (Number(quota) || 0) / perUnit;
}
export function usdToQuota(usd) {
  const perUnit = Number(siteStatus().quota_per_unit) || 500000;
  return Math.round((Number(usd) || 0) * perUnit);
}
export function quotaMoney(quota, opts) { return money(quotaToUsd(quota), opts); }

export function dateTime(unixSeconds) {
  if (!unixSeconds || unixSeconds < 0) return "";
  return new Date(unixSeconds * 1000).toLocaleString(undefined, {
    year: "numeric", month: "short", day: "numeric", hour: "2-digit", minute: "2-digit",
  });
}
export function dateOnly(unixSeconds) {
  if (!unixSeconds || unixSeconds < 0) return "";
  return new Date(unixSeconds * 1000).toLocaleDateString(undefined, { year: "numeric", month: "short", day: "numeric" });
}

// ---- toasts -----------------------------------------------------------------

let toastHost = null;
export function toast(message, kind = "info") {
  if (!toastHost) {
    toastHost = h("div", { class: "toasts", role: "status", "aria-live": "polite" });
    document.body.append(toastHost);
  }
  const el = h("div", { class: `toast toast-${kind}` },
    icon(kind === "error" ? "alert" : "check", 16), h("span", null, message));
  toastHost.append(el);
  setTimeout(() => { el.classList.add("out"); setTimeout(() => el.remove(), 250); }, kind === "error" ? 6000 : 3200);
}
export function clearToasts() { if (toastHost) toastHost.replaceChildren(); }
export function toastError(err) { toast(err?.message || "Something went wrong.", "error"); }

// ---- dialogs ----------------------------------------------------------------

// modal({ title, body, actions: [{ label, kind, onClick(close) }] }) -> { close, el }
export function modal({ title, body, actions = [], wide = false, onClose }) {
  const dialog = h("dialog", { class: `modal${wide ? " modal-wide" : ""}` });
  const close = () => { dialog.close(); };
  const foot = h("div", { class: "modal-foot" });
  for (const action of actions) {
    const btn = h("button", {
      class: `btn ${action.kind === "primary" ? "btn-primary" : action.kind === "danger" ? "btn-danger" : ""}`,
      type: action.submit ? "submit" : "button",
    }, action.label);
    if (!action.submit) btn.addEventListener("click", () => run(btn, () => action.onClick(close)));
    action.el = btn;
    foot.append(btn);
  }
  const form = h("form", { method: "dialog", class: "modal-form", novalidate: false },
    h("div", { class: "modal-head" },
      h("h2", null, title),
      h("button", { class: "btn btn-ghost btn-icon btn-sm", type: "button", "aria-label": "Close", onclick: close }, icon("x", 16))),
    h("div", { class: "modal-body" }, body),
    actions.length ? foot : null);
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    const submit = actions.find((a) => a.submit);
    if (submit) run(submit.el, () => submit.onClick(close));
  });
  dialog.append(form);
  dialog.addEventListener("close", () => { dialog.remove(); if (onClose) onClose(); });
  dialog.addEventListener("click", (event) => { if (event.target === dialog) close(); });
  document.body.append(dialog);
  dialog.showModal();
  return { close, el: dialog };
}

// Runs an async action with the button disabled; errors surface as a toast.
export async function run(button, fn) {
  if (button.disabled) return;
  button.disabled = true;
  try { await fn(); } catch (err) { toastError(err); } finally { button.disabled = false; }
}

export function confirmDialog({ title, message, confirmLabel = "Confirm", danger = false }) {
  return new Promise((resolve) => {
    let answered = false;
    modal({
      title,
      body: h("p", { class: "muted" }, message),
      onClose: () => { if (!answered) resolve(false); },
      actions: [
        { label: "Cancel", onClick: (close) => { close(); } },
        { label: confirmLabel, kind: danger ? "danger" : "primary", onClick: (close) => { answered = true; resolve(true); close(); } },
      ],
    });
  });
}

// ---- building blocks ----------------------------------------------------------

export function field(label, control, hint) {
  const id = control.id || `f-${Math.random().toString(36).slice(2, 9)}`;
  control.id = id;
  return h("div", { class: "field" }, h("label", { for: id }, label), control, hint ? h("p", { class: "hint" }, hint) : null);
}

export function pageHead(title, subtitle, ...actions) {
  return h("div", { class: "page-head" },
    h("div", null, h("h1", null, title), subtitle ? h("p", { class: "muted" }, subtitle) : null),
    actions.length ? h("div", { class: "page-actions" }, actions) : null);
}

export function emptyState(iconName, title, text, action) {
  return h("div", { class: "empty" },
    h("span", { class: "empty-icon" }, icon(iconName, 22)),
    h("h3", null, title), text ? h("p", { class: "muted" }, text) : null, action || null);
}

export function spinner(label = "Loading") {
  return h("div", { class: "loading", role: "status" }, h("span", { class: "spin", "aria-hidden": "true" }), h("span", null, label));
}

export function errorBox(err, retry) {
  return h("div", { class: "empty" },
    h("span", { class: "empty-icon bad" }, icon("alert", 22)),
    h("h3", null, "Could not load this"),
    h("p", { class: "muted" }, err?.message || "Unknown error."),
    retry ? h("button", { class: "btn", type: "button", onclick: retry }, "Try again") : null);
}

// columns: [{ label, align, cell(row) -> node|string, cls }]
export function table(columns, rows, { onRow, empty } = {}) {
  if (!rows.length && empty) return empty;
  return h("div", { class: "table-wrap" },
    h("table", { class: "table" },
      h("thead", null, h("tr", null, columns.map((c) => h("th", { scope: "col", class: c.align === "right" ? "r" : null }, c.label)))),
      h("tbody", null, rows.map((row) => {
        const tr = h("tr", onRow ? { class: "clickable", tabindex: "0" } : null,
          columns.map((c) => h("td", { class: [c.align === "right" ? "r num" : "", c.cls || ""].join(" ").trim() || null, dataset: { label: c.label } }, c.cell(row))));
        if (onRow) {
          tr.addEventListener("click", (event) => { if (!event.target.closest("button, a, input")) onRow(row); });
          tr.addEventListener("keydown", (event) => { if (event.key === "Enter") onRow(row); });
        }
        return tr;
      }))));
}

export function pager({ page, pageSize, total, onPage }) {
  const pages = Math.max(1, Math.ceil(total / pageSize));
  if (pages <= 1) return null;
  return h("div", { class: "pager" },
    h("span", { class: "faint num" }, `${((page - 1) * pageSize + 1).toLocaleString()}–${Math.min(page * pageSize, total).toLocaleString()} of ${total.toLocaleString()}`),
    h("button", { class: "btn btn-sm", type: "button", disabled: page <= 1, onclick: () => onPage(page - 1) }, "Previous"),
    h("button", { class: "btn btn-sm", type: "button", disabled: page >= pages, onclick: () => onPage(page + 1) }, "Next"));
}

export function copyButton(getText, label = "Copy") {
  const btn = h("button", { class: "btn btn-sm", type: "button" }, icon("copy", 14), label);
  btn.addEventListener("click", async () => {
    try {
      const ok = await copyText(await getText());
      toast(ok ? "Copied to clipboard" : "Copy failed. Select the text and copy it by hand.", ok ? "info" : "error");
    } catch (err) { toastError(err); }
  });
  return btn;
}

export function segmented(options, value, onChange) {
  const wrap = h("div", { class: "segmented", role: "group" });
  const buttons = options.map((opt) => h("button", {
    type: "button", class: "segmented-btn", "aria-pressed": String(opt.value === value),
    onclick: () => {
      buttons.forEach((b, i) => b.setAttribute("aria-pressed", String(options[i].value === opt.value)));
      onChange(opt.value);
    },
  }, opt.label));
  wrap.append(...buttons);
  return wrap;
}

export function statTile(label, value, sub) {
  return h("div", { class: "stat card" },
    h("div", { class: "stat-label" }, label),
    h("div", { class: "stat-value num" }, value),
    sub ? h("div", { class: "stat-sub" }, sub) : null);
}
