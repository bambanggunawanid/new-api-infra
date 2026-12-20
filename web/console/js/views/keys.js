// API keys (spec 8.4, 8.5): every key is a budget instrument on one limit line.
// Create, edit, raise cap, pause, resume, reveal, delete. Every key has a spend cap; keys
// made before caps were required show the state "No cap set" and are asked for one.
import {
  apiBase, codeLine, config, envKeyName, fillOnce, fmtDate, h, icon, meter, money, moneyDisplay, plural, stateMark, toDisplay,
} from "/assets/js/site.js";
import * as api from "../api.js";
import * as store from "../store.js";
import {
  capField, clearMessage, confirmDialog, dialog, displayToQuota, emptyState, field, FieldError, fill, flashRow, isSessionError, message, nextId,
  pageHead, quotaToDisplay, quotaToUsd, revealBlock, run, withMenu,
} from "../ui.js";

const NAME_MAX = 50;      // the gateway refuses longer names

// ---- words ---------------------------------------------------------------------

function masked(key) {
  const raw = String(key.key || "");
  return `sk-${raw.slice(0, 4)}${"•".repeat(8)}${raw.slice(-4)}`;
}
function limitedModels(key) {
  return key && key.model_limits_enabled ? String(key.model_limits || "").split(",").map((m) => m.trim()).filter(Boolean) : null;
}
function ipList(text) { return String(text || "").split(/[\s,]+/).filter(Boolean); }

// "All models, 2 IP addresses, expires 11 Mar 2027". `full` also names what is not
// restricted ("any IP address, no expiry"), for the dialog's summary line.
function restrictionWords({ models, ips, expiry }, full = false) {
  const parts = [models ? plural(models.length, "model") : "All models"];
  if (ips.length) parts.push(plural(ips.length, "IP address", "IP addresses")); else if (full) parts.push("any IP address");
  if (expiry > 0) parts.push(`${expiry * 1000 <= Date.now() ? "expired" : "expires"} ${fmtDate(expiry, "day-year")}`); else if (full) parts.push("no expiry");
  return parts.join(", ");
}
// The same words for a key row, where the column is narrow: a date never breaks in the middle.
function restrictionNodes(now) {
  const text = restrictionWords(now);
  if (!(now.expiry > 0)) return text;
  const date = fmtDate(now.expiry, "day-year");
  const at = text.lastIndexOf(date);
  return at < 0 ? text : [text.slice(0, at), h("span", { class: "nowrap num" }, date), text.slice(at + date.length)];
}

function toDateInput(unix) {
  if (!unix || unix < 0) return "";
  const d = new Date(unix * 1000);
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
}
// The key works through the end of the chosen local day.
function fromDateInput(value) {
  if (!value) return -1;
  const d = new Date(`${value}T23:59:59`);
  return Number.isNaN(d.getTime()) ? -1 : Math.floor(d.getTime() / 1000);
}

// A cap in gateway units -> the amount a customer types (whole rupiah; two decimals in USD).
function capAmount(units) {
  const amount = quotaToDisplay(units);
  return config.currency.decimals === 0 ? Math.round(amount) : Math.round(amount * 100) / 100;
}

// A typed cap -> gateway units. Throws a FieldError when the amount is too large to store
// or comes to less than one gateway unit (a cap of nothing).
function capUnits(amount, control) {
  const units = displayToQuota(amount);
  if (!Number.isSafeInteger(units) || units < 1) {
    throw new FieldError(control, units < 1 ? "Enter a larger cap." : "That cap is too large. Enter a smaller amount.");
  }
  return units;
}
// What a key has left, as it is sent to the gateway: a whole number of units, never negative.
function sendableRemain(remain, control) {
  if (!Number.isSafeInteger(remain) || remain < 0) throw new FieldError(control, "That cap cannot be saved. Enter another amount.");
  return remain;
}

// ---- the reveal dialog (after create, and "Reveal") --------------------------------

