// Documentation and price list. Every page works without it: tabs are links, the search is a form. It changes tabs in
// place, shows what was found while somebody types, marks the section on the screen, and filters a price list.
(() => {
"use strict";
const one = (what, from = document) => from.querySelector(what);
const all = (what, from = document) => [...from.querySelectorAll(what)];
const by = id => document.getElementById(id);

// A language that is chosen once is chosen in every block, and on the next page.
const parts = id => id.split("-");
const fit = (id, wanted) => {
  if (id === wanted) return 3;
  const [language, kit] = parts(id), [own, ownKit] = parts(wanted);
  return language === own ? 2 : kit && kit === ownKit ? 1 : 0;
};
const choose = (bar, wanted) => {
  const tabs = all("[data-lang]", bar);
  const best = Math.max(...tabs.map(tab => fit(tab.dataset.lang, wanted)));
  if (!best) return;
  const at = tabs.findIndex(tab => fit(tab.dataset.lang, wanted) === best);
  tabs.forEach((tab, n) => { if (n === at) tab.setAttribute("aria-current", "true"); else tab.removeAttribute("aria-current"); });
  all(".sample-text", bar.closest(".sample")).forEach((text, n) => { text.hidden = n !== at; });
};
document.addEventListener("click", e => {
  const tab = e.target.closest("[data-lang]");
  if (!tab || e.ctrlKey || e.metaKey || e.shiftKey) return;
  e.preventDefault();
  const before = tab.getBoundingClientRect().top;
  for (const bar of all(".sample .code-bar")) choose(bar, tab.dataset.lang);
  // Blocks above may have become longer or shorter: the pressed one stays where it is.
  window.scrollBy(0, tab.getBoundingClientRect().top - before);
  const secure = location.protocol === "https:" ? "; Secure" : "";
  document.cookie = "docs_lang=" + tab.dataset.lang + "; Path=/; Max-Age=31536000; SameSite=Lax" + secure;
});

// What was found, below the field, while somebody types.
const field = one("[data-search]");
if (field) {
  const box = document.createElement("div");
  box.className = "found-now";
  box.hidden = true;
  field.form.append(box);
  let timer, at = -1;
  const rows = () => all("a", box);
  const mark = n => {
    const list = rows();
    if (!list.length) return;
    at = Math.max(0, Math.min(list.length - 1, n));
    list.forEach((row, k) => row.classList.toggle("is-first", k === at));
    list[at].scrollIntoView({ block: "nearest" });
  };
  const close = () => { box.hidden = true; at = -1; };
  const look = () => {
    const asked = field.value.trim();
    if (!asked) return close();
    const ask = new XMLHttpRequest();
    ask.open("GET", "/docs/search?list=1&q=" + encodeURIComponent(asked));
    ask.responseType = "document";
    ask.onload = () => {
      const found = ask.status === 200 && ask.response && ask.response.getElementById("docs-found");
      if (!found || field.value.trim() !== asked) return;
      box.replaceChildren(...found.childNodes);
      box.hidden = false;
      mark(0);
      if (by("said")) by("said").textContent = one("p", box).textContent;
    };
    ask.send();
  };
  field.addEventListener("input", () => { clearTimeout(timer); at = -1; timer = setTimeout(look, 120); });
  field.addEventListener("keydown", e => {
    const step = { ArrowDown: 1, ArrowUp: -1 }[e.key];
    if (e.key === "Escape" && !box.hidden) { e.preventDefault(); close(); }
    if (box.hidden) return;
    if (step) { e.preventDefault(); mark(at + step); }
    // Until the answer for these letters is there nothing is marked, and Enter sends the form.
    if (e.key === "Enter" && at >= 0) { e.preventDefault(); rows()[at].click(); close(); }
  });
  document.addEventListener("click", e => { if (!field.form.contains(e.target) || e.target.closest(".found-now a")) close(); });
  document.addEventListener("keydown", e => {
    if (e.key !== "/" || e.ctrlKey || e.metaKey || e.altKey || e.target.closest("input,textarea,select")) return;
    e.preventDefault();
    field.focus();
  });
}

// The section that is being read.
const here = all(".docs-here a");
if (here.length && window.IntersectionObserver) {
  const heads = here.map(link => by(decodeURIComponent(link.hash.slice(1))));
  const show = () => {
    let now = 0;
    heads.forEach((head, n) => { if (head && head.getBoundingClientRect().top < 140) now = n; });
    if (window.innerHeight + window.scrollY >= document.body.scrollHeight - 4) now = here.length - 1;
    here.forEach((link, n) => { if (n === now) link.setAttribute("aria-current", "true"); else link.removeAttribute("aria-current"); });
  };
  let waits = false;
  addEventListener("scroll", () => {
    if (waits) return;
    waits = true;
    requestAnimationFrame(() => { waits = false; show(); });
  }, { passive: true });
  show();
}

// Rows of a price list that have every word. A long list begins short: its other rows wait until somebody types.
for (const filter of all("[data-filter]")) {
  const list = one(filter.dataset.filter), none = by(list.id + "-none");
  filter.addEventListener("input", () => {
    const words = filter.value.toLowerCase().split(/\s+/).filter(Boolean);
    let left = 0;
    for (const row of all("tr", list)) {
      row.hidden = words.length ? !words.every(word => row.dataset.words.toLowerCase().includes(word)) : "waits" in row.dataset;
      if (!row.hidden) left++;
    }
    none.hidden = left > 0;
  });
}
})();
