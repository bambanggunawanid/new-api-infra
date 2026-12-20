// Top-up codes: create a batch (shown here with copy and a CSV download), list them with
// the code itself masked, disable, enable or delete one. Unused codes are bearer money:
// whoever holds one can redeem it, so the list never prints them. Never offered here:
// "delete every used, disabled and expired code" (it removes the redemption record).
import { copyButton, fmtDate, h, plural } from "/assets/js/site.js";
import {
  FieldError, banner, confirmDialog, dialog, field, loadRegion, message, pageHead, pager, run, selectBox, skeleton,
  withMenu,
} from "/shared/ui.js";
import * as api from "../api.js";
import {
  amountField, amountInput, confirmFlow, downloadCsv, rupiahToUnits, statusMark, table, unitsMoney, unitsToRupiah,
  whenNode,
} from "../common.js";

function codeState(c) {
  if (Number(c.status) === 3) return statusMark("off", "Used");
  if (Number(c.status) === 2) return statusMark("off", "Disabled");
  if (Number(c.expired_time) > 0 && Number(c.expired_time) < Date.now() / 1000) return statusMark("off", "Expired");
  return statusMark("on", "Unused");
}
function masked(key) {
  const k = String(key || "");
  return h("span", { class: "mono", "aria-label": k ? `Code ending in ${k.slice(-4)}` : "Code hidden" }, k ? `•••• ${k.slice(-4)}` : "••••");
}

function resultDialog({ name, codes, units, expiresAt }) {
  const amountText = unitsMoney(units);
  const expiry = expiresAt ? fmtDate(expiresAt, "day-year") : "never";
  const all = codes.join("\n");
  const download = h("button", { class: "btn", type: "button" }, "Download CSV");
  download.addEventListener("click", () => {
    const rupiahValue = Math.round(unitsToRupiah(units));
    downloadCsv(`top-up-codes-${name}-${new Date().toISOString().slice(0, 10)}.csv`, [
      ["name", "code", "amount_idr", "units", "expires"],
      ...codes.map((code) => [name, code, rupiahValue, units, expiresAt ? new Date(expiresAt * 1000).toISOString().slice(0, 10) : ""]),
    ]);
  });
  dialog({
    name: "new-codes", title: `${plural(codes.length, "code")} created`, wide: true, cancelLabel: "Done",
    body: [
      h("p", { class: "dialog-text" }, `${plural(codes.length, "code")} of ${amountText} each, named ${name}, expiring ${expiry}. Copy or download them now: the list on this page hides them.`),
      h("pre", { class: "ops-pre ops-codes", tabindex: "0", "aria-label": "New codes" }, h("code", null, all)),
      h("div", { class: "ops-row" }, copyButton(() => all, "Copy all codes", { class: "btn btn-primary" }), download),
      h("p", { class: "note ops-after" }, "Anyone who has a code can redeem it. Send each code to one customer only."),
    ],
  });
}

function createDialog(reload) {
  const name = h("input", { class: "input", type: "text", maxlength: 20, autocomplete: "off", spellcheck: false, placeholder: "Example: dec-promo" });
  const howMany = h("input", { class: "input num", type: "text", inputmode: "numeric", value: "1", autocomplete: "off" });
  const amount = amountInput();
  const expiry = h("input", { class: "input", type: "date" });
  confirmFlow({
    name: "create-codes", title: "Create top-up codes",
    body: [
      field("Name", name, "1 to 20 characters. Used to find the codes later."),
      field("How many", howMany, "1 to 100 codes in one go."),
      amountField("Credit per code", amount, "In rupiah, at today's rate."),
      field("Expires", expiry, "Optional. The codes stop working after this day. Empty: they never expire."),
    ],
    review: async () => {
      const label = name.value.trim();
      if (!label) throw new FieldError(name, "Give the codes a name.");
      if ([...label].length > 20) throw new FieldError(name, "Use at most 20 characters.");
      const n = Number(howMany.value.replace(/\D+/g, ""));
      if (!(n >= 1 && n <= 100)) throw new FieldError(howMany, "Enter a number from 1 to 100.");
      const rp = amount.read();
      if (!(rp > 0)) throw new FieldError(amount.input, "Enter the credit per code.");
      const units = rupiahToUnits(rp);
      if (!(units > 0)) throw new FieldError(amount.input, "The rate is not known, so the amount cannot be converted. Reload the page.");
      let expiresAt = 0;
      if (expiry.value) {
        const end = new Date(`${expiry.value}T23:59:59`);
        expiresAt = Math.floor(end.getTime() / 1000);
        if (!(expiresAt > Date.now() / 1000)) throw new FieldError(expiry, "Choose a day in the future.");
      }
      return {
        lines: [
          `Create ${plural(n, "code")} named ${label}, each worth ${unitsMoney(units)}?`,
          `Together they are worth ${unitsMoney(units * n)}. ${expiresAt ? `They expire at the end of ${fmtDate(expiresAt, "day-year")}.` : "They never expire."}`,
        ],
        confirmLabel: `Create ${plural(n, "code")}`, label, n, units, expiresAt,
      };
    },
    commit: async (_c, r) => {
      const codes = await api.createCodes({ name: r.label, count: r.n, quota: r.units, expiredTime: r.expiresAt });
      return { codes: Array.isArray(codes) ? codes : [], name: r.label, units: r.units, expiresAt: r.expiresAt };
    },
    onDone: (result) => {
      reload();
      if (!result.codes.length) { message("The server created the codes but did not return them. Find them by name in the list.", { kind: "error" }); return; }
      resultDialog(result);
    },
  });
}

