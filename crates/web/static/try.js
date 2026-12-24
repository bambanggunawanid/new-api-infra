// The page "Try": sends a message, shows the answer while it is written, and asks the server afterwards what it cost. The
// conversation is kept in this window and nowhere else. Text of a model only ever becomes text, never HTML.
(() => {
"use strict";
const by = id => document.getElementById(id);
const form = by("try"), talk = by("talk"), ask = by("ask"), send = by("send"), empty = by("try-empty");
if (!form || !talk) return;
form.hidden = false;
// The button stops an answer too, and then the field is empty.
form.noValidate = true;
const say = words => { if (by("said")) by("said").textContent = words; };
const make = (tag, name, ...inside) => {
  const part = document.createElement(tag);
  if (name) part.className = name;
  part.append(...inside);
  return part;
};

// What both sides said, as it is sent again with every message; the answer that is being written; and the requests of this
// conversation, whose costs the server adds up.
let said = [], now = null, asked = [];

// A page of ours as a document: the server writes amounts and states, so they look as everywhere else.
const load = (address, then) => {
  const wish = new XMLHttpRequest();
  wish.open("GET", address);
  wish.responseType = "document";
  wish.onload = () => { if (wish.status < 400 && wish.response) then(wish.response); };
  wish.send();
};
const swap = (id, page) => {
  const fresh = page.getElementById(id);
  if (!by(id) || !fresh) return;
  by(id).replaceWith(fresh);
  // The patterns of its tiles, which this page may not have yet.
  document.body.append(...page.querySelectorAll(".tile-defs"));
};

// `code` and **strong** words. Everything else stays as the model wrote it.
const inline = (into, text) => {
  text.split(/(`[^`\n]+`|\*\*[^*\n]+\*\*)/).forEach((part, n) => {
    into.append(n % 2 === 0 ? part : part[0] === "`" ? make("code", "", part.slice(1, -1)) : make("b", "", part.slice(2, -2)));
  });
  return into;
};
// What a line is: a heading, a point of a list, a row of a table, or words.
const POINT = /^(\s*)([-*+]|\d{1,9}[.)])\s+/;
const kind = line => !line.trim() ? "" : /^#{1,6}\s/.test(line) ? "head" : POINT.test(line) ? /^\s*\d/.test(line) ? "ol" : "ul"
  : /^\s*\|/.test(line) ? "table" : "words";
