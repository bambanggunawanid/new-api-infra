/*
 * BlanceAI site configuration: the one file to edit to rebrand or re-point the site.
 *
 * It is loaded by the landing page and by the customer console. Nothing here is
 * secret (the browser downloads it). Change a value, push to main, done: no build step.
 *
 * Empty strings mean "use the built-in default".
 */
window.BLANCE = {
  brand: {
    name: "BlanceAI",
    // Optional image used instead of the built-in mark (SVG or PNG, about 64x64).
    logoUrl: "",
  },

  links: {
    // Base URL customers put in their SDKs (the public /v1 door).
    apiBaseUrl: "https://api.blanceai.com",
    supportEmail: "support@blanceai.com",
    // Optional: where "Talk to sales" / "Buy credit" buttons go (WhatsApp, Telegram, a
    // payment page). Empty hides those buttons and falls back to the support e-mail.
    salesUrl: "",
    // Optional public status page.
    statusUrl: "",
    terms: "/terms.html",
    privacy: "/privacy.html",
  },

  theme: {
    // Brand accent for light and dark mode, as hex colours. Empty keeps Blance green.
    accent: "",
    accentDark: "",
    // "auto" follows the visitor's system; "light" or "dark" forces a starting mode.
    // Visitors can always switch with the toggle.
    defaultMode: "auto",
  },

  // How money is shown. Balances are stored in USD by the gateway; "rate" converts
  // for display only. Example for rupiah: { symbol: "Rp", rate: 16000, decimals: 0 }.
  currency: { symbol: "$", rate: 1, decimals: 2 },

  features: {
    // Show "Create account" links. The gateway decides whether sign-up really works
    // (new-api: Settings > System > registration); this only hides the links.
    signup: true,
    // Chat playground inside the console.
    playground: true,
    // "Forgot password" link. Needs SMTP configured in new-api.
    passwordReset: false,
  },

  billing: {
    // Shown on the Billing page above the redeem form.
    note: "Credit is prepaid. Buy a top-up code, redeem it here, and it is added to your balance at once.",
    // Optional top-up packs shown as buttons that open "url". Leave empty to hide.
    // Example: { label: "Starter", amountUsd: 10, url: "https://pay.example.com/starter" }
    packs: [],
  },

  console: {
    // Spend cap pre-filled when a customer creates a key, in USD.
    defaultKeyCapUsd: 5,
  },

  // Landing page copy overrides. The default copy lives in web/index.html; set any of
  // these to replace it without touching HTML.
  landing: {
    heroTitle: "",
    heroSubtitle: "",
    // Replace the FAQ: [{ q: "Question?", a: "Answer." }, ...]
    faq: [],
  },
};
