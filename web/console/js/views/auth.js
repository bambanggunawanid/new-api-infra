// Sign in, create account, forgot password, reset link target (spec 8.1).
//
// Layout: the form at the left, always top-aligned (so a phone keyboard never covers the
// button); from 900 px a band panel at the right with the example key's meter. No card.
import { activeTheme, brand, config, figure, fromDisplay, h, highlight, meter, stateMark, themeButton } from "/assets/js/site.js";
import * as api from "../api.js";
import { clearFieldErrors, clearOnEdit, errorText, field, messageBox, passwordField, revealBlock, run, setFieldError, setFlash, takeFlash } from "../ui.js";

// Cloudflare Turnstile, only when the gateway has it switched on. Its slot is full width
// with a 300 px minimum; the widget is asked for the flexible size and the site theme.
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

// The gateway's sentence is never shown. A few of its known cases are recognised so the
// customer gets a precise sentence of ours; everything else falls back to `fallback`.
function authError(err, fallback) {
  const raw = String(err?.message || "");
  if (/turnstile/i.test(raw)) return "The check did not finish. Try again.";
  return errorText(err, fallback);
}

// The example key of the landing page, as a still: the hero meter at 32% with its readouts.
function examplePanel() {
  // amounts in the display currency (Rp 48.200 of Rp 150.000 with the shipped settings)
  const whole = config.currency.decimals === 0;
  const capShown = config.console.defaultKeyCap * 1.5;
  const spentShown = whole ? Math.round((capShown * 0.3213) / 100) * 100 : Math.round(capShown * 32.13) / 100;
  const cap = fromDisplay(capShown);
  const spent = fromDisplay(spentShown);
  return h("aside", { class: "auth-panel band", "aria-label": "Example key" },
    h("div", { class: "auth-panel-in" },
      h("p", { class: "auth-eg" }, h("strong", null, "production-backend"), h("span", { class: "quiet" }, "Example key")),
      h("div", { class: "auth-readouts" },
        h("div", { class: "stat" }, h("span", { class: "stat-label" }, "Spent"), figure(spent, "fig-m")),
        h("div", { class: "stat auth-cap" }, h("span", { class: "stat-label" }, "Cap, the limit you chose"),
          h("span", { class: "fig fig-cap num" }, highlight(cap, { fig: true })))),
      meter({ size: "hero", spent, cap, label: "Example key" }),
      h("p", { class: "auth-state" }, stateMark("within")),
      h("ul", { class: "auth-points" },
        h("li", null, "Every key has a hard cap."),
        h("li", null, "Every request shows its exact cost."),
        h("li", null, config.currency.code === "IDR" ? "Every amount is shown in rupiah." : "Every amount is shown in one currency."))));
}

// frame({ title, sentence, notice, body, after }) -> the page
function frame({ title, sentence, notice, body, after }) {
  return h("div", { class: "auth" },
    h("div", { class: "auth-main" },
      h("header", { class: "auth-bar" }, brand("/"), themeButton()),
      h("main", { class: "auth-col", id: "main", tabindex: "-1" },
        h("h1", { tabindex: "-1" }, title),
        sentence ? h("p", { class: "auth-sub" }, sentence) : null,
        h("div", { class: "msg-slot" }, notice || null),
        body,
        after ? h("div", { class: "auth-after" }, after) : null,
        h("p", { class: "auth-legal" },
          h("a", { class: "link link-solo", href: config.links.terms }, "Terms"), h("a", { class: "link link-solo", href: config.links.privacy }, "Privacy")))),
    examplePanel());
}

function showError(form, err, fallback) {
  const slot = form.parentNode.querySelector(".msg-slot");
  const box = messageBox(authError(err, fallback), { kind: "error" });
  slot.replaceChildren(box);
  box.focus();
}
function clearErrors(form) {
  clearFieldErrors(form);
  const slot = form.parentNode.querySelector(".msg-slot");
  if (slot) slot.replaceChildren();
}
// Marks the invalid fields and focuses the first. checks: [[control, sentenceOrFalsy], ...]
function validate(checks) {
  let first = null;
  for (const [control, problem] of checks) {
    if (!problem) continue;
    setFieldError(control, problem);
    if (!first) first = control;
  }
  if (first) first.focus();
  return !first;
}
const looksLikeEmail = (value) => /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(value);

// A release check for whoever runs the site, not for the customer: with the gateway's e-mail
// verification off, the address asked for at sign-up is not stored, so "Forgot password"
// cannot reach accounts created that way. Said once, in the browser console.
let warnedEmail = false;
function warnUnstoredEmail() {
  const status = api.siteStatus();
  if (warnedEmail || !("email_verification" in status) || status.email_verification === true) return;
  warnedEmail = true;
  console.warn("Gateway setting: e-mail verification is off, so the e-mail address typed at sign-up is not stored and password reset links cannot reach new accounts. Switch on SMTP and e-mail verification on the gateway.");
}

