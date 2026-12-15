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
let info = { pinned: new Set(), members: [], meeting: false, horizons: [] }; // of the open chat
let newLineId = null;   // the first unread message when the chat opened: a line goes above it
let unseen = 0;         // messages come while scrolled up
let savedIds = new Set();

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

// Teams' sections (Favorites, your own, then Chats) when nothing filters;
// a flat list while a chip or the filter box is on. Hidden chats only show
// when looked for, as in Teams.

let sections = [];          // from the server, in Teams' order
let chip = null;            // "unread" | "chats" | "meetings"
const collapsed = new Set(JSON.parse(localStorage.getItem("collapsed") || "[]"));
const fold = (t) => t.normalize("NFD").replace(/[\u0300-\u036f]/g, "").toLowerCase();

function keeps(c, f) {
  if (chip === "unread" && !c.unread) return false;
  if (chip === "chats" && c.kind !== "one" && c.kind !== "group") return false;
  if (chip === "meetings" && c.kind !== "meeting") return false;
  if (!f) return !c.hidden;
  if (f.startsWith("#")) return c.tags.some((t) => t.startsWith(f.slice(1)));
  return fold(c.title).includes(f) || fold(c.real).includes(f);
}

function chatRow(c) {
  const li = el("li", "chat" + (c.unread ? " unread" : "") + (current && current.id === c.id ? " on" : ""));
  li.setAttribute("role", "option");
  li.dataset.id = c.id;
  const draft = drafts.get(c.id) && !(current && current.id === c.id);
  const prev = el("span", "prev", c.preview);
  if (draft) prev.replaceChildren(el("b", "draft", "Draft "), document.createTextNode(c.preview));
  const name = el("span", "name");
  name.appendChild(el("span", "t", c.title));
  if (c.muted) name.appendChild(icon("bell-slash"));
  for (const t of c.tags) name.appendChild(el("span", "tag", "#" + t));
  const more = el("button", "icon-btn more");
  more.title = "More options";
  more.appendChild(icon("dots-three"));
  li.append(avatar(c.title, c.kind), name, el("span", "when", listTime(c.ms)), prev, more);
  return li;
}

function sectionOf(id) {
  return sections.find((s) => s.kind !== "recent" && s.items.includes(id));
}

function drawChats() {
  const f = fold($("filter").value.trim());
  const ul = $("chats");
  const frag = document.createDocumentFragment();
  if (f || chip || !sections.length) {
    for (const c of chats) if (keeps(c, f)) frag.appendChild(chatRow(c));
    if (!frag.childNodes.length) frag.appendChild(el("li", "nothing", f || chip ? "No chats match" : "No chats yet"));
    ul.replaceChildren(frag);
    return;
  }
  const byId = new Map(chats.map((c) => [c.id, c]));
  const placed = new Set();
  for (const sec of sections) {
    let list;
    if (sec.kind === "recent") {
      list = chats.filter((c) => !placed.has(c.id) && !c.hidden);
    } else {
      list = sec.items.map((id) => byId.get(id)).filter((c) => c && !c.hidden && !placed.has(c.id));
      if (sec.sort === "recent") list.sort((x, y) => y.ms - x.ms);
      else if (sec.sort === "alpha") list.sort((x, y) => x.title.localeCompare(y.title));
    }
    list.forEach((c) => placed.add(c.id));
    const head = el("li", "sec" + (collapsed.has(sec.id) ? " shut" : ""));
    head.dataset.sec = sec.id;
    head.append(icon("caret-down"), el("span", null, sec.name));
    const unread = list.filter((c) => c.unread).length;
    if (unread && collapsed.has(sec.id)) head.appendChild(el("span", "count", String(unread)));
    frag.appendChild(head);
    if (!collapsed.has(sec.id)) for (const c of list) frag.appendChild(chatRow(c));
  }
  ul.replaceChildren(frag);
}

$("chats").addEventListener("click", (e) => {
  const more = e.target.closest(".more");
  const li = e.target.closest(".chat");
  if (more && li) return chatMenu(chats.find((c) => c.id === li.dataset.id), more);
  if (li) return openChat(li.dataset.id);
  const sec = e.target.closest(".sec");
  if (sec) {
    const id = sec.dataset.sec;
    collapsed.has(id) ? collapsed.delete(id) : collapsed.add(id);
    localStorage.setItem("collapsed", JSON.stringify([...collapsed]));
    drawChats();
  }
});
$("chats").addEventListener("contextmenu", (e) => {
  const li = e.target.closest(".chat");
  if (!li) return;
  e.preventDefault();
  chatMenu(chats.find((c) => c.id === li.dataset.id), { x: e.clientX, y: e.clientY });
});

$("filter").addEventListener("input", drawChats);
$("filter").addEventListener("keydown", (e) => {
  if (e.key === "Escape") {
    $("filter").value = "";
    $("filters").hidden = true;
    drawChats();
  }
});
$("filter-btn").addEventListener("click", () => {
  const box = $("filters");
  box.hidden = !box.hidden;
  if (box.hidden) $("filter").value = "";
  else $("filter").focus();
  drawChats();
});
for (const b of document.querySelectorAll("#chips button")) {
  b.addEventListener("click", () => {
    chip = chip === b.dataset.f ? null : b.dataset.f;
    for (const o of document.querySelectorAll("#chips button")) o.classList.toggle("on", o.dataset.f === chip);
    drawChats();
  });
}

// ---- the chat menu -------------------------------------------------------------

function chatMenu(c, anchor) {
  if (!c) return;
  const here = sectionOf(c.id);
  const targets = sections.filter((s) => s.kind !== "recent" && s !== here);
  showMenu([
    c.unread
      ? { label: "Mark as read", act: () => chatAct(c, () => { c.unread = false; }, "mark_read", { conv: c.id }) }
      : { label: "Mark as unread", act: () => chatAct(c, () => { c.unread = true; }, "chat_unread", { conv: c.id }) },
    LIVE && targets.length && { label: "Move to ▸", keep: true, act: () => showMenu(targets.map((s) => ({
      label: s.name,
      act: () => moveChat(c, here, s),
    })), anchor) },
    LIVE && here && { label: `Remove from ${here.name}`, act: () => moveChat(c, here, null) },
    c.kind !== "notes" && { label: c.muted ? "Unmute" : "Mute", act: () => chatAct(c, () => { c.muted = !c.muted; }, "mute", { conv: c.id, on: !c.muted }) },
    { label: c.hidden ? "Show" : "Hide", act: () => chatAct(c, () => { c.hidden = !c.hidden; }, "hide", { conv: c.id, on: !c.hidden }) },
    "-",
    { label: "Nickname…", act: () => ownDialog(c, "Nickname", "Only you see it, only here. Empty takes it away.", c.title !== c.real ? c.title : "", "set_nick", "nick") },
    { label: "Tags…", act: () => ownDialog(c, "Tags", "Only here: #tag filters the list. Separate with spaces or commas.", c.tags.map((t) => "#" + t).join(" "), "set_tags", "tags") },
    { label: "Copy link", act: () => { copy(c.link); toast("Link copied"); } },
    "-",
    { label: "Summarize with Claude ▸", keep: true, act: () => showMenu(summarizeItems(c), anchor) },
  ].filter(Boolean), anchor);
}

// at once here, then on the server; put back if it says no
async function chatAct(c, change, cmd, args) {
  if (!LIVE) return toast("Offline: showing the cache");
  const before = { ...c };
  change();
  drawChats();
  try {
    await invoke(cmd, args);
  } catch (e) {
    Object.assign(c, before);
    drawChats();
    toast(`Couldn't do it: ${e}`);
  }
}

async function moveChat(c, from, to) {
  const was = sections.map((s) => ({ ...s, items: [...s.items] }));
  if (from) from.items = from.items.filter((i) => i !== c.id);
  if (to && !to.items.includes(c.id)) to.items.push(c.id);
  drawChats();
  try {
    await invoke("move_chat", { conv: c.id, from: from ? from.id : null, to: to ? to.id : null });
    toast(to ? `Moved to ${to.name}` : "Back in Chats");
  } catch (e) {
    sections = was;
    drawChats();
    toast(`Couldn't move it: ${e}`);
  }
}

function ownDialog(c, title, hint, value, cmd, field) {
  modal(title, (card, close) => {
    card.appendChild(el("p", "hint", hint));
    const input = el("input", "field");
    input.value = value;
    card.appendChild(input);
    buttons(card, close, "Save", async () => {
      try {
        chats = await invoke(cmd, { key: c.key, [field]: input.value });
        if (current) current = chats.find((x) => x.id === current.id) || current;
        drawChats();
        if (current && current.id === c.id) $("conv-title").textContent = current.title;
      } catch (e) {
        toast(`Couldn't save: ${e}`);
      }
    });
    setTimeout(() => input.focus(), 0);
  });
}

async function loadSections() {
  if (!LIVE) return;
  try {
    sections = await invoke("sections");
    drawChats();
    if (BENCH) report(`sections: ${sections.map((x) => `${x.kind} ${x.items.length}`).join(", ")}; rows ${$("chats").children.length}`);
  } catch (e) {
    console.warn("sections", e);
  }
}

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
  if (current && current !== c) stashDraft(current);
  closeResults();
  closePanel();
  current = c;
  tellViewing();
  msgs = [];
  info = { pinned: new Set(), members: [], meeting: false, horizons: [] };
  newLineId = null;
  unseen = 0;
  drawJump();
  closeShared();
  $("join").hidden = true;
  setContext(null);
  restoreDraft(c);
  atOldest = false;
  atNewest = true;
  for (const li of $("chats").children) li.classList.toggle("on", li.dataset.id === id);
  $("empty").hidden = true;
  $("conv").hidden = false;
  $("conv-title").textContent = c.title;
  drawSub(c);
  $("conv-avatar").replaceWith(Object.assign(avatar(c.title, c.kind), { id: "conv-avatar" }));
  $("msgs").replaceChildren();
  drawTyping();
  const page = await invoke("messages", { conv: id, before: null, after: null, limit: PAGE });
  if (current !== c) return;
  atOldest = page.length < PAGE;
  loadedTotal = page.length;
  msgs = page;
  // "New messages" above the first one after your read marker (none when
  // they go past this page, as the TUI)
  if (c.unread) {
    const first = page.find((m) => m.id > c.read_ms && !m.mine && !m.event);
    if (first && page[0].id <= c.read_ms) newLineId = first.id;
  }
  const frag = document.createDocumentFragment();
  msgs.forEach((m, i) => frag.appendChild(item(i)));
  $("msgs").replaceChildren(frag);
  drawSeen();
  privates = [];
  drawPrivates();
  loadPrivates(c);
  const box = $("messages");
  box.scrollTop = box.scrollHeight;
  const line = $("msgs").querySelector(".newline");
  if (line && line.offsetTop < box.scrollHeight - box.clientHeight) box.scrollTop = line.offsetTop - 40;
  report("chat open");
  if (LIVE) {
    if (c.unread) {
      c.unread = false;
      drawChats();
    }
    invoke("open_chat", { conv: id }).catch((e) => console.warn("open_chat", e));
    loadInfo(c);
  }
}

// pinned messages, members (for mentions), the meeting, who read how far
function loadInfo(c) {
  invoke("chat_info", { conv: c.id }).then((i) => {
    if (current !== c) return;
    const had = info.pinned;
    info = { pinned: new Set(i.pinned), members: i.members, meeting: i.meeting, horizons: i.horizons };
    $("join").hidden = !i.meeting;
    msgs.forEach((m, k) => (info.pinned.has(String(m.id)) !== had.has(String(m.id))) && redraw(k));
    drawSeen();
  }, () => {});
}
// "Seen" changes as others read: every 30 s while the window has focus
setInterval(() => {
  if (LIVE && current && document.hasFocus() && current.kind !== "notes") loadInfo(current);
}, 30e3);

