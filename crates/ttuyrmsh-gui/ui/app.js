// ttuyrmsh-gui spike: the page draws, Rust keeps the data. Messages come in
// pages from the disk cache; message HTML arrives already sanitized.
"use strict";

const invoke = window.__TAURI__.core.invoke;
const $ = (id) => document.getElementById(id);
const PAGE = 40;
// started by the benchmark (it opens a chat): report when things show
const BENCH = location.hash !== "";
// a session and the network (not the benchmark's offline mode)
const LIVE = !!window.__TTUYRMSH_LIVE__;

let chats = [];
let current = null;   // chat row
let msgs = [];        // rows of the open chat, oldest first
let loading = false;
let reported = new Set();

// ---- helpers ---------------------------------------------------------------

function el(tag, cls, text) {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text != null) e.textContent = text;
  return e;
}

function icon(name) {
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("class", "ico");
  const use = document.createElementNS(ns, "use");
  use.setAttribute("href", "icons.svg#" + name);
  svg.appendChild(use);
  return svg;
}

const COLORS = [
  ["#fde7e9", "#a4262c"], ["#e8ebfa", "#4f52b2"], ["#dff6dd", "#0b6a0b"], ["#fff4ce", "#8a5e00"],
  ["#e0f2f7", "#036c70"], ["#f4e7f6", "#7c3b8a"], ["#fbe9df", "#a43d0d"], ["#e6f2fb", "#0f548c"],
];

function hash(s) {
  let h = 0;
  for (let i = 0; i < s.length; i++) h = (h * 31 + s.charCodeAt(i)) | 0;
  return Math.abs(h);
}

function initials(name) {
  const words = name.replace(/\(.*?\)/g, "").trim().split(/\s+/).filter(Boolean);
  if (!words.length) return "?";
  const a = words[0][0], b = words.length > 1 ? words[words.length - 1][0] : "";
  return (a + b).toUpperCase();
}

function avatar(name, kind) {
  const a = el("div", "avatar");
  const [bg, fg] = COLORS[hash(name) % COLORS.length];
  a.style.background = bg;
  a.style.color = fg;
  if (kind === "group") a.appendChild(icon("users-three"));
  else if (kind === "meeting") a.appendChild(icon("calendar-blank"));
  else if (kind === "notes") a.appendChild(icon("note-pencil"));
  else a.textContent = initials(name);
  return a;
}

const sameDay = (a, b) => a.toDateString() === b.toDateString();

function listTime(ms) {
  if (!ms) return "";
  const d = new Date(ms), now = new Date();
  if (sameDay(d, now)) return d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  if (now - d < 6 * 864e5) return d.toLocaleDateString([], { weekday: "short" });
  return d.toLocaleDateString([], { day: "2-digit", month: "2-digit" });
}

function dayLabel(d) {
  const now = new Date();
  if (sameDay(d, now)) return "Today";
  if (sameDay(d, new Date(now - 864e5))) return "Yesterday";
  return d.toLocaleDateString([], { weekday: "long", day: "numeric", month: "long", year: d.getFullYear() === now.getFullYear() ? undefined : "numeric" });
}

function report(what) {
  if (reported.has(what)) return;
  reported.add(what);
  // after the frame that shows it is painted
  requestAnimationFrame(() => setTimeout(() => invoke("ready", { what, at: Date.now() }), 0));
}

// ---- chat list ---------------------------------------------------------------

function drawChats() {
  const q = $("search").value.trim().toLowerCase();
  const ul = $("chats");
  const frag = document.createDocumentFragment();
  for (const c of chats) {
    if (q && !c.title.toLowerCase().includes(q)) continue;
    const li = el("li", "chat" + (c.unread ? " unread" : "") + (current && current.id === c.id ? " on" : ""));
    li.setAttribute("role", "option");
    li.dataset.id = c.id;
    li.append(avatar(c.title, c.kind), el("span", "name", c.title), el("span", "when", listTime(c.ms)), el("span", "prev", c.preview));
    frag.appendChild(li);
  }
  ul.replaceChildren(frag);
}

$("chats").addEventListener("click", (e) => {
  const li = e.target.closest(".chat");
  if (li) openChat(li.dataset.id);
});
$("search").addEventListener("input", drawChats);

// ---- conversation ----------------------------------------------------------
// A window of at most WINDOW messages is in the page; what scrolls far away
// is let go and read back from the disk cache when scrolled to again.

const WINDOW = 300;
let atOldest = false;   // msgs[0] is the chat's first stored message
let atNewest = true;    // msgs ends at its newest
let loadedTotal = 0;    // messages read so far (benchmark)

