// Sign in to the operator console: password, then the authenticator code when the account
// has two-factor sign-in, with Cloudflare Turnstile when the server has it switched on.
// Accounts below administrator are refused (api.js ends the session they opened).
import { activeTheme, brand, h, themeButton } from "/assets/js/site.js";
import { clearFieldErrors, clearOnEdit, field, messageBox, passwordField, run, setFieldError, takeFlash } from "/shared/ui.js";
import * as api from "../api.js";

function turnstileWidget() {
  const status = api.siteStatus();
  if (!status.turnstile_check || !status.turnstile_site_key) return { el: null, token: () => "", reset() {} };
  let token = "";
  let widgetId = null;
  const el = h("div", { class: "turnstile" });
  const mount = () => {
    widgetId = window.turnstile.render(el, {
      sitekey: status.turnstile_site_key,
      size: "flexible",
      theme: activeTheme(),
      callback: (value) => { token = value; },
      "expired-callback": () => { token = ""; },
    });
  };
  if (window.turnstile) mount();
  else {
    const script = h("script", { src: "https://challenges.cloudflare.com/turnstile/v0/api.js?render=explicit", async: true });
    script.addEventListener("load", mount);
    document.head.append(script);
  }
  return {
    el,
    token: () => token,
    reset() { token = ""; if (window.turnstile && widgetId !== null) window.turnstile.reset(widgetId); },
  };
}

export function authView({ onSignedIn, envMarker }) {
  const slot = h("div", { class: "msg-slot" });
  const showError = (err) => {
    const box = messageBox(err, { kind: "error", fallback: "Sign-in failed. Try again." });
    slot.replaceChildren(box);
    box.focus();
  };
  const flash = takeFlash();
  if (flash?.text) slot.append(messageBox(flash.text));

  const col = h("main", { class: "auth-col", id: "main", tabindex: "-1" });
  const heading = h("h1", { tabindex: "-1" }, "Sign in");
  const sub = h("p", { class: "auth-sub" }, "Root or administrator accounts only.");

  function passwordStep() {
    const username = h("input", { class: "input input-full", name: "username", type: "text", autocomplete: "username", autocapitalize: "none", spellcheck: false, autofocus: true, value: flash?.username || "" });
    const password = h("input", { class: "input input-full", name: "password", type: "password", autocomplete: "current-password" });
    const captcha = turnstileWidget();
    const submit = h("button", { class: "btn btn-primary btn-lg btn-block", type: "submit" }, "Sign in");
    const form = clearOnEdit(h("form", { class: "auth-form", novalidate: true },
      field("Username", username), passwordField("Password", password), captcha.el, submit));
    form.addEventListener("submit", (event) => {
      event.preventDefault();
      clearFieldErrors(form);
      slot.replaceChildren();
      const user = username.value.trim();
      if (!user) { setFieldError(username, "Enter the username."); username.focus(); return; }
      if (!password.value) { setFieldError(password, "Enter the password."); password.focus(); return; }
      if (captcha.el && !captcha.token()) { showError("Wait for the check under the password to finish, then sign in."); return; }
      run(submit, async () => {
        const result = await api.login(user, password.value, captcha.token());
        password.value = "";
        if (result.challenge) { codeStep(result.challenge); return; }
        await onSignedIn();
      }, { onError: (err) => { captcha.reset(); showError(err); } });
    });
    heading.textContent = "Sign in";
    sub.textContent = "Root or administrator accounts only.";
    col.replaceChildren(heading, sub, slot, form);
  }

  function codeStep(challenge) {
    if (!challenge.methods.includes("2fa")) {
      showError("This account signs in with a passkey, which this console does not support. Use the built-in dashboard, or add an authenticator app to the account.");
      return;
    }
    const code = h("input", { class: "input input-full num", name: "code", type: "text", inputmode: "numeric", autocomplete: "one-time-code", spellcheck: false, autofocus: true });
    const submit = h("button", { class: "btn btn-primary btn-lg btn-block", type: "submit" }, "Confirm and sign in");
    const restart = h("button", { class: "link-btn", type: "button", onclick: () => { slot.replaceChildren(); passwordStep(); col.querySelector("input")?.focus(); } }, "Start again");
    const form = clearOnEdit(h("form", { class: "auth-form", novalidate: true },
      field("Authenticator code", code, "The 6-digit code from your authenticator app. A backup code works too."), submit));
    form.addEventListener("submit", (event) => {
      event.preventDefault();
      clearFieldErrors(form);
      slot.replaceChildren();
      const value = code.value.replace(/\s+/g, "");
      if (!value) { setFieldError(code, "Enter the code."); code.focus(); return; }
      if (challenge.expiresAt && Date.now() / 1000 > challenge.expiresAt) {
        showError("The sign-in took longer than 5 minutes. Start again.");
        return;
      }
      run(submit, async () => {
        await api.loginCode(challenge.flowToken, value);
        await onSignedIn();
      }, { onError: (err) => { if (err.code === "SECURITY_VERIFICATION_FAILED") { setFieldError(code, err.message); code.focus(); } else showError(err); } });
    });
    heading.textContent = "Two-factor sign-in";
    sub.textContent = "This account asks for a code from its authenticator app.";
    col.replaceChildren(heading, sub, slot, form, h("p", { class: "auth-after" }, restart));
    code.focus();
  }

  passwordStep();
  return h("div", { class: "auth ops-auth" },
    h("div", { class: "auth-main" },
      h("header", { class: "auth-bar" }, brand(null), themeButton()),
      envMarker("ops-env-auth"),
      col),
    h("aside", { class: "auth-panel band", "aria-label": "About this console" },
      h("div", { class: "auth-panel-in" },
        h("h2", { class: "ops-panel-title" }, "Operator console"),
        h("ul", { class: "auth-points" },
          h("li", null, "Reachable only on your tailnet."),
          h("li", null, "Customers, credit, payments, providers and prices in one place."),
          h("li", null, "Every money change shows the customer and the amount before it runs."),
          h("li", null, "Sign out when you are done. A session lasts 30 days.")))));
}