// Teams' "Seen" under your last message, when it is the chat's newest
function drawSeen() {
  drawScheduled();
  const old = $("seen");
  if (old) old.remove();
  const last = [...msgs].reverse().find((m) => !m.event);
  if (!atNewest || !last || !last.mine || last.pending || last.failed || !info.horizons.length) return;
  const me = window.__TTUYRMSH_ME__;
  const others = info.horizons.filter(([mri]) => mri !== me);
  const read = others.filter(([, ms]) => ms >= last.id).length;
  if (!read) return;
  const label = read === others.length ? "Seen" : `Seen by ${read} of ${others.length}`;
  const seen = el("div", "seen");
  seen.id = "seen";
  seen.append(icon("eye"), el("span", null, label));
  $("msgs").after(seen);
}

// ---- "↓ N new" and jumps -------------------------------------------------------

function drawJump() {
  const b = $("jump");
  b.hidden = !unseen;
  b.textContent = `↓ ${unseen} new message${unseen === 1 ? "" : "s"}`;
}

$("jump").addEventListener("click", async () => {
  unseen = 0;
  drawJump();
  if (!atNewest) await openChat(current.id);
  const box = $("messages");
  box.scrollTop = box.scrollHeight;
});

// a reply's quote goes to the message it quotes (older pages come from
// Teams until it shows)
$("msgs").addEventListener("click", (e) => {
  const q = e.target.closest("blockquote.quote[data-mid]");
  if (q && !e.target.closest("a")) jumpTo(Number(q.dataset.mid));
});

async function jumpTo(id) {
  const chat = current;
  let i = msgs.findIndex((m) => m.id === id);
  if (i < 0) {
    const rows = await invoke("around", { conv: chat.id, id, pages: 20 }).catch((e) => (toast(String(e)), null));
    if (chat !== current || !rows) return;
    if (!rows.length) return toast("That message isn't in the history here");
    msgs = rows;
    atOldest = false;
    atNewest = false;
    const frag = document.createDocumentFragment();
    msgs.forEach((m, k) => frag.appendChild(item(k)));
    $("msgs").replaceChildren(frag);
    drawSeen();
    i = msgs.findIndex((m) => m.id === id);
  }
  const node = $("msgs").children[i];
  if (!node) return;
  node.scrollIntoView({ block: "center" });
  node.classList.remove("flash");
  void node.offsetWidth;
  node.classList.add("flash");
}

// ---- search ------------------------------------------------------------------
// The top box: the cache's messages as you type (all chats, or the open
// one), and Teams' own search on demand, as the TUI's panel.

let search = null; // { q, scope, local, server, serverTotal, busy }
let searchTimer;

$("search").addEventListener("input", () => {
  clearTimeout(searchTimer);
  searchTimer = setTimeout(() => runSearch(), 250);
});
$("search").addEventListener("keydown", (e) => {
  if (e.key === "Enter") {
    clearTimeout(searchTimer);
    runSearch(e.ctrlKey);
  } else if (e.key === "Escape") {
    $("search").value = "";
    closeResults();
    $("search").blur();
  }
});
document.addEventListener("keydown", (e) => {
  // Ctrl+E: search everywhere (Teams'); Ctrl+F: in the open chat
  if (e.ctrlKey && (e.key === "e" || e.key === "f")) {
    e.preventDefault();
    if (search) search.scope = e.key === "f" && current ? current.id : null;
    else pendingScope = e.key === "f" && current ? current.id : null;
    $("search").focus();
    $("search").select();
  }
});
let pendingScope = null;

async function runSearch(server) {
  const q = $("search").value.trim();
  if (!q) return closeResults();
  const scope = search ? search.scope : pendingScope;
  search = { q, scope, local: null, server: null, serverTotal: 0, busy: false };
  showResults();
  const mine = search;
  const res = await invoke("search", { q, conv: scope, server: false, from: 0 }).catch((e) => (toast(String(e)), { hits: [] }));
  if (search !== mine) return;
  search.local = res.hits;
  drawResults();
  if (server) moreFromTeams();
}

async function moreFromTeams() {
  const s = search;
  if (!s || s.busy || !LIVE) return;
  s.busy = true;
  drawResults();
  try {
    const res = await invoke("search", { q: s.q, conv: s.scope, server: true, from: s.server ? s.server.length : 0 });
    if (search !== s) return;
    s.server = (s.server || []).concat(res.hits);
    s.serverTotal = res.total;
  } catch (e) {
    toast(`Teams' search: ${e}`);
  } finally {
    s.busy = false;
    if (search === s) drawResults();
  }
}

let behindResults = null; // what the results cover: "conv" or "empty"

function showResults() {
  if ($("results").hidden) {
    behindResults = $("conv").hidden ? "empty" : "conv";
    $("conv").hidden = true;
    $("empty").hidden = true;
    $("results").hidden = false;
  }
  drawResults();
}

function closeResults() {
  search = null;
  if ($("results").hidden) return;
  $("results").hidden = true;
  $(behindResults || "empty").hidden = false;
}

function marked(text, q) {
  const words = q.toLowerCase().split(/\s+/).filter(Boolean);
  const span = el("span", "snip");
  const lower = fold(text);
  let at = 0;
  // the first hit, with some text before it
  let first = Math.min(...words.map((w) => lower.indexOf(fold(w))).filter((i) => i >= 0), text.length);
  let start = Math.max(0, first - 60);
  if (start > 0) span.append("…");
  text = text.slice(start, start + 260);
  const low = fold(text);
  const re = new RegExp(words.map((w) => fold(w).replace(/[.*+?^${}()|[\]\\]/g, "\\$&")).join("|"), "g");
  let m;
  while ((m = re.exec(low)) && m[0]) {
    span.append(text.slice(at, m.index), el("mark", null, text.slice(m.index, m.index + m[0].length)));
    at = m.index + m[0].length;
  }
  span.append(text.slice(at));
  return span;
}

function hitRow(h) {
  const li = el("li", "hit");
  const when = new Date(h.row.ms);
  const head = el("div", "hit-head");
  head.append(el("b", null, h.title), el("span", "hit-who", h.row.mine ? "You" : h.row.sender), el("span", "hit-when", listTime(h.row.ms) + (sameDay(when, new Date()) ? "" : " " + when.getFullYear())));
  li.append(avatar(h.title, "group"), head, marked(textOf(h.row).replace(/\s+/g, " "), search.q));
  li.addEventListener("click", () => openHit(h));
  return li;
}

function drawResults() {
  const s = search;
  if (!s) return;
  const box = $("results");
  const head = el("div", "res-head");
  head.appendChild(el("h2", null, `Results for “${s.q}”`));
  const chips = el("div", "chips");
  const scoped = s.scope && chats.find((c) => c.id === s.scope);
  for (const [label, scope] of [["All chats", null], ...(current || scoped ? [[`In ${(scoped || current).title}`, (scoped || current).id]] : [])]) {
    const b = el("button", s.scope === scope ? "on" : "", label);
    b.addEventListener("click", () => {
      search.scope = scope;
      runSearch(!!s.server);
    });
    chips.appendChild(b);
  }
  const x = el("button", "icon-btn", "×");
  x.title = "Close (Esc)";
  x.addEventListener("click", () => {
    $("search").value = "";
    closeResults();
  });
  head.append(chips, x);
  const list = el("ul", "hits");
  if (!s.local) list.appendChild(el("li", "nothing", "Searching…"));
  else if (!s.local.length) list.appendChild(el("li", "nothing", "Nothing in the history here"));
  else s.local.forEach((h) => list.appendChild(hitRow(h)));
  const more = el("div", "res-more");
  if (s.server) {
    list.appendChild(el("li", "res-sep", `From Teams · ${s.serverTotal} in all`));
    s.server.forEach((h) => list.appendChild(hitRow(h)));
  }
  if (LIVE && (!s.server || s.server.length < s.serverTotal)) {
    const b = el("button", "btn", s.busy ? "Searching Teams…" : s.server ? "More from Teams" : "Search Teams too (Ctrl+Enter)");
    b.disabled = s.busy;
    b.addEventListener("click", moreFromTeams);
    more.appendChild(b);
  }
  box.replaceChildren(head, list, more);
}

async function openHit(h) {
  closeResults();
  let c = chats.find((x) => x.id === h.conv);
  if (!c) {
    // not in the list (older, or hidden): opened all the same
    c = { id: h.conv, title: h.title, real: h.title, kind: "group", preview: "", ms: h.row.ms, unread: false, muted: false, tags: [], hidden: true, read_ms: 0, key: h.conv, link: "" };
    chats.push(c);
  }
  if (!current || current.id !== c.id || !atNewest) await openChat(c.id);
  await jumpTo(h.row.id);
}

// ---- panels: Saved, Reminders, Calls, Calendar ---------------------------------
// In the conversation's place, as the TUI's; opening a chat closes them.

let panel = null; // "saved" | "reminders" | "calls" | "calendar"

function showPanel(kind) {
  closeResults();
  if (!panel) {
    $("conv").hidden = true;
    $("empty").hidden = true;
  }
  panel = kind;
  tellViewing();
  $("panel").hidden = false;
  for (const [id, k] of [["row-saved", "saved"], ["row-reminders", "reminders"]]) $(id).classList.toggle("on", k === kind);
  for (const [id, k] of [["app-chat", null], ["app-calendar", "calendar"], ["app-calls", "calls"]]) {
    $(id).classList.toggle("on", k === kind || (k === null && (kind === "saved" || kind === "reminders")));
  }
  $("panel").replaceChildren(panelHead(kind), el("p", "nothing", "Loading…"));
  ({ saved: loadSaved, reminders: loadReminders, calls: loadCalls, calendar: loadCalendar })[kind]();
}

function closePanel() {
  if (!panel) return;
  panel = null;
  setTimeout(tellViewing, 0);
  $("panel").hidden = true;
  for (const id of ["row-saved", "row-reminders", "app-calendar", "app-calls"]) $(id).classList.remove("on");
  $("app-chat").classList.add("on");
  if (current) $("conv").hidden = false;
  else $("empty").hidden = false;
}

const TITLES = { saved: "Saved", reminders: "Reminders", calls: "Calls", calendar: "Calendar" };

function panelHead(kind, ...extra) {
  const head = el("div", "res-head");
  head.appendChild(el("h2", null, TITLES[kind]));
  head.append(...extra);
  const x = el("button", "icon-btn", "×");
  x.title = "Close";
  x.addEventListener("click", closePanel);
  head.appendChild(x);
  return head;
}

function panelBody(kind, head, items, empty) {
  if (panel !== kind) return;
  const list = el("ul", "hits");
  if (!items.length) list.appendChild(el("li", "nothing", empty));
  else list.append(...items);
  $("panel").replaceChildren(head || panelHead(kind), list);
}

// a chat, opened by id, even when the list doesn't have it
async function openById(id, title, kind) {
  if (!chats.find((c) => c.id === id)) {
    chats.push({ id, title, real: title, kind: kind || "group", preview: "", ms: 0, unread: false, muted: false, tags: [], hidden: true, read_ms: 0, key: id, link: "" });
  }
  await openChat(id);
}

async function openAt(conv, title, id) {
  await openById(conv, title);
  if (id) await jumpTo(Number(id));
}

function itemButton(label, title, run) {
  const b = el("button", "btn small", label);
  b.title = title || label;
  b.addEventListener("click", (e) => {
    e.stopPropagation();
    run(e);
  });
  return b;
}