async function openChat(id) {
  const c = chats.find((x) => x.id === id);
  if (!c) return;
  current = c;
  msgs = [];
  atOldest = false;
  atNewest = true;
  for (const li of $("chats").children) li.classList.toggle("on", li.dataset.id === id);
  $("empty").hidden = true;
  $("conv").hidden = false;
  $("conv-title").textContent = c.title;
  $("conv-avatar").replaceWith(Object.assign(avatar(c.title, c.kind), { id: "conv-avatar" }));
  $("msgs").replaceChildren();
  drawTyping();
  const page = await invoke("messages", { conv: id, before: null, after: null, limit: PAGE });
  if (current !== c) return;
  atOldest = page.length < PAGE;
  loadedTotal = page.length;
  msgs = page;
  const frag = document.createDocumentFragment();
  msgs.forEach((m, i) => frag.appendChild(item(i)));
  $("msgs").replaceChildren(frag);
  const box = $("messages");
  box.scrollTop = box.scrollHeight;
  report("chat open");
  if (LIVE) {
    if (c.unread) {
      c.unread = false;
      drawChats();
    }
    invoke("open_chat", { conv: id }).catch((e) => console.warn("open_chat", e));
  }
}

// the newest page again, from the cache (after the network brought more)
async function reloadNewest() {
  const chat = current;
  const page = await invoke("messages", { conv: chat.id, before: null, after: null, limit: PAGE });
  if (chat !== current || !atNewest) return;
  const box = $("messages");
  const atBottom = box.scrollHeight - box.scrollTop - box.clientHeight < 40;
  const echoes = msgs.filter((m) => (m.pending || m.failed) && !page.some((r) => r.cmid === m.cmid));
  msgs = page.concat(echoes);
  atOldest = page.length < PAGE;
  const frag = document.createDocumentFragment();
  msgs.forEach((m, i) => frag.appendChild(item(i)));
  $("msgs").replaceChildren(frag);
  if (atBottom) box.scrollTop = box.scrollHeight;
}

// one message, with the day line above it when the day changes
function item(i) {
  const m = msgs[i], prev = i > 0 ? msgs[i - 1] : null;
  const d = new Date(m.ms);
  const newDay = !prev || !sameDay(new Date(prev.ms), d);
  const first = newDay || prev.sender !== m.sender || prev.mine !== m.mine || m.ms - prev.ms > 5 * 60e3;
  const wrap = el("div", "item");
  if (newDay) wrap.appendChild(el("div", "day", dayLabel(d)));
  wrap.appendChild(drawMessage(m, first));
  return wrap;
}

function redraw(i) {
  const node = $("msgs").children[i];
  if (node) node.replaceWith(item(i));
}

// keeps what the reader looks at in place while nodes come and go
function anchored(change) {
  const box = $("messages");
  const top = box.getBoundingClientRect().top;
  const anchor = [...$("msgs").children].find((n) => n.getBoundingClientRect().bottom > top);
  const before = anchor ? anchor.getBoundingClientRect().top : 0;
  change();
  if (anchor && anchor.isConnected) box.scrollTop += anchor.getBoundingClientRect().top - before;
}

async function loadOlder() {
  if (loading || atOldest || !current || !msgs.length) return;
  loading = true;
  const chat = current;
  try {
    const page = await invoke("messages", { conv: chat.id, before: msgs[0].id, after: null, limit: PAGE });
    if (chat !== current) return;
    if (page.length < PAGE) atOldest = true;
    if (!page.length) return;
    loadedTotal += page.length;
    anchored(() => {
      msgs = page.concat(msgs);
      const frag = document.createDocumentFragment();
      page.forEach((m, i) => frag.appendChild(item(i)));
      $("msgs").prepend(frag);
      redraw(page.length); // its predecessor changed
      const extra = msgs.length - WINDOW;
      if (extra > 0) {
        msgs.splice(WINDOW);
        for (let k = 0; k < extra; k++) $("msgs").lastElementChild.remove();
        atNewest = false;
      }
    });
  } finally {
    loading = false;
  }
}

async function loadNewer() {
  if (loading || atNewest || !current || !msgs.length) return;
  loading = true;
  const chat = current;
  try {
    const page = await invoke("messages", { conv: chat.id, before: null, after: msgs[msgs.length - 1].id, limit: PAGE });
    if (chat !== current) return;
    if (page.length < PAGE) atNewest = true;
    if (!page.length) return;
    loadedTotal += page.length;
    anchored(() => {
      const from = msgs.length;
      msgs = msgs.concat(page);
      const frag = document.createDocumentFragment();
      for (let i = from; i < msgs.length; i++) frag.appendChild(item(i));
      $("msgs").appendChild(frag);
      const extra = msgs.length - WINDOW;
      if (extra > 0) {
        msgs.splice(0, extra);
        for (let k = 0; k < extra; k++) $("msgs").firstElementChild.remove();
        redraw(0); // the first one shows its day and sender again
        atOldest = false;
      }
    });
  } finally {
    loading = false;
  }
}

