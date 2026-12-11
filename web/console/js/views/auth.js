// Sign in, create account, forgot password, password reset.
import { brandMark, config, h } from "/assets/js/site.js";
import * as api from "../api.js";
import { copyButton, field, run, toast } from "../ui.js";

// Cloudflare Turnstile, only when the gateway has it switched on.
function turnstileWidget() {
  const status = api.siteStatus();
  if (!status.turnstile_check || !status.turnstile_site_key) return { el: null, token: () => "", reset() {} };
  let token = "";
  let widgetId = null;
  const el = h("div", { class: "turnstile" });
  const mount = () => {
    widgetId = window.turnstile.render(el, {
      sitekey: status.turnstile_site_key,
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

function frame(title, subtitle, form, footer) {
  return h("div", { class: "auth" },
    h("div", { class: "auth-card card" },
      h("a", { class: "brand auth-brand", href: "/" }, brandMark(), config.brand.name),
      h("h1", null, title),
      subtitle ? h("p", { class: "muted auth-sub" }, subtitle) : null,
      form,
      footer ? h("p", { class: "auth-foot muted" }, footer) : null),
    h("p", { class: "auth-legal faint" },
      h("a", { href: config.links.terms }, "Terms"), " · ", h("a", { href: config.links.privacy }, "Privacy")));
}

function loginForm({ onSignedIn }) {
  const username = h("input", { class: "input", name: "username", autocomplete: "username", required: true, autofocus: true });
  const password = h("input", { class: "input", name: "password", type: "password", autocomplete: "current-password", required: true });
  const captcha = turnstileWidget();
  const submit = h("button", { class: "btn btn-primary btn-lg", type: "submit" }, "Sign in");
  const form = h("form", { class: "auth-form" },
    field("Username or e-mail", username),
    field("Password", password),
    config.features.passwordReset ? h("a", { class: "auth-link", href: "#/forgot" }, "Forgot your password?") : null,
    captcha.el, submit);
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    run(submit, async () => {
      try {
        await api.login(username.value.trim(), password.value, captcha.token());
      } catch (err) {
        captcha.reset();
        throw err;
      }
      onSignedIn();
    });
  });
  return frame("Sign in", "Welcome back.", form,
    config.features.signup ? ["New here? ", h("a", { href: "#/register" }, "Create an account")] : null);
}

function registerForm({ navigate }) {
  const status = api.siteStatus();
  const needsEmail = Boolean(status.email_verification);
  const username = h("input", { class: "input", name: "username", autocomplete: "username", required: true, maxLength: 20, autofocus: true });
  const password = h("input", { class: "input", name: "new-password", type: "password", autocomplete: "new-password", required: true, minLength: 8, maxLength: 20 });
  const email = h("input", { class: "input", name: "email", type: "email", autocomplete: "email", required: needsEmail });
  const code = h("input", { class: "input input-mono", name: "code", inputMode: "numeric", autocomplete: "one-time-code", required: needsEmail });
  const captcha = turnstileWidget();
  const sendCode = h("button", { class: "btn", type: "button" }, "Send code");
  sendCode.addEventListener("click", () => run(sendCode, async () => {
    if (!email.reportValidity()) return;
    await api.sendEmailCode(email.value.trim(), captcha.token());
    toast("Verification code sent. Check your inbox.");
  }));
  const submit = h("button", { class: "btn btn-primary btn-lg", type: "submit" }, "Create account");
  const form = h("form", { class: "auth-form" },
    field("Username", username, "Up to 20 characters."),
    needsEmail ? field("E-mail", h("div", { class: "row" }, email, sendCode)) : null,
    needsEmail ? field("Verification code", code) : null,
    field("Password", password, "8 to 20 characters."),
    captcha.el, submit);
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    run(submit, async () => {
      try {
        await api.register({
          username: username.value.trim(), password: password.value,
          email: needsEmail ? email.value.trim() : "", verificationCode: needsEmail ? code.value.trim() : "",
        }, captcha.token());
      } catch (err) {
        captcha.reset();
        throw err;
      }
      toast("Account created. Sign in to continue.");
      navigate("login");
    });
  });
  if (status.register_enabled === false || status.password_register_enabled === false) {
    return frame("Sign-up is closed", "New accounts are created by our team at the moment.",
      h("div", { class: "auth-form" },
        config.links.supportEmail ? h("a", { class: "btn btn-primary btn-lg", href: `mailto:${config.links.supportEmail}` }, "Request an account") : null),
      ["Already have an account? ", h("a", { href: "#/login" }, "Sign in")]);
  }
  return frame("Create your account", "One account, one balance, as many keys as you need.", form,
    ["Already have an account? ", h("a", { href: "#/login" }, "Sign in")]);
}

function forgotForm() {
  const email = h("input", { class: "input", name: "email", type: "email", autocomplete: "email", required: true, autofocus: true });
  const captcha = turnstileWidget();
  const submit = h("button", { class: "btn btn-primary btn-lg", type: "submit" }, "Send reset link");
  const form = h("form", { class: "auth-form" }, field("E-mail", email), captcha.el, submit);
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    run(submit, async () => {
      await api.sendPasswordReset(email.value.trim(), captcha.token());
      toast("If that address has an account, a reset link is on its way.");
    });
  });
  return frame("Reset your password", "We e-mail you a link that sets a new password.", form,
    [h("a", { href: "#/login" }, "Back to sign in")]);
}

// Reached from the e-mailed link: /console/?email=..&token=..#/reset
function resetForm() {
  const params = new URLSearchParams(location.search);
  const email = params.get("email") || "";
  const token = params.get("token") || "";
  const result = h("div", { class: "auth-form" });
  const submit = h("button", { class: "btn btn-primary btn-lg", type: "button" }, "Set a new password");
  if (!email || !token) {
    result.append(h("p", { class: "muted" }, "This reset link is incomplete. Request a new one."),
      h("a", { class: "btn", href: "#/forgot" }, "Request a new link"));
  } else {
    result.append(h("p", { class: "muted" }, `Account: ${email}`), submit);
    submit.addEventListener("click", () => run(submit, async () => {
      const password = await api.completePasswordReset(email, token);
      history.replaceState(null, "", `${location.pathname}#/reset`);
      result.replaceChildren(
        h("p", { class: "muted" }, "Your new password. Copy it now; it is not shown again. You can change it in Settings after signing in."),
        h("div", { class: "secret mono" }, String(password)),
        h("div", { class: "row" }, copyButton(() => String(password), "Copy password"), h("a", { class: "btn btn-primary", href: "#/login" }, "Sign in")));
    }));
  }
  return frame("Choose a new password", null, result, null);
}

export function authView(route, ctx) {
  document.title = `${{ login: "Sign in", register: "Create account", forgot: "Reset password", reset: "New password" }[route]} · ${config.brand.name}`;
  if (route === "register") return config.features.signup ? registerForm(ctx) : loginForm(ctx);
  if (route === "forgot") return forgotForm();
  if (route === "reset") return resetForm();
  return loginForm(ctx);
}