const dateLabel = (ms) => new Date(ms).toLocaleString([], { weekday: "short", day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" });

// -- saved
async function loadSaved() {
  let list;
  try {
    list = await invoke("saved_list");
  } catch (e) {
    return panelBody("saved", null, [], `Couldn't read them: ${e}`);
  }
  $("n-saved").textContent = list.length || "";
  savedIds = new Set(list.map((s) => s.id));
  const today = new Date().toISOString().slice(0, 10);
  // with a due date first, soonest first; then newest saved
  list.sort((a, b) => (a.due && b.due ? a.due.localeCompare(b.due) : a.due ? -1 : b.due ? 1 : b.saved_ms - a.saved_ms));
  panelBody("saved", null, list.map((s) => {
    const li = el("li", "hit");
    const head = el("div", "hit-head");
    head.append(el("b", null, s.title), el("span", "hit-who", s.row ? (s.row.mine ? "You" : s.row.sender) : ""), el("span", "hit-when", s.row ? listTime(s.row.ms) : ""));
    const body = el("div", "hit-body");
    body.appendChild(el("span", "snip", s.row ? textOf(s.row).replace(/\s+/g, " ").slice(0, 280) : "(not readable now)"));
    const tools = el("div", "hit-tools");
    if (s.due) tools.appendChild(el("span", "due" + (s.due < today ? " over" : s.due === today ? " today" : ""), s.due < today ? `Overdue · ${s.due}` : s.due === today ? "Due today" : `Due ${s.due}`));
    tools.append(
      itemButton(s.due ? "Change due" : "Due date…", "Only here: tomorrow, +3, fri, 20/12", () => dueDialog(s)),
      itemButton("Unsave", "Remove from Saved", async () => {
        try {
          await invoke("save", { conv: s.conv, id: s.id, save: false });
          loadSaved();
        } catch (e) {
          toast(`Couldn't: ${e}`);
        }
      }),
    );
    body.appendChild(tools);
    li.append(avatar(s.title, "group"), head, body);
    li.addEventListener("click", () => openAt(s.conv, s.title, s.id));
    return li;
  }), "Nothing saved. Save a message from its menu.");
}

function dueDialog(s) {
  modal("Due date", (card, close) => {
    card.appendChild(el("p", "hint", "Only here, on this computer: today, tomorrow, +3, +2w, fri, 20/12. Empty takes it away."));
    const input = el("input", "field");
    input.value = s.due || "";
    card.appendChild(input);
    buttons(card, close, "Save", async () => {
      try {
        await invoke("set_due", { conv: s.conv, id: s.id, date: input.value });
        loadSaved();
      } catch (e) {
        toast(String(e));
      }
    });
    setTimeout(() => input.focus(), 0);
  });
}

// -- reminders
async function loadReminders() {
  let list;
  try {
    list = await invoke("reminders_list");
  } catch (e) {
    return panelBody("reminders", null, [], `Couldn't read them: ${e}`);
  }
  const now = Date.now();
  const open = list.filter((r) => !r.done_ms).length;
  $("n-reminders").textContent = open || "";
  panelBody("reminders", null, list.map((r) => {
    const li = el("li", "hit" + (r.done_ms ? " done" : ""));
    const head = el("div", "hit-head");
    const over = !r.done_ms && r.due_ms <= now;
    head.append(el("b", null, r.title), el("span", "hit-who", r.sender), el("span", "hit-when" + (over ? " over" : ""), r.done_ms ? "Done" : dateLabel(r.due_ms)));
    const body = el("div", "hit-body");
    body.appendChild(el("span", "snip", r.preview));
    const tools = el("div", "hit-tools");
    const run = (cmd, args, done) => async () => {
      try {
        await invoke(cmd, args);
        toast(done);
        loadReminders();
      } catch (e) {
        toast(`Couldn't: ${e}`);
      }
    };
    if (!r.done_ms) {
      tools.append(
        itemButton("Done", "Mark as completed", run("reminder_done", { conv: r.conv, id: r.id }, "Completed")),
        itemButton("Later ▸", "Remind me later", (e) => showMenu(laterItems().map(([label, ms]) => ({
          label,
          act: run("remind", { conv: r.conv, id: r.id, atMs: ms }, `I'll remind you ${dateLabel(ms)}`),
        })), e.currentTarget)),
      );
    }
    tools.appendChild(itemButton("Remove", "Remove the reminder", run("reminder_remove", { conv: r.conv, id: r.id }, "Removed")));
    body.appendChild(tools);
    li.append(avatar(r.title, "group"), head, body);
    li.addEventListener("click", () => openAt(r.conv, r.title, r.id));
    return li;
  }), "No reminders. Set one from a message's menu.");
}

function laterItems() {
  const now = Date.now();
  const day = (plus, h) => {
    const d = new Date();
    d.setDate(d.getDate() + plus);
    d.setHours(h, 0, 0, 0);
    return d.getTime();
  };
  return [["In 20 minutes", now + 20 * 60e3], ["In 1 hour", now + 60 * 60e3], ["In 3 hours", now + 3 * 60 * 60e3], ["Tomorrow at 9:00", day(1, 9)], ["Next week", day(7, 9)]];
}

// -- calls
async function loadCalls() {
  let list;
  try {
    list = await invoke("calls_list");
  } catch (e) {
    return panelBody("calls", null, [], `Couldn't read the call log: ${e}`);
  }
  const dur = (s) => (s >= 3600 ? `${Math.floor(s / 3600)}h ${Math.floor((s % 3600) / 60)}m` : s >= 60 ? `${Math.floor(s / 60)}m ${s % 60}s` : `${s}s`);
  panelBody("calls", null, list.map((c) => {
    const li = el("li", "hit call");
    const missed = c.state === "missed" || c.state === "declined";
    const kind = missed ? "phone-x" : c.incoming ? "phone-incoming" : "phone-outgoing";
    const head = el("div", "hit-head");
    head.append(el("b", missed ? "over" : null, c.name), el("span", "hit-when", c.start_ms ? listTime(c.start_ms) : ""));
    const what = `${c.incoming ? "Incoming" : "Outgoing"}${c.group ? " group" : ""} call · ${c.state}${c.seconds ? " · " + dur(c.seconds) : ""}`;
    const body = el("div", "hit-body");
    body.appendChild(el("span", "snip", what));
    const ic = el("span", "call-ico" + (missed ? " over" : ""));
    ic.appendChild(icon(kind));
    li.append(ic, head, body);
    li.title = "Open the chat";
    li.addEventListener("click", async () => {
      if (c.thread) return openById(c.thread, c.name);
      if (!c.mri) return;
      const [id, title] = await invoke("chat_with", { mri: c.mri });
      openById(id, title, "one");
    });
    return li;
  }), "No calls in the log.");
}

// -- calendar: a week at a time, from Outlook
let weekStart = (() => {
  const d = new Date();
  d.setHours(0, 0, 0, 0);
  d.setDate(d.getDate() - ((d.getDay() + 6) % 7)); // Monday
  return d;
})();

async function loadCalendar() {
  const from = weekStart.getTime();
  const to = from + 7 * 864e5;
  const nav = el("div", "chips");
  const step = (days) => () => {
    weekStart = new Date(weekStart.getTime() + days * 864e5);
    showPanel("calendar");
  };
  const today = itemButton("Today", "This week", () => {
    const d = new Date();
    d.setHours(0, 0, 0, 0);
    d.setDate(d.getDate() - ((d.getDay() + 6) % 7));
    weekStart = d;
    showPanel("calendar");
  });
  const last = new Date(to - 864e5);
  nav.append(itemButton("New meeting", "A Teams meeting; the people you add are invited", newMeeting),
    itemButton("‹", "Previous week", step(-7)), today, itemButton("›", "Next week", step(7)),
    el("span", "week", `${weekStart.toLocaleDateString([], { day: "numeric", month: "short" })} – ${last.toLocaleDateString([], { day: "numeric", month: "short", year: "numeric" })}`));
  const head = panelHead("calendar", nav);
  let events;
  try {
    events = await invoke("agenda", { fromMs: from, toMs: to });
  } catch (e) {
    return panelBody("calendar", head, [], `Couldn't read the calendar: ${e}`);
  }
  const items = [];
  let day = null;
  const time = (ms) => new Date(ms).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  for (const ev of events) {
    const d = new Date(ev.start_ms);
    if (!day || !sameDay(day, d)) {
      day = d;
      const label = dayLabel(d);
      const weekday = d.toLocaleDateString([], { weekday: "long" });
      items.push(el("li", "res-sep", label.toLowerCase().includes(weekday.toLowerCase()) || sameDay(d, new Date()) ? label : `${label} · ${weekday}`));
    }
    items.push(eventRow(ev, ev.all_day ? "All day" : `${time(ev.start_ms)} – ${time(ev.end_ms)}`));
  }
  panelBody("calendar", head, items, "Nothing this week.");
}

const ANSWERS = { accepted: "Accepted", tentative: "Tentative", declined: "Declined", organizer: "Organizer", none: "Not answered" };

function eventRow(ev, when) {
  const li = el("li", "hit event-row" + (ev.cancelled ? " done" : ""));
  const now = Date.now();
  const on = ev.start_ms - 10 * 60e3 <= now && now < ev.end_ms;
  const head = el("div", "hit-head");
  head.append(el("b", null, ev.subject), el("span", "hit-when" + (on ? " now" : ""), ev.cancelled ? "Cancelled" : when));
  const body = el("div", "hit-body");
  const where = [ev.organizer && `by ${ev.organizer}`, ev.location, ev.attendees > 1 && `${ev.attendees} people`].filter(Boolean).join(" · ");
  body.appendChild(el("span", "snip", where));
  const tools = el("div", "hit-tools");
  tools.appendChild(el("span", "due answer-" + ev.response, ANSWERS[ev.response]));
  if (ev.join_url && !ev.cancelled) tools.appendChild(itemButton("Join", "Join in the browser", () => invoke("open_url", { url: ev.join_url }).catch((e) => toast(String(e)))));
  if (ev.chat) tools.appendChild(itemButton("Chat", "The meeting's chat", () => openById(ev.chat, ev.subject, "meeting")));
  if (ev.response !== "organizer" && !ev.cancelled) {
    tools.appendChild(itemButton("Answer ▸", "Accept, tentative or decline", (e) => showMenu(["accepted", "tentative", "declined"].flatMap((a) => [
      { label: ANSWERS[a].replace("Accepted", "Accept").replace("Declined", "Decline"), act: () => answer(ev, a, null) },
      { label: `${ANSWERS[a].replace("Accepted", "Accept").replace("Declined", "Decline")}, with a message…`, act: () => answerDialog(ev, a) },
    ]), e.currentTarget)));
  }
  if (ev.web_link) tools.appendChild(itemButton("Outlook", "Open in Outlook on the web", () => invoke("open_url", { url: ev.web_link }).catch(() => {})));
  if (ev.response === "organizer" || ev.cancelled) {
    tools.appendChild(itemButton("Delete", ev.cancelled ? "Remove from your calendar" : "Delete: Outlook tells the attendees", () =>
      confirmDialog(ev.cancelled ? "Remove it from your calendar?" : "Delete this event? Outlook tells the attendees.", "Delete", async () => {
        try {
          await invoke("delete_event", { id: ev.id });
          toast("Deleted");
          showPanel("calendar");
        } catch (e) {
          toast(`Couldn't: ${e}`);
        }
      })));
  }
  body.appendChild(tools);
  if (ev.preview) li.title = ev.preview;
  const ic = el("span", "call-ico");
  ic.appendChild(icon("calendar-blank"));
  li.append(ic, head, body);
  return li;
}

function newMeeting() {
  pickPeople("New meeting", "Send invitation", [], async (picked, f) => {
    const ms = new Date(f.when.value).getTime();
    const minutes = Number(f.minutes.value);
    if (!f.title.value.trim()) return toast("A title first");
    if (!(ms > Date.now() - 60e3)) return toast("That time has passed");
    const emails = picked.map((p) => p.email).filter(Boolean);
    const without = picked.filter((p) => !p.email).map((p) => p.name);
    try {
      await invoke("create_meeting", { subject: f.title.value, startMs: ms, minutes, attendees: emails });
      toast(`Meeting made${without.length ? `; no address for ${without.join(", ")}` : ""}`);
      showPanel("calendar");
    } catch (e) {
      toast(`Couldn't: ${e}`);
    }
  }, (card) => {
    const title = el("input", "field");
    title.placeholder = "Title";
    const when = el("input", "field");
    when.type = "datetime-local";
    const d = new Date(Date.now() + 60 * 60e3);
    d.setMinutes(0, 0, 0);
    when.value = new Date(d - d.getTimezoneOffset() * 60e3).toISOString().slice(0, 16);
    const minutes = el("select", "field");
    for (const m of [15, 30, 45, 60, 90, 120]) minutes.appendChild(Object.assign(el("option", null, `${m} minutes`), { value: m, selected: m === 30 }));
    card.append(title, when, minutes);
    setTimeout(() => title.focus(), 0);
    return { title, when, minutes };
  }, true);
}

async function answer(ev, a, comment) {
  try {
    await invoke("respond", { id: ev.id, answer: a, comment });
    toast(`${ANSWERS[a]}: the organizer is told`);
    showPanel("calendar");
  } catch (e) {
    toast(`Couldn't answer: ${e}`);
  }
}

function answerDialog(ev, a) {
  modal(`${ANSWERS[a]}: a message to the organizer`, (card, close) => {
    const input = el("textarea", "field");
    input.rows = 3;
    card.appendChild(input);
    buttons(card, close, "Send", () => answer(ev, a, input.value));
    setTimeout(() => input.focus(), 0);
  });
}

$("row-saved").addEventListener("click", () => showPanel("saved"));
$("row-reminders").addEventListener("click", () => showPanel("reminders"));
$("app-calendar").addEventListener("click", () => showPanel("calendar"));
$("app-calls").addEventListener("click", () => showPanel("calls"));
$("app-chat").addEventListener("click", closePanel);

// ---- scheduled messages ------------------------------------------------------
// What waits to be sent shows at the end of its chat, as the TUI's: Edit
// (text and time) or Cancel.

let scheduledList = [];

async function loadScheduled() {
  if (!LIVE) return;
  try {
    scheduledList = await invoke("scheduled_list");
  } catch {
    return;
  }
  drawScheduled();
}

function drawScheduled() {
  const box = $("scheduled");
  const here = current ? scheduledList.filter((s) => s.conv === current.id) : [];
  box.hidden = !here.length || !atNewest;
  box.replaceChildren(...here.map((s) => {
    const row = el("div", "msg mine first sched");
    const b = el("div", "bubble");
    const meta = el("div", "meta");
    meta.append(icon("clock"), el("span", "time", `Scheduled for ${dateLabel(s.at_ms)}`));
    const body = el("div", "body");
    body.innerHTML = s.html; // sanitized in Rust
    const tools = el("div", "hit-tools");
    tools.append(
      itemButton("Edit", "Change the text or the time", () => editScheduled(s)),
      itemButton("Cancel", "It won't be sent", () => confirmDialog("Cancel this scheduled message? It won't be sent.", "Cancel it", async () => {
        try {
          await invoke("scheduled_cancel", { id: s.id });
          toast("Cancelled");
          loadScheduled();
        } catch (e) {
          toast(`Couldn't: ${e}`);
        }
      })),
    );
    b.append(meta, body, tools);
    row.appendChild(b);
    return row;
  }));
}

function editScheduled(s) {
  modal("Edit the scheduled message", (card, close) => {
    const text = el("div", "editor field");
    text.contentEditable = "true";
    text.innerHTML = s.html;
    const when = el("input", "field");
    when.type = "datetime-local";
    const d = new Date(s.at_ms);
    when.value = new Date(d - d.getTimezoneOffset() * 60e3).toISOString().slice(0, 16);
    card.append(text, when);
    buttons(card, close, "Save", async () => {
      const ms = new Date(when.value).getTime();
      if (!(ms > Date.now())) return toast("That time has passed");
      try {
        await invoke("scheduled_edit", { id: s.id, html: text.innerHTML, people: [], atMs: ms });
        toast("Changed");
        loadScheduled();
      } catch (e) {
        toast(`Couldn't: ${e}`);
      }
    });
  });
}

// what the window shows, for desktop notifications (none for the chat
// you are looking at)
function tellViewing() {
  if (LIVE) invoke("viewing", { conv: current && !panel ? current.id : null, focused: document.hasFocus() }).catch(() => {});
}
window.addEventListener("focus", tellViewing);
window.addEventListener("blur", tellViewing);

// ---- Claude: summaries and rewrites -------------------------------------------
// Claude Code (`claude -p`, your own login), as the TUI's. A summary is a
// private line: only here, kept in the cache (the TUI shows it too).

let privates = [];

async function loadPrivates(c) {
  privates = await invoke("privates", { conv: c.id }).catch(() => []);
  if (current === c) drawPrivates();
}

const ROLE = { me: "You, to Claude", claude: "Claude", draft: "Draft by Claude" };

function drawPrivates() {
  const box = $("privates");
  box.hidden = !privates.length || !atNewest;
  if (box.hidden) return box.replaceChildren();
  const head = el("div", "priv-head");
  head.append(icon("sparkle"), el("span", null, "Only you see these, kept on this computer"));
  box.replaceChildren(head, ...privates.map((p) => {
    const row = el("div", "priv " + p.role);
    const meta = el("div", "meta");
    meta.append(el("span", "who", ROLE[p.role] || p.role), el("span", "at", listTime(p.ts)));
    const body = el("div", "body");
    body.innerHTML = p.html; // sanitized in Rust
    const tools = el("div", "hit-tools");
    if (p.role === "draft") tools.appendChild(itemButton("Use in the box", "Edit and send it yourself", () => {
      setEditor(p.html);
      compose.focus();
    }));
    tools.append(
      itemButton("Copy", "Copy the text", () => { copy(p.markdown); toast("Copied"); }),
      itemButton("Remove", "Remove this line", async () => {
        await invoke("remove_private", { id: p.id }).catch((e) => toast(String(e)));
        loadPrivates(current);
      }),
    );
    row.append(meta, body, tools);
    return row;
  }));
}

async function summarize(c, span, label) {
  toast(`✦ Claude is summarizing ${label}…`);
  try {
    const p = await invoke("summarize", { conv: c.id, span });
    if (current !== c) return toast(`✦ The summary of ${c.title} is ready`);
    privates.push(p);
    drawPrivates();
    const box = $("messages");
    box.scrollTop = box.scrollHeight;
  } catch (e) {
    toast(`✦ ${e}`);
  }
}

function summarizeItems(c) {
  return [
    { label: "The last 80 messages", act: () => summarize(c, "", "the last 80 messages") },
    { label: "The last 24 hours", act: () => summarize(c, "24h", "the last 24 hours") },
    { label: "The last 7 days", act: () => summarize(c, "7d", "the last 7 days") },
  ];
}

$("claude-btn").addEventListener("click", async (e) => {
  if (isEmpty()) return toast("Write something first");
  const anchor = e.currentTarget;
  const list = await invoke("rewrites").catch(() => []);
  showMenu(list.map(([how, label]) => ({
    label,
    act: async () => {
      const before = compose.innerHTML;
      toast(`✦ ${label}…`);
      try {
        const html = await invoke("rewrite", { htmlIn: composed().html, how });
        if (compose.innerHTML !== before) return toast("✦ The box changed meanwhile: rewrite left out");
        // as an edit, so Ctrl+Z brings the old text back
        compose.focus();
        document.execCommand("selectAll");
        document.execCommand("insertHTML", false, html);
        placeholder();
        toast("✦ Rewritten · Ctrl+Z undoes it");
      } catch (err) {
        toast(`✦ ${err}`);
      }
    },
  })), anchor);
});

// ---- people ------------------------------------------------------------------
// Presence and the profile card, a group's members, new chats and groups,
// and your status, as the TUI's people panel and status menu.

const AVAIL = {
  Available: ["Available", "#6bb700"], AvailableIdle: ["Available", "#6bb700"],
  Busy: ["Busy", "#c4314b"], BusyIdle: ["Busy", "#c4314b"], InACall: ["In a call", "#c4314b"], InAMeeting: ["In a meeting", "#c4314b"],
  DoNotDisturb: ["Do not disturb", "#c4314b"], Presenting: ["Presenting", "#c4314b"], Focusing: ["Focusing", "#c4314b"],
  Away: ["Away", "#ffaa44"], BeRightBack: ["Be right back", "#ffaa44"],
  Offline: ["Offline", "#8a8886"], PresenceUnknown: ["Unknown", "#8a8886"],
};
const availOf = (p) => AVAIL[p && (p.activity in AVAIL ? p.activity : p.availability)] || [p ? p.availability : "Unknown", "#8a8886"];

function dot(p) {
  const d = el("span", "pdot");
  d.style.background = availOf(p)[1];
  d.title = availOf(p)[0];
  return d;
}

// under the title: a 1:1's presence and status message; a group's people
async function drawSub(c) {
  const sub = $("conv-sub");
  sub.replaceChildren();
  if (!LIVE) return;
  if (c.kind === "one" && c.key.startsWith("8:")) {
    const p = (await invoke("presence", { mris: [c.key] }).catch(() => ({})))[c.key];
    if (current !== c || !p) return;
    sub.append(dot(p), el("span", null, availOf(p)[0] + (p.out_of_office ? " · Out of office" : "") + (p.note ? ` · ${p.note.replace(/<[^>]*>/g, "")}` : "")));
  }
}

$("conv-title").addEventListener("click", () => current && current.kind === "one" && current.key.startsWith("8:") && profileCard(current.key));

async function profileCard(mri) {
  if (!LIVE) return toast("Offline: showing the cache");
  modal("", async (card, close) => {
    card.classList.add("profile");
    card.appendChild(el("p", "hint", "Loading…"));
    let p;
    try {
      p = await invoke("profile", { mri });
    } catch (e) {
      card.replaceChildren(el("p", "hint", `Couldn't read the profile: ${e}`));
      return;
    }
    const top = el("div", "pc-top");
    const av = avatar(p.name, "one");
    av.classList.add("big");
    const id = el("div", "pc-id");
    id.append(el("h3", null, p.name + (p.guest ? " (Guest)" : "")));
    if (p.presence) {
      const line = el("div", "pc-pres");
      line.append(dot(p.presence), el("span", null, availOf(p.presence)[0] + (p.presence.out_of_office ? " · Out of office" : "")));
      id.appendChild(line);
    }
    top.append(av, id);
    const rows = el("div", "pc-rows");
    if (p.presence && p.presence.note) rows.appendChild(el("p", "pc-note", p.presence.note.replace(/<[^>]*>/g, "")));
    for (const [label, v] of [["Job", p.job], ["Department", p.department], ["Company", p.company], ["Email", p.email]]) {
      if (!v) continue;
      const r = el("div", "pc-row");
      r.append(el("span", "k", label), el("span", "v", v));
      if (label === "Email") {
        const b = itemButton("Copy", "Copy the address", () => { copy(v); toast("Copied"); });
        r.appendChild(b);
      }
      rows.appendChild(r);
    }
    const chat = itemButton(mri === window.__TTUYRMSH_ME__ ? "Your notes" : "Chat", "Your chat with them", async () => {
      close();
      const [cid, title] = await invoke("chat_with", { mri });
      openById(cid, title, mri === window.__TTUYRMSH_ME__ ? "notes" : "one");
    });
    card.replaceChildren(top, rows, chat);
  });
}

// the header's people button: a 1:1's card; a group's members
$("people-btn").addEventListener("click", () => {
  if (!current) return;
  if (current.kind === "one" && current.key.startsWith("8:")) return profileCard(current.key);
  membersDialog(current);
});
$("more-btn").addEventListener("click", (e) => current && chatMenu(current, e.currentTarget));

function membersDialog(c) {
  if (!LIVE) return toast("Offline: showing the cache");
  modal(`People · ${c.title}`, async (card, close) => {
    const list = el("ul", "members");
    card.appendChild(list);
    const draw = async () => {
      const i = await invoke("chat_info", { conv: c.id }).catch(() => null);
      if (!i) return list.replaceChildren(el("li", "hint", "Couldn't read the members"));
      if (current === c) info.members = i.members;
      const pres = await invoke("presence", { mris: i.members.map(([m]) => m) }).catch(() => ({}));
      const me = window.__TTUYRMSH_ME__;
      const sorted = [...i.members].sort((a, b) => (a[0] === me) - (b[0] === me) || a[1].localeCompare(b[1]));
      list.replaceChildren(...sorted.map(([mri, name]) => {
        const li = el("li", "member");
        const n = el("button", "m-name");
        n.append(avatar(name || "?", "one"), dot(pres[mri]), el("span", null, mri === me ? `${name} (you)` : name || mri));
        n.addEventListener("click", () => profileCard(mri));
        li.appendChild(n);
        if (c.kind === "group" && mri !== me) {
          li.appendChild(itemButton("Remove", `Remove ${name} from the group`, () => confirmDialog(`Remove ${name} from the group?`, "Remove", async () => {
            try {
              await invoke("remove_member", { conv: c.id, mri });
              toast(`Removed ${name}`);
              draw();
            } catch (e) {
              toast(String(e));
            }
          })));
        }
        return li;
      }));
    };
    draw();
    if (c.kind !== "group") return;
    const tools = el("div", "hit-tools");
    tools.append(
      itemButton("Add people", "Add someone to the group", () => pickPeople("Add to the group", "Add", [], async (picked) => {
        for (const p of picked) {
          try {
            await invoke("add_member", { conv: c.id, mri: p.mri });
          } catch (e) {
            toast(String(e));
          }
        }
        toast(`Added ${picked.map((p) => p.name).join(", ")}`);
        draw();
      })),
      itemButton("Rename", "The group's name (empty: the members' names)", () => modal("Rename the group", (card2, close2) => {
        const input = el("input", "field");
        input.value = c.real !== c.title ? "" : c.title;
        card2.appendChild(input);
        buttons(card2, close2, "Save", async () => {
          try {
            await invoke("rename", { conv: c.id, topic: input.value });
            toast("Renamed");
          } catch (e) {
            toast(String(e));
          }
        });
        setTimeout(() => input.focus(), 0);
      })),
      itemButton("Leave", "You stop getting its messages", () => confirmDialog("Leave the group? You stop getting its messages.", "Leave", async () => {
        try {
          await invoke("leave", { conv: c.id });
          close();
          toast("You left the group");
        } catch (e) {
          toast(String(e));
        }
      })),
    );
    card.appendChild(tools);
  });
}

// a people picker: names as you type (known here, then the organization's)
function pickPeople(title, label, start, done, extra, nobodyOk) {
  modal(title, (card, close) => {
    const picked = [...start];
    const chips = el("div", "attachments");
    const input = el("input", "field");
    input.placeholder = "Type a name or address";
    const found = el("ul", "menu found");
    const drawChips = () => chips.replaceChildren(...picked.map((p, i) => {
      const chip = el("span", "chip");
      chip.appendChild(el("span", null, p.name));
      const x = el("button", "x", "×");
      x.addEventListener("click", () => {
        picked.splice(i, 1);
        drawChips();
      });
      chip.appendChild(x);
      return chip;
    }));
    let timer, asked = 0;
    input.addEventListener("input", () => {
      clearTimeout(timer);
      timer = setTimeout(async () => {
        const q = input.value.trim();
        const n = ++asked;
        const list = q ? await invoke("people_search", { q }).catch(() => []) : [];
        if (n !== asked) return;
        found.replaceChildren(...list.filter((p) => !picked.some((x) => x.mri === p.mri)).map((p) => {
          const b = el("button", "mi");
          b.append(avatar(p.name, "one"), el("span", null, p.name), el("span", "detail", p.detail));
          b.addEventListener("click", () => {
            picked.push(p);
            drawChips();
            input.value = "";
            found.replaceChildren();
            input.focus();
          });
          return b;
        }));
      }, 200);
    });
    card.append(chips, input, found);
    const more = extra ? extra(card, picked) : null;
    buttons(card, close, label, () => {
      if (!picked.length && !nobodyOk) return toast("Pick someone first");
      done(picked, more);
    });
    setTimeout(() => input.focus(), 0);
  });
}

// a new chat: one person opens your 1:1; more make a group with its first
// message, as Teams
function newChat() {
  if (!LIVE) return toast("Offline: showing the cache");
  pickPeople("New chat", "Start chat", [], async (picked, nameBox) => {
    if (picked.length === 1) {
      const [id, title] = await invoke("chat_with", { mri: picked[0].mri });
      return openById(id, title, "one");
    }
    const topic = nameBox.value.trim();
    const id = `new:group:${Date.now()}`;
    const title = topic || picked.map((p) => p.name.split(" ")[0]).join(", ");
    chats.unshift({ id, title, real: title, kind: "group", preview: "", ms: Date.now(), unread: false, muted: false, tags: [], hidden: false, read_ms: 0, key: id, link: "", fresh: { members: picked.map((p) => p.mri), topic } });
    drawChats();
    await openChat(id);
    toast("The group is made with its first message");
  }, (card) => {
    const name = el("input", "field");
    name.placeholder = "Group name (optional, for more than one person)";
    card.appendChild(name);
    return name;
  });
}
$("new-chat").addEventListener("click", newChat);

// Alt+↑↓: the previous or next chat in the list (headers skipped), and
// Ctrl+Alt+G: go to a chat by name, as Teams web
document.addEventListener("keydown", (e) => {
  if (e.altKey && !e.ctrlKey && (e.key === "ArrowUp" || e.key === "ArrowDown")) {
    const rows = [...$("chats").querySelectorAll(".chat")];
    if (!rows.length) return;
    e.preventDefault();
    const at = rows.findIndex((r) => current && r.dataset.id === current.id);
    const next = at < 0 ? 0 : Math.max(0, Math.min(rows.length - 1, at + (e.key === "ArrowDown" ? 1 : -1)));
    rows[next].scrollIntoView({ block: "nearest" });
    openChat(rows[next].dataset.id);
  } else if (e.ctrlKey && e.altKey && e.key.toLowerCase() === "g") {
    e.preventDefault();
    $("filters").hidden = false;
    $("filter").focus();
    $("filter").select();
  }
});
document.addEventListener("keydown", (e) => {
  if (e.ctrlKey && e.key === "n") {
    e.preventDefault();
    newChat();
  }
});

// -- your status
let myPresence = null;

async function loadMe() {
  if (!LIVE) return;
  const me = window.__TTUYRMSH_ME__;
  $("me").hidden = false;
  $("me-avatar").replaceWith(Object.assign(avatar(window.__TTUYRMSH_MYNAME__ || "Me", "one"), { id: "me-avatar" }));
  myPresence = (await invoke("presence", { mris: [me] }).catch(() => ({})))[me] || null;
  const d = $("me-dot");
  d.style.background = availOf(myPresence)[1];
  $("me").title = `${availOf(myPresence)[0]}${myPresence && myPresence.note ? " · " + myPresence.note.replace(/<[^>]*>/g, "") : ""} — change your status`;
}

$("me").addEventListener("click", async (e) => {
  const anchor = e.currentTarget;
  const list = await invoke("statuses").catch(() => []);
  const now = myPresence && myPresence.availability;
  const set = (a) => async () => {
    try {
      await invoke("set_status", { availability: a });
      toast(a ? `Status: ${list.find((s) => s[1] === a)[0]}` : "Status reset");
    } catch (err) {
      toast(`Couldn't: ${err}`);
    }
    setTimeout(loadMe, 1500);
  };
  const note = myPresence && myPresence.note;
  showMenu([
    ...list.map(([label, a]) => ({ label: `${now === a ? "✓ " : ""}${label}`, act: set(a) })),
    { label: "Reset status", act: set(null) },
    "-",
    { label: note ? "Edit status message…" : "Set status message…", act: () => modal("Status message", (card, close) => {
      const input = el("textarea", "field");
      input.rows = 3;
      input.value = note ? note.replace(/<[^>]*>/g, "") : "";
      card.appendChild(input);
      buttons(card, close, "Save", async () => {
        try {
          await invoke("set_note", { note: input.value });
          toast(input.value.trim() ? "Status message set" : "Status message cleared");
        } catch (err) {
          toast(`Couldn't: ${err}`);
        }
        setTimeout(loadMe, 1500);
      });
      setTimeout(() => input.focus(), 0);
    }) },
    note && { label: "Clear status message", act: async () => {
      await invoke("set_note", { note: "" }).catch((err) => toast(String(err)));
      setTimeout(loadMe, 1500);
    } },
  ].filter(Boolean), anchor);
});

// ---- the Shared tab ------------------------------------------------------------
// The chat's files and links, newest first, from the cache (as far back as
// the history was fetched), as the TUI's.

let sharedItems = null;
let sharedFiles = true;

function closeShared() {
  $("shared").hidden = true;
  for (const id of ["messages", "typing"]) $(id).hidden = false;
  document.querySelector(".composer").hidden = false;
  $("tab-chat").classList.add("on");
  $("tab-shared").classList.remove("on");
  sharedItems = null;
}

async function openShared() {
  const chat = current;
  $("shared").hidden = false;
  for (const id of ["messages", "typing", "jump"]) $(id).hidden = true;
  document.querySelector(".composer").hidden = true;
  $("tab-chat").classList.remove("on");
  $("tab-shared").classList.add("on");
  $("sh-list").replaceChildren(el("li", "nothing", "Reading the history…"));
  const items = await invoke("shared", { conv: chat.id }).catch(() => []);
  if (chat !== current || $("shared").hidden) return;
  sharedItems = items;
  sharedFiles = items.some((i) => i.file) || !items.length;
  drawShared();
}

function drawShared() {
  $("sh-files").classList.toggle("on", sharedFiles);
  $("sh-links").classList.toggle("on", !sharedFiles);
  const shown = (sharedItems || []).filter((i) => i.file === sharedFiles);
  if (!shown.length) {
    $("sh-list").replaceChildren(el("li", "nothing", sharedFiles ? "No files in the history here" : "No links in the history here"));
    return;
  }
  $("sh-list").replaceChildren(...shown.map((it) => {
    const li = el("li", "sh");
    const open = el("button", "sh-open");
    open.append(icon(it.file ? "file" : "link-simple"), el("span", "sh-name", it.name));
    open.title = it.file ? "Download and open" : it.url;
    open.addEventListener("click", () => {
      if (it.file) openFile({ name: it.name, url: it.url });
      else invoke("open_url", { url: it.url }).catch(() => {});
    });
    const when = it.time ? new Date(it.time) : null;
    const meta = el("span", "sh-meta", `${it.who}${when ? " · " + listTime(when.getTime()) : ""}`);
    const go = el("button", "icon-btn");
    go.title = "Go to the message";
    go.appendChild(icon("arrow-square-out"));
    go.addEventListener("click", () => {
      closeShared();
      jumpTo(Number(it.msg));
    });
    li.append(open, meta, go);
    return li;
  }));
}

$("tab-shared").addEventListener("click", () => current && $("shared").hidden && openShared());
$("tab-chat").addEventListener("click", () => !$("shared").hidden && closeShared());
$("sh-files").addEventListener("click", () => { sharedFiles = true; drawShared(); });
$("sh-links").addEventListener("click", () => { sharedFiles = false; drawShared(); });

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
  const first = newDay || !!prev.event || prev.sender !== m.sender || prev.mine !== m.mine || m.ms - prev.ms > 5 * 60e3;
  const wrap = el("div", "item");
  if (newDay) wrap.appendChild(el("div", "day", dayLabel(d)));
  if (m.id === newLineId) wrap.appendChild(el("div", "newline", "New messages"));
  wrap.appendChild(m.event ? drawEvent(m) : drawMessage(m, first));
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
    // the disk, then Teams' older pages once the cache runs out
    $("older").hidden = false;
    const { rows: page, more } = await invoke("older", { conv: chat.id, before: msgs[0].id, limit: PAGE });
    if (chat !== current) return;
    if (!more) atOldest = true;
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
  } catch (e) {
    toast(`Couldn't load older messages: ${e}`);
  } finally {
    loading = false;
    $("older").hidden = true;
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

const QUICK = [["like", "👍"], ["heart", "❤️"], ["laugh", "😆"], ["surprised", "😮"], ["sad", "😢"], ["angry", "😠"]];
const clock = (ms) => new Date(ms).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });

