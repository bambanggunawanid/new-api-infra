// Settings (spec 8.11): profile, password, appearance. Nothing else: the gateway has no
// delete-account call, so the console offers none.
import { h, themeControl } from "/assets/js/site.js";
import * as api from "../api.js";
import {
  clearFieldErrors, clearOnEdit, confirmSlot, confirmText, errorText, field, isSessionError, pageHead, passwordField, run, setFieldError,
} from "../ui.js";

const NAME_MAX = 20;      // the gateway refuses a longer display name
const PASS_MIN = 8;
const PASS_MAX = 20;

// Marks every failed check and focuses the first one. checks: [[control, "sentence" | ""]]
function validate(form, checks) {
  clearFieldErrors(form);
  let first = null;
  for (const [control, text] of checks) {
    if (!text) continue;
    setFieldError(control, text);
    if (!first) first = control;
  }
  if (first) first.focus();
  return !first;
}

export async function settingsView({ refreshUser }) {
  const user = await refreshUser();

  // --- profile
  const display = h("input", { class: "input", name: "display_name", type: "text", autocomplete: "name", value: user.display_name || "" });
  const saveProfile = h("button", { class: "btn btn-primary", type: "submit" }, "Save");
  const savedProfile = confirmSlot();
  const profile = h("form", { class: "set-form", novalidate: true },
    field("Username", h("input", { class: "input", type: "text", value: user.username || "", readonly: true }), "Your sign-in name. It cannot be changed."),
    field("E-mail", h("input", { class: "input", type: "email", value: user.email || "", readonly: true }),
      user.email ? null : "No e-mail address is stored for this account."),
    field("Display name", display),
    h("div", { class: "set-actions" }, saveProfile, savedProfile));
  clearOnEdit(profile);
  profile.addEventListener("submit", (event) => {
    event.preventDefault();
    const name = display.value.trim();
    confirmText(savedProfile, "", 0);
    if (!validate(profile, [[display, !name ? "Enter a display name." : [...name].length > NAME_MAX ? `Use ${NAME_MAX} characters or fewer.` : ""]])) return;
    run(saveProfile, async () => {
      await api.updateProfile({ display_name: name });
      await refreshUser();
      display.value = name;
      confirmText(savedProfile, "Saved");
    }, { fallback: "The profile was not saved. Try again." });
  });

  // --- password: the gateway asks for proof of the current one first (api.changePassword)
  const current = h("input", { class: "input", name: "current", type: "password", autocomplete: "current-password" });
  const next = h("input", { class: "input", name: "new", type: "password", autocomplete: "new-password" });
  const again = h("input", { class: "input", name: "repeat", type: "password", autocomplete: "new-password" });
  const savePassword = h("button", { class: "btn", type: "submit" }, "Change password");
  const savedPassword = confirmSlot();
  const password = h("form", { class: "set-form", novalidate: true },
    h("input", { type: "text", name: "username", autocomplete: "username", value: user.username || "", hidden: true }),
    passwordField("Current password", current),
    passwordField("New password", next, `${PASS_MIN} to ${PASS_MAX} characters.`),
    passwordField("Repeat new password", again),
    h("div", { class: "set-actions" }, savePassword, savedPassword));
  clearOnEdit(password);
  password.addEventListener("submit", (event) => {
    event.preventDefault();
    confirmText(savedPassword, "", 0);
    const length = [...next.value].length;
    const ok = validate(password, [
      [current, current.value ? "" : "Enter your current password."],
      [next, length < PASS_MIN || length > PASS_MAX ? `Use ${PASS_MIN} to ${PASS_MAX} characters.` : next.value === current.value ? "Choose a password that differs from the current one." : ""],
      [again, again.value !== next.value ? "The two new passwords are not the same." : ""],
    ]);
    if (!ok) return;
    run(savePassword, async () => {
      await api.changePassword(current.value, next.value);
      for (const input of [current, next, again]) input.value = "";
      confirmText(savedPassword, "Password changed. Other devices were signed out.", 8000);
    }, {
      onError: (err) => {
        // The proof step answers with its own code when the current password is wrong.
        if (err && err.code === "SECURITY_VERIFICATION_FAILED") { setFieldError(current, "The current password is wrong."); current.focus(); return; }
        if (isSessionError(err)) return;
        setFieldError(next, errorText(err, "The password was not changed. Try again."));
        next.focus();
      },
    });
  });

  const section = (title, id, ...body) => h("section", { class: "set-sec", "aria-labelledby": id }, h("h2", { id }, title), body);
  return h("div", { class: "page page-narrow" },
    pageHead("Settings", "Your profile, password and theme."),
    h("div", { class: "set" },
      section("Profile", "set-profile", profile),
      section("Password", "set-password", password),
      section("Appearance", "set-look",
        h("div", { class: "field" },
          h("span", { class: "field-label", id: "set-theme" }, "Theme"),
          themeControl({ label: "Theme", class: "seg-stretch" }),
          h("p", { class: "help" }, "System follows the setting of your device.")))));
}
