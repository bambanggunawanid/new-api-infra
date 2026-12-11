// Shared helpers for the landing page and the console. No dependencies, no build step.

const RAW = window.BLANCE || {};

export const config = {
  brand: { name: "BlanceAI", logoUrl: "", ...(RAW.brand || {}) },
  links: {
    apiBaseUrl: "", supportEmail: "", salesUrl: "", statusUrl: "",
    terms: "/terms.html", privacy: "/privacy.html", ...(RAW.links || {}),
  },
  theme: { accent: "", accentDark: "", defaultMode: "auto", ...(RAW.theme || {}) },
  currency: { symbol: "$", rate: 1, decimals: 2, ...(RAW.currency || {}) },
  features: { signup: true, playground: true, passwordReset: false, ...(RAW.features || {}) },
  billing: { note: "", packs: [], ...(RAW.billing || {}) },
  console: { defaultKeyCapUsd: 5, ...(RAW.console || {}) },
  landing: { heroTitle: "", heroSubtitle: "", faq: [], ...(RAW.landing || {}) },
};

// The API base shown in code samples. Falls back to api.<this host> when unset.
export function apiBase() {
  const set = (config.links.apiBaseUrl || "").replace(/\/+$/, "");
  if (set) return set;
  const host = location.hostname.replace(/^www\./, "");
  return `${location.protocol}//api.${host}`;
}

const SVG_NS = "http://www.w3.org/2000/svg";
const SVG_TAGS = new Set(["svg", "path", "circle", "rect", "line", "g", "polyline", "text", "title", "defs", "clipPath"]);

// h("div", { class: "x", onclick: fn }, "text", childNode, ...)
// Text always goes in as text nodes, so API data can never inject markup.
export function h(tag, attrs, ...children) {
  const el = SVG_TAGS.has(tag) ? document.createElementNS(SVG_NS, tag) : document.createElement(tag);
  if (attrs) {
    for (const [key, value] of Object.entries(attrs)) {
      if (value === null || value === undefined || value === false) continue;
      if (key.startsWith("on") && typeof value === "function") el.addEventListener(key.slice(2), value);
      else if (key === "class") el.setAttribute("class", value);
      else if (key === "dataset") Object.assign(el.dataset, value);
      else if (key === "style" && typeof value === "object") {
        for (const [prop, v] of Object.entries(value)) el.style.setProperty(prop, v);
      } else if (key in el && !SVG_TAGS.has(tag) && key !== "list" && key !== "form") el[key] = value;
      else el.setAttribute(key, value === true ? "" : value);
    }
  }
  append(el, children);
  return el;
}

function append(el, children) {
  for (const child of children) {
    if (child === null || child === undefined || child === false) continue;
    if (Array.isArray(child)) append(el, child);
    else el.append(child instanceof Node ? child : document.createTextNode(String(child)));
  }
}

const ICONS = {
  balance: "M4 8h16M12 8v10M8.5 18h7M6 8l-2.5 5a2.5 2.5 0 005 0zM18 8l-2.5 5a2.5 2.5 0 005 0z",
  sun: "M12 4V2m0 20v-2m8-8h2M2 12h2m13.7-5.7l1.4-1.4M4.9 19.1l1.4-1.4m0-11.4L4.9 4.9m14.2 14.2l-1.4-1.4M12 8a4 4 0 100 8 4 4 0 000-8z",
  moon: "M20 14.5A8 8 0 019.5 4a8 8 0 1010.5 10.5z",
  copy: "M9 9h10v10H9zM5 15V5h10",
  check: "M5 12.5l4.5 4.5L19 7.5",
  key: "M15 7a4 4 0 11-3.9 4.9L4 19v-3h3v-3h2.6A4 4 0 0115 7zm1.5 2.5h.01",
  chart: "M4 20V10m6 10V4m6 16v-7m4 7H2",
  list: "M8 6h12M8 12h12M8 18h12M4 6h.01M4 12h.01M4 18h.01",
  card: "M3 7h18v10H3zM3 10.5h18M7 14.5h3",
  cube: "M12 3l8 4.5v9L12 21l-8-4.5v-9zM12 12l8-4.5M12 12v9M12 12L4 7.5",
  chat: "M4 5h16v11H9l-5 4z",
  book: "M5 4h9a4 4 0 014 4v12H9a4 4 0 01-4-4zM5 16a4 4 0 014-4h9",
  gear: "M12 9a3 3 0 100 6 3 3 0 000-6zm8 3l-2 .7a6 6 0 01-.5 1.3l1 1.9-1.6 1.6-1.9-1a6 6 0 01-1.3.5L13 20h-2l-.7-2a6 6 0 01-1.3-.5l-1.9 1-1.6-1.6 1-1.9a6 6 0 01-.5-1.3L4 13v-2l2-.7a6 6 0 01.5-1.3l-1-1.9 1.6-1.6 1.9 1a6 6 0 011.3-.5L11 4h2l.7 2a6 6 0 011.3.5l1.9-1 1.6 1.6-1 1.9a6 6 0 01.5 1.3l2 .7z",
  home: "M4 11l8-7 8 7v9h-5v-6H9v6H4z",
  plus: "M12 5v14M5 12h14",
  x: "M6 6l12 12M18 6L6 18",
  eye: "M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7S2 12 2 12zm10-3a3 3 0 100 6 3 3 0 000-6z",
  trash: "M4 7h16M9 7V4h6v3m-8 0l1 13h8l1-13",
  logout: "M10 4H5v16h5m4-4l4-4-4-4m4 4H9",
  menu: "M4 7h16M4 12h16M4 17h16",
  arrow: "M5 12h14m-5-5l5 5-5 5",
  send: "M4 12l16-8-6 16-3-7z",
  shield: "M12 3l8 3v6c0 4.5-3.2 8-8 9-4.8-1-8-4.5-8-9V6z",
  bolt: "M13 3L5 14h6l-1 7 8-11h-6z",
  layers: "M12 3l9 5-9 5-9-5zm-9 9l9 5 9-5m-18 4l9 5 9-5",
  edit: "M4 20h4L19 9l-4-4L4 16zM13.5 6.5l4 4",
  pause: "M8 5v14M16 5v14",
  play: "M7 5l12 7-12 7z",
  alert: "M12 4l9 16H3zm0 6v4m0 3h.01",
};