// a thread or call event: a quiet line
function drawEvent(m) {
  const line = el("div", "event");
  const text = el(m.event_url ? "a" : "span", null, `${m.event} · ${clock(m.ms)}`);
  if (m.event_url) text.href = m.event_url;
  line.appendChild(text);
  return line;
}

function drawMessage(m, first) {
  const row = el("div", "msg" + (m.mine ? " mine" : "") + (first ? " first" : "") + (m.pending ? " pending" : "") + (m.failed ? " failed" : ""));
  row.msg = m;
  row.appendChild(avatar(m.sender || "?", "one"));
  const b = el("div", "bubble");
  const meta = el("div", "meta");
  if (!m.mine) {
    const who = el("span", "who", m.sender);
    if (m.sender_mri && m.sender_mri.startsWith("8:")) {
      who.classList.add("link");
      who.title = "Profile";
      who.addEventListener("click", (e) => {
        e.stopPropagation();
        profileCard(m.sender_mri);
      });
    }
    meta.appendChild(who);
  }
  meta.appendChild(el("span", "at", clock(m.ms)));
  if (m.edited && !m.deleted) meta.appendChild(el("span", "ed", "Edited"));
  if (info.pinned.has(String(m.id))) meta.appendChild(el("span", "ed", "📌 Pinned"));
  if (savedIds.has(String(m.id))) meta.appendChild(el("span", "ed", "🔖 Saved"));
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
  for (const f of m.files || []) {
    const card = el("button", "file");
    card.title = f.url ? "Download and open" : "No link to this file";
    card.append(icon("paperclip"), el("span", "fname", f.name), el("span", "fkind", (f.kind || "").toUpperCase()));
    card.addEventListener("click", () => openFile(f));
    b.appendChild(card);
  }
  if (m.reactions.length) {
    const r = el("div", "reacts");
    for (const x of m.reactions) {
      const chip = el("button", "react" + (x.mine ? " mine" : ""), x.n > 1 ? `${x.emoji} ${x.n}` : x.emoji);
      chip.title = (x.who && x.who.length ? x.who.join(", ") + "\n" : "") + (x.mine ? "Click to remove yours" : "Click to react");
      chip.addEventListener("click", () => toggleReaction(m, x.key));
      r.appendChild(chip);
    }
    b.appendChild(r);
  }
  if (LIVE && !m.pending && !m.failed && !m.deleted) b.appendChild(actions(m));
  row.appendChild(b);
  return row;
}

