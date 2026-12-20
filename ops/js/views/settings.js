// Settings and health: the state of the gateway and the billing service, a few switches
// (sign-up, credit for new accounts), the payment terms confirmation, this account's
// security and sessions, and the guided setup of the billing service account.
//
// Settings that can lock everyone out or re-price every balance (display currency, units
// per dollar, password sign-in, usage logging, self-use mode) are deliberately absent:
// they stay in the built-in dashboard.
import { codeLine, copyButton, h, plural } from "/assets/js/site.js";
import {
  FieldError, Notice, confirmDialog, field, loadRegion, message, pageHead, revealBlock, run, sectionHead, skeleton,
} from "/shared/ui.js";
import * as api from "../api.js";
import {
  amountField, amountInput, confirmFlow, dashboardLink, facts, nowSeconds, randomPassword, rateInfo, rupiah,
  rupiahToUnits, statusMark, table, toUnix, unitsMoney, unitsToRupiah, whenNode, withProof,
} from "../common.js";

const SERVICE_SCOPES = ["log:read", "user:write"];
const PROVIDERS = { tripay: "Tripay", duitku: "Duitku", oxapay: "OxaPay", none: "None" };

function yes(value) { return value === true || value === "true" || value === 1 || value === "1"; }

// ---- health ------------------------------------------------------------------------------------

function billingFacts(s) {
  const rate = rateInfo();
  const provider = s.provider || "none";
  const modes = s.modes || {};
  const mode = modes[provider] || "";
  const crypto = s.crypto || {};
  const gw = s.gateway_token || {};
  const queue = s.queue || {};
  const pollAge = s.last_poll ? nowSeconds() - toUnix(s.last_poll) : null;
  const modeText = (m) => (m ? h("span", { class: "quiet" }, ` ${m === "production" ? "Live" : "Sandbox"} mode`) : null);
  const sandbox = s.sandbox_overrides || {};
  let credit;
  if (gw.configured === false) credit = statusMark("stop", "No token: set up the service account below");
  else if (gw.ok === false) credit = statusMark("stop", gw.error ? `Refused: ${gw.error}` : "Its token was refused");
  else if (Number(gw.role) >= api.ROLE_ROOT) credit = statusMark("stop", `${gw.username} is root: use a separate administrator account`);
  else if (gw.matches_config === false) credit = statusMark("warn", `The token belongs to ${gw.username}, not to BILLING_SERVICE_USERNAME`);
  else credit = h("span", null, statusMark("on", gw.username || "Working"), h("span", { class: "quiet" }, " Administrator"));
  return [facts([
    ["Rupiah payments", provider !== "none" && s.provider_configured !== false
      ? h("span", null, statusMark("on", PROVIDERS[provider] || provider), modeText(mode))
      : provider !== "none" ? statusMark("stop", `${PROVIDERS[provider] || provider} is chosen but its keys are missing`) : statusMark("off", "Not configured")],
    ["Crypto payments", crypto.enabled
      ? h("span", null, crypto.configured === false ? statusMark("stop", "On, but OxaPay is not configured") : statusMark("on", "On"), modeText(modes.oxapay))
      : statusMark("off", "Off")],
    ["Rate", h("span", null, h("span", { class: "num" }, `${rupiah(rate.billingRate || s.rate)} per US dollar`),
      rate.mismatch ? h("span", null, " ", statusMark("stop", `The website shows ${rupiah(rate.websiteRate)}`)) : null)],
    ["Credit account", credit],
    ["Checks open payments", pollAge === null ? statusMark("off", "Not yet") : pollAge > 600
      ? statusMark("warn", `Last check ${whenNode(s.last_poll).textContent}`) : h("span", null, "Last check ", whenNode(s.last_poll))],
    ["Open work", h("span", { class: "num" },
      `${(Number(queue.created) || 0) + (Number(queue.pending) || 0)} waiting, ${Number(queue.paid) || 0} paid, ${Number(queue.crediting) || 0} being credited, ${Number(queue.needs_review) || 0} to review`)],
    s.last_credit_error ? ["Last credit problem", h("span", null, h("a", { class: "link", href: `#/payments?id=${encodeURIComponent(s.last_credit_error.id)}` }, s.last_credit_error.id), ` ${s.last_credit_error.last_error || ""}`)] : null,
    sandbox.test_base_urls || sandbox.skip_readback ? ["Sandbox settings", statusMark("warn", "On: never take real payments like this")] : null,
    s.version ? ["Version", h("span", { class: "mono" }, String(s.version))] : null,
  ]), (s.warnings || []).length ? h("ul", { class: "ops-warnings" }, s.warnings.map((w) => h("li", null, statusMark("warn", String(w))))) : null];
}