function drawMessage(m, first) {
  const row = el("div", "msg" + (m.mine ? " mine" : "") + (first ? " first" : "") + (m.pending ? " pending" : "") + (m.failed ? " failed" : ""));
  row.appendChild(avatar(m.sender || "?", "one"));
  const b = el("div", "bubble");
  const meta = el("div", "meta");
  if (!m.mine) meta.appendChild(el("span", "who", m.sender));
  meta.appendChild(el("span", "at", new Date(m.ms).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })));
  if (m.edited) meta.appendChild(el("span", "ed", "Edited"));
  if (m.pending) meta.appendChild(el("span", "ed", "Sending…"));
  if (m.failed) {
    const f = el("span", "fail", "Failed to send");
    f.title = m.failed;
    const r = el("span", "retry", "Retry");
    r.addEventListener("click", () => retry(m));
    meta.append(f, r);
  }
  b.appendChild(meta);
  const body = el("div", "body");
  if (m.deleted) body.appendChild(el("span", "deleted", "This message has been deleted."));
  else body.innerHTML = m.html; // sanitized in Rust (ammonia); CSP forbids inline script
  b.appendChild(body);
  if (m.reactions.length) {
    const r = el("div", "reacts");
    for (const [emoji, n] of m.reactions) r.appendChild(el("span", "react", n > 1 ? `${emoji} ${n}` : emoji));
    b.appendChild(r);
  }
  row.appendChild(b);
  return row;
}

$("messages").addEventListener("scroll", (e) => {
  const box = e.target;
  if (box.scrollTop < 600) loadOlder();
  else if (box.scrollHeight - box.scrollTop - box.clientHeight < 600) loadNewer();
});

// links in messages open in the system browser, never in this window
document.addEventListener("click", (e) => {
  const a = e.target.closest("a[href]");
  if (!a) return;
  e.preventDefault();
  invoke("open_url", { url: a.href }).catch(() => {});
});

// ---- live ------------------------------------------------------------------
// The Rust side syncs, writes the cache and sends what changed.

const listen = window.__TAURI__.event.listen;

listen("synced", ({ payload }) => {
  chats = payload.chats;
  if (current) current = chats.find((c) => c.id === current.id) || current;
  drawChats();
  if (!current) return;
  const here = payload.messages.filter((m) => m.conv === current.id);
  if (!here.length) return;
  const box = $("messages");
  const atBottom = box.scrollHeight - box.scrollTop - box.clientHeight < 40;
  for (const { row } of here) {
    const echo = row.cmid ? msgs.findIndex((m) => (m.pending || m.failed) && m.cmid === row.cmid) : -1;
    if (echo >= 0) {
      msgs[echo] = row; // the server's copy of what we sent
      redraw(echo);
      if (BENCH) invoke("ready", { what: `confirmed ${row.id}`, at: Date.now() });
      continue;
    }
    const i = msgs.findIndex((m) => m.id === row.id);
    if (i >= 0) {
      msgs[i] = row; // edited, deleted, reacted to
      redraw(i);
      continue;
    }
    // only after what is shown; anything else is read from the cache when
    // scrolled to
    const shown = msgs.filter((m) => !m.pending && !m.failed);
    if (!atNewest || (shown.length && row.id < shown[shown.length - 1].id)) continue;
    // before our own echoes, which stay at the bottom until confirmed
    let at = msgs.length;
    while (at > 0 && (msgs[at - 1].pending || msgs[at - 1].failed)) at--;
    msgs.splice(at, 0, row);
    if (at === msgs.length - 1) $("msgs").appendChild(item(at));
    else {
      $("msgs").children[at].before(item(at));
      redraw(at + 1);
    }
    if (BENCH) requestAnimationFrame(() => invoke("ready", { what: `live ${row.id}`, at: Date.now() }));
    clearTyping(current.id, row.sender);
  }
  const extra = msgs.length - WINDOW;
  if (extra > 0) {
    anchored(() => {
      msgs.splice(0, extra);
      for (let k = 0; k < extra; k++) $("msgs").firstElementChild.remove();
      redraw(0);
      atOldest = false;
    });
  }
  if (atBottom) box.scrollTop = box.scrollHeight;
  if (LIVE && document.hasFocus() && here.some((m) => m.new && !m.row.mine)) {
    invoke("mark_read", { conv: current.id }).catch(() => {});
  }
});

listen("history", ({ payload: conv }) => {
  if (current && current.id === conv && atNewest) reloadNewest();
});

// back to the window: what came meanwhile in the open chat is read now
window.addEventListener("focus", () => {
  if (!LIVE || !current) return;
  const c = chats.find((x) => x.id === current.id);
  if (c && c.unread) {
    c.unread = false;
    drawChats();
    invoke("mark_read", { conv: current.id }).catch(() => {});
  }
});