// what shows over a bubble on hover: quick reactions and the ⋯ menu
function actions(m) {
  const bar = el("div", "actions");
  for (const [key, emoji] of QUICK) {
    const btn = el("button", "qr", emoji);
    btn.title = key;
    btn.addEventListener("click", () => toggleReaction(m, key));
    bar.appendChild(btn);
  }
  const all = el("button", "qr");
  all.title = "More reactions";
  all.appendChild(icon("smiley"));
  all.addEventListener("click", (e) => emojiPicker(e.currentTarget, (key) => toggleReaction(m, key)));
  bar.appendChild(all);
  const more = el("button", "qr more");
  more.title = "More options";
  more.appendChild(icon("dots-three"));
  more.addEventListener("click", (e) => messageMenu(m, e.currentTarget));
  bar.appendChild(more);
  return bar;
}

function redrawMsg(m) {
  const i = msgs.indexOf(m);
  if (i >= 0) redraw(i);
}

async function toggleReaction(m, key) {
  const had = m.reactions.find((r) => r.key === key);
  const add = !(had && had.mine);
  const before = m.reactions.map((r) => ({ ...r }));
  if (had) {
    had.mine = add;
    had.n += add ? 1 : -1;
    if (had.n <= 0) m.reactions = m.reactions.filter((r) => r !== had);
  } else {
    const emoji = ([...QUICK, ...(emojiList || [])].find(([k]) => k === key) || [key, key])[1];
    m.reactions.push({ key, emoji, n: 1, mine: true });
  }
  redrawMsg(m);
  try {
    await invoke("react", { conv: current.id, id: String(m.id), key, add });
  } catch (e) {
    m.reactions = before;
    redrawMsg(m);
    toast(`Couldn't react: ${e}`);
  }
}