function healthSection(ctx) {
  const gateway = h("div", { class: "ops-region" });
  const billing = h("div", { class: "ops-region" });
  const loadGateway = () => loadRegion(gateway, () => api.statusTest(), (res) => {
    const status = api.siteStatus();
    return facts([
      ["Gateway", statusMark("on", res?.message === "Server is running" ? "Running" : "Answering")],
      ["Version", status.version ? h("span", { class: "mono" }, status.version) : ""],
      ["Units per US dollar", h("span", { class: "num" }, String(status.quota_per_unit || 500000))],
      ["Display currency", status.quota_display_type === "USD" ? "US dollar, as it should be" : h("span", null, statusMark("warn", String(status.quota_display_type || "unknown")), " Set it back to USD in the built-in dashboard: amounts in logs depend on it.")],
    ]);
  }, { skeleton: skeleton("lines"), fallback: "The gateway did not answer." });
  const loadBilling = () => loadRegion(billing, async () => {
    const s = await api.billingStatus();
    await ctx.reloadRate();
    return s;
  }, billingFacts, { skeleton: skeleton("lines"), fallback: "The billing service did not answer. Check that it is running." });
  const again = h("button", { class: "btn btn-sm", type: "button", onclick: () => { loadGateway(); loadBilling(); } }, "Check again");
  loadGateway();
  loadBilling();
  return h("section", { class: "block" }, sectionHead("Health", { end: again }),
    gateway, h("h3", { class: "ops-sub" }, "Billing service"), billing);
}

// ---- sign-up and new accounts (root) -----------------------------------------------------------------

function signupSection() {
  const region = h("div", { class: "ops-region" });
  const draw = () => loadRegion(region, () => api.options(), (o) => {
    const open = yes(o.RegisterEnabled);
    const toggle = h("button", { class: "btn btn-sm", type: "button" }, open ? "Close sign-up" : "Open sign-up");
    toggle.addEventListener("click", () => run(toggle, async () => {
      const ok = await confirmDialog({
        title: open ? "Close sign-up?" : "Open sign-up?",
        message: open ? "Nobody can create a new account until you open it again. Existing customers are not affected." : "Anyone can create an account on the website again.",
        confirmLabel: open ? "Close sign-up" : "Open sign-up", danger: open,
      });
      if (!ok) return;
      await api.setOption("RegisterEnabled", open ? "false" : "true");
      await draw();
      message(open ? "Sign-up is closed." : "Sign-up is open.");
    }));
    const credit = Number(o.QuotaForNewUser) || 0;
    const change = h("button", { class: "btn btn-sm", type: "button", onclick: () => newUserCreditDialog(credit, draw) }, "Change");
    return facts([
      ["Sign-up", h("span", { class: "ops-inline" }, open ? statusMark("on", "Open") : statusMark("off", "Closed"), toggle)],
      ["Credit for new accounts", h("span", { class: "ops-inline" }, h("span", { class: "num" }, credit ? unitsMoney(credit) : "None"), change)],
      ["E-mail verification", yes(o.EmailVerificationEnabled)
        ? statusMark("on", "On: new accounts confirm their e-mail address")
        : h("span", null, statusMark("off", "Off"), h("span", { class: "quiet" }, " E-mail addresses typed at sign-up are not stored, so password reset cannot reach those accounts. Needs outgoing mail; set it up in the built-in dashboard."))],
      ["Turnstile check", yes(o.TurnstileCheckEnabled) ? statusMark("on", "On for sign-in and sign-up") : statusMark("off", "Off")],
    ]);
  }, { skeleton: skeleton("lines") });
  draw();
  return h("section", { class: "block" }, sectionHead("Sign-up"), region);
}

