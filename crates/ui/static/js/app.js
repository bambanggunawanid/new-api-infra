// The one script of the pages. Every page works without it: forms, links and dialogs exist as pages. It adds live updates,
// copying, the find window, keys for lists, and a question to the floor. HTML from the server passes one policy.
(() => {
"use strict";
const body = document.body;
const one = (what, from = document) => from.querySelector(what);
const all = (what, from = document) => [...from.querySelectorAll(what)];
const by = id => document.getElementById(id);
const rules = window.trustedTypes?.createPolicy("blance", { createHTML: html => html });
const safe = html => rules ? rules.createHTML(html) : html;
const say = words => { if (by("said")) by("said").textContent = words; };
const space = "\u00a0";

const swap = (old, fresh) => old && fresh && old.replaceWith(fresh);

// Runs `act` for an event inside anything that matches `what`, also when it came to the page later.
const on = (event, what, act) => document.addEventListener(event, e => {
  const found = e.target.closest?.(what);
  if (found) act(found, e);
});
const later = (wait, act) => { let timer; return (...with_) => { clearTimeout(timer); timer = setTimeout(act, wait, ...with_); }; };

// Fetches a page of ours as a document. A session that has ended leads to the sign-in page: follow it.
const load = (address, then) => {
  const ask = new XMLHttpRequest();
  ask.open("GET", address);
  ask.responseType = "document";
  ask.onload = () => {
    const same = new URL(ask.responseURL).pathname === new URL(address, location).pathname;
    // Something that is gone, such as a deleted key, must not go on standing there.
    if (!same || ask.status === 404) location.reload();
    else if (ask.status < 400 && ask.response) then(ask.response);
  };
  ask.send();
};

// What needs the script appears, what replaces it goes away.
const start = part => {
  for (const button of all("[data-copy],[data-show],[data-print]", part)) button.hidden = false;
  for (const button of all("[data-hide]", part)) button.hidden = true;
  for (const floor of all("[data-floor]", part)) floor.tabIndex = 0;
  for (const late of all("[data-after]", part)) setTimeout(() => { late.hidden = false; late.previousElementSibling.remove(); }, late.dataset.after);
  if (part.dataset?.goneAfter) setTimeout(() => part.remove(), part.dataset.goneAfter);
};

// The word of a state is read aloud when it changes; the seconds that count beside it are not.
const word = part => (one("b", part) || part).textContent;

// The patterns of tiles that this page does not have yet. Each stands here once, however often a page is fetched.
const patterns = from => {
  const home = one(".tile-defs defs") || body;
  for (const part of all(".tile-defs defs > *", from)) if (!by(part.id)) home.append(part);
};

// A live message: parts with an id replace the part with that id, others go to the top of the list they name.
const put = html => {
  const box = document.createElement("template");
  box.innerHTML = safe(html);
  patterns(box.content);
  for (const part of [...box.content.children]) {
    const { once, into } = part.dataset;
    const old = by(part.id), list = by(into);
    if (once) continue;
    if (old) {
      if (part.id === "status" && word(old) !== word(part)) say(part.textContent);
      old.replaceWith(part);
    } else if (list) {
      part.classList.add("is-new");
      list.prepend(part);
      for (const row of [...list.children].slice(list.dataset.rows || 50)) row.remove();
    }
    start(part);
  }
};

// Something in a form that differs from how the page came: a chosen amount, a word, an open menu.
const begun = field => field.type === "radio" || field.type === "checkbox" ? field.checked !== field.defaultChecked
  : field.options ? field.value !== ([...field.options].find(o => o.defaultSelected) || field.options[0] || field).value
  : field.type !== "hidden" && field.value !== undefined && field.value !== field.defaultValue;

// The page again, with everything that changed. What somebody has begun is never taken away: then a line says that there is
// something new, and the person decides. Otherwise the focus and what was opened are as before.
const renew = later(400, now => load(location.href, page => {
  // A part that keeps itself, such as a conversation, stays whatever happens elsewhere. What exists only in this answer
  // stays as long as the new page still has what it names.
  const only = one("main [data-holds]"), keeps = !!one("main [data-keep]") || !!only && !!one(only.dataset.holds, page);
  const waits = keeps || !now && all("main form :is(input,select,textarea)").some(begun);
  const places = [".top .places", ".top .credit", ".credit-line", ".side .places"];
  if (!waits) { places.push("main"); by("newer")?.remove(); }
  const at = document.activeElement, link = at?.closest("main") && at.getAttribute("href");
  const same = at && (at.id ? "#" + CSS.escape(at.id) : link && 'main a[href="' + CSS.escape(link) + '"]');
  const open = all("main details").map(part => part.open);
  for (const what of places) swap(one(what), one(what, page));
  patterns(page);
  start(body);
  if (waits) {
    if (keeps || by("newer")) return;
    one("main").insertAdjacentHTML("beforebegin", safe(
      '<p id="newer" class="flash">Something changed while you were choosing.<button class="link" data-newer>Show it</button></p>'));
    return say("Something changed while you were choosing.");
  }
  all("main details").forEach((part, n) => { if (open[n]) part.open = true; });
  if (same && one(same)) one(same).focus({ preventScroll: true });
}));
on("click", "[data-newer]", () => renew(true));

// A part that follows the requests of one key has its own address: it is fetched again when a request begins or ends.
const follow = later(300, () => {
  const part = one("[data-follow]");
  if (part) load(part.dataset.follow, page => {
    const fresh = page.getElementById(part.id);
    if (!fresh || fresh.textContent === part.textContent) return;
    part.replaceWith(fresh);
    patterns(page);
    say(one("h2", fresh).textContent);
  });
});

const live = body.dataset.live;
if (live && window.EventSource) {
  const state = by("live-state");
  let source, last, began, paused = false;
  const hear = (names, act) => names.split(" ").forEach(name => source.addEventListener(name, message => {
    last = Date.now();
    if (paused) { paused = false; state.textContent = ""; renew(); }
    act(message.data);
  }));
  const open = () => {
    source = new EventSource(live);
    began = Date.now();
    last = last || began;
    hear("beat", () => {});
    hear("status admitted first_byte progress settled refused balance", html => { put(html); follow(); });
    hear("key_state key_deleted payment_state resync", words => { say(words); renew(); });
  };
  open();
  // A page that was left lies in the memory of the browser for the button Back. Its stream would count as one of ours.
  addEventListener("pagehide", () => source.close());
  addEventListener("pageshow", e => { if (e.persisted) { open(); renew(); } });
  setInterval(() => {
    // A lost connection comes back by itself. After a refusal, or while a server starts, the browser gives up.
    if (source.readyState === 2 && Date.now() - began > 15000) open();
    if (paused || Date.now() - last < 30000) return;
    paused = true;
    state.textContent = "Live updates paused at " + new Date(last).toTimeString().slice(0, 5) + ".";
  }, 5000);
}

// A form is sent once. The second click of a double click would only show its answer in place of the first one.
document.addEventListener("submit", e => {
  const form = e.target;
  if (e.defaultPrevented || form.getAttribute("method") !== "post") return;
  if (form.dataset.sent) return e.preventDefault();
  form.dataset.sent = "yes";
  setTimeout(() => { delete form.dataset.sent; }, 8000);
});
addEventListener("pageshow", () => { for (const form of all("[data-sent]")) delete form.dataset.sent; });

// Times that pass: counted from the clock of the server.
const over = new Set();
const ahead = Date.parse(body.dataset.now) - Date.now();
const lasts = s => {
  const pair = (a, b, c, d) => (a | 0) + space + b + (c | 0 ? space + (c | 0) + space + d : "");
  return s < 1 ? "<\u00a01\u00a0s" : s < 60 ? pair(s, "s") : s < 3600 ? pair(s / 60, "min", s % 60, "s") : pair(s / 3600, "h", s % 3600 / 60, "min");
};
setInterval(() => {
  const now = Date.now() + ahead;
  for (const time of all("[data-until]")) {
    const left = Math.floor((Date.parse(time.dataset.until) - now) / 1000);
    time.textContent = lasts(left < 300 ? left : left - left % 60);
    if (left < 0 && !over.has(time.dataset.until)) { over.add(time.dataset.until); renew(); }
  }
  for (const time of all("[data-ago]")) {
    const past = Math.floor((now - Date.parse(time.dataset.ago)) / 1000);
    if (past < 3600) time.textContent = past < 1 ? "just now" : lasts(past < 60 ? past : past - past % 60) + space + "ago";
  }
}, 1000);

on("click", "[data-copy]", async button => {
  const from = button.dataset.copy;
  button.dataset.words = button.dataset.words || button.textContent;
  try { await navigator.clipboard.writeText(from[0] === "#" ? one(from).textContent : from); 
    button.textContent = "Copied";
  } catch { button.textContent = "Copy failed"; }
  say(button.textContent);
  setTimeout(() => { button.textContent = button.dataset.words; }, 1600);
});
on("click", "[data-print]", () => print());
on("click", "[data-show]", button => {
  const field = by(button.dataset.show), hide = field.type === "text";
  field.type = hide ? "password" : "text";
  button.textContent = hide ? "Show" : "Hide";
});
// A menu sends its form when a pointer chose. With the keyboard people walk through it, and "Show" sends it.
on("pointerdown", "[data-submit]", field => { field.dataset.pointed = "yes"; });
on("keydown", "[data-submit]", field => { delete field.dataset.pointed; });
on("change", "[data-submit]", field => { if (field.dataset.pointed) field.form.requestSubmit(); });
on("change", "[name=theme]", choice => {
  document.documentElement.dataset.theme = choice.value;
  fetch(choice.form.action, { method: "POST", body: new URLSearchParams(new FormData(choice.form)) });
});

// Amounts get their dots while they are typed; the words that name the amount follow.
const dots = digits => digits.replace(/\B(?=(\d{3})+$)/g, ".");
const preview = later(350, (at, digits) => load(at + (at.includes("?") ? "" : "?amount=") + digits, page => {
  patterns(page);
  for (const id of ["own-picture", "own-promise"]) swap(by(id), page.getElementById(id));
}));
// "100.000,00" is a hundred thousand: decimals stay as they are written, and the server drops them. "150 ribu" and "-5" are
// left alone, because the server asks what they mean. Whoever takes a digit from 1.500 has 1.50, which are no decimals.
const whole = (field, how = "") => {
  const text = field.value.replace(/^\s*(rp\.?|idr)|\s/gi, "");
  if (/[^\d.,]/.test(text)) return "";
  const cents = how.startsWith("delete") && !field.dataset.cents ? "" : (text.match(/[.,]\d{0,2}$/) || [""])[0];
  const digits = text.slice(0, text.length - cents.length).replace(/\D/g, "").replace(/^0+/, "").slice(0, 15);
  const behind = field.value.slice(field.selectionStart).replace(/\D/g, "").length;
  field.dataset.cents = cents;
  field.value = dots(digits) + cents;
  let at = field.value.length;
  for (let n = behind; n && at; ) if (/\d/.test(field.value[--at])) n--;
  field.setSelectionRange(at, at);
  return digits;
};
on("input", "[data-amount]", (field, e) => {
  const digits = whole(field, e.inputType);
  if (field.dataset.own === undefined) return;
  const form = field.form, amount = Number(digits), { least = 1, most = Infinity } = field.dataset, fits = amount >= least && amount <= most;
  one(".pick-5", form).checked = true;
  // Nothing is promised for an amount that cannot be paid.
  form.classList.toggle("is-open-amount", !fits);
  by("own-error")?.remove();
  field.removeAttribute("aria-invalid");
  for (const words of all("[data-own-words]", form)) {
    words.textContent = fits ? "Rp" + space + dots(String(Math.round((words.dataset.plus || 0) / 1e6) + amount)) : field.dataset.most ? "" : "this amount";
  }
  if (field.dataset.preview && digits) preview(field.dataset.preview, digits);
});
// Tab passes the field without choosing it. A typed amount counts no more when another one is chosen.
on("click", "[data-own]", field => { one(".pick-5", field.form).checked = true; });
on("change", "[name=amount]", choice => { const own = one("[data-own]", choice.form); if (own && choice.value !== "own") own.value = ""; });
// The sentence about a new key says whether it ends.
on("input", "[name=expires]", field => { if (by("ends")) by("ends").hidden = !field.value; });

// One window for finding and for questions. Its content is a page of ours; styles come with it.
const pane = document.createElement("dialog");
const show = (address, what) => load(address, page => {
  for (const style of all("link[rel=stylesheet]", page)) if (!one('link[href="' + style.getAttribute("href") + '"]')) document.head.append(style);
  pane.replaceChildren(...all(what, page));
  patterns(page);
  pane.setAttribute("aria-label", page.title.split(" \u00b7 ")[0]);
  if (!pane.isConnected) body.append(pane);
  if (!pane.open) pane.showModal();
  start(pane);
  mark(0);
});
const mark = step => {
  const rows = all("#found a", pane), at = rows.findIndex(row => row.classList.contains("is-first"));
  rows[at]?.classList.remove("is-first");
  const row = rows[Math.max(0, Math.min(rows.length - 1, at + step))];
  if (row) { row.classList.add("is-first"); row.scrollIntoView({ block: "nearest" }); }
};
const find = () => { if (one("[data-find]")) show(one("[data-find]").href, ".find-form, #found"); };
on("click", "[data-find]", (link, e) => { e.preventDefault(); find(); });
on("click", "[data-dialog]", (link, e) => {
  e.preventDefault();
  show(link.href, ".question");
  // The page may have come again meanwhile: then the new link takes the focus back.
  pane.onclose = () => link.isConnected || one('main a[href="' + link.getAttribute("href") + '"]')?.focus();
});
on("click", "dialog", (box, e) => { if (e.target === pane || e.target.closest("[data-close]")) { e.preventDefault(); pane.close(); } });
// Until the answer for these letters is there, nothing is marked, and Enter sends the form instead of opening an old line.
const look = later(120, form => {
  const asked = form.q.value;
  load(form.action + "?q=" + encodeURIComponent(asked), page => {
    if (form.q.value !== asked) return;
    swap(by("found"), page.getElementById("found"));
    patterns(page);
    mark(0);
  });
});
on("input", "dialog .find-form", form => {
  for (const row of all("#found .is-first", pane)) row.classList.remove("is-first");
  look(form);
});

document.addEventListener("keydown", e => {
  if (e.ctrlKey || e.metaKey || e.altKey) return;
  const step = { ArrowDown: 1, ArrowUp: -1 }[e.key], first = one("#found .is-first", pane);
  if (pane.open) {
    if (step && first) { e.preventDefault(); mark(step); }
    if (e.key === "Enter" && first && e.target.name === "q") { e.preventDefault(); first.click(); }
    return;
  }
  if (e.target.closest("input,textarea,select") || body.dataset.keys === "off") return;
  if (e.key === "/") { e.preventDefault(); find(); }
  const way = { j: 1, k: -1 }[e.key];
  if (way) {
    const rows = all("[data-row]");
    const row = rows[Math.max(0, Math.min(rows.length - 1, rows.indexOf(document.activeElement) + way))];
    row?.focus();
  }
});

// The floor answers what a day or a key spent. It is one stop for the Tab key; arrows go from day to day.
let plain;
// The numbers come as a table, and only when somebody asks for them.
const table = then => {
  const link = one("[data-table]"), place = by("table");
  if (one("table", place)) return then(link, place);
  if (place.dataset.asked) return;
  place.dataset.asked = "yes";
  load(link.href.split("#")[0], page => {
    place.replaceChildren(...page.getElementById("table").childNodes);
    then(link, place);
  });
};
on("click", "[data-table]", (link, e) => {
  e.preventDefault();
  table((_, place) => { place.hidden = !place.hidden; link.textContent = place.hidden ? "Show as table" : "Hide the table"; });
});
let day = -1;
let wanted;
const ask = (name, value) => {
  wanted = value;
  const floor = one("[data-floor] .tile-floor"), says = by("floor-says");
  if (!floor || !says) return;
  if (plain?.[0] !== says) plain = [says, [...says.childNodes]];
  floor.classList.toggle("is-asked", !!value);
  for (const path of all("path[data-day]", floor)) path.classList.toggle("is-on", path.dataset[name] === value);
  if (name === "day" && value && !one("tr[data-day]")) return table(() => { if (wanted === value) ask(name, value); });
  const rows = all("tr[data-day]").filter(row => row.dataset.day === value), cell = (row, n) => row.cells[n].textContent;
  if (rows[0]) says.textContent = cell(rows[0], 0) + ": " + rows.map(row => cell(row, 1) + " " + cell(row, 2)).join(", ") + ".";
  else says.replaceChildren(...plain[1]);
};
on("pointerover", "[data-floor] path[data-day]", path => ask("day", path.dataset.day));
on("pointerover", ".legend-keys [data-key]", entry => ask("key", entry.dataset.key));
on("pointerout", "[data-floor], .legend-keys", () => ask());
on("focusout", "[data-floor]", () => { day = -1; ask(); });
on("keydown", "[data-floor]", (floor, e) => {
  const way = { ArrowRight: 1, ArrowLeft: -1 }[e.key];
  const days = [...new Set(all("path[data-day]", floor).map(path => path.dataset.day))];
  if (!way || !days[0]) return;
  e.preventDefault();
  day = Math.max(0, Math.min(days.length - 1, day < 0 && way < 0 ? days.length - 1 : day + way));
  ask("day", days[day]);
});

start(document);
})();