// ---- the message menu --------------------------------------------------------

const msgLink = (conv, id) =>
  `https://teams.microsoft.com/l/message/${conv}/${id}?context=%7B%22contextType%22%3A%22chat%22%7D`;

function messageMenu(m, anchor) {
  const id = String(m.id), conv = current.id;
  const saved = savedIds.has(id), pinned = info.pinned.has(id);
  const items = [
    { label: "Reply", act: () => setContext("reply", m) },
    m.mine && { label: "Edit", act: () => setContext("edit", m) },
    { label: "Forward", act: () => forwardDialog(m) },
    "-",
    { label: "Copy text", act: () => copy(textOf(m)) },
    { label: "Copy link", act: () => copy(msgLink(conv, id)) },
    "-",
    { label: saved ? "Remove from saved" : "Save this message", act: () => act(saved ? "Removed from saved" : "Saved 🔖", "save", { conv, id, save: !saved }, () => {
      saved ? savedIds.delete(id) : savedIds.add(id);
      redrawMsg(m);
    }) },
    { label: pinned ? "Unpin" : "Pin for everyone", act: () => act(pinned ? "Unpinned" : "📌 Pinned for everyone", "pin", { conv, id, pin: !pinned }, () => {
      pinned ? info.pinned.delete(id) : info.pinned.add(id);
      redrawMsg(m);
    }) },
    { label: "Remind me ▸", keep: true, act: () => showMenu(remindItems(m), anchor) },
    !m.mine && { label: "Mark as unread", act: () => act("Marked as unread", "mark_unread", { conv, id: m.id }, () => {
      const c = chats.find((x) => x.id === conv);
      if (c) c.unread = true;
      drawChats();
    }) },
    (m.edited || m.deleted) && { label: "Edit history", act: () => historyDialog(m) },
    m.mine && "-",
    m.mine && { label: "Delete", danger: true, act: () => confirmDialog("Delete this message?", "Delete", () => act("Deleted", "delete", { conv, id }, () => {
      m.deleted = true;
      redrawMsg(m);
    })) },
  ];
  showMenu(items.filter(Boolean), anchor);
}

function remindItems(m) {
  const at = (ms) => () => act(`I'll remind you ${new Date(ms).toLocaleString([], { weekday: "short", hour: "2-digit", minute: "2-digit" })}`, "remind", { conv: current.id, id: String(m.id), atMs: ms });
  const now = Date.now();
  const tomorrow = new Date();
  tomorrow.setDate(tomorrow.getDate() + 1);
  tomorrow.setHours(9, 0, 0, 0);
  return [
    { label: "In 20 minutes", act: at(now + 20 * 60e3) },
    { label: "In 1 hour", act: at(now + 60 * 60e3) },
    { label: "In 3 hours", act: at(now + 3 * 60 * 60e3) },
    { label: "Tomorrow at 9:00", act: at(tomorrow.getTime()) },
  ];
}

// runs a command, says how it went
async function act(done, cmd, args, after) {
  try {
    await invoke(cmd, args);
    if (after) after();
    toast(done);
  } catch (e) {
    toast(`Couldn't do it: ${e}`);
  }
}

// the text of a message, lines kept; parsed inert (no image loads)
function textOf(m) {
  const doc = new DOMParser().parseFromString(m.html, "text/html");
  doc.querySelectorAll("br").forEach((b) => b.replaceWith("\n"));
  doc.querySelectorAll("p, div, li, blockquote, pre, h1, h2, h3, tr").forEach((b) => b.append("\n"));
  return doc.body.textContent.replace(/\n{3,}/g, "\n\n").trim();
}

function copy(text) {
  const ta = el("textarea", "offscreen");
  ta.value = text;
  document.body.appendChild(ta);
  ta.select();
  const ok = document.execCommand("copy");
  ta.remove();
  toast(ok ? "Copied" : "Couldn't copy");
}

function openFile(f) {
  if (!f.url) return toast("No link to this file");
  toast(`Downloading ${f.name}…`);
  invoke("open_file", { url: f.url, name: f.name }).then(
    (path) => toast(`Saved to ${path}`),
    (e) => toast(`Couldn't open it: ${e}`),
  );
}

// ---- popups ------------------------------------------------------------------

function showMenu(items, anchor) {
  closeMenu();
  const menu = el("div", "menu");
  menu.id = "menu";
  for (const it of items) {
    if (it === "-") {
      menu.appendChild(el("div", "sep"));
      continue;
    }
    const b = el("button", "mi" + (it.danger ? " danger" : ""), it.label);
    b.addEventListener("click", (e) => {
      e.stopPropagation();
      if (!it.keep) closeMenu();
      it.act();
    });
    menu.appendChild(b);
  }
  document.body.appendChild(menu);
  // an element, or the point where the mouse was (a right click)
  const point = anchor.getBoundingClientRect === undefined;
  const r = point ? { left: anchor.x, right: anchor.x, top: anchor.y, bottom: anchor.y } : anchor.getBoundingClientRect();
  const w = menu.offsetWidth, h = menu.offsetHeight;
  menu.style.left = Math.max(8, Math.min(point ? r.left : r.right - w, innerWidth - w - 8)) + "px";
  menu.style.top = (r.bottom + h + 8 > innerHeight ? Math.max(8, r.top - h - 4) : r.bottom + 4) + "px";
}

function closeMenu() {
  const m = $("menu");
  if (m) m.remove();
}

document.addEventListener("mousedown", (e) => {
  if (!e.target.closest("#menu")) closeMenu();
});

function modal(title, build) {
  const back = el("div", "modal");
  const card = el("div", "card");
  card.appendChild(el("h3", null, title));
  back.appendChild(card);
  const close = () => back.remove();
  back.addEventListener("mousedown", (e) => {
    if (e.target === back) close();
  });
  build(card, close);
  document.body.appendChild(back);
  return close;
}

function buttons(card, close, label, run, danger) {
  const row = el("div", "btns");
  const cancel = el("button", "btn", "Cancel");
  cancel.addEventListener("click", close);
  const ok = el("button", "btn primary" + (danger ? " danger" : ""), label);
  ok.addEventListener("click", () => {
    close();
    run();
  });
  row.append(cancel, ok);
  card.appendChild(row);
  return ok;
}

function confirmDialog(text, label, run) {
  modal(text, (card, close) => buttons(card, close, label, run, true).focus());
}

