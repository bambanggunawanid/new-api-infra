// Writes web/docs/search-index.json, the index the docs search box reads (docs.js).
//
//   node web/docs/make-search-index.js
//
// Run it after any change to the text of a docs page, and commit the JSON with the page.
// Nothing runs at deploy: the site is served as it is in the repository. Node.js 18 or later,
// no packages. The script reads only the files next to it; it also writes web/llms.txt, a copy
// of docs/llms.txt for tools that look for it at the root of the site.
//
// One entry per page (title and summary), per section (h2 and its text), per part of a section
// with its own id (h3) and per row with an id in a table (the error rows, so a search for
// "insufficient_user_quota" lands on its row). x is the text shown under a result; m, when
// present, is text that is searched but not shown (a row's anchor and the gateway's message).
// Code samples are left out: they repeat the same few lines on every page.
import { readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));

const ENTITIES = { amp: "&", lt: "<", gt: ">", quot: '"', apos: "'", nbsp: " ", ldquo: "“", rdquo: "”", hellip: "…" };
function decode(text) {
  return text
    .replace(/&#(\d+);/g, (_, n) => String.fromCodePoint(Number(n)))
    .replace(/&#x([0-9a-f]+);/gi, (_, n) => String.fromCodePoint(parseInt(n, 16)))
    .replace(/&([a-z]+);/gi, (all, name) => ENTITIES[name.toLowerCase()] ?? all);
}

function textOf(html) {
  return decode(html
    .replace(/<!--[\s\S]*?-->/g, " ")
    .replace(/<div class="code"[\s\S]*?<\/pre><\/div>\s*<\/div>/g, " ")
    .replace(/<pre[\s\S]*?<\/pre>/g, " ")
    .replace(/<caption[\s\S]*?<\/caption>/g, " ")
    .replace(/<br\s*\/?>/g, " ")
    .replace(/<\/(p|li|td|th|tr|h3|div)>/g, " ")
    .replace(/<[^>]+>/g, ""))
    .replace(/\s+/g, " ")
    .trim();
}

function pageFiles() {
  const files = [join(here, "index.html")];
  for (const name of readdirSync(here).sort()) {
    const file = join(here, name, "index.html");
    try { if (statSync(file).isFile()) files.push(file); } catch { /* not a page directory */ }
  }
  return files;
}

const entries = [];
for (const file of pageFiles()) {
  const html = readFileSync(file, "utf8");
  const rel = file.slice(here.length).replace(/index\.html$/, "");
  const url = `/docs${rel}`;
  const title = textOf((html.match(/<h1>([\s\S]*?)<\/h1>/) || ["", ""])[1]);
  const lede = textOf((html.match(/<p class="docs-lede">([\s\S]*?)<\/p>/) || ["", ""])[1]);
  if (!title) throw new Error(`${file}: no <h1>`);
  entries.push({ k: "page", u: url, p: title, h: title, x: lede });

  const body = (html.match(/<div class="docs-body">([\s\S]*?)<nav class="docs-pager"/) || ["", ""])[1];
  const sections = body.split(/<section class="docs-sec"[^>]*>/).slice(1);
  for (const section of sections) {
    const head = section.match(/<h2 id="([^"]+)">([\s\S]*?)<\/h2>/);
    if (!head) continue;
    const [, id, headHtml] = head;
    const rest = section.slice(section.indexOf("</h2>") + 5);
    const rowsHtml = [];
    const withoutRows = rest.replace(/<tr role="row" id="([^"]+)">([\s\S]*?)<\/tr>/g, (_, rowId, cells) => {
      rowsHtml.push([rowId, cells]);
      return " ";
    });
    // A part with its own heading and id (h3) is an entry of its own, so a search lands on it.
    // Every word of the section is indexed: nothing is cut off.
    const [own, ...parts] = withoutRows.split(/(?=<h3 id=")/);
    entries.push({ k: "section", u: `${url}#${id}`, p: title, h: textOf(headHtml), x: textOf(own) });
    for (const part of parts) {
      const sub = part.match(/^<h3 id="([^"]+)">([\s\S]*?)<\/h3>/);
      if (!sub) throw new Error(`${file}: an h3 with an id needs its heading on one element`);
      entries.push({ k: "section", u: `${url}#${sub[1]}`, p: title, h: textOf(sub[2]), x: textOf(part.slice(sub[0].length)) });
    }
    for (const [rowId, cells] of rowsHtml) {
      // The gateway's own message (err-msg) and the row's anchor are searched but not shown:
      // the snippet reads as our sentences only.
      const message = textOf((cells.match(/<span class="err-msg">([\s\S]*?)<\/span>/) || ["", ""])[1]);
      const shown = cells.replace(/<span class="err-msg">[\s\S]*?<\/span>/g, " ");
      const sit = textOf((cells.match(/<span class="err-sit">([\s\S]*?)<\/span>/) || ["", ""])[1]);
      const status = textOf((cells.match(/<td[^>]*>([\s\S]*?)<\/td>/) || ["", ""])[1]);
      const heading = sit ? `${status} ${sit}` : textOf(shown).slice(0, 80);
      entries.push({ k: "row", u: `${url}#${rowId}`, p: title, h: heading, x: textOf(shown), m: `${rowId} ${message}`.trim() });
    }
  }
}

const out = join(here, "search-index.json");
writeFileSync(out, `${JSON.stringify({ entries })}\n`);
console.log(`${out}: ${entries.length} entries from ${pageFiles().length} pages`);

// Tools look for llms.txt at the root of a site. docs/llms.txt is the one to edit; this keeps
// the copy at web/llms.txt (served as /llms.txt) the same.
const llms = join(here, "..", "llms.txt");
writeFileSync(llms, readFileSync(join(here, "llms.txt")));
console.log(`${llms}: copied from docs/llms.txt`);