function loginForm({ onSignedIn }) {
  const flash = takeFlash();
  const username = h("input", { class: "input input-full", name: "username", type: "text", autocomplete: "username", autocapitalize: "none", spellcheck: false, autofocus: true, value: flash?.username || "" });
  const password = h("input", { class: "input input-full", name: "password", type: "password", autocomplete: "current-password" });
  const captcha = turnstileWidget();
  const submit = h("button", { class: "btn btn-primary btn-lg btn-block", type: "submit" }, "Sign in");
  const form = clearOnEdit(h("form", { class: "auth-form", novalidate: true },
    field("Username or e-mail", username),
    passwordField("Password", password, null, {
      labelEnd: config.features.passwordReset ? h("a", { class: "link", href: "#/forgot" }, "Forgot password") : null,
    }),
    captcha.el, submit));
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    clearErrors(form);
    if (!validate([
      [username, !username.value.trim() && "Enter your username or e-mail."],
      [password, !password.value && "Enter your password."],
    ])) return;
    run(submit, async () => {
      try {
        await api.login(username.value.trim(), password.value, captcha.token());
      } catch (err) {
        captcha.reset();
        throw err;
      }
      onSignedIn();
    }, { onError: (err) => showError(form, err, "The username or password is wrong.") });
  });
  return frame({
    title: "Sign in",
    notice: flash?.text ? messageBox(flash.text) : null,
    body: form,
    after: config.features.signup ? h("p", null, "No account yet? ", h("a", { class: "link", href: "#/register" }, "Create an account")) : null,
  });
}

function registerForm({ navigate }) {
  const status = api.siteStatus();
  if (status.register_enabled === false || status.password_register_enabled === false) {
    return frame({
      title: "Sign-up is closed",
      sentence: "New accounts are created by our team at the moment.",
      body: h("div", { class: "auth-form" },
        config.links.supportEmail ? h("a", { class: "btn btn-primary btn-lg btn-block", href: `mailto:${config.links.supportEmail}` }, "Request an account") : null),
      after: h("p", null, h("a", { class: "link link-solo", href: "#/login" }, "Sign in")),
    });
  }

  // The gateway stores and verifies the address only when its e-mail verification is on;
  // then a code is sent to the address and asked for here.
  const verifies = Boolean(status.email_verification);
  warnUnstoredEmail();
  const username = h("input", { class: "input input-full", name: "username", type: "text", autocomplete: "username", autocapitalize: "none", spellcheck: false, autofocus: true });
  const email = h("input", { class: "input input-full", name: "email", type: "email", autocomplete: "email", inputmode: "email" });
  const code = h("input", { class: "input input-full mono", name: "code", type: "text", inputmode: "numeric", autocomplete: "one-time-code" });
  const password = h("input", { class: "input input-full", name: "new-password", type: "password", autocomplete: "new-password" });
  const captcha = turnstileWidget();
  const sendCode = h("button", { class: "btn", type: "button" }, "Send code");
  const sent = h("p", { class: "help", role: "status" });
  const emailField = field("E-mail", email, null, { wrap: verifies ? h("div", { class: "input-row" }, email, sendCode) : null });
  if (verifies) emailField.append(sent);
  const submit = h("button", { class: "btn btn-primary btn-lg btn-block", type: "submit" }, "Create account");
  const form = clearOnEdit(h("form", { class: "auth-form", novalidate: true },
    field("Username", username, "Up to 20 characters."),
    emailField,
    verifies ? field("Verification code", code) : null,
    passwordField("Password", password, "8 to 20 characters."),
    captcha.el, submit));

  const emailProblem = () => {
    const value = email.value.trim();
    if (!value) return "Enter your e-mail address.";
    return looksLikeEmail(value) ? "" : "Enter a complete e-mail address, like name@example.com.";
  };

  sendCode.addEventListener("click", () => {
    if (sendCode.getAttribute("aria-disabled") === "true") return;
    clearErrors(form);
    sent.textContent = "";
    if (!validate([[email, emailProblem()]])) return;
    run(sendCode, async () => {
      await api.sendEmailCode(email.value.trim(), captcha.token());
      sent.textContent = "We sent a code to that address.";
      // "Code sent" for 30 s, then the button offers to send again.
      sendCode.textContent = "Code sent";
      sendCode.setAttribute("aria-disabled", "true");
      setTimeout(() => { sendCode.textContent = "Send code"; sendCode.removeAttribute("aria-disabled"); }, 30000);
      code.focus();
    }, { onError: (err) => { captcha.reset(); showError(form, err, "The code could not be sent. Check the address and try again."); } });
  });

  form.addEventListener("submit", (event) => {
    event.preventDefault();
    clearErrors(form);
    const name = username.value.trim();
    if (!validate([
      [username, !name ? "Choose a username." : name.length > 20 ? "Use a username of up to 20 characters." : ""],
      [email, emailProblem()],
      [code, verifies && !code.value.trim() && "Enter the code we sent to your e-mail."],
      [password, (password.value.length < 8 || password.value.length > 20) && "Use 8 to 20 characters."],
    ])) return;
    run(submit, async () => {
      try {
        await api.register({ username: name, password: password.value, email: email.value.trim(), verificationCode: verifies ? code.value.trim() : "" }, captcha.token());
      } catch (err) {
        captcha.reset();
        throw err;
      }
      setFlash({ text: "Account created. Sign in to continue.", username: name });
      navigate("login");
    }, { onError: (err) => showError(form, err, registerProblem(err, verifies)) });
  });

  return frame({
    title: "Create account",
    sentence: "One account, one balance, as many keys as you need.",
    body: form,
    after: [
      h("p", null, "By creating an account you agree to the ", h("a", { class: "link", href: config.links.terms }, "Terms"), " and the ",
        h("a", { class: "link", href: config.links.privacy }, "Privacy notice"), "."),
      h("p", null, "Already have an account? ", h("a", { class: "link", href: "#/login" }, "Sign in")),
    ],
  });
}

