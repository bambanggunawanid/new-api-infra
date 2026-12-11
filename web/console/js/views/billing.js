// Billing: balance, redeem a top-up code, credit history.
import { config, h, icon, money } from "/assets/js/site.js";
import * as api from "../api.js";
import { dateTime, field, pageHead, quotaMoney, run, statTile, table, toast } from "../ui.js";

export async function billingView({ refreshUser }) {
  const [user, info, history] = await Promise.all([
    refreshUser(),
    api.topupInfo().catch(() => ({})),
    api.listLogs({ p: 1, page_size: 20, type: 1 }).catch(() => ({ items: [] })),
  ]);

  const balance = h("div");
  const drawBalance = (u) => balance.replaceChildren(
    statTile("Balance", quotaMoney(u.quota), "Prepaid credit. Requests are deducted as they happen."),
    statTile("Spent, all time", quotaMoney(u.used_quota, { precise: true })));
  drawBalance(user);
  balance.className = "stats stats-2";

  const historyCard = h("div", { class: "card" });
  const drawHistory = (items) => historyCard.replaceChildren(
    h("div", { class: "card-head card-pad" }, h("h2", null, "Credit history")),
    table([
      { label: "Date", cell: (r) => dateTime(r.created_at) },
      { label: "Entry", cell: (r) => r.content || "Top-up" },
    ], items, { empty: h("div", { class: "card-pad" }, h("p", { class: "muted" }, "No top-ups yet.")) }));
  drawHistory(history?.items || []);

  // --- redeem
  const code = h("input", { class: "input input-mono", required: true, autocomplete: "off", spellcheck: false, placeholder: "Paste your code" });
  const submit = h("button", { class: "btn btn-primary", type: "submit" }, "Redeem");
  const form = h("form", { class: "row redeem" }, code, submit);
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    run(submit, async () => {
      const added = await api.redeem(code.value.trim());
      code.value = "";
      toast(`${quotaMoney(added)} added to your balance`);
      drawBalance(await refreshUser());
      drawHistory((await api.listLogs({ p: 1, page_size: 20, type: 1 }))?.items || []);
    });
  });

  const buyUrl = info.topup_link || config.links.salesUrl || (config.links.supportEmail ? `mailto:${config.links.supportEmail}?subject=Top-up` : "");
  const packs = (config.billing.packs || []).filter((p) => p && p.url);

  const topup = h("div", { class: "card card-pad" },
    h("div", { class: "card-head" }, h("h2", null, "Add credit")),
    config.billing.note ? h("p", { class: "muted" }, config.billing.note) : null,
    packs.length ? h("div", { class: "packs" }, packs.map((p) => h("a", { class: "pack", href: p.url, target: "_blank", rel: "noopener" },
      h("span", { class: "pack-amount num" }, money(p.amountUsd)), h("span", { class: "muted small" }, p.label || "")))) : null,
    info.enable_redemption === false
      ? h("p", { class: "notice" }, icon("alert", 16), "Top-up codes are not switched on yet. Contact us to add credit.")
      : field("Top-up code", form, "Codes are single-use. The amount is added to your balance at once."),
    buyUrl ? h("a", { class: "btn", href: buyUrl, target: buyUrl.startsWith("mailto:") ? null : "_blank", rel: "noopener" }, "Buy a top-up code", icon("arrow", 14)) : null);

  return h("div", { class: "page" },
    pageHead("Billing", "Prepaid credit. No subscription, no invoice at the end of the month."),
    balance, topup, historyCard);
}
