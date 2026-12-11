// Quickstart: copy-paste samples with the real base URL and a model the account can use.
import { apiBase, codeBlock, h, quickstartSamples } from "/assets/js/site.js";
import * as api from "../api.js";
import { copyButton, pageHead } from "../ui.js";

export async function quickstartView() {
  const models = await api.userModels().catch(() => []);
  const select = h("select", { class: "select", "aria-label": "Model used in the samples" },
    (models || []).length ? models.map((m) => h("option", { value: m }, m)) : h("option", { value: "MODEL_NAME" }, "MODEL_NAME"));
  const holder = h("div");
  const draw = () => holder.replaceChildren(codeBlock(quickstartSamples("YOUR_API_KEY", select.value), { label: "Quickstart code" }));
  select.addEventListener("change", draw);
  draw();
  const base = apiBase();

  return h("div", { class: "page page-narrow" },
    pageHead("Quickstart", "Three things to change in the code you already have."),
    h("div", { class: "card card-pad" },
      h("ol", { class: "qs-steps" },
        h("li", null, h("h3", null, "Base URL"),
          h("p", { class: "muted" }, "OpenAI-style SDKs take the URL with /v1; the Anthropic SDK takes it without."),
          h("div", { class: "kv" }, h("code", { class: "mono" }, `${base}/v1`), copyButton(() => `${base}/v1`, "Copy"))),
        h("li", null, h("h3", null, "API key"),
          h("p", { class: "muted" }, "Create a key with a spend cap and keep it on your server, never in a browser or mobile app."),
          h("a", { class: "btn btn-sm", href: "#/keys" }, "Go to API keys")),
        h("li", null, h("h3", null, "Model name"),
          h("p", { class: "muted" }, "Pick a model for the samples below. All names and prices are on the Models page."),
          select))),
    holder,
    h("div", { class: "card card-pad" },
      h("h2", null, "Good to know"),
      h("ul", { class: "notes" },
        h("li", null, "Set ", h("code", null, "\"stream\": true"), " for long answers. Tokens arrive as they are generated and the connection stays alive."),
        h("li", null, "A key that reaches its cap, or an empty balance, returns an error with a clear message. Top up or raise the cap to continue."),
        h("li", null, "Every response carries an ", h("code", null, "X-Oneapi-Request-Id"), " header. The same ID is in your Usage log."),
        h("li", null, "Request bodies can be up to 25 MB, enough for images sent as base64."))));
}
