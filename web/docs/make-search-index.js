// Writes web/docs/search-index.json, the index the docs search box reads (docs.js).
//
//   node web/docs/make-search-index.js
//
// Run it after any change to the text of a docs page, and commit the JSON with the page.
// Nothing runs at deploy: the site is served as it is in the repository. Node.js 18 or later,
// no packages. The script reads only the files next to it.
//
// One entry per page (title and summary), per section (h2 and its text) and per row with an id
// in a table (the error rows, so a search for "insufficient_user_quota" lands on its row).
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
    entries.push({ k: "section", u: `${url}#${id}`, p: title, h: textOf(headHtml), x: textOf(withoutRows).slice(0, 600) });
    for (const [rowId, cells] of rowsHtml) {
      const sit = textOf((cells.match(/<span class="err-sit">([\s\S]*?)<\/span><span class="err-msg">/) || ["", ""])[1]);
      const status = textOf((cells.match(/<td[^>]*>([\s\S]*?)<\/td>/) || ["", ""])[1]);
      const heading = sit ? `${status} ${sit}` : textOf(cells).slice(0, 80);
      entries.push({ k: "row", u: `${url}#${rowId}`, p: title, h: heading, x: `${rowId} ${textOf(cells)}`.slice(0, 400) });
    }
  }
}

const out = join(here, "search-index.json");
writeFileSync(out, `${JSON.stringify({ entries })}\n`);
console.log(`${out}: ${entries.length} entries from ${pageFiles().length} pages`);