function openReveal(secret, key, { created = false, returnFocus } = {}) {
  const block = revealBlock(secret, "Copy key");
  dialog({
    name: "key", title: "Your API key", cancelLabel: null, submitLabel: "Done", submitKind: "quiet", returnFocus,
    initialFocus: block.querySelector(".btn"),
    body: [
      h("p", { class: "dialog-text" }, created ? "The key " : "This is the key ", h("strong", { class: "wrap-any" }, key.name), created ? " was created." : "."),
      block,
      h("div", { class: "reveal-env" },
        h("p", { class: "field-label" }, "For your environment"),
        codeLine(`${envKeyName()}=${secret}`, { ariaLabel: "Copy the line that sets the API key" }),
        codeLine(`OPENAI_BASE_URL=${apiBase()}/v1`, { ariaLabel: "Copy the line that sets the base URL" })),
      h("p", { class: "help" }, "You can reveal this key again from the key list."),
      h("p", { class: "reveal-links" },
        h("a", { class: "link link-solo", href: "#/quickstart" }, "Open the quickstart"),
        config.features.playground ? h("a", { class: "link link-solo", href: "#/playground" }, "Try it in the Playground") : null),
    ],
    onSubmit: (ctl) => ctl.close("submit"),
  });
}

// ---- the create / edit form -----------------------------------------------------------