export function icon(name, size = 18) {
  const svg = h("svg", {
    viewBox: "0 0 24 24", width: size, height: size, fill: "none", stroke: "currentColor",
    "stroke-width": "1.8", "stroke-linecap": "round", "stroke-linejoin": "round", "aria-hidden": "true",
  });
  svg.append(h("path", { d: ICONS[name] || "" }));
  return svg;
}

export function brandMark() {
  const mark = h("span", { class: "brand-mark" });
  if (config.brand.logoUrl) mark.append(h("img", { src: config.brand.logoUrl, alt: "" }));
  else mark.append(icon("balance", 18));
  return mark;
}

// Fills every [data-brand] element with the mark + name and every [data-brand-name]
// with the plain name; wires [data-theme-toggle] buttons.
export function applyBrand(root = document) {
  for (const el of root.querySelectorAll("[data-brand]")) {
    el.replaceChildren(brandMark(), document.createTextNode(config.brand.name));
  }
  for (const el of root.querySelectorAll("[data-brand-name]")) el.textContent = config.brand.name;
  for (const el of root.querySelectorAll("[data-year]")) el.textContent = String(new Date().getFullYear());
  for (const el of root.querySelectorAll("[data-api-base]")) el.textContent = apiBase();
  for (const el of root.querySelectorAll("[data-theme-toggle]")) {
    el.replaceChildren(withClass(icon("moon"), "icon-moon"), withClass(icon("sun"), "icon-sun"));
    el.addEventListener("click", toggleTheme);
  }
}

function withClass(el, cls) { el.classList.add(cls); return el; }

export function toggleTheme() {
  const root = document.documentElement;
  const next = root.getAttribute("data-theme") === "dark" ? "light" : "dark";
  root.setAttribute("data-theme", next);
  try { localStorage.setItem("blance-theme", next); } catch { /* storage blocked */ }
  const accent = next === "dark" ? (config.theme.accentDark || config.theme.accent) : config.theme.accent;
  if (/^#[0-9a-fA-F]{6}$/.test(accent || "")) root.style.setProperty("--accent", accent);
  document.dispatchEvent(new CustomEvent("blance:theme", { detail: next }));
}

export async function copyText(text) {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    const area = h("textarea", { value: text, style: { position: "fixed", opacity: "0" } });
    document.body.append(area);
    area.select();
    let ok = false;
    try { ok = document.execCommand("copy"); } catch { ok = false; }
    area.remove();
    return ok;
  }
}

// ---- money and numbers ------------------------------------------------------

// Amounts are USD inside the gateway; currency.rate converts for display only.
export function money(usd, { precise = false } = {}) {
  const { symbol, rate, decimals } = config.currency;
  const value = (Number(usd) || 0) * (Number(rate) || 1);
  const digits = Number.isInteger(decimals) ? decimals : 2;
  // Per-request costs are tiny: allow extra digits so they are not shown as zero, but
  // never pad with zeros ($0.50 stays $0.50, $0.476 keeps its third digit).
  let maxDigits = digits;
  if (precise && value !== 0 && Math.abs(value) < 1) maxDigits = Math.max(digits, Math.abs(value) < 0.01 ? 6 : 4);
  const text = Math.abs(value).toLocaleString("en-US", { minimumFractionDigits: digits, maximumFractionDigits: maxDigits });
  return `${value < 0 ? "-" : ""}${symbol}${text}`;
}

export function compact(n) {
  const v = Number(n) || 0;
  if (Math.abs(v) < 10000) return v.toLocaleString("en-US");
  return new Intl.NumberFormat("en-US", { notation: "compact", maximumFractionDigits: 1 }).format(v);
}

// ---- code sample tabs -------------------------------------------------------

