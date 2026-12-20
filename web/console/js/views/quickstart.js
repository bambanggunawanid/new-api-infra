// Quickstart (spec 8.10): the three things to change in code a customer already has, the
// two-line diff and a first request with the real base URL and a model of this account.
import { apiBase, codeBlock, copyButton, diffSamples, h, plural, quickstartSamples } from "/assets/js/site.js";
import * as api from "../api.js";
import * as store from "../store.js";
import { fill, pageHead, sectionHead, selectBox } from "../ui.js";

const MODEL_KEY = "blance-qs-model";

export async function quickstartView() {
  const [models, keys] = await Promise.all([
    api.userModels().catch(() => []),
    store.keysLoaded() ? store.keys() : store.loadKeys().catch(() => []),
  ]);
  const list = Array.isArray(models) ? models : [];
  let saved = "";
  try { saved = sessionStorage.getItem(MODEL_KEY) || ""; } catch { saved = ""; }
  const first = list.includes(saved) ? saved : list.includes("gpt-4o-mini") ? "gpt-4o-mini" : list[0];
  const select = h("select", { class: "select mono", "aria-label": "Model used in the samples" },
    list.length ? list.map((m) => h("option", { value: m, selected: m === first }, m)) : h("option", { value: "MODEL_ID" }, "MODEL_ID"));
  const base = `${apiBase()}/v1`;
  const count = (keys || []).length;

  // --- the two code blocks; a change of model keeps the tab that was open
  const diffHolder = h("div", { class: "qs-code" });
  const firstHolder = h("div", { class: "qs-code" });
  const redraw = (holder, samples, label) => {
    const tabs = [...holder.querySelectorAll('.code-tab[role="tab"]')];
    const open = Math.max(0, tabs.findIndex((tab) => tab.getAttribute("aria-selected") === "true"));
    fill(holder, codeBlock(samples, { label }));
    const next = holder.querySelectorAll('.code-tab[role="tab"]')[open];
    if (open > 0 && next) next.click();
  };
  const draw = () => {
    redraw(diffHolder, diffSamples("YOUR_API_KEY", select.value), "The two lines to change");
    redraw(firstHolder, quickstartSamples("YOUR_API_KEY", select.value), "A first request");
  };
  select.addEventListener("change", () => {
    try { sessionStorage.setItem(MODEL_KEY, select.value); } catch { /* private mode */ }
    draw();
  });
  draw();

  const step = (n, title, text, extra, action) => h("li", null,
    h("span", { class: "step-n num", "aria-hidden": "true" }, String(n)),
    h("div", { class: "qs-step" }, h("p", { class: "step-text" }, h("strong", null, title), " ", text), extra || null),
    action || null);
  const term = (name, ...text) => h("div", null, h("dt", null, name), h("dd", null, text));

  return h("div", { class: "page page-narrow" },
    pageHead("Quickstart", "Three things to change in the code you already have."),
    h("ol", { class: "steps qs-steps" },
      step(1, "Base URL.", "OpenAI-style SDKs take the URL with /v1. The Anthropic SDK takes it without.",
        h("p", { class: "qs-url" }, h("span", { class: "mono wrap-any" }, base), " ", copyButton(base, "Copy", { ariaLabel: "Copy the base URL" }))),
      step(2, "API key.", "Create a key with a spend cap and keep it on your server, never in a browser or a mobile app.",
        count ? h("p", { class: "qs-have" }, "You have ", h("span", { class: "num" }, plural(count, "key")), ". ", h("a", { class: "link", href: "#/keys" }, "Open API keys")) : null,
        h("a", { class: `btn${count ? "" : " btn-primary"}`, href: "#/keys?create=1" }, "Create key")),
      step(3, "Model.", "Pick a model for the samples below.",
        h("div", { class: "qs-model" }, selectBox(select), h("a", { class: "link link-solo", href: "#/models" }, "All models and prices")))),
    h("section", { class: "block" }, sectionHead("Change two lines"), diffHolder),
    h("section", { class: "block" }, sectionHead("Send a first request"), firstHolder),
    h("section", { class: "block" }, sectionHead("Good to know"),
      h("dl", { class: "spec qs-spec" },
        term("Streaming.", "Set ", h("code", { class: "mono" }, "\"stream\": true"), " for long answers. Tokens arrive as they are generated."),
        term("401.", "The key is mistyped, paused, expired or at its cap. The API gives the same answer for all four. ",
          h("a", { class: "link", href: "#/keys" }, "API keys"), " shows which."),
        term("403.", "The input of the request alone costs more than the key has left under its cap, or your balance is empty."),
        term("Request ID.", "Every response carries a request ID in the ", h("code", { class: "mono" }, "X-Oneapi-Request-Id"), " header. The same ID is in your ",
          h("a", { class: "link", href: "#/usage" }, "Usage"), " log."),
        term("Size.", "A request body can be up to 25 MB."))));
}