function newUserCreditDialog(currentUnits, reload) {
  const amount = amountInput({ value: Math.round(unitsToRupiah(currentUnits)) });
  confirmFlow({
    name: "new-user-credit", title: "Credit for new accounts",
    body: [amountField("Amount", amount, "Added once to every new account. 0 for none. Free credit invites sign-ups made only to use it.")],
    review: async () => {
      const rp = amount.read();
      const units = rp > 0 ? rupiahToUnits(rp) : 0;
      if (rp > 0 && !(units > 0)) throw new FieldError(amount.input, "The rate is not known. Reload the page.");
      if (units === currentUnits) throw new Notice("Nothing changed.");
      return {
        lines: [units ? `Give every new account ${unitsMoney(units)} of credit?` : "Stop giving credit to new accounts?",
          `Now: ${currentUnits ? unitsMoney(currentUnits) : "none"}. Accounts that exist are not changed.`],
        confirmLabel: units ? `Give ${unitsMoney(units)}` : "Give none", units,
      };
    },
    commit: async (_c, r) => {
      await api.setOption("QuotaForNewUser", String(r.units));
      return r.units ? `New accounts get ${unitsMoney(r.units)} of credit.` : "New accounts get no credit.";
    },
    onDone: async (text) => { await reload(); message(text); },
  });
}

// ---- payment terms (root) ------------------------------------------------------------------------

function termsSection() {
  const region = h("div", { class: "ops-region" });
  const draw = () => loadRegion(region, () => api.topupInfo(), (info) => {
    if (info.payment_compliance_confirmed) {
      return h("p", { class: "ops-line" }, statusMark("on", "Confirmed"), h("span", { class: "quiet" }, info.payment_compliance_terms_version ? ` Terms version ${info.payment_compliance_terms_version}.` : ""));
    }
    const btn = h("button", { class: "btn btn-primary", type: "button" }, "Confirm the payment terms");
    btn.addEventListener("click", () => run(btn, async () => {
      const ok = await confirmDialog({
        title: "Confirm the payment terms?",
        message: "The gateway asks its operator once to confirm that selling credit follows its terms of use. Until then top-up codes cannot be created or redeemed. Read the terms in the built-in dashboard first if you have not.",
        confirmLabel: "Confirm the payment terms", danger: false,
      });
      if (!ok) return;
      await api.confirmCompliance();
      await draw();
      message("The payment terms are confirmed.");
    }));
    return [h("p", { class: "ops-line" }, statusMark("warn", "Not confirmed"), " Top-up codes cannot be created or redeemed."), btn];
  }, { skeleton: skeleton("lines") });
  draw();
  return h("section", { class: "block" }, sectionHead("Payment terms"), region);
}

// ---- security --------------------------------------------------------------------------------------

function securitySection() {
  const twofa = h("div", { class: "ops-region" });
  const list = h("div", { class: "ops-region" });
  loadRegion(twofa, () => api.twoFactorStatus(), (s) => (s.enabled
    ? h("p", { class: "ops-line" }, statusMark("on", "Two-factor sign-in is on"), h("span", { class: "quiet" }, s.backup_codes_remaining !== undefined ? ` ${plural(s.backup_codes_remaining, "backup code")} left.` : ""))
    : h("p", { class: "ops-line" }, statusMark("warn", "Two-factor sign-in is off"), " Anyone with the password can sign in. Turn it on in the built-in dashboard under your profile; this console then asks for the code. ", dashboardLink())), { skeleton: skeleton("lines") });
  const drawSessions = () => loadRegion(list, () => api.sessions(), (rows) => {
    const items = Array.isArray(rows) ? rows : [];
    const others = items.filter((s) => !s.current).length;
    const revoke = h("button", { class: "btn btn-sm", type: "button" }, "Sign out other sessions");
    revoke.addEventListener("click", () => run(revoke, async () => {
      const ok = await confirmDialog({
        title: "Sign out every other session?",
        message: `${plural(others, "other session")} of this account end at once, including the built-in dashboard in other browsers. This one stays signed in.`,
        confirmLabel: "Sign out other sessions",
      });
      if (!ok) return;
      const res = await api.revokeOtherSessions();
      await drawSessions();
      message(`${plural(Number(res?.revoked_count) || 0, "session")} signed out.`);
    }));
    return [
      table([
        { label: "Device", cls: "wrap", cell: (s) => h("span", null, (s.user_agent || "Unknown").slice(0, 80), s.current ? h("span", { class: "ops-tag" }, "This one") : null) },
        { label: "Address", cls: "mono ops-hide-phone", cell: (s) => s.ip || "" },
        { label: "Signed in", cell: (s) => whenNode(s.created_at) },
        { label: "Last active", cls: "ops-hide-phone", cell: (s) => whenNode(s.last_active_at) },
      ], items.slice(0, 10), { caption: "Sessions" }),
      items.length > 10 ? h("p", { class: "note ops-after" }, `And ${plural(items.length - 10, "older session")}.`) : null,
      others ? h("div", { class: "ops-row ops-after" }, revoke) : null,
    ];
  }, { skeleton: skeleton("rows", 3) });
  drawSessions();
  return h("section", { class: "block" }, sectionHead("Your sign-in"), twofa, h("h3", { class: "ops-sub" }, "Sessions"), list);
}