const lines = text => {
  const parts = [];
  let last = "";
  for (const line of text.split("\n")) {
    const is = kind(line), old = parts[parts.length - 1];
    if (is === "head") parts.push(make("p", "talk-head", inline(make("b"), line.replace(/^#+\s+/, ""))));
    else if (is === "ul" || is === "ol") {
      const [mark, deep, sign] = POINT.exec(line), point = inline(make("li", deep.length > 1 ? "is-deep" : ""), line.slice(mark.length));
      if (last === "list" && (deep.length > 1 || old.tagName === is.toUpperCase())) old.append(point);
      else {
        const list = make(is, "", point);
        if (is === "ol") list.start = parseInt(sign, 10);
        parts.push(list);
      }
    }
    // A line that is moved in belongs to the point above it.
    else if (is === "words" && last === "list" && /^\s{2,}/.test(line)) { inline(old.lastElementChild, "\n" + line.trim()); continue; }
    else if (is === "table") { if (last === "table") old.append("\n" + line.trim()); else parts.push(make("pre", "", line.trim())); }
    else if (is === "words") { if (last === "words") inline(old, "\n" + line); else parts.push(inline(make("p"), line)); }
    last = is === "ul" || is === "ol" ? "list" : is;
  }
  return parts;
};
const show = (place, text) => {
  const parts = [];
  text.split(/^```[^\n]*$\n?/m).forEach((part, n) => {
    if (n % 2) parts.push(make("pre", "", part.replace(/\n$/, ""))); else parts.push(...lines(part));
  });
  place.replaceChildren(...parts);
};

const row = (name, who, text) => {
  const place = make("div", "talk-text"), item = make("li", name, make("p", "talk-who", who), place);
  show(place, text);
  if (empty) empty.remove();
  talk.append(item);
  return item;
};
const bill = (item, ...inside) => {
  const line = make("p", "talk-cost", ...inside), old = item.querySelector(".talk-cost");
  if (old) old.replaceWith(line); else item.append(line);
};
const follows = () => innerHeight + scrollY > document.documentElement.scrollHeight - 160;
const down = () => scrollTo({ top: document.documentElement.scrollHeight - innerHeight });

// What it cost stands in the database a moment after the last word.
const costs = id => form.dataset.page + "?" + new URLSearchParams({ request: id, before: asked.filter(old => old !== id).join(".") });
const settle = (item, id, tries = 12) => load(costs(id), page => {
  const line = page.querySelector("#talk .talk-cost"), running = page.querySelector("#talk [aria-busy]");
  if (!item.isConnected || !line) return;
  if (running && tries) return void setTimeout(settle, 400, item, id, tries - 1);
  const again = item.querySelector("[data-again]");
  if (!again && line.querySelector("[data-again]")) line.querySelector("[data-again]").remove();
  item.querySelector(".talk-cost").replaceWith(line);
  swap("payer", page);
  if (item === talk.lastElementChild) say(line.textContent.replace(/\s+/g, " ").trim());
});

// What helps against a refusal, before the same message is sent again.
const repair = code => {
  const key = by("payer").dataset.key;
  const [words, href] = code === "credit_balance_exhausted" || code === "input_larger_than_reserved" ? ["Add credit", "/app/money"]
    : code === "api_key_spend_limit_exceeded" && key ? ["Raise its cap", key + "/raise"]
    : ["key_paused", "key_expired"].includes(code) && key ? ["Open the key", key] : [];
  if (!words) return [];
  const link = make("a", "", words);
  link.href = href;
  return [link, " "];
};
const fault = (item, words, code) => {
  const again = make("button", "link", "Send it again"), name = by("payer").dataset.name;
  again.type = "button";
  again.dataset.again = "";
  if (name) words = words.replace(/^This key\b/, "The key " + name);
  bill(item, make("span", "state is-stop", words), " ", ...repair(code), again);
  say(words);
};

// Sentences for answers that have none of their own.
const sentence = status => status === 403 ? "This page is out of date. Load it again."
  : status === 413 ? "The conversation has become too long. Clear it and begin again."
  : status === 429 ? "Too many messages in a short time. Wait a minute."
  : "Something went wrong on our side. Nothing was charged.";

// Reads server-sent events: one JSON text in each.
const read = async (body, take) => {
  const reader = body.pipeThrough(new TextDecoderStream()).getReader();
  let rest = "";
  for (;;) {
    const { value, done } = await reader.read();
    rest += (value || "") + (done ? "\n\n" : "");
    const events = rest.replace(/\r\n/g, "\n").split("\n\n");
    rest = events.pop();
    for (const event of events) {
      const data = event.split("\n").filter(line => line.startsWith("data:")).map(line => line.slice(5).trim()).join("\n");
      if (data && data !== "[DONE]") take(JSON.parse(data));
    }
    if (done) return;
  }
};

const answer = async () => {
  const mine = now = { stop: new AbortController(), text: "", id: "", over: false };
  const model = by("model").value, item = row("is-model", model, ""), place = item.querySelector(".talk-text");
  item.setAttribute("aria-busy", "true");
  bill(item, make("span", "quiet", "Waiting for the first token"));
  send.textContent = "Stop";
  say(model + " is writing.");
  down();
  let drawn = false, wrong = "", code = "";
  const draw = () => {
    drawn = false;
    const stay = follows();
    show(place, mine.text);
    if (stay) down();
  };
  const take = event => {
    if (event.error) { wrong = event.error.message || sentence(500); code = event.error.code; }
    const piece = event.choices && event.choices[0] && event.choices[0].delta && event.choices[0].delta.content;
    if (!piece) return;
    if (!mine.text) bill(item, make("span", "quiet", "Writing"));
    mine.text += piece;
    if (!drawn) { drawn = true; requestAnimationFrame(draw); }
  };
  try {
    const got = await fetch(form.action, {
      method: "POST",
      headers: { "content-type": "application/json", "x-csrf-token": form.elements._csrf.value },
      body: JSON.stringify({ model, limit: by("limit").value, system: by("system").value, talk: said }),
      signal: mine.stop.signal,
    });
    // The session has ended: the sign-in page came instead.
    if (got.redirected) return location.reload();
    mine.id = got.headers.get("request-id") || "";
    if (got.ok) await read(got.body, take);
    else {
      const error = await got.json().then(told => told.error, () => null) || {};
      wrong = error.message || sentence(got.status);
      code = error.code;
    }
  } catch (error) {
    if (!mine.stop.signal.aborted) wrong = "The connection broke. What was written until then is charged.";
  }
  if (mine.over) return;
  now = null;
  send.textContent = "Send";
  item.removeAttribute("aria-busy");
  draw();
  if (mine.text) said.push({ role: "assistant", text: mine.text });
  if (mine.stop.signal.aborted && !mine.text) {
    // Nothing came yet: the message goes back into the field.
    const own = said.pop();
    item.previousElementSibling.remove();
    item.remove();
    if (!ask.value) ask.value = own.text;
    say("Stopped.");
  } else if (wrong) fault(item, wrong, code);
  else bill(item, make("span", "quiet", mine.stop.signal.aborted ? "Stopped." : "Done."));
  if (mine.id && mine.text) {
    asked = [...asked, mine.id].slice(-60);
    settle(item, mine.id);
  } else if (wrong) load(costs(""), page => swap("payer", page));
};

const begin = () => {
  const text = ask.value.trim();
  if (!text || now) return;
  // A message that was never answered is not sent along with the next one.
  if (said.length && said[said.length - 1].role === "user") said.pop();
  for (const old of talk.querySelectorAll("[data-again]")) old.remove();
  said.push({ role: "user", text });
  row("is-you", "You", text);
  ask.value = "";
  answer();
};

form.addEventListener("submit", event => {
  event.preventDefault();
  if (now) now.stop.abort(); else begin();
});
ask.addEventListener("keydown", event => {
  if (event.key !== "Enter" || event.shiftKey || event.isComposing) return;
  event.preventDefault();
  begin();
});
talk.addEventListener("click", event => {
  if (!event.target.closest("[data-again]") || now) return;
  // What had come of the answer goes with it.
  if (said.length && said[said.length - 1].role === "assistant") said.pop();
  event.target.closest("li").remove();
  answer();
});
by("clear").addEventListener("click", () => {
  if (now) { now.over = true; now.stop.abort(); now = null; send.textContent = "Send"; }
  said = asked = [];
  talk.replaceChildren(...(empty ? [empty] : []));
  load(costs(""), page => swap("payer", page));
  say("The conversation is cleared.");
  ask.focus();
});

// The address keeps the model and the limit, and the server says what they can cost.
const choose = () => {
  const address = form.dataset.page + "?" + new URLSearchParams({ model: by("model").value, limit: by("limit").value });
  history.replaceState(null, "", address);
  load(address, page => { swap("limit-hint", page); swap("try-title", page); if (page.getElementById("limit")) by("limit").value = page.getElementById("limit").value; });
};
by("model").addEventListener("change", choose);
by("limit").addEventListener("change", choose);
talk.addEventListener("click", event => {
  const example = event.target.closest("[data-ask]");
  if (!example) return;
  ask.value = example.textContent;
  ask.focus();
});
// On a phone the message comes first, and the rest is there when somebody looks for it.
if (innerWidth < 900) document.querySelector(".try-more").open = false;
ask.focus({ preventScroll: true });
})();