// samples: [{ id, label, code }]; returns a .code element with tabs and a copy button.
export function codeBlock(samples, { label = "Code sample" } = {}) {
  const pre = h("pre", { tabindex: "0" });
  const tabs = samples.map((s, i) => h("button", {
    class: "code-tab", type: "button", role: "tab", "aria-selected": i === 0 ? "true" : "false",
    onclick: () => select(i),
  }, s.label));
  const copy = h("button", { class: "code-copy", type: "button" }, "Copy");
  let current = 0;
  function select(i) {
    current = i;
    tabs.forEach((t, j) => t.setAttribute("aria-selected", j === i ? "true" : "false"));
    pre.replaceChildren(...highlight(samples[i].code));
  }
  copy.addEventListener("click", async () => {
    const ok = await copyText(samples[current].code);
    copy.textContent = ok ? "Copied" : "Press Ctrl+C";
    setTimeout(() => { copy.textContent = "Copy"; }, 1600);
  });
  select(0);
  return h("div", { class: "code", role: "group", "aria-label": label },
    h("div", { class: "code-head", role: "tablist" }, samples.length > 1 ? tabs : h("span", { class: "code-tab", "aria-selected": "true" }, samples[0].label), copy),
    pre);
}

// Tiny tokenizer: comments, strings and a few keywords. Good enough for short samples.
function highlight(code) {
  const out = [];
  const re = /((?<!\S)#[^\n]*|(?<![:\w])\/\/[^\n]*)|("(?:[^"\\\n]|\\.)*"|'(?:[^'\\\n]|\\.)*')|\b(curl|import|from|const|await|async|for|in|print|new|if|def|return)\b/g;
  let last = 0;
  for (const m of code.matchAll(re)) {
    if (m.index > last) out.push(document.createTextNode(code.slice(last, m.index)));
    const cls = m[1] ? "tok-c" : m[2] ? "tok-s" : "tok-k";
    out.push(h("span", { class: cls }, m[0]));
    last = m.index + m[0].length;
  }
  if (last < code.length) out.push(document.createTextNode(code.slice(last)));
  return out;
}

export function quickstartSamples(key = "YOUR_API_KEY", model = "MODEL_NAME") {
  const base = apiBase();
  return [
    {
      id: "curl", label: "curl",
      code: `curl ${base}/v1/chat/completions \\
  -H "Authorization: Bearer ${key}" \\
  -H "Content-Type: application/json" \\
  -d '{
    "model": "${model}",
    "stream": true,
    "messages": [{"role": "user", "content": "Hello!"}]
  }'`,
    },
    {
      id: "python", label: "Python",
      code: `from openai import OpenAI

client = OpenAI(
    base_url="${base}/v1",
    api_key="${key}",
)

stream = client.chat.completions.create(
    model="${model}",
    messages=[{"role": "user", "content": "Hello!"}],
    stream=True,
)
for chunk in stream:
    print(chunk.choices[0].delta.content or "", end="")`,
    },
    {
      id: "node", label: "Node.js",
      code: `import OpenAI from "openai";

const client = new OpenAI({
  baseURL: "${base}/v1",
  apiKey: "${key}",
});

const stream = await client.chat.completions.create({
  model: "${model}",
  messages: [{ role: "user", content: "Hello!" }],
  stream: true,
});
for await (const chunk of stream) {
  process.stdout.write(chunk.choices[0]?.delta?.content ?? "");
}`,
    },
    {
      id: "anthropic", label: "Anthropic SDK",
      code: `import anthropic

client = anthropic.Anthropic(
    base_url="${base}",
    api_key="${key}",
)

message = client.messages.create(
    model="${model}",
    max_tokens=1024,
    messages=[{"role": "user", "content": "Hello!"}],
)
print(message.content[0].text)`,
    },
  ];
}

// ---- pricing ----------------------------------------------------------------

// new-api pricing rows -> { name, input, output, perCall } in USD.
// A model ratio of 1 equals 2 USD per million input tokens.
export function priceRows(pricing, group = "default") {
  const groupRatio = Number(pricing?.group_ratio?.[group] ?? 1) || 1;
  return (pricing?.data || [])
    .filter((m) => !Array.isArray(m.enable_groups) || m.enable_groups.length === 0 || m.enable_groups.includes(group))
    .map((m) => {
      if (m.quota_type === 1) {
        return { name: m.model_name, perCall: Number(m.model_price) * groupRatio, vendor: m.owner_by || "" };
      }
      const input = Number(m.model_ratio) * 2 * groupRatio;
      return { name: m.model_name, input, output: input * (Number(m.completion_ratio) || 1), vendor: m.owner_by || "" };
    })
    .sort((a, b) => a.name.localeCompare(b.name));
}

export function perMillion(usd) {
  const { symbol, rate } = config.currency;
  const v = (Number(usd) || 0) * (Number(rate) || 1);
  const digits = v >= 100 ? 0 : v >= 1 ? 2 : v >= 0.01 ? 3 : 4;
  return `${symbol}${v.toLocaleString("en-US", { minimumFractionDigits: Math.min(digits, 2), maximumFractionDigits: digits })}`;
}