// ---- billing service account: guided setup (root) --------------------------------------------------------

function serviceSetupSection(ctx) {
  const billing = ctx.billing() || {};
  // set up already: the billing service's token works and names its account
  const gw = billing.gateway_token || {};
  const existing = gw.ok && Number(gw.role || 0) < api.ROLE_ROOT ? (gw.username || "") : "";
  const username = h("input", { class: "input", type: "text", value: existing ? "" : "billing-svc", autocomplete: "off", spellcheck: false, autocapitalize: "none" });
  const step1 = h("div", { class: "ops-step-body" });
  const create = h("button", { class: existing ? "btn" : "btn btn-primary", type: "button" }, existing ? "Create a different account" : "Create the account");
  const consoleUrl = `${location.origin}/`;

  create.addEventListener("click", () => run(create, async () => {
    const name = username.value.trim();
    if (!/^[A-Za-z0-9_.-]{3,20}$/.test(name)) throw new Notice("Use 3 to 20 letters, digits, dots, dashes or underscores for the username.");
    const found = await api.searchUsers({ keyword: name, p: 1, page_size: 10 });
    const same = (found.items || []).find((u) => u.username === name && !u.DeletedAt);
    if (same) throw new Notice(`An account named ${name} exists already (ID ${same.id}). Continue with step 2 if you know its password, or choose another name.`);
    const password = randomPassword(24);
    const ok = await confirmDialog({
      title: `Create the administrator account ${name}?`,
      message: "It can add and remove credit for any customer and read all usage. Only the billing service uses it. You confirm with your own password next.",
      confirmLabel: `Create ${name}`, danger: false,
    });
    if (!ok) return;
    const done = await withProof({
      scope: "admin.user.create", context: { role: api.ROLE_ADMIN },
      title: `Confirm: create ${name}`, actionLabel: "Create account",
    }, (proof) => api.createUser({ username: name, password, display_name: "Billing service", role: api.ROLE_ADMIN }, proof));
    if (done === undefined) return;
    step1.replaceChildren(
      h("p", { class: "ops-line" }, statusMark("on", `${name} is created`)),
      h("p", null, "Its password, generated in this browser. Copy it now: it is needed once, in step 2, and is not stored anywhere."),
      revealBlock(password, "Copy password"));
  }, { fallback: "The account was not created." }));

  const form = [field("Username", username, "Becomes BILLING_SERVICE_USERNAME in the server's .env."), create];
  if (existing) {
    step1.append(
      h("p", { class: "ops-line" }, statusMark("on", `${existing} exists`), "The billing service adds credit with it now."),
      h("details", { class: "fold" }, h("summary", null, "Use a different account"), h("div", { class: "fold-body" }, form)));
  } else step1.append(...form);

  return h("section", { class: "block" },
    sectionHead("Billing service account", { note: "Do this once, and again to rotate the token" }),
    h("p", { class: "ops-intro" }, "The billing service adds credit with its own administrator account and a token limited to changing balances and reading usage. Never use root's token for it."),
    h("ol", { class: "ops-steps" },
      h("li", null, h("h3", null, "Create the account"), step1),
      h("li", null, h("h3", null, "Sign in as that account in a private window"),
        h("div", { class: "ops-step-body" },
          h("p", null, "A token can only be made by the account it belongs to, and signing in here as another account would end your root session in this browser. So open a private window, go to the address below and sign in with the username and password from step 1. To rotate the token, first set a new random password for the account in the built-in dashboard: the one from step 1 was not stored."),
          codeLine(consoleUrl, { copyLabel: "Copy address" }))),
      h("li", null, h("h3", null, "Create its token there"),
        h("div", { class: "ops-step-body" },
          h("p", null, "In the private window, open Settings and health and choose Create service token. Copy the two lines it shows."))),
      h("li", null, h("h3", null, "Finish on the server"),
        h("div", { class: "ops-step-body" },
          h("p", null, "Put the two lines into the server's .env, restart the billing service, then sign out of the private window and delete the password from wherever you pasted it."),
          codeLine("make restart SERVICE=billing", { copyLabel: "Copy command" }),
          h("p", { class: "note ops-after" }, "Then press Check again under Health: Credit account should name the account. Rotate the token every 90 days, or at once if it may have leaked: in the built-in dashboard set a new random password for the account, then repeat steps 2 to 4 and delete the old token there.")))));
}