listen("push", ({ payload: up }) => {
  $("offline").hidden = up;
  if (BENCH && up) invoke("ready", { what: "push up", at: Date.now() });
});

// who is typing, by chat: name -> timer (Teams repeats the signal while
// typing goes on; silence for a while means it stopped)
const typing = new Map();

listen("typing", ({ payload: { conv, name, still } }) => {
  if (!typing.has(conv)) typing.set(conv, new Map());
  const who = typing.get(conv);
  clearTimeout(who.get(name));
  if (still) who.set(name, setTimeout(() => clearTyping(conv, name), 8000));
  else who.delete(name);
  drawTyping();
});

function clearTyping(conv, name) {
  const who = typing.get(conv);
  if (!who || !who.has(name)) return;
  clearTimeout(who.get(name));
  who.delete(name);
  drawTyping();
}

function drawTyping() {
  const names = current ? [...(typing.get(current.id) || new Map()).keys()] : [];
  $("typing").textContent =
    names.length === 0 ? "" :
    names.length === 1 ? `${names[0]} is typing…` :
    names.length === 2 ? `${names[0]} and ${names[1]} are typing…` :
    "Several people are typing…";
}

// ---- composer --------------------------------------------------------------

const compose = $("compose");
let typingSent = 0;

if (LIVE) {
  compose.disabled = false;
  $("send").disabled = false;
  compose.placeholder = "Type a message";
}

function grow() {
  compose.style.height = "auto";
  compose.style.height = compose.scrollHeight + "px";
}

compose.addEventListener("input", () => {
  grow();
  // Teams repeats "typing" while it goes on; every 3 s is enough
  if (current && compose.value.trim() && Date.now() - typingSent > 3000) {
    typingSent = Date.now();
    invoke("typing", { conv: current.id }).catch(() => {});
  }
});

compose.addEventListener("keydown", (e) => {
  if (e.key === "Enter" && !e.shiftKey && !e.isComposing) {
    e.preventDefault();
    sendNow();
  }
});
$("send").addEventListener("click", sendNow);

async function sendNow() {
  const text = compose.value;
  if (!LIVE || !current || !text.trim()) return;
  const chat = current;
  compose.value = "";
  grow();
  typingSent = 0;
  if (!atNewest) await openChat(chat.id); // what you send goes at the bottom
  const { html, cmid } = await invoke("draft", { text });
  if (chat !== current) return;
  const now = Date.now();
  const echo = { id: now, cmid, sender: "", mine: true, ms: now, html, edited: false, deleted: false, reactions: [], pending: true, text };
  msgs.push(echo);
  $("msgs").appendChild(item(msgs.length - 1));
  const box = $("messages");
  box.scrollTop = box.scrollHeight;
  deliver(chat, echo);
}

async function deliver(chat, echo) {
  try {
    await invoke("send", { conv: chat.id, text: echo.text, cmid: echo.cmid });
  } catch (e) {
    echo.pending = false;
    echo.failed = String(e);
    redrawEcho(chat, echo);
  }
}

function retry(echo) {
  echo.failed = undefined;
  echo.pending = true;
  redrawEcho(current, echo);
  deliver(current, echo);
}

function redrawEcho(chat, echo) {
  if (chat !== current) return;
  const i = msgs.indexOf(echo);
  if (i >= 0) redraw(i);
}

// ---- start -----------------------------------------------------------------

(async () => {
  invoke("ready", { what: "script start", at: Date.now() });
  // the first screen's chats come with the page (no IPC round trip while
  // WebKit is still busy loading it); later refreshes ask for them
  chats = window.__TTUYRMSH_CHATS__ || (await invoke("chats"));
  delete window.__TTUYRMSH_CHATS__;
  drawChats();
  report("chat list");
  const want = decodeURIComponent(location.hash.slice(1));
  if (!want) return;
  await openChat(want);
  // benchmark: page up through the history, as a reader would
  const pages = Number(new URLSearchParams(location.search).get("scroll") || 0);
  for (let i = 0; i < pages && !atOldest; i++) {
    $("messages").scrollTop = 0;
    await loadOlder();
    await new Promise((r) => setTimeout(r, 500)); // a reader's pace
  }
  if (pages) report(`scrolled ${loadedTotal} messages, ${$("msgs").children.length} in the page`);
  // benchmark: type and send this many messages here
  const sends = Number(new URLSearchParams(location.search).get("send") || 0);
  for (let i = 0; i < sends; i++) {
    await new Promise((r) => setTimeout(r, 4000));
    compose.value = `ttuyrmsh gui send ${i + 1}`;
    invoke("ready", { what: `sending ${i + 1}`, at: Date.now() });
    await sendNow();
  }
})();