// Which of our sentences fits a refused sign-up. The gateway's text is only inspected.
function registerProblem(err, verifies) {
  const raw = String(err?.message || "");
  if (verifies && /验证码|verification code|code/i.test(raw)) return "That code is wrong or has expired. Send a new code and try again.";
  if (/已存在|已被|exist|taken|duplicate|占用/i.test(raw)) return "That username or e-mail is already in use. Choose another, or sign in.";
  return "The account was not created. Check the fields and try again.";
}

function forgotForm() {
  const email = h("input", { class: "input input-full", name: "email", type: "email", autocomplete: "email", inputmode: "email", autofocus: true });
  const captcha = turnstileWidget();
  const submit = h("button", { class: "btn btn-primary btn-lg btn-block", type: "submit" }, "Send reset link");
  const form = clearOnEdit(h("form", { class: "auth-form", novalidate: true }, field("E-mail", email), captcha.el, submit));
  const back = h("p", null, h("a", { class: "link link-solo", href: "#/login" }, "Back to sign in"));
  warnUnstoredEmail();
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    clearErrors(form);
    const value = email.value.trim();
    if (!validate([[email, !value ? "Enter your e-mail address." : !looksLikeEmail(value) && "Enter a complete e-mail address, like name@example.com."]])) return;
    run(submit, async () => {
      await api.sendPasswordReset(value, captcha.token());
      // The same answer whether or not the address has an account.
      const done = h("p", { class: "auth-done", role: "status", tabindex: "-1" }, "If that address has an account, a reset link is on its way.");
      form.replaceWith(done);
      done.focus();
    }, { onError: (err) => { captcha.reset(); showError(form, err, "The reset link could not be sent. Try again in a moment."); } });
  });
  return frame({ title: "Reset your password", sentence: "We send a link that sets a new password.", body: form, after: back });
}

// Reached from the e-mailed link: /console/?email=..&token=..#/reset
function resetForm() {
  const params = new URLSearchParams(location.search);
  const email = params.get("email") || "";
  const token = params.get("token") || "";
  const body = h("div", { class: "auth-form" });
  if (!email || !token) {
    body.append(h("p", { class: "auth-done" }, "This reset link is incomplete. Request a new one."),
      h("a", { class: "btn btn-primary btn-lg btn-block", href: "#/forgot" }, "Request a new link"));
    return frame({ title: "Reset your password", body });
  }
  const submit = h("button", { class: "btn btn-primary btn-lg btn-block", type: "button" }, "Set a new password");
  body.append(h("p", { class: "auth-done" }, "Account: ", h("strong", { class: "wrap-any" }, email)), submit);
  submit.addEventListener("click", () => {
    clearErrors(body);
    run(submit, async () => {
      const password = String(await api.completePasswordReset(email, token));
      history.replaceState(null, "", `${location.pathname}#/reset`);
      body.replaceChildren(
        revealBlock(password, "Copy password"),
        h("p", { class: "auth-done" }, "This is your new password. Change it in Settings after you sign in."),
        h("a", { class: "btn btn-lg btn-block", href: "#/login" }, "Sign in"));
    }, { onError: (err) => showError(body, err, "This reset link is no longer valid. Request a new one.") });
  });
  return frame({ title: "Reset your password", body });
}

const TITLES = { login: "Sign in", register: "Create account", forgot: "Reset your password", reset: "Reset your password" };

export function authView(route, ctx) {
  let view;
  let title = TITLES[route] || TITLES.login;
  if (route === "register" && config.features.signup) view = registerForm(ctx);
  else if (route === "forgot") view = forgotForm();
  else if (route === "reset") view = resetForm();
  else { view = loginForm(ctx); title = TITLES.login; }
  document.title = `${title} · ${config.brand.name}`;
  return view;
}