async function setStatus(c, status, reload) {
  const enable = status === 1;
  const ok = await confirmDialog({
    title: enable ? `Enable code ${c.name}?` : `Disable code ${c.name}?`,
    message: enable
      ? `The code ending in ${String(c.key).slice(-4)} can be redeemed again for ${unitsMoney(c.quota)}.`
      : `The code ending in ${String(c.key).slice(-4)}, worth ${unitsMoney(c.quota)}, can no longer be redeemed. You can enable it again.`,
    confirmLabel: enable ? "Enable code" : "Disable code", danger: !enable,
  });
  if (!ok) return;
  await api.setCodeStatus(c.id, status);
  await reload();
  message(enable ? `Code ${c.name} ending in ${String(c.key).slice(-4)} is enabled.` : `Code ${c.name} ending in ${String(c.key).slice(-4)} is disabled.`);
}

async function remove(c, reload) {
  const used = Number(c.status) === 3;
  const ok = await confirmDialog({
    title: `Delete code ${c.name}?`,
    message: used
      ? `The used code ending in ${String(c.key).slice(-4)} (${unitsMoney(c.quota)}) leaves this list. The customer's credit stays.`
      : `The code ending in ${String(c.key).slice(-4)}, worth ${unitsMoney(c.quota)}, stops working and leaves this list. This cannot be undone.`,
    confirmLabel: `Delete code ${c.name}`,
  });
  if (!ok) return;
  await api.deleteCode(c.id);
  await reload();
  message(`Code ${c.name} ending in ${String(c.key).slice(-4)} is deleted.`);
}

export async function codesView(ctx) {
  const q = ctx.query;
  const filters = { q: q.get("q") || "", status: q.get("status") || "", page: Number(q.get("p")) || 1 };
  const size = 25;
  const search = h("input", { class: "input", type: "search", placeholder: "Name, or the start of it", value: filters.q, "aria-label": "Search codes by name" });
  const statusSelect = h("select", { class: "select", "aria-label": "Status" },
    [["", "Every status"], ["1", "Unused"], ["2", "Disabled"], ["3", "Used"], ["expired", "Expired"]].map(([v, l]) => h("option", { value: v, selected: v === filters.status }, l)));
  const region = h("div", { class: "ops-region" });

  const load = () => {
    ctx.setQuery({ q: filters.q, status: filters.status, p: filters.page > 1 ? filters.page : null });
    const query = { p: filters.page, page_size: size };
    const call = filters.q || filters.status ? api.searchCodes({ ...query, keyword: filters.q, status: filters.status }) : api.codes(query);
    return loadRegion(region, () => call, (data) => {
      const items = data.items || [];
      if (!items.length) {
        return h("div", { class: "empty ops-empty" }, h("h2", null, filters.q || filters.status ? "No codes match" : "No codes yet"),
          h("p", null, "A top-up code adds credit to the account that redeems it."));
      }
      return [
        table([
          { label: "Name", cls: "wrap", cell: (c) => c.name },
          { label: "Code", cell: (c) => masked(c.key) },
          { label: "Credit", align: "right", cls: "amt", cell: (c) => unitsMoney(c.quota) },
          { label: "Status", cell: codeState },
          { label: "Created", cls: "ops-hide-phone", cell: (c) => whenNode(c.created_time) },
          { label: "Expires", cls: "ops-hide-phone", cell: (c) => (Number(c.expired_time) > 0 ? h("span", { class: "num" }, fmtDate(c.expired_time, "day")) : h("span", { class: "quiet" }, "Never")) },
          { label: "Redeemed by", cls: "ops-hide-phone", cell: (c) => (c.used_user_id ? h("a", { class: "link", href: `#/customers?id=${encodeURIComponent(c.used_user_id)}` }, `ID ${c.used_user_id}`) : "") },
          {
            label: "", head: "sr-only", cell: (c) => {
              const btn = h("button", { class: "btn btn-sm", type: "button", "aria-label": `Actions for code ${c.name} ending in ${String(c.key).slice(-4)}` }, "Actions");
              const items = [];
              if (Number(c.status) === 1) items.push({ label: "Disable", onSelect: () => run(btn, () => setStatus(c, 2, load)) });
              if (Number(c.status) === 2) items.push({ label: "Enable", onSelect: () => run(btn, () => setStatus(c, 1, load)) });
              items.push({ label: "Delete", onSelect: () => run(btn, () => remove(c, load)) });
              return withMenu(btn, { label: `Actions for code ${c.name}`, items });
            },
          },
        ], items, { caption: "Top-up codes", class: "ops-codes-table" }),
        pager({ page: filters.page, pageSize: size, total: Number(data.total) || items.length, onPage: (p) => { filters.page = p; load(); } }),
      ];
    }, { skeleton: skeleton("rows", 6) });
  };
  statusSelect.addEventListener("change", () => { filters.status = statusSelect.value; filters.page = 1; load(); });
  const form = h("form", { class: "ops-filters", role: "search" }, search, selectBox(statusSelect), h("button", { class: "btn", type: "submit" }, "Search"));
  form.addEventListener("submit", (event) => { event.preventDefault(); filters.q = search.value.trim(); filters.page = 1; load(); });

  const create = h("button", { class: "btn btn-primary", type: "button", onclick: () => createDialog(load) }, "Create codes");
  const page = h("div", { class: "page" },
    pageHead("Top-up codes", "Codes that add credit when a customer redeems them. Use them for manual sales and goodwill.", create));
  const notice = h("div", { class: "ops-alerts" });
  api.topupInfo().then((info) => {
    if (info && info.payment_compliance_confirmed === false) {
      notice.replaceChildren(banner("near", ["Payment terms are not confirmed.", "Codes cannot be created or redeemed until they are."], { label: "Open settings", href: "#/settings" }));
    }
  }).catch(() => {});
  page.append(notice, form, region);
  load();
  return page;
}