// keyForm(key | null, models, preset) -> { nodes, read(freshKey), expiry }
// preset: { name, cap } for a new key; { newDate: true } opens an expired key with the date
// field empty, so the date it gets is one the customer chose.
function keyForm(key, allModels, preset = {}) {
  const editing = Boolean(key);
  const budget = editing ? store.budget(key) : null;
  const name = h("input", { class: "input input-full", name: "name", type: "text", autocomplete: "off", value: key?.name || preset.name || "" });
  const sentence = h("p", { class: "key-sentence" });
  const fold = h("span", { class: "fold-now" });

  const startCap = editing ? (budget.nocap ? 0 : capAmount((Number(key.used_quota) || 0) + (Number(key.remain_quota) || 0))) : (preset.cap || config.console.defaultKeyCap);
  const cap = capField({
    value: startCap, spent: editing ? budget.spent : 0, onInput: () => describe(),
    note: editing && budget.spent > 0 ? [h("span", { class: "num" }, money(budget.spent)), " of this cap is already spent."] : null,
  });
  cap.el.classList.add("cap-block");
  const initialAmount = cap.read();

  // restrictions, folded
  const chosen = new Set(limitedModels(key) || []);
  const names = [...new Set([...(allModels || []), ...chosen])];
  const limit = h("input", { type: "checkbox", name: "limit-models", checked: Boolean(key?.model_limits_enabled) });
  const boxes = names.map((m) => h("input", { type: "checkbox", name: "model", value: m, checked: chosen.has(m) }));
  const toggleAll = h("button", { class: "link-btn", type: "button" }, "Select all");
  const listId = nextId("models");
  const modelBox = h("div", { class: "field restrict-models" },
    h("div", { class: "checklist-head" }, h("span", { class: "field-label", id: listId }, "Models"), names.length ? toggleAll : null),
    h("div", { class: "checklist", role: "group", "aria-labelledby": listId }, names.length
      ? boxes.map((box) => h("label", { class: "check" }, box, h("span", { class: "mono" }, box.value)))
      : h("p", { class: "help" }, "No models are enabled for your account yet.")));
  const ips = h("textarea", { class: "input input-full mono", name: "ips", rows: 3, autocomplete: "off", spellcheck: false, value: key?.allow_ips || "" });
  const initialExpiry = toDateInput(key?.expired_time);
  const expiry = h("input", { class: "input", name: "expiry", type: "date", value: preset.newDate ? "" : initialExpiry });
  const details = h("details", { class: "fold" },
    h("summary", null, h("span", null, "Restrictions"), fold),
    h("div", { class: "fold-body" },
      h("label", { class: "check" }, limit, h("span", null, "Allow only certain models")),
      modelBox,
      field("Allowed IP addresses", ips, "One address or CIDR range per line. Leave empty to allow any address."),
      field("Expires on", expiry, "Leave empty for a key that does not expire.")));

  const selected = () => boxes.filter((box) => box.checked).map((box) => box.value);
  const current = () => ({ models: limit.checked ? selected() : null, ips: ipList(ips.value), expiry: fromDateInput(expiry.value) });
  function describe() {
    const now = current();
    modelBox.hidden = !limit.checked;
    toggleAll.textContent = boxes.length && boxes.every((box) => box.checked) ? "Select none" : "Select all";
    fold.textContent = restrictionWords(now, true);
    const amount = cap.read();
    const who = name.value.trim();
    fill(sentence,
      who ? h("b", { class: "wrap-any" }, who) : "This key",
      ` can call ${now.models ? (now.models.length ? plural(now.models.length, "model") : "no models") : "all models"} from ${now.ips.length ? plural(now.ips.length, "IP address", "IP addresses") : "any IP address"} until it has spent `,
      amount > 0 ? h("b", { class: "num" }, moneyDisplay(amount)) : "its cap",
      now.expiry > 0 ? [", or until ", h("span", { class: "num" }, fmtDate(now.expiry, "day-year")), ", whichever comes first"] : null, ".");
  }
  toggleAll.addEventListener("click", () => {
    const all = boxes.every((box) => box.checked);
    for (const box of boxes) box.checked = !all;
    describe();
  });
  const nodes = [field("Name", name, "Only you see this. Use one key per app."), cap.el, details, sentence];
  for (const node of nodes) { node.addEventListener("input", describe); node.addEventListener("change", describe); }
  describe();

  // read(fresh): the request body. `fresh` is the key as the gateway has it now, so the cap
  // is worked out against what it has really spent. Throws a FieldError for the first problem.
  function read(fresh) {
    const row = fresh || key;
    const label = name.value.trim();
    if (!label) throw new FieldError(name, "Give the key a name.");
    if (label.length > NAME_MAX) throw new FieldError(name, `Use a name of up to ${NAME_MAX} characters.`);
    const amount = cap.read();
    if (!(amount > 0)) throw new FieldError(cap.input, "Enter a cap. Every key needs one.");
    const used = editing ? Math.max(0, Number(row.used_quota) || 0) : 0;
    const units = capUnits(amount, cap.input);
    let remain = units - used;
    // Cap not changed: the key keeps what it has left. A key whose last request finished over
    // its cap has less than nothing left, which the gateway does not accept: it stays at zero.
    if (editing && !row.unlimited_quota && amount === initialAmount) remain = Math.max(0, Math.round(Number(row.remain_quota) || 0));
    else if (editing && units <= used) {
      throw new FieldError(cap.input, `This key has already spent ${money(quotaToUsd(used))}. Enter a higher cap, or pause the key.`);
    }
    const now = current();
    if (now.models && !now.models.length) throw new FieldError(boxes[0] || limit, "Pick at least one model, or allow all models.");
    // A date that was not touched is sent back to the second as the gateway has it. An expired
    // key is the exception: its old date must be replaced or removed, never saved again.
    const sameDate = editing && expiry.value === initialExpiry;
    if (expiry.value && (sameDate ? budget.state === "expired" : now.expiry * 1000 <= Date.now())) {
      throw new FieldError(expiry, "Choose a date in the future, or leave it empty.");
    }
    return {
      ...(editing ? { id: row.id } : {}),
      name: label,
      unlimited_quota: false,                       // there is no key without a cap
      remain_quota: sendableRemain(remain, cap.input),
      expired_time: sameDate ? (Number(row.expired_time) || -1) : now.expiry,
      model_limits_enabled: Boolean(now.models),
      model_limits: now.models ? now.models.join(",") : "",
      allow_ips: now.ips.join("\n"),
      group: row?.group || "",
      ...(editing && row.cross_group_retry !== undefined ? { cross_group_retry: row.cross_group_retry } : {}),
    };
  }
  return { nodes, read, name, expiry, details };
}

// ---- the page -----------------------------------------------------------------------------

