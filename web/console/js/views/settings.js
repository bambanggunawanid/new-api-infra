// Settings: profile and password.
import { h } from "/assets/js/site.js";
import * as api from "../api.js";
import { field, pageHead, run, toast } from "../ui.js";

export async function settingsView({ refreshUser }) {
  const user = await refreshUser();

  const display = h("input", { class: "input", maxLength: 20, required: true, value: user.display_name || "" });
  const saveProfile = h("button", { class: "btn btn-primary", type: "submit" }, "Save");
  const profile = h("form", { class: "form-grid" },
    field("Username", h("input", { class: "input", value: user.username || "", disabled: true }), "Your sign-in name. It cannot be changed."),
    user.email ? field("E-mail", h("input", { class: "input", value: user.email, disabled: true })) : null,
    field("Display name", display),
    h("div", null, saveProfile));
  profile.addEventListener("submit", (event) => {
    event.preventDefault();
    run(saveProfile, async () => {
      await api.updateProfile({ display_name: display.value.trim() });
      await refreshUser();
      toast("Profile saved");
    });
  });

  const current = h("input", { class: "input", type: "password", autocomplete: "current-password", required: true });
  const next = h("input", { class: "input", type: "password", autocomplete: "new-password", required: true, minLength: 8, maxLength: 20 });
  const again = h("input", { class: "input", type: "password", autocomplete: "new-password", required: true, minLength: 8, maxLength: 20 });
  const savePassword = h("button", { class: "btn btn-primary", type: "submit" }, "Change password");
  const password = h("form", { class: "form-grid" },
    field("Current password", current),
    field("New password", next, "8 to 20 characters."),
    field("Repeat new password", again),
    h("div", null, savePassword));
  password.addEventListener("submit", (event) => {
    event.preventDefault();
    run(savePassword, async () => {
      if (next.value !== again.value) throw new Error("The two new passwords are not the same.");
      await api.changePassword(current.value, next.value);
      password.reset();
      toast("Password changed. Other devices were signed out.");
    });
  });

  return h("div", { class: "page page-narrow" },
    pageHead("Settings", "Your profile and sign-in."),
    h("div", { class: "card card-pad" }, h("div", { class: "card-head" }, h("h2", null, "Profile")), profile),
    h("div", { class: "card card-pad" }, h("div", { class: "card-head" }, h("h2", null, "Password")), password));
}