// ---- the service account's own token (signed in as the service account) -----------------------------------

function serviceTokenSection() {
  const me = api.currentUser() || {};
  const region = h("div", { class: "ops-region" });
  const draw = () => loadRegion(region, () => api.accessTokens(), (data) => {
    const items = data.items || [];
    return items.length ? table([
      { label: "Name", cls: "wrap", cell: (t) => t.name },
      { label: "Ends in", cls: "mono", cell: (t) => (t.token_hint ? `…${t.token_hint}` : "") },
      { label: "Scopes", cls: "wrap ops-hide-phone", cell: (t) => (t.scopes || []).join(", ") },
      { label: "Created", cell: (t) => whenNode(t.created_at) },
      { label: "Last used", cls: "ops-hide-phone", cell: (t) => whenNode(t.last_used_at, "Never") },
      { label: "Expires", cls: "ops-hide-phone", cell: (t) => (Number(t.expires_at) ? whenNode(t.expires_at) : h("span", { class: "quiet" }, "Never")) },
    ], items, { caption: "Tokens of this account" }) : h("p", { class: "quiet" }, "This account has no tokens yet.");
  }, { skeleton: skeleton("rows", 2) });
  draw();
  const result = h("div", { class: "ops-step-body" });
  const create = h("button", { class: "btn btn-primary", type: "button" }, "Create service token");
  create.addEventListener("click", () => run(create, async () => {
    const ok = await confirmDialog({
      title: "Create the billing service token?",
      message: `A token for ${me.username} that can change balances and read usage, and nothing else. It does not expire; rotate it every 90 days.`,
      confirmLabel: "Create service token", danger: false,
    });
    if (!ok) return;
    const name = `billing-${new Date().toISOString().slice(0, 10)}`;
    const created = await withProof({
      scope: "access_token.generate", context: { scopes: SERVICE_SCOPES, expires_at: 0 },
      title: "Confirm with this account's password", actionLabel: "Create token",
    }, (proof) => api.createAccessToken({ name, scopes: SERVICE_SCOPES, expiresAt: 0 }, proof));
    if (!created) return;
    const token = created.token || "";
    const lines = `BILLING_SERVICE_USERNAME=${me.username}\nBILLING_GATEWAY_TOKEN=${token}`;
    result.replaceChildren(
      h("p", null, statusMark("on", "Token created"), " Copy these two lines into the server's .env now. The token cannot be shown again."),
      h("pre", { class: "ops-pre", tabindex: "0", "aria-label": "Lines for .env" }, h("code", null, lines)),
      h("div", { class: "ops-row" }, copyButton(() => lines, "Copy both lines", { class: "btn btn-primary" })),
      h("p", { class: "note ops-after" }, "Then sign out of this window and delete the account's password from wherever you pasted it."));
    draw();
  }, { fallback: "The token was not created." }));
  return h("section", { class: "block" },
    sectionHead("Service token"),
    h("p", { class: "ops-intro" }, `You are signed in as ${me.username}, an administrator account. If this is the billing service account, create its token here.`),
    region, h("div", { class: "ops-row ops-after" }, create), result);
}

export async function settingsView(ctx) {
  const root = api.isRoot();
  const page = h("div", { class: "page page-narrow ops-settings" },
    pageHead("Settings and health", "The state of the service and the few settings an operator changes often."),
    healthSection(ctx));
  if (root) {
    page.append(signupSection(), termsSection());
  }
  page.append(securitySection());
  if (root) page.append(serviceSetupSection(ctx));
  else page.append(serviceTokenSection());
  page.append(h("section", { class: "block" }, sectionHead("Everything else"),
    h("p", null, "Outgoing mail, Turnstile, sign-in methods, groups, the request policy and the other settings are in the built-in dashboard. ", dashboardLink())));
  return page;
}