export async function keysView(ctx) {
  const [, models] = await Promise.all([store.loadKeys(), api.userModels().catch(() => []), ctx.refreshUser().catch(() => null)]);
  const region = h("div", { class: "keys-region" });
  let firstPaint = true;

  const rowOf = (id) => document.getElementById(`key-${id}`);
  const actionOf = (id) => () => rowOf(id)?.querySelector(".k-act .btn") || createBtn;
  const fresh = (id) => store.keys().find((k) => k.id === id);

  async function reload(changedId) {
    await store.loadKeys();
    draw();
    if (changedId !== undefined) flashRow(rowOf(changedId));
  }

  // The gateway leaves a key "exhausted" or "expired" after its cap or date was changed:
  // set it active again, so raising the cap is the one action that restores service.
  async function reactivate(id) {
    const key = fresh(id);
    if (!key) return;
    const stillStopped = key.status === 4 && !key.unlimited_quota && key.remain_quota > 0;
    const stillExpired = key.status === 3 && (key.expired_time === -1 || key.expired_time * 1000 > Date.now());
    if (stillStopped || stillExpired) {
      await api.setKeyStatus(id, 1);
      await store.loadKeys();
    }
  }

  // After a saved change: read the list back and set a stopped key active again. A failure
  // here is not a failure of the change, so it is never reported as "not saved". Resolves to
  // the function that tells the outcome; the caller runs it once its dialog has closed.
  async function afterSave(id, saved) {
    try { await store.loadKeys(); } catch (err) { return () => { if (!isSessionError(err)) message(`${saved} Reload the page to see the updated list.`); }; }
    let stopped = false;
    try { await reactivate(id); } catch { stopped = true; }
    draw();
    if (!stopped) return () => flashRow(rowOf(id));
    const retry = async () => { clearMessage(); (await afterSave(id, saved))(); };
    return () => message(`The key is still stopped. ${saved} Switching it back on failed.`, { kind: "error", action: { label: "Try again", onClick: retry } });
  }

  // ---- dialogs

  function openCreate(preset = {}) {
    const form = keyForm(null, models, preset);
    dialog({
      name: "create-key", title: "Create key", body: form.nodes, submitLabel: "Create key", returnFocus: () => createBtn,
      fallback: "The key was not created. Try again.",
      onSubmit: async (ctl) => {
        const payload = form.read();
        const before = new Set(store.keys().map((k) => k.id));
        await api.createKey(payload);
        // The key exists from here on. If the list cannot be read back, that is said as it is:
        // "not created" would have the customer create a second key with the same name.
        try { await store.loadKeys(); } catch (err) {
          await ctl.close("submit");
          if (!isSessionError(err)) message(`The key ${payload.name} was created. Reload the page to see it.`);
          return;
        }
        draw();
        // The create call does not return the key: find the new row, then reveal it.
        const created = store.keys().filter((k) => !before.has(k.id) && k.name === payload.name).sort((a, b) => b.id - a.id)[0];
        let secret = "";
        if (created) { try { secret = await api.revealKey(created.id); } catch { secret = ""; } }
        await ctl.close("submit");
        if (created) flashRow(rowOf(created.id));
        if (created && secret) openReveal(secret, created, { created: true, returnFocus: actionOf(created.id) });
        else message(`The key ${payload.name} was created. Reveal it from the list.`);
      },
    });
  }

  function openEdit(key, { focusExpiry = false } = {}) {
    const form = keyForm(key, models, { newDate: focusExpiry });
    if (focusExpiry) form.details.open = true;
    dialog({
      name: "edit-key", title: "Edit key", body: form.nodes, submitLabel: "Save changes", returnFocus: actionOf(key.id),
      initialFocus: focusExpiry ? form.expiry : form.name, fallback: "The changes were not saved. Try again.",
      onSubmit: async (ctl) => {
        form.read(key);                                        // field problems first, without a request
        await store.loadKeys();
        const now = fresh(key.id);
        if (!now) { await ctl.close("submit"); draw(); message("That key no longer exists."); return; }
        await api.updateKey(form.read(now));
        const report = await afterSave(key.id, "The changes were saved.");
        await ctl.close("submit");
        report();
      },
    });
  }

  // "Raise cap", and "Set cap" for a key made before caps were required.
  function openRaise(key) {
    const budget = store.budget(key);
    const setting = budget.nocap;
    const start = setting ? 0 : capAmount((Number(key.used_quota) || 0) + (Number(key.remain_quota) || 0));
    const sentence = h("p", { class: "key-sentence" });
    const describe = (amount) => {
      const left = amount - toDisplay(budget.spent);
      fill(sentence, amount > 0 && left > 0
        ? ["After this the key has ", h("b", { class: "num" }, moneyDisplay(left)), " left."]
        : [h("span", { class: "num" }, money(budget.spent)), " is already spent. The cap must be higher than that."]);
    };
    const cap = capField({
      value: start, spent: budget.spent, increments: !setting, onInput: describe,
      help: "Checked before every request. When it is spent, this key stops answering.",
    });
    describe(cap.read());
    const ctl = dialog({
      name: "raise-cap", title: setting ? `Set a cap for ${key.name}` : `Raise the cap of ${key.name}`,
      body: [cap.el, sentence], submitLabel: setting ? "Set cap" : "Raise cap", returnFocus: actionOf(key.id),
      fallback: "The cap was not changed. Try again.",
      onSubmit: async (c) => {
        const amount = cap.read();
        if (!(amount > 0)) throw new FieldError(cap.input, "Enter a cap. Every key needs one.");
        await store.loadKeys();
        const now = fresh(key.id);
        if (!now) { await c.close("submit"); draw(); message("That key no longer exists."); return; }
        const used = Math.max(0, Number(now.used_quota) || 0);
        const units = capUnits(amount, cap.input);
        if (units <= used) throw new FieldError(cap.input, `This key has already spent ${money(quotaToUsd(used))}. Enter a higher cap, or pause the key.`);
        await api.updateKey({
          id: now.id, name: now.name, unlimited_quota: false, remain_quota: sendableRemain(units - used, cap.input), expired_time: now.expired_time,
          model_limits_enabled: now.model_limits_enabled, model_limits: now.model_limits, allow_ips: now.allow_ips, group: now.group || "",
          ...(now.cross_group_retry !== undefined ? { cross_group_retry: now.cross_group_retry } : {}),
        });
        const report = await afterSave(key.id, setting ? "The cap was set." : "The cap was raised.");
        await c.close("submit");
        report();
      },
    });
    cap.input.select();
    return ctl;
  }

  async function reveal(key, button) {
    await run(button, async () => {
      const secret = await api.revealKey(key.id);
      openReveal(secret, key, { returnFocus: () => rowOf(key.id)?.querySelector(".key-id .link-btn") || createBtn });
    }, { fallback: "The key could not be revealed. Try again." });
  }

  async function setStatus(key, status, button) {
    await run(button, async () => {
      await api.setKeyStatus(key.id, status);
      await reload(key.id);
      const next = rowOf(key.id)?.querySelector(".k-act .btn");
      if (next) next.focus();
    }, { fallback: status === 1 ? "The key was not resumed. Try again." : "The key was not paused. Try again." });
  }

  async function remove(key) {
    const ok = await confirmDialog({
      name: "delete-key", title: `Delete the key ${key.name}?`,
      message: "Apps that use this key stop working at once. This cannot be undone.",
      confirmLabel: "Delete key", returnFocus: actionOf(key.id),
    });
    if (!ok) return;
    try {
      await api.deleteKey(key.id);
      await store.loadKeys();
      draw();
      const note = message(`The key ${key.name} was deleted.`);
      if (note) note.focus();
    } catch (err) {
      message(err, { kind: "error", fallback: "The key was not deleted. Try again." });
    }
  }

  // ---- one row

  function usedParts(key, budget) {
    if (!(budget.spent > 0)) return null;
    const at = Number(key.accessed_time) || 0;
    return at > 0 ? { time: fmtDate(at, "time"), day: fmtDate(at, "relative") } : null;
  }

  function keyRow(key) {
    const budget = store.budget(key);
    const { state } = budget;
    const id = `key-${key.id}`;
    const used = usedParts(key, budget);
    const meta = restrictionNodes({ models: limitedModels(key), ips: ipList(key.allow_ips), expiry: Number(key.expired_time) || 0 });

    // "Not used yet" only for a key that has spent nothing. A key that has spent money but
    // carries no access time gets the time of its latest request from the usage log.
    const usedCell = h("div", { class: "k-used" });
    const usedInline = h("span", { class: "key-used-inline" });
    const showUsed = (parts) => {
      fill(usedCell, parts ? [h("span", { class: "mono" }, parts.time), " ", parts.day] : (budget.spent > 0 ? "" : "Not used yet"));
      // on its own line under the restrictions (base.css); the day and time stay together
      fill(usedInline, parts ? ["Last used ", h("span", { class: "nowrap" }, parts.day, ", ", h("span", { class: "mono" }, parts.time))] : (budget.spent > 0 ? "" : "Not used yet"));
    };
    showUsed(used);
    if (!used && budget.spent > 0) {
      api.listLogs({ p: 1, page_size: 1, type: 2, token_name: key.name }).then((logs) => {
        const at = Number(logs?.items?.[0]?.created_at) || 0;
        if (at > 0) showUsed({ time: fmtDate(at, "time"), day: fmtDate(at, "relative") });
      }).catch(() => {});
    }

    const revealBtn = h("button", { class: "link-btn", type: "button", "aria-label": `Reveal the key ${key.name}` }, "Reveal");
    revealBtn.addEventListener("click", () => reveal(key, revealBtn));

    let sentence;
    let action;
    const primary = state === "reached" || state === "nocap";
    const btn = (label, onClick) => {
      const el = h("button", { class: `btn btn-sm${primary ? " btn-primary" : ""}`, type: "button", "aria-label": `${label}: ${key.name}` }, label);
      el.addEventListener("click", () => onClick(el));
      return el;
    };
    if (state === "within") {
      sentence = "Requests are answered.";
      action = btn("Pause", (el) => setStatus(key, 2, el));
    } else if (state === "near") {
      sentence = ["A request whose input alone costs more than ", h("span", { class: "num" }, money(budget.left)), " is refused."];
      action = btn("Raise cap", () => openRaise(key));
    } else if (state === "reached") {
      sentence = ["Returns 401 until you raise its cap.",
        budget.over > 0 ? [" The last request finished ", h("span", { class: "num" }, money(budget.over)), " over."] : null];
      action = btn("Raise cap", () => openRaise(key));
    } else if (state === "paused") {
      sentence = "Paused by you. Returns 401 until you resume it.";
      action = btn("Resume", (el) => setStatus(key, 1, el));
    } else if (state === "expired") {
      sentence = ["Expired", key.expired_time > 0 ? [" on ", h("span", { class: "num nowrap" }, fmtDate(key.expired_time, "day-year"))] : null, ". Returns 401 until you set a new date."];
      action = btn("Set new date", () => openEdit(key, { focusExpiry: true }));
    } else {
      sentence = "Created before caps were required. Set a cap.";
      action = btn("Set cap", () => openRaise(key));
    }

    const more = h("button", { class: "icon-btn", type: "button", "aria-label": `More actions for ${key.name}` }, icon("more"));
    const menu = withMenu(more, {
      label: `Actions for ${key.name}`,
      items: [
        { label: "Reveal key", onSelect: () => reveal(key, revealBtn) },
        { label: "Edit key", onSelect: () => openEdit(key) },
        key.status === 1 ? { label: "Pause key", onSelect: () => setStatus(key, 2, more) } : null,
        key.status === 2 ? { label: "Resume key", onSelect: () => setStatus(key, 1, more) } : null,
        "hr",
        { label: "Delete key", onSelect: () => remove(key) },
      ],
    });

    return h("div", { class: `key is-${state}`, role: "listitem", id },
      h("div", { class: "k-name" },
        h("div", { class: "key-name", id: `${id}-name` }, key.name),
        h("div", { class: "key-id" }, h("span", { class: "mono" }, masked(key)), revealBtn),
        h("div", { class: "key-meta" }, meta,
          usedInline)),
      h("div", { class: "k-amt" }, budget.nocap
        ? [h("span", { class: "key-left" }, "No cap"), " ", h("span", { class: "key-of num" }, `${money(budget.spent)} spent`)]
        : [h("span", { class: "key-left num" }, money(budget.left)), " ", h("span", { class: "only-stack" }, "left"), h("span", { class: "key-of num" }, `of ${money(budget.cap)}`)]),
      meter({ spent: budget.spent, cap: budget.cap, state, labelledby: `${id}-name` }),
      h("div", { class: "k-state" }, stateMark(state), h("p", { class: "key-note" }, sentence)),
      usedCell,
      h("div", { class: "k-act" }, action, menu));
  }

  // ---- the list

  function draw() {
    const keys = store.keys();
    if (!keys.length) {
      region.replaceChildren(emptyState({
        title: "No keys yet", text: "A key needs a name and a cap.",
        action: h("button", { class: "btn btn-primary", type: "button", onclick: () => openCreate() }, "Create key"),
      }));
      return;
    }
    const list = h("div", { class: "keys keys-console", role: "list", "aria-label": "API keys" },
      h("div", { class: "keys-scale", "aria-hidden": "true" },
        h("span", null, "Key"), h("span", null, "Left"),
        h("div", { class: "scale-head" }, h("span", { class: "s0" }, "0"), h("span", { class: "s80" }, "80%"), h("span", { class: "s100" }, "Cap")),
        h("span", null, "State"), h("span", { class: "k-used" }, "Last used"), h("span")),
      keys.map(keyRow));
    if (firstPaint) { fillOnce(list); firstPaint = false; }

    // "4 keys. Their caps add up to ...; your balance is ... ." (the second part only when
    // the caps add up to more than the balance). Added from exact values, formatted once.
    const capped = keys.map((k) => store.budget(k)).filter((b) => !b.nocap);
    const caps = capped.reduce((sum, b) => sum + b.cap, 0);
    const balance = quotaToUsd(api.currentUser()?.quota);
    const foot = h("p", { class: "keys-foot" }, h("span", { class: "num" }, plural(keys.length, "key")), ".",
      caps > balance ? [" Their caps add up to ", h("span", { class: "num" }, money(caps)), "; your balance is ",
        h("span", { class: "num" }, money(balance)), ". Requests stop at whichever runs out first."] : null);
    region.replaceChildren(list, foot);
  }

  const createBtn = h("button", { class: "btn btn-primary", type: "button", onclick: () => { clearMessage(); openCreate(); } }, "Create key");
  draw();
  const view = h("div", { class: "page" },
    pageHead("API keys", "One key per app. Every key has a spend cap. When the cap is spent, that key stops answering and the others keep working.", createBtn),
    region);

  // Links from other pages: #/keys?create=1&cap=150000&name=checkout  (cap in the display
  // currency), #/keys?raise=<id>, #/keys?show=<id>. The parameters are consumed.
  function follow(query) {
    const wantsCreate = query.has("create");
    const raiseId = Number(query.get("raise")) || 0;
    const showId = Number(query.get("show")) || 0;
    if (!wantsCreate && !raiseId && !showId) return;
    // a cap from a link is taken only when it is a plausible amount; otherwise the default
    const linked = Number(query.get("cap"));
    const preset = { cap: Number.isFinite(linked) && linked > 0 && linked <= 1e12 ? linked : 0, name: query.get("name") || "" };
    ctx.setQuery({ create: null, cap: null, name: null, raise: null, show: null });
    if (wantsCreate) openCreate(preset);
    else if (raiseId && fresh(raiseId)) openRaise(fresh(raiseId));
    const row = rowOf(raiseId || showId);
    if (row) { row.scrollIntoView({ block: "center" }); if (showId) flashRow(row); }
  }
  ctx.onQuery(follow);
  let tries = 0;
  const whenMounted = () => {
    if (view.isConnected) follow(ctx.query);
    else if ((tries += 1) < 80) setTimeout(whenMounted, 25);
  };
  setTimeout(whenMounted, 0);

  return view;
}