function forwardDialog(m) {
  modal("Forward to", (card, close) => {
    const q = el("input", "field");
    q.placeholder = "Search chats";
    const list = el("div", "pick");
    const picked = new Set();
    const draw = () => {
      const f = q.value.trim().toLowerCase();
      list.replaceChildren(...chats.filter((c) => !f || c.title.toLowerCase().includes(f)).slice(0, 50).map((c) => {
        const row = el("label", "pickrow");
        const box = el("input");
        box.type = "checkbox";
        box.checked = picked.has(c.id);
        box.addEventListener("change", () => (box.checked ? picked.add(c.id) : picked.delete(c.id)));
        row.append(box, avatar(c.title, c.kind), el("span", null, c.title));
        return row;
      }));
    };
    q.addEventListener("input", draw);
    card.append(q, list);
    draw();
    buttons(card, close, "Forward", () => {
      if (!picked.size) return;
      act(`Forwarded to ${picked.size} chat${picked.size > 1 ? "s" : ""}`, "forward", { conv: current.id, id: String(m.id), targets: [...picked] });
    });
    setTimeout(() => q.focus(), 0);
  });
}

async function historyDialog(m) {
  let versions = [];
  try {
    versions = await invoke("versions", { conv: current.id, id: m.id });
  } catch (e) {
    return toast(`Couldn't read the history: ${e}`);
  }
  modal("Edit history", (card, close) => {
    const list = el("div", "history");
    if (!versions.length) list.appendChild(el("p", "hint", "No earlier version was seen by this app."));
    for (const v of versions) {
      const item = el("div", "version");
      item.appendChild(el("div", "meta", v.edited ? "Earlier version" : "First version"));
      const body = el("div", "body");
      body.innerHTML = v.html; // sanitized in Rust
      item.appendChild(body);
      list.appendChild(item);
    }
    const now = el("div", "version");
    now.appendChild(el("div", "meta", "Now"));
    const body = el("div", "body");
    if (m.deleted) body.appendChild(el("span", "deleted", "Deleted"));
    else body.innerHTML = m.html;
    now.appendChild(body);
    list.appendChild(now);
    card.appendChild(list);
    const row = el("div", "btns");
    const ok = el("button", "btn primary", "Close");
    ok.addEventListener("click", close);
    row.appendChild(ok);
    card.appendChild(row);
  });
}

let toastTimer;
function toast(text) {
  let t = $("toast");
  if (!t) {
    t = el("div", "toast");
    t.id = "toast";
    document.body.appendChild(t);
  }
  t.textContent = text;
  t.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => (t.hidden = true), 3500);
}

// images: the thumbnail is in the bubble, the original opens on a click;
// one that fails to load becomes a placeholder
$("msgs").addEventListener("click", (e) => {
  const img = e.target.closest("img.pic");
  if (!img) return;
  toast("Opening the image…");
  invoke("open_image", { full: img.dataset.full }).catch((err) => toast(`Couldn't open it: ${err}`));
});
$("msgs").addEventListener("error", (e) => {
  if (e.target.tagName !== "IMG") return;
  if (BENCH) invoke("ready", { what: "image failed", at: Date.now() });
  e.target.replaceWith(el("span", "imgph", "Image unavailable"));
}, true);
$("msgs").addEventListener("load", (e) => {
  if (BENCH && e.target.tagName === "IMG") invoke("ready", { what: "image shown", at: Date.now() });
}, true);

// at the bottom, the chat stays there when the composer grows or shrinks
let stuck = true;
new ResizeObserver(() => {
  if (stuck) $("messages").scrollTop = $("messages").scrollHeight;
}).observe(document.querySelector(".composer"));

