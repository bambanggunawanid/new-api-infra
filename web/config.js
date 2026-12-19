/*
 * BlanceAI site configuration: the one file to edit to rebrand or re-point the site.
 *
 * It is loaded by the landing page and by the customer console. Nothing here is
 * secret (the browser downloads it). Change a value, push to main, done: no build step.
 *
 * Empty strings and empty lists mean "use the built-in default".
 */
window.BLANCE = {
  brand: {
    name: "BlanceAI",
    // Optional image used instead of the built-in mark (SVG or PNG, about 64x64).
    logoUrl: "",
  },

  links: {
    // Base URL customers put in their SDKs (the public API door), without "/v1".
    apiBaseUrl: "https://api.blanceai.com",
    supportEmail: "support@blanceai.com",
    // Optional: where "Contact us" and "Contact us to buy credit" go (WhatsApp, Telegram,
    // a contact page). Empty falls back to an e-mail to supportEmail.
    salesUrl: "",
    // Optional public status page. A "Status" link appears in the footer only when set.
    statusUrl: "",
    terms: "/terms.html",
    privacy: "/privacy.html",
  },

  theme: {
    // Optional colour for buttons, links and the focus ring, as "#RRGGBB": one for the
    // light theme, one for the dark theme. Empty keeps the built-in pen blue.
    // The colour must be readable as text on the page (contrast of at least 4.5 to 1),
    // otherwise it is ignored and a warning is printed in the browser console.
    // Do not choose yellow, amber or red. Those mean cap, near cap and stopped.
    accent: "",
    accentDark: "",
    // "auto" follows the visitor's system; "light" or "dark" forces a starting theme.
    // Visitors can always switch (Light, Dark, System).
    defaultMode: "auto",
  },

  // The one currency the whole site shows. The gateway keeps money in USD; "rate"
  // converts it for display.
  //
  //   rate = how many rupiah one US dollar is worth on this site.
  //
  // 16300 IS A PLACEHOLDER. YOU MUST SET YOUR OWN RATE before launch. Changing it later
  // changes every balance, cap and past cost the site shows, all at once, so decide
  // who may change it and when.
  //
  // To show US dollars instead, remove this line (or set
  // { code: "USD", locale: "en-US", rate: 1 }) and set the caps below in dollars.
  currency: { code: "IDR", locale: "id-ID", rate: 16300 },

  features: {
    // Show "Create an account" links. The gateway decides whether sign-up really works
    // (new-api: Settings > System > registration); this only hides the links.
    signup: true,
    // Chat playground inside the console.
    playground: true,
    // "Forgot password" on the sign-in page. Reset links are sent by e-mail, so the
    // gateway needs outgoing mail (SMTP) configured. Set to false to hide the link.
    passwordReset: true,
  },

  billing: {
    // Optional paragraph printed on the Billing page under "Contact us to buy credit".
    // Empty by default: the site states no minimum, expiry, refund or delivery terms
    // until you write your own here.
    note: "",
    // Optional credit packs, shown on the Billing page as links that open "url".
    // "amount" is in the display currency set above (rupiah here). Leave empty to hide.
    // Example: { label: "Starter", amount: 100000, url: "https://pay.example.com/starter" }
    packs: [],
  },

  // Console settings. Amounts are in the display currency set above (rupiah here).
  console: {
    // Spend cap pre-filled when a customer creates a key. Every key has a cap.
    defaultKeyCap: 100000,
    // The four quick choices under the cap field.
    capPresets: [25000, 50000, 100000, 250000],
    // The low-balance banner appears when the balance would last fewer days than this
    // at the customer's average spend of the last 7 days.
    lowBalanceDays: 3,
  },

  // Landing page copy overrides. The default copy lives in web/index.html; set any of
  // these to replace it without touching HTML.
  landing: {
    heroTitle: "",
    heroSubtitle: "",
    // Replace the questions: [{ q: "Question?", a: "Answer." }, ...]
    faq: [],
  },
};