$("messages").addEventListener("scroll", (e) => {
  const box = e.target;
  stuck = box.scrollHeight - box.scrollTop - box.clientHeight < 40;
  if (stuck && atNewest && unseen) {
    unseen = 0;
    drawJump();
  }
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
  drawSeen();
  if (atBottom) box.scrollTop = box.scrollHeight;
  else {
    unseen += here.filter((m) => m.new && !m.row.mine && !m.row.event).length;
    drawJump();
  }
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
// A rich editor (contenteditable): Teams' formatting, @mentions as chips,
// attachments listed under it (their bytes stay in Rust), scheduled send.
// Each chat keeps its draft while the app runs, as in the TUI.

const compose = $("compose");
let typingSent = 0;
let attachments = []; // { path, name, image }
const drafts = new Map(); // chat id -> { html, attachments }

if (LIVE) {
  compose.contentEditable = "true";
  compose.dataset.placeholder = "Type a message";
  for (const b of document.querySelectorAll(".composer .tools button")) b.disabled = false;
}

// textContent, not innerText: that one depends on layout
const isEmpty = () => !compose.textContent.trim() && !compose.querySelector(".mention");
const placeholder = () => compose.classList.toggle("blank", isEmpty());
placeholder();

function setEditor(html) {
  compose.innerHTML = html || "";
  placeholder();
}

// the composer's HTML for sending: chips become "@Name" (the core makes
// them Teams mentions), with the people they stand for
function composed() {
  const copy = compose.cloneNode(true);
  const people = [];
  for (const chip of copy.querySelectorAll(".mention")) {
    const name = chip.dataset.name || chip.textContent.replace(/^@/, "");
    if (chip.dataset.mri) people.push({ name, mri: chip.dataset.mri });
    chip.replaceWith(document.createTextNode("@" + name));
  }
  return { html: copy.innerHTML, people };
}

// leaving a chat keeps what was being written; coming back restores it
function stashDraft(chat) {
  if (!chat) return;
  if (isEmpty() && !attachments.length) drafts.delete(chat.id);
  else drafts.set(chat.id, { html: compose.innerHTML, attachments });
}
function restoreDraft(chat) {
  const d = drafts.get(chat.id);
  setEditor(d ? d.html : "");
  attachments = d ? d.attachments : [];
  drawAttachments();
}

compose.addEventListener("input", () => {
  placeholder();
  mentionPopup();
  // Teams repeats "typing" while it goes on; every 3 s is enough
  if (current && !isEmpty() && Date.now() - typingSent > 3000) {
    typingSent = Date.now();
    invoke("typing", { conv: current.id }).catch(() => {});
  }
});

compose.addEventListener("keydown", (e) => {
  if (mention && mentionKey(e)) return;
  const fmt = !$("fmt").hidden;
  if (e.key === "Enter" && !e.isComposing && (e.ctrlKey || (!e.shiftKey && !fmt))) {
    // with the formatting bar open Enter is a new line and Ctrl+Enter sends, as in Teams
    e.preventDefault();
    sendNow();
  } else if (e.key === "Escape" && context) {
    if (context.kind === "edit") setEditor("");
    setContext(null);
  } else if (e.key === "ArrowUp" && isEmpty() && LIVE) {
    // as in Teams: up in an empty box edits your last message
    const last = [...msgs].reverse().find((m) => m.mine && !m.event && !m.deleted && !m.pending && !m.failed);
    if (last) {
      e.preventDefault();
      setContext("edit", last);
    }
  }
});

// pasting: an image becomes an attachment, anything else plain text
compose.addEventListener("paste", async (e) => {
  const file = [...(e.clipboardData.files || [])].find((f) => f.type.startsWith("image/"));
  e.preventDefault();
  if (!file) {
    document.execCommand("insertText", false, e.clipboardData.getData("text/plain"));
    return;
  }
  const data = await new Promise((ok) => {
    const r = new FileReader();
    r.onload = () => ok(String(r.result).split(",")[1]);
    r.readAsDataURL(file);
  });
  try {
    attachments.push(await invoke("paste_image", { data }));
    drawAttachments();
  } catch (err) {
    toast(`Couldn't paste the image: ${err}`);
  }
});

const escapeHtml = (t) => t.replace(/[&<>"]/g, (c) => `&#${c.charCodeAt(0)};`);
$("send").addEventListener("click", () => sendNow());

// ---- formatting --------------------------------------------------------------

const FORMAT = [
  ["B", "Bold (Ctrl+B)", () => document.execCommand("bold")],
  ["I", "Italic (Ctrl+I)", () => document.execCommand("italic")],
  ["U", "Underline (Ctrl+U)", () => document.execCommand("underline")],
  ["S", "Strikethrough", () => document.execCommand("strikeThrough")],
  ["•", "Bulleted list", () => document.execCommand("insertUnorderedList")],
  ["1.", "Numbered list", () => document.execCommand("insertOrderedList")],
  ["❝", "Quote", () => document.execCommand("formatBlock", false, "blockquote")],
  ["</>", "Code", () => document.execCommand("formatBlock", false, "pre")],
  ["🔗", "Insert link", () => linkDialog()],
  ["⌫", "Clear formatting", () => { document.execCommand("removeFormat"); document.execCommand("formatBlock", false, "div"); }],
];
for (const [label, title, run] of FORMAT) {
  const b = el("button", "fbtn", label);
  b.title = title;
  b.addEventListener("mousedown", (e) => e.preventDefault()); // keep the selection
  b.addEventListener("click", () => {
    compose.focus();
    run();
    placeholder();
  });
  $("fmt").appendChild(b);
}
$("fmt-toggle").addEventListener("click", () => {
  $("fmt").hidden = !$("fmt").hidden;
  $("fmt-toggle").classList.toggle("on", !$("fmt").hidden);
  compose.focus();
});

function linkDialog() {
  const sel = window.getSelection();
  const range = sel.rangeCount ? sel.getRangeAt(0).cloneRange() : null;
  modal("Insert link", (card, close) => {
    const url = el("input", "field");
    url.placeholder = "https://";
    card.appendChild(url);
    buttons(card, close, "Insert", () => {
      const href = url.value.trim();
      if (!/^(https?:|mailto:)/.test(href)) return toast("Only web and mail links");
      compose.focus();
      if (range) {
        sel.removeAllRanges();
        sel.addRange(range);
      }
      if (range && !range.collapsed) document.execCommand("createLink", false, href);
      else document.execCommand("insertHTML", false, `<a href="${escapeHtml(href)}">${escapeHtml(href)}</a>`);
    });
    setTimeout(() => url.focus(), 0);
  });
}

// ---- @mentions ---------------------------------------------------------------

let mention = null; // { node, start, list, at }

// "@word" right before the caret, in a text node
function mentionQuery() {
  const sel = window.getSelection();
  if (!sel.rangeCount || !sel.isCollapsed) return null;
  const node = sel.anchorNode;
  if (!node || node.nodeType !== 3 || !compose.contains(node)) return null;
  const before = node.textContent.slice(0, sel.anchorOffset);
  const m = before.match(/(?:^|\s)@([^\s@]{0,30})$/);
  return m ? { node, start: sel.anchorOffset - m[1].length - 1, q: m[1].toLowerCase(), end: sel.anchorOffset } : null;
}

function mentionPopup() {
  closeMention();
  const q = mentionQuery();
  if (!q) return;
  const list = info.members
    .filter(([mri, name]) => name && mri !== window.__TTUYRMSH_ME__)
    .filter(([, name]) => !q.q || name.toLowerCase().split(/\s+/).some((w) => w.startsWith(q.q)) || name.toLowerCase().includes(q.q))
    .slice(0, 8);
  if (!list.length) return;
  const pop = el("div", "menu mention-pop");
  pop.id = "mention-pop";
  list.forEach(([mri, name], i) => {
    const b = el("button", "mi" + (i === 0 ? " sel" : ""));
    b.append(avatar(name, "one"), el("span", null, name));
    b.addEventListener("mousedown", (e) => {
      e.preventDefault();
      pickMention(i);
    });
    pop.appendChild(b);
  });
  document.body.appendChild(pop);
  const r = $("compose").getBoundingClientRect();
  pop.style.left = r.left + "px";
  pop.style.top = r.top - pop.offsetHeight - 6 + "px";
  mention = { ...q, list, at: 0 };
}

function closeMention() {
  const p = $("mention-pop");
  if (p) p.remove();
  mention = null;
}

function mentionKey(e) {
  if (e.key === "ArrowDown" || e.key === "ArrowUp") {
    mention.at = (mention.at + (e.key === "ArrowDown" ? 1 : mention.list.length - 1)) % mention.list.length;
    [...$("mention-pop").children].forEach((b, i) => b.classList.toggle("sel", i === mention.at));
  } else if (e.key === "Enter" || e.key === "Tab") {
    pickMention(mention.at);
  } else if (e.key === "Escape") {
    closeMention();
  } else {
    return false;
  }
  e.preventDefault();
  return true;
}

function pickMention(i) {
  const { node, start, end, list } = mention;
  const [mri, name] = list[i];
  closeMention();
  const range = document.createRange();
  range.setStart(node, start);
  range.setEnd(node, end);
  range.deleteContents();
  const chip = el("span", "mention", name);
  chip.contentEditable = "false";
  chip.dataset.mri = mri;
  chip.dataset.name = name;
  const space = document.createTextNode("\u00a0");
  range.insertNode(space);
  range.insertNode(chip);
  const sel = window.getSelection();
  sel.removeAllRanges();
  const after = document.createRange();
  after.setStartAfter(space);
  sel.addRange(after);
  placeholder();
}

// ---- emoji -------------------------------------------------------------------

let emojiList = null;

async function emojiPicker(anchor, pick) {
  if (!emojiList) emojiList = await invoke("emoji").catch(() => QUICK);
  closeMenu();
  const pop = el("div", "menu emoji-pop");
  pop.id = "menu";
  const q = el("input", "field");
  q.placeholder = "Search emoji";
  const grid = el("div", "emoji-grid");
  const draw = () => {
    const f = q.value.trim().toLowerCase();
    grid.replaceChildren(...emojiList.filter(([name]) => !f || name.includes(f)).slice(0, 240).map(([name, emoji]) => {
      const b = el("button", "qr", emoji);
      b.title = name;
      b.addEventListener("mousedown", (e) => e.preventDefault());
      b.addEventListener("click", () => {
        closeMenu();
        pick(name, emoji);
      });
      return b;
    }));
  };
  q.addEventListener("input", draw);
  pop.append(q, grid);
  draw();
  document.body.appendChild(pop);
  const r = anchor.getBoundingClientRect();
  pop.style.left = Math.max(8, Math.min(r.right - pop.offsetWidth, innerWidth - pop.offsetWidth - 8)) + "px";
  pop.style.top = (r.top - pop.offsetHeight - 6 > 8 ? r.top - pop.offsetHeight - 6 : r.bottom + 6) + "px";
  q.focus();
}

let savedRange = null;
compose.addEventListener("blur", () => {
  const sel = window.getSelection();
  if (sel.rangeCount && compose.contains(sel.anchorNode)) savedRange = sel.getRangeAt(0).cloneRange();
});

$("emoji-btn").addEventListener("click", (e) => emojiPicker(e.currentTarget, (_, emoji) => {
  compose.focus();
  if (savedRange) {
    const sel = window.getSelection();
    sel.removeAllRanges();
    sel.addRange(savedRange);
  }
  document.execCommand("insertText", false, emoji);
  placeholder();
}));

// ---- attachments -------------------------------------------------------------

$("attach").addEventListener("click", async () => {
  try {
    attachments.push(...(await invoke("pick_files")));
    drawAttachments();
  } catch (e) {
    toast(`Couldn't attach: ${e}`);
  }
});

function drawAttachments() {
  const box = $("attachments");
  box.hidden = !attachments.length;
  box.replaceChildren(...attachments.map((a, i) => {
    const chip = el("span", "chip");
    chip.append(icon(a.image ? "smiley" : "paperclip"), el("span", null, a.name));
    const x = el("button", "x", "×");
    x.title = "Remove";
    x.addEventListener("click", () => {
      attachments.splice(i, 1);
      drawAttachments();
    });
    chip.appendChild(x);
    return chip;
  }));
}

// ---- replying and editing ----------------------------------------------------

let context = null; // { kind: "reply" | "edit", m }

function setContext(kind, m) {
  context = kind ? { kind, m } : null;
  const bar = $("context");
  bar.hidden = !context;
  if (!context) return;
  $("context-text").textContent = kind === "edit" ? "Editing your message" : `Replying to ${m.sender || "yourself"}: ${textOf(m).slice(0, 120)}`;
  if (kind === "edit") setEditor(m.html); // sanitized in Rust
  compose.focus();
}
$("context-x").addEventListener("click", () => {
  if (context && context.kind === "edit") setEditor("");
  setContext(null);
});

// ---- sending -----------------------------------------------------------------

$("schedule").addEventListener("click", (e) => {
  if (isEmpty() && !attachments.length) return toast("Write the message first");
  const at = (d) => () => sendNow(d.getTime());
  const day = (plus, h) => {
    const d = new Date();
    d.setDate(d.getDate() + plus);
    d.setHours(h, 0, 0, 0);
    return d;
  };
  const monday = new Date();
  monday.setDate(monday.getDate() + ((8 - monday.getDay()) % 7 || 7));
  monday.setHours(9, 0, 0, 0);
  const label = (d) => d.toLocaleString([], { weekday: "short", day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" });
  const today17 = day(0, 17);
  showMenu([
    today17 > Date.now() + 5 * 60e3 && { label: `Later today · ${label(today17)}`, act: at(today17) },
    { label: `Tomorrow · ${label(day(1, 9))}`, act: at(day(1, 9)) },
    { label: `Next Monday · ${label(monday)}`, act: at(monday) },
    { label: "Custom time…", act: () => scheduleDialog() },
  ].filter(Boolean), e.currentTarget);
});

function scheduleDialog() {
  modal("Schedule send", (card, close) => {
    const when = el("input", "field");
    when.type = "datetime-local";
    const d = new Date(Date.now() + 60 * 60e3);
    d.setMinutes(0, 0, 0);
    when.value = new Date(d - d.getTimezoneOffset() * 60e3).toISOString().slice(0, 16);
    card.appendChild(when);
    buttons(card, close, "Schedule", () => {
      const ms = new Date(when.value).getTime();
      if (!(ms > Date.now())) return toast("That time has passed");
      sendNow(ms);
    });
  });
}

async function sendNow(atMs) {
  if (!LIVE || !current || (isEmpty() && !attachments.length)) return;
  const chat = current;
  const ctx = context;
  const { html: raw, people } = composed();
  const files = attachments;
  setEditor("");
  attachments = [];
  drawAttachments();
  drafts.delete(chat.id);
  typingSent = 0;
  setContext(null);
  closeMention();
  if (ctx && ctx.kind === "edit") {
    const m = ctx.m;
    const before = m.html;
    m.html = (await invoke("draft", { html: raw })).html;
    m.edited = true;
    redrawMsg(m);
    try {
      m.html = await invoke("edit", { conv: chat.id, id: String(m.id), html: raw, people });
      redrawMsg(m);
    } catch (e) {
      m.html = before;
      redrawMsg(m);
      toast(`Couldn't edit: ${e}`);
    }
    return;
  }
  const { html, cmid } = await invoke("draft", { html: raw });
  const reply = ctx && ctx.kind === "reply"
    ? { id: String(ctx.m.id), mri: ctx.m.sender_mri, name: ctx.m.sender, html: ctx.m.html }
    : null;
  if (atMs) {
    try {
      await invoke("send", { conv: chat.id, html: raw, people, cmid, reply, attachments: files, atMs });
      toast(`Scheduled for ${new Date(atMs).toLocaleString([], { weekday: "short", hour: "2-digit", minute: "2-digit" })}`);
      loadScheduled();
    } catch (e) {
      toast(`Couldn't schedule: ${e}`);
      setEditor(raw);
    }
    return;
  }
  if (!atNewest) await openChat(chat.id); // what you send goes at the bottom
  if (chat !== current) return;
  const now = Date.now();
  const quote = reply ? `<blockquote><b>${escapeHtml(reply.name)}</b><br>${escapeHtml(textOf(ctx.m).slice(0, 120))}</blockquote>` : "";
  const echo = {
    id: now, cmid, sender: "", mine: true, ms: now, html: quote + html, edited: false, deleted: false, reactions: [],
    files: files.map((f) => ({ name: f.name, kind: f.image ? "image" : "", url: null })),
    pending: true, raw, people, reply, attachments: files,
  };
  msgs.push(echo);
  $("msgs").appendChild(item(msgs.length - 1));
  const box = $("messages");
  box.scrollTop = box.scrollHeight;
  deliver(chat, echo);
}

async function deliver(chat, echo) {
  try {
    if (chat.fresh) {
      // a new group: made now, with its first message
      const id = await invoke("create_group", { members: chat.fresh.members, topic: chat.fresh.topic || null });
      delete chat.fresh;
      chat.id = id;
      chat.key = id;
      drawChats();
    }
    await invoke("send", { conv: chat.id, html: echo.raw, people: echo.people, cmid: echo.cmid, reply: echo.reply, attachments: echo.attachments, atMs: null });
  } catch (e) {
    if (BENCH) invoke("ready", { what: `send failed: ${e}`, at: Date.now() });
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

$("join").addEventListener("click", () => {
  if (current) invoke("join", { conv: current.id }).catch((e) => toast(`Couldn't join: ${e}`));
});

// ---- start -----------------------------------------------------------------

(async () => {
  invoke("ready", { what: "script start", at: Date.now() });
  // the first screen's chats come with the page (no IPC round trip while
  // WebKit is still busy loading it); later refreshes ask for them
  chats = window.__TTUYRMSH_CHATS__ || (await invoke("chats"));
  delete window.__TTUYRMSH_CHATS__;
  drawChats();
  if (LIVE) invoke("saved_ids").then((ids) => {
    savedIds = new Set(ids);
    $("n-saved").textContent = ids.length || "";
  }, () => {});
  report("chat list");
  loadSections();
  setInterval(loadSections, 5 * 60e3); // moved in another client meanwhile
  loadScheduled();
  setInterval(loadScheduled, 60e3);
  loadMe();
  setInterval(loadMe, 5 * 60e3);
  // benchmark: read every panel once, as a check against the real account
  if (Number(new URLSearchParams(location.search).get("panels"))) {
    for (const [cmd, args] of [["saved_list", {}], ["reminders_list", {}], ["calls_list", {}], ["scheduled_list", {}],
      ["agenda", { fromMs: weekStart.getTime(), toMs: weekStart.getTime() + 7 * 864e5 }],
      ["presence", { mris: [window.__TTUYRMSH_ME__] }], ["profile", { mri: window.__TTUYRMSH_ME__ }], ["people_search", { q: "a" }]]) {
      const t = Date.now();
      await invoke(cmd, args).then((l) => report(`${cmd}: ${Array.isArray(l) ? l.length : Object.keys(l).length} in ${Date.now() - t} ms`), (e) => report(`${cmd} failed: ${e}`));
    }
  }
  if (LIVE) {
    invoke("reminders_list").then((l) => ($("n-reminders").textContent = l.filter((r) => !r.done_ms).length || ""), () => {});
  }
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
  if (BENCH) invoke("ready", { what: `images in the page: ${document.querySelectorAll("img.pic").length}`, at: Date.now() });
  if (pages) report(`scrolled ${loadedTotal} messages, ${$("msgs").children.length} in the page`);
  // benchmark: type and send this many messages here
  const sends = Number(new URLSearchParams(location.search).get("send") || 0);
  for (let i = 0; i < sends; i++) {
    await new Promise((r) => setTimeout(r, 4000));
    setEditor(`<b>ttuyrmsh</b> gui send <i>${i + 1}</i>`);
    invoke("ready", { what: `sending ${i + 1}`, at: Date.now() });
    await sendNow();
  }
})();
