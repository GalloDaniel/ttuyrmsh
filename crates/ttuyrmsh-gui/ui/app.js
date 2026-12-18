// ttuyrmsh-gui: the page draws, Rust keeps the data. Messages come in
// pages from the disk cache; message HTML arrives already sanitized.
"use strict";

translatePage(document.body);

const invoke = window.__TAURI__.core.invoke;
const $ = (id) => document.getElementById(id);
const PAGE = 40;
// started by the benchmark (it opens a chat): report when things show
const BENCH = location.hash !== "";
// WebKitGTK: its scrollbars are ours (style.css)
document.documentElement.classList.toggle("gtk", !/Chrome|Macintosh/.test(navigator.userAgent));
// a session and the network (not the benchmark's offline mode)
const LIVE = !!window.__TTUYRMSH_LIVE__;

let chats = [];
let current = null;   // chat row
let msgs = [];        // rows of the open chat, oldest first
let loading = false;
let reported = new Set();
let info = { pinned: new Set(), members: [], meeting: false, horizons: [] }; // of the open chat
let newLineId = null;   // the first unread message when the chat opened: a line goes above it
let landing = null;     // { line, readMs, top } from a chat's opening until the reader moves it (land)
let stuck = true;       // at the bottom, the chat stays there when the composer grows or shrinks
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

// addresses that had no photo to give: not asked for again for now
const noPhoto = new Set();

// where the photo is: of a person (`who`: their mri, or an address), or of
// the chat `id` (the other person's in a one-on-one, the group's own)
function photoOf(who, id, big) {
  if (!who && id) {
    const c = chats.find((x) => x.id === id);
    if (c && c.kind !== "one") return c.picture || null;
    who = c && c.key;
  }
  const person = /^8:orgid:([\w-]+)$/.exec(who || "")?.[1] || (/^[\w.+'-]+@[\w.-]+$/.test(who || "") && who);
  return person && window.__TTUYRMSH_PERSON__ ? window.__TTUYRMSH_PERSON__ + (big ? "big/" : "") + person : null;
}

// over the initials, which show until it comes, or stay when there is none
function putPhoto(a, src) {
  if (!src || noPhoto.has(src)) return;
  const i = el("img", "photo");
  i.alt = "";
  i.loading = "lazy"; // only those near the screen
  i.decoding = "async";
  i.draggable = false;
  // once more a little later (Graph may have said "too many" while a
  // chat's photos came at once), then the initials for this run
  i.addEventListener("error", () => {
    if (!i.dataset.again) {
      i.dataset.again = "1";
      i.style.visibility = "hidden";
      return setTimeout(() => i.isConnected && (i.src = `${src}${src.includes("?") ? "&" : "?"}again`), 4000);
    }
    noPhoto.add(src);
    i.remove();
  });
  i.addEventListener("load", () => (i.style.visibility = ""));
  i.src = src;
  a.appendChild(i);
}

// `id`: the chat's, whose own icon (if you gave it one) takes the usual's
// place; `who`: the person's mri or address, for their photo
function avatar(name, kind, id, who, big) {
  const a = el("div", "avatar");
  const [bg, fg] = COLORS[hash(name) % COLORS.length];
  a.style.background = bg;
  a.style.color = fg;
  if (id && icons[id]) a.appendChild(icon(icons[id]));
  else if (kind === "group") a.appendChild(icon("users-three"));
  else if (kind === "meeting") a.appendChild(icon("calendar-blank"));
  else if (kind === "notes") a.appendChild(icon("note-pencil"));
  else a.textContent = initials(name);
  if (!(id && icons[id]) && kind !== "notes") putPhoto(a, photoOf(who, id, big));
  return a;
}

const sameDay = (a, b) => a.toDateString() === b.toDateString();

function listTime(ms) {
  if (!ms) return "";
  const d = new Date(ms), now = new Date();
  if (sameDay(d, now)) return dateText(d, { hour: HOUR, minute: "2-digit" });
  if (now - d < 6 * 864e5) return dateText(d, { weekday: "short" });
  return dateText(d, { day: "2-digit", month: "2-digit" });
}

function dayLabel(d) {
  const now = new Date();
  if (sameDay(d, now)) return t("Today");
  if (sameDay(d, new Date(now - 864e5))) return t("Yesterday");
  return dateText(d, { weekday: "long", day: "numeric", month: "long", year: d.getFullYear() === now.getFullYear() ? undefined : "numeric" });
}

function report(what) {
  if (reported.has(what)) return;
  reported.add(what);
  // after the frame that shows it is painted
  requestAnimationFrame(() => setTimeout(() => invoke("ready", { what, at: Date.now() }), 0));
}

// ---- chat list ---------------------------------------------------------------

// the column folds to a strip: Mentions, Saved, Reminders and a button per section,
// whose chats come out beside it under the mouse
function foldList(shut) {
  localStorage.setItem("listShut", shut ? "1" : "0");
  document.body.classList.toggle("list-shut", shut);
  $("list-fold").title = shut ? t("Show the chats") : t("Hide the chats");
  closeFly();
  drawStrip();
}
$("list-fold").addEventListener("click", () => foldList(!document.body.classList.contains("list-shut")));

const secName = (sec) => (sec.kind === "user" ? sec.name : t(sec.name));

// two letters: a word's first two, or the first of the first two words
function secLetters(name) {
  const words = name.split(/[^\p{L}\p{N}]+/u).filter(Boolean);
  const two = words.length > 1 ? [...words[0]][0] + [...words[1]][0] : [...(words[0] || name)].slice(0, 2).join("");
  return two.toUpperCase();
}

function stripButton(title, inside, n) {
  const b = el("button", "strip-btn");
  b.title = title;
  b.append(inside);
  if (n) b.appendChild(el("b", "btn-n", n > 99 ? "99+" : String(n)));
  return b;
}

function drawStrip() {
  if (!document.body.classList.contains("list-shut")) return $("strip").replaceChildren();
  const saved = stripButton(t("Saved"), icon("bookmark-simple"));
  saved.classList.add("strip-saved");
  saved.classList.toggle("on", side === "saved");
  saved.addEventListener("click", () => toggleSide("saved"));
  const all = [saved];
  if (mentionsNew || side === "mentions") {
    const b = stripButton(t("Mentions"), icon("at"), mentionsNew);
    b.classList.add("strip-mentions");
    b.classList.toggle("on", side === "mentions");
    b.addEventListener("click", () => toggleSide("mentions"));
    all.unshift(b);
  }
  if (remindersOpen) {
    const b = stripButton(t("Reminders"), icon("clock"), remindersOpen);
    b.addEventListener("click", () => showPanel("reminders"));
    all.push(b);
  }
  all.push(el("span", "strip-line"));
  for (const { sec, list } of sectionLists()) {
    if (!list.length) continue;
    const inside = icons[sec.id] ? icon(icons[sec.id]) : sec.kind === "recent" ? icon("chat-circle-text") : document.createTextNode(secLetters(sec.name));
    const b = stripButton("", inside, list.filter((c) => c.unread).length);
    b.setAttribute("aria-label", secName(sec));
    b.dataset.fly = "sec:" + sec.id;
    b.classList.toggle("on", !!current && list.includes(current));
    b.addEventListener("click", () => openFly(b));
    all.push(b);
  }
  $("strip").replaceChildren(...all);
}

// ---- what comes out of a strip, under the mouse: a section's chats, an event
// [data-fly="kind:id"] opens it; FLY[kind](id) fills it, null: nothing (any more)
const FLY = {
  sec: (id) => {
    const got = sectionLists().find((x) => x.sec.id === id);
    if (!got || !got.list.length) return null;
    const ul = el("ul", "fly-chats");
    ul.append(...got.list.map(chatRow));
    ul.addEventListener("click", (e) => {
      const li = e.target.closest(".chat");
      if (li && !e.target.closest(".more")) closeFly();
      chatClick(e);
    });
    ul.addEventListener("contextmenu", chatContext);
    ul.addEventListener("scroll", () => fillRows(ul), { passive: true });
    return [el("h3", null, secName(got.sec)), ul];
  },
};
let flyKey = null, flyTimer;

function openFly(anchor) {
  clearTimeout(flyTimer);
  const key = anchor.dataset.fly;
  if (key === flyKey) return;
  closeFly();
  const right = !!anchor.closest("#agenda");
  const box = el("section", "fly" + (right ? " right" : ""));
  box.id = "fly";
  document.body.appendChild(box);
  flyKey = key;
  if (!fillFly()) return;
  // level with its button, up a little when it would not fit; offsets, not
  // rectangles: they do not change with the zoom
  const pane = anchor.offsetParent;
  let y = anchor.offsetTop - anchor.closest(".strip").scrollTop;
  for (let p = pane; p && p !== document.body; p = p.offsetParent) y += p.offsetTop;
  box.style.marginTop = Math.max(8, Math.min(y, document.body.clientHeight - box.offsetHeight - 8)) + "px";
}

function fillFly() {
  const box = $("fly");
  if (!box) return false;
  const at = flyKey.indexOf(":");
  const got = FLY[flyKey.slice(0, at)](flyKey.slice(at + 1));
  if (!got) return closeFly();
  const top = box.querySelector("ul")?.scrollTop || 0;
  box.replaceChildren(...got);
  const ul = box.querySelector("ul.fly-chats");
  if (top) box.querySelector("ul").scrollTop = top;
  if (ul) fillRows(ul);
  return true;
}

function closeFly() {
  clearTimeout(flyTimer);
  flyKey = null;
  $("fly")?.remove();
  return false;
}

// by what is under the mouse, not by leaving the button: a sync may draw
// the strip again meanwhile
document.addEventListener("mouseover", (e) => {
  const anchor = e.target.closest("[data-fly]");
  if (!flyKey && !anchor) return clearTimeout(flyTimer);
  clearTimeout(flyTimer);
  if (e.target.closest("#fly, #menu, #submenu") || (anchor && anchor.dataset.fly === flyKey)) return;
  if (anchor) flyTimer = setTimeout(() => anchor.isConnected && openFly(anchor), flyKey ? 60 : 120);
  else flyTimer = setTimeout(closeFly, 250);
});
document.documentElement.addEventListener("mouseleave", () => {
  clearTimeout(flyTimer);
  if (flyKey) flyTimer = setTimeout(closeFly, 250);
});
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && flyKey) {
    e.stopPropagation();
    closeFly();
  }
}, true);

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

// A chat's row starts empty, at its height, and is filled when it comes near
// the screen (`fillRows`): 300 full ones took 37 MB and most of the start-up.
function chatRow(c) {
  const li = el("li", "chat hollow" + (c.unread ? " unread" : "") + (current && current.id === c.id ? " on" : ""));
  li.setAttribute("role", "option");
  li.setAttribute("aria-label", c.title);
  li.dataset.id = c.id;
  li.chat = c;
  return li;
}

// the empty rows of `ul` on screen or less than a screen away
function fillRows(ul) {
  if (!ul.querySelector(".hollow")) return;
  const box = ul.getBoundingClientRect();
  const from = box.top - box.height, to = box.bottom + box.height;
  const near = [];
  for (const li of ul.children) {
    const r = li.getBoundingClientRect();
    if (r.top > to) break;
    if (r.bottom >= from && li.classList.contains("hollow")) near.push(li);
  }
  near.forEach(fillRow);
}

function fillRow(li) {
  const c = li.chat;
  li.classList.remove("hollow");
  li.removeAttribute("aria-label");
  const draft = drafts.get(c.id) && !(current && current.id === c.id);
  // the core writes "You: " before your own last message
  const preview = c.preview.startsWith("You: ") ? t("You") + ": " + c.preview.slice(5) : c.preview;
  const prev = el("span", "prev", preview);
  if (draft) prev.replaceChildren(el("b", "draft", t("Draft ")), document.createTextNode(preview));
  const name = el("span", "name");
  name.appendChild(el("span", "t", c.title));
  if (c.muted) name.appendChild(icon("bell-slash"));
  for (const t of c.tags) name.appendChild(el("span", "tag", "#" + t));
  // as the TUI's: a talkback with Claude (dim), a reply waiting (strong)
  if (c.claude && !c.unread) {
    const s = icon("sparkle");
    s.classList.add("ai", c.claude === 2 ? "wait" : "talk");
    s.setAttribute("title", c.claude === 2 ? t("A reply by Claude waits here") : t("You talked to Claude about this chat"));
    name.appendChild(s);
  }
  const more = el("button", "icon-btn more");
  more.title = t("More options");
  more.appendChild(icon("dots-three"));
  const av = avatar(c.title, c.kind, c.id);
  if (c.kind === "one" && presences.has(c.key)) av.appendChild(badge(presences.get(c.key)));
  if (li.grip) {
    const grip = el("span", "grip");
    grip.title = t("Drag to reorder");
    grip.appendChild(icon("dots-six-vertical"));
    li.appendChild(grip);
  }
  li.append(av, name, el("span", "when", listTime(c.ms)), prev, more);
}

function sectionOf(id) {
  return sections.find((s) => s.kind !== "recent" && s.items.includes(id));
}

// the sections, each with the chats it shows: one chat in one section
function sectionLists() {
  const byId = new Map(chats.map((c) => [c.id, c]));
  const placed = new Set();
  return (sections.length ? sections : [{ id: "recent", name: "Chats", kind: "recent", items: [] }]).map((sec) => {
    let list;
    if (sec.kind === "recent") {
      list = chats.filter((c) => !placed.has(c.id) && !c.hidden);
    } else {
      list = sec.items.map((id) => byId.get(id)).filter((c) => c && !c.hidden && !placed.has(c.id));
      if (sec.sort === "recent") list.sort((x, y) => y.ms - x.ms);
      else if (sec.sort === "alpha") list.sort((x, y) => x.title.localeCompare(y.title));
    }
    list.forEach((c) => placed.add(c.id));
    // "Unread only": the open chat stays till another one opens, as Teams
    if (sec.unread) list = list.filter((c) => c.unread || c === current);
    return { sec, list };
  });
}

let listed = !LIVE; // the first start's list came (or none will)
function drawChats() {
  if (sorting) return void (sorting.stale = true); // drawn when the drag ends
  // your own chat, "Your Name (You)" from Rust: "(You)" in your language
  for (const c of chats) {
    if (c.kind !== "notes") continue;
    const you = (s) => (s && s.endsWith(" (You)") ? `${s.slice(0, -6) === "Notes" ? t("Notes") : s.slice(0, -6)} (${t("You")})` : s);
    c.title = you(c.title);
    c.real = you(c.real);
  }
  drawStrip();
  if (flyKey) fillFly();
  const f = fold($("filter").value.trim());
  const ul = $("chats");
  const frag = document.createDocumentFragment();
  if (!chats.length && !listed) return ul.replaceChildren(el("li", "nothing", t("Loading…")));
  if (f || chip || !sections.length) {
    for (const c of chats) if (keeps(c, f)) frag.appendChild(chatRow(c));
    if (!frag.childNodes.length) frag.appendChild(el("li", "nothing", f || chip ? t("No chats match") : t("No chats yet")));
    ul.replaceChildren(frag);
    fillRows(ul);
    return;
  }
  for (const { sec, list } of sectionLists()) {
    // folded with unread chats: bold, with how many, as Teams
    const unread = collapsed.has(sec.id) ? list.filter((c) => c.unread).length : 0;
    const head = el("li", "sec" + (collapsed.has(sec.id) ? " shut" : "") + (unread ? " unread" : ""));
    head.dataset.sec = sec.id;
    head.appendChild(icon("caret-down"));
    if (icons[sec.id]) head.appendChild(Object.assign(icon(icons[sec.id]), { classList: "ico own" }));
    head.appendChild(el("span", "t", secName(sec)));
    if (sec.unread) {
      const only = el("span", "only");
      only.title = t("Unread only");
      only.appendChild(icon("funnel-simple"));
      head.appendChild(only);
    }
    if (LIVE) {
      const more = el("button", "icon-btn more");
      more.title = t("More options");
      more.appendChild(icon("dots-three"));
      head.appendChild(more);
    }
    if (unread) head.appendChild(el("span", "count", String(unread)));
    frag.appendChild(head);
    if (collapsed.has(sec.id)) continue;
    const grips = LIVE && sec.sort === "custom" && sec.kind !== "recent" && list.length > 1;
    for (const c of list) {
      const row = chatRow(c);
      row.grip = grips;
      frag.appendChild(row);
    }
  }
  ul.replaceChildren(frag);
  fillRows(ul);
}
$("chats").addEventListener("scroll", () => fillRows($("chats")), { passive: true });
window.addEventListener("resize", () => fillRows($("chats")));

// -- a section in your own order: its chats are dragged by their dots. With
// pointer events: Tauri keeps the page's own drag and drop for files.
let sorting = null; // {row, sec, next, y, timer, stale}

function sortStart(e) {
  const grip = e.button === 0 && e.target.closest(".grip");
  if (!grip || sorting) return;
  e.preventDefault();
  const row = grip.closest(".chat");
  const sec = sectionOf(row.dataset.id);
  if (!sec) return;
  sorting = { row, sec: sec.id, next: row.nextElementSibling, y: e.clientY };
  row.classList.add("lifted");
  document.body.classList.add("sorting");
  // near the list's edges it scrolls
  sorting.timer = setInterval(() => {
    const ul = $("chats"), r = ul.getBoundingClientRect();
    const by = sorting.y < r.top + 24 ? -8 : sorting.y > r.bottom - 24 ? 8 : 0;
    if (!by) return;
    ul.scrollTop += by;
    sortPlace();
  }, 16);
}

// the section's rows: those beside the lifted one, up to a header
function sortRows() {
  const rows = [];
  for (let n = sorting.row.previousElementSibling; n && n.matches(".chat"); n = n.previousElementSibling) rows.unshift(n);
  for (let n = sorting.row.nextElementSibling; n && n.matches(".chat"); n = n.nextElementSibling) rows.push(n);
  return rows;
}

// the lifted row goes where the mouse is, within its section
function sortPlace() {
  const rows = sortRows();
  if (!rows.length) return;
  const under = rows.find((n) => {
    const r = n.getBoundingClientRect();
    return sorting.y < r.top + r.height / 2;
  });
  if (under) {
    if (under !== sorting.row.nextElementSibling) under.before(sorting.row);
  } else if (rows[rows.length - 1] !== sorting.row.previousElementSibling) rows[rows.length - 1].after(sorting.row);
}

function sortEnd(keep) {
  const { row, sec: id, next, timer, stale } = sorting;
  clearInterval(timer);
  row.classList.remove("lifted");
  document.body.classList.remove("sorting");
  const after = row.nextElementSibling;
  sorting = null;
  if (!keep || after === next) {
    if (stale || after !== next) drawChats();
    return;
  }
  placeInSection(id, row.dataset.id, after && after.matches(".chat") ? after.dataset.id : null);
}

// at once here, then on the server; put back if it says no
async function placeInSection(id, conv, before) {
  const sec = sections.find((x) => x.id === id);
  if (!sec) return drawChats();
  const was = sec.items;
  const items = was.filter((x) => x !== conv);
  const at = before ? items.indexOf(before) : -1;
  items.splice(at < 0 ? items.length : at, 0, conv);
  sec.items = items;
  drawChats();
  try {
    await invoke("section_reorder", { id, conv, before });
  } catch (e) {
    const now = sections.find((x) => x.id === id);
    if (now && now.items === items) now.items = was;
    drawChats();
    toast(t("Couldn't move it: {0}", { 0: e }));
  }
}

$("chats").addEventListener("pointerdown", sortStart);
document.addEventListener("pointermove", (e) => {
  if (!sorting) return;
  if (!(e.buttons & 1)) return sortEnd(true); // let go outside the window
  sorting.y = e.clientY;
  sortPlace();
});
document.addEventListener("pointerup", () => sorting && sortEnd(true));
document.addEventListener("pointercancel", () => sorting && sortEnd(false));
document.addEventListener("keydown", (e) => {
  if (!sorting || e.key !== "Escape") return;
  e.preventDefault();
  e.stopPropagation();
  sortEnd(false);
}, true);

function chatClick(e) {
  if (e.target.closest(".grip")) return; // it is for dragging
  const more = e.target.closest(".more");
  const li = e.target.closest(".chat");
  if (more && li) return chatMenu(chats.find((c) => c.id === li.dataset.id), more);
  if (li) return openChat(li.dataset.id);
}
$("chats").addEventListener("click", (e) => {
  chatClick(e);
  const sec = e.target.closest(".sec");
  if (sec) {
    const id = sec.dataset.sec;
    const more = e.target.closest(".more");
    if (more) return sectionMenu(sections.find((x) => x.id === id), more);
    collapsed.has(id) ? collapsed.delete(id) : collapsed.add(id);
    localStorage.setItem("collapsed", JSON.stringify([...collapsed]));
    drawChats();
  }
});
function chatContext(e) {
  const li = e.target.closest(".chat");
  if (!li) return;
  e.preventDefault();
  chatMenu(chats.find((c) => c.id === li.dataset.id), { x: e.clientX, y: e.clientY });
}
$("chats").addEventListener("contextmenu", chatContext);
$("chats").addEventListener("contextmenu", (e) => {
  const sec = e.target.closest(".sec");
  if (!sec) return;
  e.preventDefault();
  if (LIVE) sectionMenu(sections.find((x) => x.id === sec.dataset.sec), { x: e.clientX, y: e.clientY });
});

$("filter").addEventListener("input", drawChats);
$("filter").addEventListener("keydown", (e) => {
  if (e.key === "Escape") {
    $("filter").value = "";
    $("filters").hidden = true;
    drawChats();
  }
});
// the filter box shows and the button is lit while it does, as Teams'
new MutationObserver(() => $("filter-btn").classList.toggle("on", !$("filters").hidden)).observe($("filters"), { attributes: true, attributeFilter: ["hidden"] });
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

// ---- icons of your own, for sections and groups --------------------------------
// Teams has an emoji for a section and a picture for a group; here, icons as
// the app's own, kept on this computer (the core's `own` table).

let icons = {}; // a section's or a chat's id -> its icon's name in icons.svg
const ICONS = [
  "star", "heart", "crown", "flag", "users-three", "chat-circle-text", "megaphone", "headset",
  "handshake", "briefcase", "buildings", "house", "folder-simple", "book-open", "graduation-cap", "calendar-blank",
  "chart-bar", "money", "shopping-cart", "scales", "target", "trophy", "rocket-launch", "lightbulb",
  "code", "bug", "wrench", "gear-six", "database", "cloud", "robot", "shield-check",
  "lightning", "fire", "leaf", "globe", "truck", "airplane-tilt", "paint-brush", "music-notes",
  "coffee", "pizza", "soccer-ball", "game-controller", "confetti", "paw-print", "sparkle",
];

// the submenu they are picked from; the first cell takes the icon away
function iconGrid(key) {
  const box = el("div", "icon-grid");
  for (const name of ["", ...ICONS]) {
    const b = el("button", (icons[key] || "") === name ? "on" : "");
    b.title = name ? "" : t("No icon of its own");
    b.setAttribute("aria-label", name || t("No icon of its own"));
    b.appendChild(icon(name || "x"));
    b.addEventListener("click", () => {
      closeMenu();
      setIcon(key, name);
    });
    box.appendChild(b);
  }
  return [box, el("div", "icon-note", t("Only you see it, only here."))];
}

async function setIcon(key, name) {
  const was = icons[key];
  const show = (n) => {
    if (n) icons[key] = n;
    else delete icons[key];
    drawChats();
    if (current && current.id === key) headAvatar(current);
  };
  show(name);
  try {
    await invoke("set_icon", { key, icon: name });
  } catch (e) {
    show(was);
    toast(t("Couldn't save: {0}", { 0: e }));
  }
}

// ---- the chat menu -------------------------------------------------------------

function chatMenu(c, anchor) {
  if (!c) return;
  const here = sectionOf(c.id);
  const targets = sections.filter((s) => s.kind !== "recent" && s !== here);
  showMenu([
    c.claude && { icon: "sparkle", label: t("End conversations with Claude"), act: () => endClaude(c) },
    c.unread
      ? { icon: "eye", label: t("Mark as read"), act: () => chatAct(c, () => { c.unread = false; }, "mark_read", { conv: c.id }) }
      : { icon: "eye-slash", label: t("Mark as unread"), act: () => chatAct(c, () => { c.unread = true; }, "chat_unread", { conv: c.id }) },
    LIVE && { icon: "star", label: t("Move to section"), sub: () => [
      ...targets.map((s) => ({ label: s.kind === "user" ? s.name : t(s.name), act: () => moveChat(c, here, s) })),
      { icon: "plus", label: t("New section"), act: () => newSection(c) },
    ] },
    LIVE && here && { icon: "minus-square", label: t("Remove from section"), act: () => moveChat(c, here, null) },
    c.kind !== "notes" && { icon: c.muted ? "bell" : "bell-slash", label: c.muted ? t("Unmute") : t("Mute"), act: () => chatAct(c, () => { c.muted = !c.muted; }, "mute", { conv: c.id, on: !c.muted }) },
    { icon: "link", label: t("Copy link"), act: () => { copy(c.link); toast(t("Link copied")); } },
    "-",
    { icon: c.hidden ? "eye" : "eye-slash", label: c.hidden ? t("Show") : t("Hide"), act: () => chatAct(c, () => { c.hidden = !c.hidden; }, "hide", { conv: c.id, on: !c.hidden }) },
    "-",
    { icon: "pencil-simple", label: t("Nickname…"), act: () => ownDialog(c, t("Nickname"), t("Only you see it, only here. Empty takes it away."), c.title !== c.real ? c.title : "", "set_nick", "nick") },
    (c.kind === "group" || c.kind === "meeting") && { icon: icons[c.id] || "smiley-sticker", label: t("Icon"), sub: () => iconGrid(c.id) },
    { icon: "hash", label: t("Tags…"), act: () => ownDialog(c, t("Tags"), t("Only here: #tag filters the list. Separate with spaces or commas."), c.tags.map((t) => "#" + t).join(" "), "set_tags", "tags") },
    { icon: "sparkle", label: t("Summarize with Claude"), sub: () => summarizeItems(c) },
  ].filter(Boolean), anchor);
}

// at once here, then on the server; put back if it says no
async function chatAct(c, change, cmd, args) {
  if (!LIVE) return toast(t("Offline: showing the cache"));
  const before = { ...c };
  change();
  drawChats();
  try {
    await invoke(cmd, args);
  } catch (e) {
    Object.assign(c, before);
    drawChats();
    toast(t("Couldn't do it: {0}", { 0: e }));
  }
}

async function moveChat(c, from, to) {
  const was = sections.map((s) => ({ ...s, items: [...s.items] }));
  if (from) from.items = from.items.filter((i) => i !== c.id);
  if (to && !to.items.includes(c.id)) to.items.push(c.id);
  drawChats();
  try {
    await invoke("move_chat", { conv: c.id, from: from ? from.id : null, to: to ? to.id : null });
    toast(to ? t("Moved to {0}", { 0: to.name }) : t("Back in Chats"));
  } catch (e) {
    sections = was;
    drawChats();
    toast(t("Couldn't move it: {0}", { 0: e }));
  }
}

function ownDialog(c, title, hint, value, cmd, field) {
  modal(title, (card, close) => {
    card.appendChild(el("p", "hint", hint));
    const input = el("input", "field");
    input.value = value;
    card.appendChild(input);
    buttons(card, close, t("Save"), async () => {
      try {
        chats = await invoke(cmd, { key: c.key, [field]: input.value });
        if (current) current = chats.find((x) => x.id === current.id) || current;
        drawChats();
        if (current && current.id === c.id) $("conv-title").textContent = current.title;
      } catch (e) {
        toast(t("Couldn't save: {0}", { 0: e }));
      }
    });
    setTimeout(() => input.focus(), 0);
  });
}

// as Teams': a section of your own, named; with a chat, the chat goes in it
function newSection(c) {
  if (!LIVE) return toast(t("Offline: showing the cache"));
  modal(t("New section"), (card, close) => {
    const input = el("input", "field");
    input.placeholder = t("Name the section");
    input.maxLength = 50;
    card.appendChild(input);
    const ok = buttons(card, close, t("Create"), async () => {
      const name = input.value.trim();
      if (!name) return;
      try {
        const id = await invoke("section_new", { name });
        await loadSections();
        const sec = sections.find((x) => x.id === id);
        if (c && sec) await moveChat(c, sectionOf(c.id), sec);
        else toast(t("Section {0} made", { 0: name }));
      } catch (e) {
        toast(t("Couldn't do it: {0}", { 0: e }));
      }
    });
    input.addEventListener("keydown", (e) => {
      if (e.key === "Enter") ok.click();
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

// ---- a section's menu, as Teams': what it shows, its order, its name ---------
// Chats has no name of its own nor an order to make: only what it shows.
function sectionMenu(sec, anchor) {
  if (!sec) return;
  const pick = (label, on, change) => ({ label, icon: on ? "check" : el("span", "ico"), act: () => on || changeSection(sec, change) });
  const yours = sec.kind !== "recent";
  showMenu([
    el("div", "mh", t("View")),
    pick(t("All"), !sec.unread, { unread: false }),
    pick(t("Unread only"), sec.unread, { unread: true }),
    ...(yours ? [
      el("div", "mh", t("Sort")),
      pick(t("Custom"), sec.sort === "custom", { sort: "custom" }),
      pick(t("Most recent"), sec.sort === "recent", { sort: "recent" }),
    ] : []),
    "-",
    { icon: icons[sec.id] || "smiley-sticker", label: t("Icon"), sub: () => iconGrid(sec.id) },
    ...(yours ? [
      { icon: "pencil-simple", label: t("Rename section"), act: () => renameSection(sec) },
      { icon: "trash", label: t("Remove section"), act: () => removeSection(sec) },
    ] : []),
  ], anchor);
}

// at once here, then on the server; put back if it says no
async function changeSection(sec, change) {
  const id = sec.id;
  const keep = Object.fromEntries(Object.keys(change).map((k) => [k, sec[k]]));
  Object.assign(sec, change);
  drawChats();
  try {
    await invoke("section_change", { id, ...change });
  } catch (e) {
    // the list may have been read again meanwhile
    const now = sections.find((x) => x.id === id);
    if (now) Object.assign(now, keep);
    drawChats();
    toast(t("Couldn't do it: {0}", { 0: e }));
  }
}

function renameSection(sec) {
  modal(t("Rename section"), (card, close) => {
    const input = el("input", "field");
    input.value = secName(sec);
    input.maxLength = 50;
    card.appendChild(input);
    const ok = buttons(card, close, t("Save"), () => {
      const name = input.value.trim();
      if (name && name !== secName(sec)) changeSection(sec, { name });
    });
    input.addEventListener("keydown", (e) => {
      if (e.key === "Enter") ok.click();
    });
    setTimeout(() => input.select(), 0);
  });
}

function removeSection(sec) {
  confirmDialog(t("Remove section {0}? Its chats go back to Chats.", { 0: secName(sec) }), t("Remove"), async () => {
    const at = sections.findIndex((x) => x.id === sec.id);
    sections = sections.filter((x) => x.id !== sec.id);
    drawChats();
    try {
      await invoke("section_delete", { id: sec.id });
      if (icons[sec.id]) setIcon(sec.id, "");
    } catch (e) {
      if (!sections.some((x) => x.id === sec.id)) sections.splice(at, 0, sec);
      drawChats();
      toast(t("Couldn't do it: {0}", { 0: e }));
    }
  });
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
  if (current && current !== c && schedAt) clearSched(); // a time is for that chat
  if (current && current !== c) stashDraft(current);
  if (current && current !== c && current.fresh && !current.fresh.members.length) {
    chats.splice(chats.indexOf(current), 1);
    drawChats();
  }
  closeResults();
  closePanel();
  if (!sideOpening) closeSide();
  current = c;
  chatOpenings++;
  $("apps-btn").hidden = !(c.kind === "group" || c.kind === "meeting");
  tellViewing();
  msgs = [];
  info = { pinned: new Set(), members: [], meeting: false, horizons: [] };
  newLineId = null;
  landing = null;
  unseen = 0;
  drawJump();
  closeShared();
  $("join").hidden = true;
  setContext(null);
  frames = [];
  feet.clear();
  restoreDraft(c);
  atOldest = false;
  atNewest = true;
  if (sections.some((x) => x.unread)) drawChats(); // the one left, now read, goes
  else {
    for (const li of $("chats").children) li.classList.toggle("on", li.dataset.id === id);
    drawStrip();
  }
  $("empty").hidden = true;
  $("conv").hidden = false;
  $("conv-title").textContent = c.title;
  drawSub(c);
  headAvatar(c);
  $("msgs").replaceChildren();
  drawTyping();
  drawToBar(c);
  if (c.fresh) return;
  // Claude's notes and frames too, so the chat is drawn once, at its height
  const [page, notes, framed] = await Promise.all([
    invoke("messages", { conv: id, before: null, after: null, limit: PAGE }),
    invoke("privates", { conv: id }).catch(() => []),
    invoke("frames", { conv: id }).catch(() => []),
  ]);
  if (current !== c) return;
  atOldest = page.length < PAGE;
  loadedTotal = page.length;
  msgs = page;
  landing = { line: true, readMs: c.unread ? c.read_ms : null, top: 0 };
  markNewLine();
  const frag = document.createDocumentFragment();
  msgs.forEach((m, i) => frag.appendChild(item(i)));
  $("msgs").replaceChildren(frag);
  drawSeen();
  privates = notes;
  frames = framed;
  refreshFrames();
  markClaude(c);
  land();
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

// "New messages" above the first one after your read marker (none when
// they go past this page, as the TUI)
function markNewLine() {
  if (newLineId || !landing || landing.readMs == null || !msgs.length) return;
  const first = msgs.find((m) => m.id > landing.readMs && !m.mine && !m.event);
  if (first && msgs[0].id <= landing.readMs) newLineId = first.id;
}

// Pictures that come without their size: it is kept once they load, so the
// next time their place is there before they are. By a hash of the address,
// the newest PIC_SIZES of them.
const PIC_SIZES = 2000;
const picSizes = new Map((() => { try { return JSON.parse(localStorage.getItem("picSizes") || "[]"); } catch { return []; } })());
let picTimer = null;
function picKey(img) {
  let a = 0x811c9dc5, b = 0x1b873593;
  for (const ch of img.dataset.full || "") {
    a = Math.imul(a ^ ch.charCodeAt(0), 0x01000193);
    b = Math.imul(b ^ ch.charCodeAt(0), 0x5bd1e995);
  }
  return (a >>> 0).toString(36) + (b >>> 0).toString(36);
}
const sized = (img) => img.hasAttribute("width") && img.hasAttribute("height");
function reservePic(img) {
  const size = !sized(img) && picSizes.get(picKey(img));
  if (!size) return;
  const w = Number(img.getAttribute("width")) || size[0];
  img.setAttribute("width", w);
  img.setAttribute("height", Math.round(w * size[1] / size[0]));
}
function rememberPic(img) {
  if (sized(img) || !img.dataset.full || !img.naturalWidth || !img.naturalHeight) return;
  picSizes.set(picKey(img), [img.naturalWidth, img.naturalHeight]);
  if (picSizes.size > PIC_SIZES) picSizes.delete(picSizes.keys().next().value);
  clearTimeout(picTimer);
  picTimer = setTimeout(() => localStorage.setItem("picSizes", JSON.stringify([...picSizes])), 500);
}

// Where a chat opens, as Teams: as far down as it goes with the "New
// messages" line still in view. Pictures seen for the first time and messages
// the cache missed come after that and make the chat taller, so it lands
// again each time, until the reader scrolls or clicks in it.
function land() {
  if (!landing) return;
  const box = $("messages");
  const line = landing.line && $("msgs").querySelector(".newline");
  let top = box.scrollHeight - box.clientHeight;
  if (line) top = Math.min(top, line.getBoundingClientRect().top - box.getBoundingClientRect().top + box.scrollTop - 12);
  box.scrollTop = top;
  landing.top = box.scrollTop;
  stuck = box.scrollHeight - box.scrollTop - box.clientHeight < 40;
}

// pinned messages, members (for mentions), the meeting, who read how far
function loadInfo(c) {
  invoke("chat_info", { conv: c.id }).then((i) => {
    if (current !== c) return;
    const had = info.pinned;
    info = { pinned: new Set(i.pinned), members: i.members, meeting: i.meeting, horizons: i.horizons };
    $("join").hidden = !i.meeting;
    $("people-n").textContent = c.kind === "group" || c.kind === "meeting" ? String(i.members.length || "") : "";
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
  // Teams' marks by your last message: a tick while nobody read it
  const label = !read ? t("Sent") : read === others.length ? t("Seen") : t("Seen by {0} of {1}", { 0: read, 1: others.length });
  const seen = el("div", "seen");
  seen.id = "seen";
  seen.title = label;
  seen.append(icon(read ? "eye" : "check-circle"), el("span", null, label));
  $("msgs").after(seen);
}

// ---- "↓ N new" and jumps -------------------------------------------------------

function drawJump() {
  const b = $("jump");
  b.hidden = !unseen;
  b.textContent = "↓ " + (unseen === 1 ? t("1 new message") : t("{0} new messages", { 0: unseen }));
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
// a mentioned name opens their card, as Teams ("8:": a person, not "everyone")
const mentioned = (span) => {
  const row = span.closest(".msg");
  const who = row && row.msg && (row.msg.mentions || []).find(([item]) => item === span.dataset.item);
  return who && who[1].startsWith("8:") ? who[1] : null;
};
$("msgs").addEventListener("click", (e) => {
  const span = e.target.closest(".body .mention[data-item]");
  const mri = span && getSelection().isCollapsed && mentioned(span);
  if (mri) profileCard(mri);
});
$("msgs").addEventListener("mouseover", (e) => {
  const span = e.target.closest(".body .mention[data-item]");
  if (span && mentioned(span)) span.classList.add("link");
});
$("msgs").addEventListener("click", (e) => {
  const q = e.target.closest("blockquote.quote[data-mid]");
  if (q && !e.target.closest("a")) jumpTo(Number(q.dataset.mid));
});

async function jumpTo(id) {
  const chat = current;
  landing = null;
  let i = msgs.findIndex((m) => m.id === id);
  if (i < 0) {
    const rows = await invoke("around", { conv: chat.id, id, pages: 20 }).catch((e) => (toast(String(e)), null));
    if (chat !== current || !rows) return;
    if (!rows.length) return toast(t("That message isn't in the history here"));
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
$("conv-search").addEventListener("click", () => document.dispatchEvent(new KeyboardEvent("keydown", { key: "f", ctrlKey: true })));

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
    toast(t("Teams' search: {0}", { 0: e }));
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

// Teams' result card: the chat on top, a rule, then who, when and the text
function hitRow(h) {
  const li = el("li", "scard");
  const when = new Date(h.row.ms);
  const conv = el("div", "scard-conv");
  conv.append(avatar(h.title, "group", h.conv), el("span", null, h.title));
  const who = el("div", "scard-who");
  const line = el("div", "scard-line");
  line.append(el("span", null, h.row.mine ? t("You") : h.row.sender),
    el("span", "hit-when", dateText(when, { day: "2-digit", month: "2-digit", hour: "2-digit", minute: "2-digit" }).replace(",", "")));
  const col = el("div", "scard-col");
  col.append(line, marked(textOf(h.row).replace(/\s+/g, " "), search.q));
  who.append(avatar(h.row.mine ? window.__TTUYRMSH_MYNAME__ || t("You") : h.row.sender || "?", "one", null, h.row.sender_mri), col);
  li.append(conv, who);
  li.addEventListener("click", () => openHit(h));
  return li;
}

function drawResults() {
  const s = search;
  if (!s) return;
  const box = $("results");
  // as Teams' page: the scopes as pills, then "Messages" over the cards
  const head = el("div", "res-head");
  const chips = el("div", "chips");
  const scoped = s.scope && chats.find((c) => c.id === s.scope);
  for (const [label, scope] of [[t("All chats"), null], ...(current || scoped ? [[t("In {0}", { 0: (scoped || current).title }), (scoped || current).id]] : [])]) {
    const b = el("button", s.scope === scope ? "on" : "", label);
    b.addEventListener("click", () => {
      search.scope = scope;
      runSearch(!!s.server);
    });
    chips.appendChild(b);
  }
  const x = el("button", "icon-btn", "×");
  x.title = t("Close (Esc)");
  x.addEventListener("click", () => {
    $("search").value = "";
    closeResults();
  });
  head.append(chips, x);
  const sub = el("div", "res-sub");
  sub.appendChild(el("h3", null, t("Messages")));
  const list = el("ul", "hits");
  if (!s.local) list.appendChild(el("li", "nothing", t("Searching…")));
  else if (!s.local.length) list.appendChild(el("li", "nothing", t("Nothing in the history here")));
  else s.local.forEach((h) => list.appendChild(hitRow(h)));
  const more = el("div", "res-more");
  if (s.server) {
    list.appendChild(el("li", "res-sep", t("From Teams · {0} in all", { 0: s.serverTotal })));
    s.server.forEach((h) => list.appendChild(hitRow(h)));
  }
  if (LIVE && (!s.server || s.server.length < s.serverTotal)) {
    const b = el("button", "btn", s.busy ? t("Searching Teams…") : s.server ? t("More from Teams") : t("Search Teams too (Ctrl+Enter)"));
    b.disabled = s.busy;
    b.addEventListener("click", moreFromTeams);
    more.appendChild(b);
  }
  box.replaceChildren(head, sub, list, more);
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

// ---- panels: Saved, Reminders ---------------------------------------------------
// In the conversation's place, as the TUI's; opening a chat closes them.

let panel = null; // "saved" | "reminders"

function showPanel(kind) {
  closeResults();
  closeSide();
  if (!panel) {
    $("conv").hidden = true;
    $("empty").hidden = true;
  }
  panel = kind;
  tellViewing();
  $("panel").hidden = false;
  $("row-reminders").classList.add("on");
  $("panel").replaceChildren(panelHead(kind), el("p", "nothing", t("Loading…")));
  loadReminders();
}

function closePanel() {
  if (!panel) return;
  panel = null;
  setTimeout(tellViewing, 0);
  $("panel").hidden = true;
  $("row-reminders").classList.remove("on");
  quickRows();
  if (current) $("conv").hidden = false;
  else $("empty").hidden = false;
}

const TITLES = { mentions: t("Mentions"), saved: t("Saved"), reminders: t("Reminders") };

function panelHead(kind, ...extra) {
  const head = el("div", "res-head");
  head.appendChild(el("h2", null, TITLES[kind]));
  head.append(...extra);
  const x = el("button", "icon-btn", "×");
  x.title = t("Close");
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

const dateLabel = (ms) => dateText(new Date(ms), { weekday: "short", day: "numeric", month: "short", hour: HOUR, minute: "2-digit" });

// -- saved
// taken away here but still in Teams' list for a few seconds: kept out of it
const unsaving = new Map(); // message id -> when

async function loadSaved() {
  let list;
  try {
    list = await invoke("saved_list");
  } catch (e) {
    return drawSide("saved", [], t("Couldn't read them: {0}", { 0: e }));
  }
  for (const [id, at] of unsaving) if (Date.now() - at > 60e3 || !list.some((s) => s.id === id)) unsaving.delete(id);
  list = list.filter((s) => !unsaving.has(s.id));
  savedIds = new Set(list.map((s) => s.id));
  quickRows();
  const today = new Date().toISOString().slice(0, 10);
  // with a due date first, soonest first; then newest saved
  list.sort((a, b) => (a.due && b.due ? a.due.localeCompare(b.due) : a.due ? -1 : b.due ? 1 : b.saved_ms - a.saved_ms));
  drawSide("saved", list.map((s) => {
    const c = chats.find((x) => x.id === s.conv);
    const kind = c ? c.kind : "group";
    const li = el("li", "sv" + (sideOn === s.id ? " on" : ""));
    const av = avatar(s.title, kind, s.conv);
    if (c && kind === "one" && presences.has(c.key)) av.appendChild(badge(presences.get(c.key)));
    // as Teams': who said it before the text, but in a one-on-one
    const text = s.row ? textOf(s.row).replace(/\s+/g, " ").trim().slice(0, 280) : t("(not readable now)");
    const who = s.row && (s.row.mine ? t("You") : kind !== "one" ? s.row.sender : "");
    li.append(av, el("span", "name", s.title), el("span", "when", s.row ? listTime(s.row.ms) : ""), el("span", "prev", who ? who + ": " + text : text));
    if (s.due) li.appendChild(el("span", "due" + (s.due < today ? " over" : s.due === today ? " today" : ""), s.due < today ? t("Overdue · {0}", { 0: s.due }) : s.due === today ? t("Due today") : t("Due {0}", { 0: s.due })));
    const more = el("button", "icon-btn more");
    more.title = t("More options");
    more.appendChild(icon("dots-three"));
    const menu = (anchor) => showMenu([
      { icon: "calendar-blank", label: s.due ? t("Change due") : t("Due date…"), act: () => dueDialog(s) },
      { icon: "bookmark-simple", label: t("Remove from saved"), act: () => unsave(s, li) },
    ], anchor);
    more.addEventListener("click", (e) => {
      e.stopPropagation();
      menu(more);
    });
    li.addEventListener("contextmenu", (e) => {
      e.preventDefault();
      menu({ x: e.clientX, y: e.clientY });
    });
    li.appendChild(more);
    li.addEventListener("click", () => {
      sideOn = s.id;
      for (const x of $("side").querySelectorAll(".sv")) x.classList.toggle("on", x === li);
      fromSide(() => openAt(s.conv, s.title, s.id));
    });
    return li;
  }), t("Nothing saved. Save a message from its menu."));
}

async function unsave(s, li) {
  // out of the list at once (Teams' own takes a few seconds)
  unsaving.set(s.id, Date.now());
  li.remove();
  savedIds.delete(s.id);
  if (current && current.id === s.conv) msgs.filter((m) => String(m.id) === s.id).forEach(redrawMsg);
  if (!savedIds.size) drawSide("saved", [], t("Nothing saved. Save a message from its menu."));
  quickRows();
  try {
    await invoke("save", { conv: s.conv, id: s.id, save: false });
    toast(t("Removed from saved"));
  } catch (e) {
    unsaving.delete(s.id);
    toast(t("Couldn't: {0}", { 0: e }));
    loadSaved();
  }
}

// ---- the Saved and Mentions column, as Teams': between the list and the chat;
// a chat opened from it keeps it, one picked anywhere else closes it
let side = null; // "saved" | "mentions"
let sideOn = null, sideOpening = false;

function showSide(kind) {
  closeResults();
  closePanel();
  side = kind;
  sideOn = null;
  document.body.classList.add("with-side");
  $("side").hidden = false;
  $("side").setAttribute("aria-label", TITLES[kind]);
  markSide();
  if (kind === "mentions") {
    if (!feed.items || feed.error) loadFeed(); // activity.js
    return drawMentions();
  }
  drawSide("saved", null);
  loadSaved();
}

const toggleSide = (kind) => (side === kind ? closeSide() : showSide(kind));

function markSide() {
  for (const kind of ["saved", "mentions"]) $("row-" + kind).classList.toggle("on", side === kind);
  quickRows();
}

function fromSide(open) {
  sideOpening = true;
  return open().finally(() => (sideOpening = false));
}

function closeSide() {
  if (!side) return;
  side = null;
  sideOn = null;
  document.body.classList.remove("with-side");
  $("side").hidden = true;
  markSide();
}

function drawSide(kind, items, empty) {
  if (side !== kind) return;
  const head = el("div", "list-head");
  head.appendChild(el("h1", null, TITLES[kind]));
  const list = el("ul");
  if (!items) list.appendChild(el("li", "nothing", t("Loading…")));
  else if (!items.length) list.appendChild(el("li", "nothing", empty));
  else list.append(...items);
  $("side").replaceChildren(head, list);
}

// -- mentions of you not seen yet, as Teams' (Activity keeps the others;
// activity.js tells of every change)
let mentions = [], mentionsNew = 0;

function setMentions(list) {
  mentions = list;
  mentionsNew = list.filter(feedUnread).length;
  $("n-mentions").textContent = mentionsNew || "";
  quickRows();
  drawMentions();
}

function drawMentions() {
  if (side !== "mentions") return;
  const top = $("side").querySelector("ul")?.scrollTop || 0;
  // the one opened from here stays until another is, or the column closes
  const items = mentions.filter((a) => feedUnread(a) || sideOn === a.id).map((a) => {
    const c = chats.find((x) => x.id === a.conv);
    const kind = c ? c.kind : /@unq\.gbl\.spaces$/.test(a.conv || "") ? "one" : "group";
    const title = (c && c.title) || a.title || a.name;
    const li = el("li", "sv" + (feedUnread(a) ? " unread" : "") + (sideOn === a.id ? " on" : ""));
    const when = el("span", "when", listTime(a.at_ms));
    when.title = dateLabel(a.at_ms);
    li.append(avatar(title, kind, a.conv), el("span", "name", title), when, el("span", "prev", kind === "one" ? a.preview : a.name + ": " + a.preview));
    li.addEventListener("click", () => {
      sideOn = a.id;
      fromSide(() => openActivity(a)).catch((e) => toast(String(e)));
    });
    return li;
  });
  drawSide("mentions", feed.items || feed.error ? items : null, feed.error ? t("Couldn't read them: {0}", { 0: feed.error }) : t("Nothing here"));
  $("side").querySelector("ul").scrollTop = top;
}

// Quick views show only what has something (or is open), as Teams'
let remindersOpen = 0;
let remindIds = new Set(); // messages with an open reminder: an alarm by their time

// the open reminders' count and marks, redrawn where they changed
function setReminders(list) {
  const open = list.filter((r) => !r.done_ms);
  const was = remindIds;
  remindIds = new Set(open.map((r) => String(r.id)));
  remindersOpen = open.length;
  $("n-reminders").textContent = remindersOpen || "";
  quickRows();
  for (const m of msgs) if (was.has(String(m.id)) !== remindIds.has(String(m.id))) redrawMsg(m);
}
function quickRows() {
  const shut = localStorage.getItem("quickShut") === "1";
  const has = { mentions: mentionsNew > 0 || side === "mentions", saved: savedIds.size > 0 || side === "saved", reminders: remindersOpen > 0 || panel === "reminders" };
  $("quick-head").classList.toggle("shut", shut);
  $("row-mentions").hidden = shut || !has.mentions;
  $("row-saved").hidden = shut || !has.saved;
  $("row-reminders").hidden = shut || !has.reminders;
  $("pinned-rows").hidden = !has.mentions && !has.saved && !has.reminders;
  drawStrip();
}

function dueDialog(s) {
  modal(t("Due date"), (card, close) => {
    card.appendChild(el("p", "hint", t("Only here, on this computer: today, tomorrow, +3, +2w, fri, 20/12. Empty takes it away.")));
    const input = el("input", "field");
    input.value = s.due || "";
    card.appendChild(input);
    buttons(card, close, t("Save"), async () => {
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
    return panelBody("reminders", null, [], t("Couldn't read them: {0}", { 0: e }));
  }
  const now = Date.now();
  setReminders(list);
  panelBody("reminders", null, list.map((r) => {
    const li = el("li", "hit" + (r.done_ms ? " done" : ""));
    const head = el("div", "hit-head");
    const over = !r.done_ms && r.due_ms <= now;
    head.append(el("b", null, r.title), el("span", "hit-who", r.sender), el("span", "hit-when" + (over ? " over" : ""), r.done_ms ? t("Done") : dateLabel(r.due_ms)));
    const body = el("div", "hit-body");
    body.appendChild(el("span", "snip", r.preview));
    const tools = el("div", "hit-tools");
    const run = (cmd, args, done) => async () => {
      try {
        await invoke(cmd, args);
        toast(done);
        loadReminders();
      } catch (e) {
        toast(t("Couldn't: {0}", { 0: e }));
      }
    };
    if (!r.done_ms) {
      tools.append(
        itemButton(t("Done"), t("Mark as completed"), run("reminder_done", { conv: r.conv, id: r.id }, t("Completed"))),
        itemButton(t("Later ▸"), t("Remind me later"), (e) => showMenu(laterItems().map(([label, ms]) => ({
          label,
          act: run("remind", { conv: r.conv, id: r.id, atMs: ms }, t("I'll remind you {0}", { 0: dateLabel(ms) })),
        })), e.currentTarget)),
      );
    }
    tools.appendChild(itemButton(t("Remove"), t("Remove the reminder"), run("reminder_remove", { conv: r.conv, id: r.id }, t("Removed"))));
    body.appendChild(tools);
    li.append(avatar(r.title, "group", r.conv), head, body);
    li.addEventListener("click", () => openAt(r.conv, r.title, r.id));
    return li;
  }), t("No reminders. Set one from a message's menu."));
}

function laterItems() {
  const now = Date.now();
  const day = (plus, h) => {
    const d = new Date();
    d.setDate(d.getDate() + plus);
    d.setHours(h, 0, 0, 0);
    return d.getTime();
  };
  return [[t("In 20 minutes"), now + 20 * 60e3], [t("In 1 hour"), now + 60 * 60e3], [t("In 3 hours"), now + 3 * 60 * 60e3], [t("Tomorrow at 9:00"), day(1, 9)], [t("Next week"), day(7, 9)]];
}

$("row-mentions").addEventListener("click", () => toggleSide("mentions"));
$("row-saved").addEventListener("click", () => toggleSide("saved"));
// "Quick views", as Teams: Mentions, Saved and Reminders, folded or not
$("quick-head").addEventListener("click", () => {
  localStorage.setItem("quickShut", localStorage.getItem("quickShut") === "1" ? "0" : "1");
  quickRows();
});
quickRows();
$("row-reminders").addEventListener("click", () => showPanel("reminders"));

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

// as Teams': your bubble, outlined, "Sending on …" in it, a clock beside;
// on hover the pencil (back to the box) and ⋯ (Delete)
function drawScheduled() {
  const box = $("scheduled");
  const here = current ? scheduledList.filter((s) => s.conv === current.id) : [];
  box.hidden = !here.length || !atNewest;
  box.replaceChildren(...here.map((s) => {
    const row = el("div", "msg mine first last sched");
    const col = el("div", "col");
    const b = el("div", "bubble");
    const body = el("div", "body");
    body.innerHTML = s.html; // sanitized in Rust
    const bar = el("div", "actions");
    const edit = el("button", "qr");
    edit.title = t("Edit");
    edit.appendChild(icon("pencil-simple"));
    edit.addEventListener("click", () => editScheduled(s));
    const more = el("button", "qr more");
    more.title = t("More options");
    more.appendChild(icon("dots-three"));
    more.addEventListener("click", (e) => showMenu([
      { icon: "pencil-simple", label: t("Edit"), act: () => editScheduled(s) },
      { icon: "trash", label: t("Delete"), hint: "Del", act: () => cancelScheduled(s) },
    ], e.currentTarget));
    bar.append(edit, more);
    b.append(bar, el("div", "sched-when", t("Sending on {0} at {1}", { 0: longDay(s.at_ms), 1: hm(s.at_ms) })), body);
    col.appendChild(b);
    const clock = icon("clock");
    clock.classList.add("sched-clock");
    row.append(col, clock);
    row.tabIndex = -1;
    row.addEventListener("keydown", (e) => {
      if (e.key === "Delete") cancelScheduled(s);
    });
    return row;
  }));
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
  if (current === c) {
    drawPrivates();
    for (const n of feet.values()) fillFoot(n);
    markClaude(c);
  }
}

const ROLE = { me: t("You, to Claude"), claude: "Claude", draft: t("Draft by Claude") };

// the lines in no frame (summaries, an agent's drafts, the TUI's older
// talkback) at the chat's end; and frames about messages not in view
function drawPrivates() {
  const box = $("privates");
  const loose = privates.filter((p) => !p.frame);
  const away = frames.filter((f) => !msgs.some((m) => m.id >= f.first && m.id <= f.last));
  box.hidden = !(loose.length || away.length) || !atNewest;
  if (box.hidden) return box.replaceChildren();
  box.replaceChildren();
  for (const f of away) {
    const head = el("div", "priv-head");
    head.append(icon("sparkle"), el("span", null, t("About older messages")), itemButton(t("Show them"), t("Go to these messages"), () => jumpTo(f.last)));
    box.append(head, footOf(f));
  }
  if (!loose.length) return;
  const head = el("div", "priv-head");
  head.append(icon("sparkle"), el("span", null, t("Only you see these, kept on this computer")));
  box.append(head, ...loose.map((p) => {
    const row = el("div", "priv by-" + p.role);
    const meta = el("div", "meta");
    meta.append(el("span", "who", ROLE[p.role] || p.role), el("span", "at", listTime(p.ts)));
    const body = el("div", "body");
    body.innerHTML = p.html; // sanitized in Rust
    const tools = el("div", "hit-tools");
    if (p.role === "draft") tools.appendChild(itemButton(t("Use in the box"), t("Edit and send it yourself"), async () => {
      setEditor(p.html);
      compose.focus();
      await invoke("remove_private", { id: p.id }).catch(() => {});
      loadPrivates(current);
    }));
    tools.append(
      itemButton(t("Copy"), t("Copy the text"), () => { copy(p.markdown); toast(t("Copied")); }),
      itemButton(t("Remove"), t("Remove this line"), async () => {
        await invoke("remove_private", { id: p.id }).catch((e) => toast(String(e)));
        loadPrivates(current);
      }),
    );
    row.append(meta, body, tools);
    return row;
  }));
}

// the list's ✦ follows the chat's private lines
function markClaude(c) {
  const was = c.claude;
  c.claude = privates.some((p) => p.role === "draft") ? 2 : privates.length || frames.length ? 1 : 0;
  if (c.claude !== was) drawChats();
}

async function summarize(c, span, label) {
  toast(t("✦ Claude is summarizing {0}…", { 0: label }));
  try {
    const p = await invoke("summarize", { conv: c.id, span });
    if (current !== c) return toast(t("✦ The summary of {0} is ready", { 0: c.title }));
    privates.push(p);
    drawPrivates();
    markClaude(c);
    const box = $("messages");
    box.scrollTop = box.scrollHeight;
  } catch (e) {
    toast(`✦ ${e}`);
  }
}

function summarizeItems(c) {
  return [
    { label: t("The last 80 messages"), act: () => summarize(c, "", t("the last 80 messages")) },
    { label: t("The last 24 hours"), act: () => summarize(c, "24h", t("the last 24 hours")) },
    { label: t("The last 7 days"), act: () => summarize(c, "7d", t("the last 7 days")) },
  ];
}

$("claude-btn").addEventListener("click", async (e) => {
  const anchor = e.currentTarget;
  const list = await invoke("rewrites").catch(() => []);
  // the core's labels, said here for t()
  const names = [t("Rewrite, clearer"), t("Shorten"), t("More formal"), t("More casual"), t("Translate to English"), t("Translate to Portuguese")];
  showMenu([...list.map(([how, en]) => ({
    label: names[how] || en,
    act: async () => {
      if (isEmpty()) return toast(t("Write something first"));
      const before = compose.innerHTML;
      const pics = [...compose.querySelectorAll("img.att, img.pic")].map((i) => i.outerHTML).join(""); // not Claude's to lose
      toast(`✦ ${names[how] || en}…`);
      try {
        const html = await invoke("rewrite", { htmlIn: composed().html.replace(/<img[^>]* data-(at|full)=[^>]*>/g, ""), how });
        if (compose.innerHTML !== before) return toast(t("✦ The box changed meanwhile: rewrite left out"));
        // as an edit, so Ctrl+Z brings the old text back
        compose.focus();
        document.execCommand("selectAll");
        insertHtml(html + pics);
        if (compose.querySelector("pre")) tidyCode();
        placeholder();
        toast(t("✦ Rewritten · Ctrl+Z undoes it"));
      } catch (err) {
        toast(`✦ ${err}`);
      }
    },
  }))], anchor);
});

// ---- Claude: frames ------------------------------------------------------------
// A conversation with Claude about some of the chat's messages, never sent
// to it: opened on a message (its hover bar, its ⋯ menu, or Ctrl+T on the
// last one), a frame around them that you pull wider or narrower by its
// edges, and under them your lines and Claude's, with a small box of its
// own. Each frame is its own Claude Code session (as the TUI's).

let frames = [];               // the open chat's
const feet = new Map();        // frame id -> its foot (lines and box), kept across redraws
const handles = new Map();     // frame id -> [top, bottom]
const frameBusy = new Set();   // frames Claude is answering in
const frameWork = new Map();   // frame id -> { start, steps }: what Claude did so far

const inFrame = (f, m) => m && m.id >= f.first && m.id <= f.last;
const frameTop = (f, i) => inFrame(f, msgs[i]) && !inFrame(f, msgs[i - 1]);
const frameBottom = (f, i) => inFrame(f, msgs[i]) && !inFrame(f, msgs[i + 1]);

// message i's wrapper: in a frame or not, its edges, its foot
function decorate(wrap, i) {
  wrap.classList.remove("framed", "f-top", "f-bot");
  for (const n of [...wrap.children]) if (n.classList.contains("f-handle") || n.classList.contains("frame-foot")) n.remove();
  const f = frames.find((x) => inFrame(x, msgs[i]));
  if (!f) return;
  const [top, bottom] = handlesOf(f);
  wrap.classList.add("framed");
  if (frameTop(f, i)) {
    wrap.classList.add("f-top");
    wrap.appendChild(top);
  }
  if (frameBottom(f, i)) {
    wrap.classList.add("f-bot");
    wrap.append(footOf(f), bottom);
  }
}

function refreshFrames() {
  const items = $("msgs").children;
  for (let i = 0; i < items.length; i++) decorate(items[i], i);
  for (const n of feet.values()) countFoot(n);
  drawPrivates();
}

function handlesOf(f) {
  if (!handles.has(f.id)) handles.set(f.id, [handle(f, "top"), handle(f, "bot")]);
  return handles.get(f.id);
}

// an edge you drag over the messages: the frame takes in what it passes
function handle(f, side) {
  const h = el("div", "f-handle " + side);
  h.title = side === "top" ? t("Drag up to take in earlier messages") : t("Drag down to take in later messages");
  h.addEventListener("pointerdown", (e) => {
    e.preventDefault();
    const box = $("messages");
    let y = e.clientY;
    document.body.classList.add("frame-drag");
    const pick = () => {
      const r = box.getBoundingClientRect();
      if (y < r.top + 40) box.scrollTop -= 14;
      else if (y > r.bottom - 40) box.scrollTop += 14;
      const items = [...$("msgs").children];
      let j = items.findIndex((n) => n.getBoundingClientRect().bottom > y);
      if (j < 0) j = items.length - 1;
      if (!msgs[j]) return;
      const id = side === "top" ? Math.min(msgs[j].id, f.last) : Math.max(msgs[j].id, f.first);
      if (id === (side === "top" ? f.first : f.last)) return;
      if (side === "top") f.first = id;
      else f.last = id;
      refreshFrames();
    };
    const timer = setInterval(pick, 60);
    const move = (ev) => { y = ev.clientY; pick(); };
    const up = () => {
      clearInterval(timer);
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      document.body.classList.remove("frame-drag");
      invoke("frame_span", { id: f.id, first: f.first, last: f.last }).catch((err) => toast(String(err)));
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
  });
  return h;
}

function footOf(f) {
  if (!feet.has(f.id)) feet.set(f.id, buildFoot(f));
  return feet.get(f.id);
}

function buildFoot(f) {
  const foot = el("div", "frame-foot");
  foot.frame = f;
  const head = el("div", "ff-head");
  const close = el("button", "ff-end");
  close.title = t("End this conversation with Claude: it and its lines go");
  close.append(icon("x"), el("span", null, t("End")));
  close.addEventListener("click", () => closeFrame(f));
  head.append(icon("sparkle"), el("b", null, "Claude"), el("span", "ff-count"), el("span", "ff-only", t("· only you see this")), close);
  const lines = el("div", "ff-lines");
  const box = el("div", "ff-box");
  const input = el("textarea");
  input.rows = 1;
  input.placeholder = t("Ask Claude about these messages");
  const fit = () => {
    input.style.height = "auto";
    input.style.height = Math.min(input.scrollHeight, 140) + "px";
  };
  input.addEventListener("input", fit);
  input.addEventListener("keydown", (e) => {
    if (e.key === "Enter" && !e.shiftKey && !e.isComposing) {
      e.preventDefault();
      frameAsk(f, foot);
    } else if (e.key === "Escape" && frameBusy.has(f.id)) invoke("frame_stop", { id: f.id });
    else if (e.key === "Escape") input.blur();
  });
  const send = el("button", "icon-btn ff-send");
  send.addEventListener("click", () => (frameBusy.has(f.id) ? invoke("frame_stop", { id: f.id }) : frameAsk(f, foot)));
  box.append(input, send);
  foot.append(head, lines, box);
  fillFoot(foot);
  return foot;
}

function countFoot(foot) {
  const n = msgs.filter((m) => inFrame(foot.frame, m)).length;
  foot.querySelector(".ff-count").textContent = n === 1 ? t("about 1 message") : t("about {0} messages", { 0: n });
}

function fillFoot(foot) {
  const f = foot.frame;
  const mine = privates.filter((p) => p.frame === f.id);
  const lines = foot.querySelector(".ff-lines");
  lines.replaceChildren(...mine.map(frameLine));
  if (!mine.length && !frameBusy.has(f.id)) lines.appendChild(el("div", "ff-hint", t("Drag the frame's edges to take in the messages Claude should look at, then ask.")));
  if (frameBusy.has(f.id)) {
    const wait = el("div", "fl by-claude wait");
    wait.append(sparkleAvatar(), el("div", "fw"));
    drawWork(wait, f.id);
    lines.appendChild(wait);
  }
  // while it answers the send button stops it
  const send = foot.querySelector(".ff-send");
  const busy = frameBusy.has(f.id);
  send.classList.toggle("stop", busy);
  send.title = busy ? t("Stop Claude") : t("Ask Claude (Enter)");
  send.replaceChildren(icon(busy ? "stop" : "paper-plane-right"));
  countFoot(foot);
}

// what Claude does while it answers: how long, and the tools it used
const STEP_NAMES = () => ({
  Read: t("Read"), Grep: t("Searched"), Glob: t("Looked for files"), Bash: t("Ran"), Edit: t("Edited"), Write: t("Wrote"),
  WebFetch: t("Opened"), WebSearch: t("Searched the web"), Agent: t("Agent"), Task: t("Agent"), TodoWrite: t("Planned"), Skill: t("Skill"),
});

function stepLabel(tool) {
  const m = /^mcp__(.+?)__(.+)$/.exec(tool);
  if (m) return `${m[1] === "ttuyrmsh" ? "Teams" : m[1]} · ${m[2].replace(/_/g, " ")}`;
  return STEP_NAMES()[tool] || tool;
}

function drawWork(wait, id) {
  const box = wait.querySelector(".fw");
  if (!box) return;
  const w = frameWork.get(id) || { start: Date.now(), steps: [] };
  const secs = Math.max(0, Math.round((Date.now() - w.start) / 1000));
  const head = el("div", "fw-head");
  const dots = el("span", "dots");
  dots.append(el("i"), el("i"), el("i"));
  const last = w.steps[w.steps.length - 1];
  head.append(dots, el("span", null, last ? t("Claude is working…") : t("Claude is reading…")), el("span", "fw-time", secs < 60 ? `${secs}s` : `${Math.floor(secs / 60)}m${String(secs % 60).padStart(2, "0")}s`));
  const list = el("div", "fw-steps");
  const shown = w.steps.slice(-6);
  if (w.steps.length > shown.length) list.appendChild(el("div", "fw-more", t("+{0} earlier steps", { 0: w.steps.length - shown.length })));
  shown.forEach((st, i) => {
    const row = el("div", "fw-step" + (i === shown.length - 1 ? " fw-cur" : ""));
    row.append(el("span", "fw-tool", stepLabel(st.tool)));
    if (st.detail) row.appendChild(el("span", "fw-detail", st.detail));
    list.appendChild(row);
  });
  box.replaceChildren(head, list);
}

function sparkleAvatar() {
  const a = el("span", "ff-av");
  a.appendChild(icon("sparkle"));
  return a;
}

function frameLine(p) {
  const row = el("div", "fl by-" + p.role);
  const bubble = el("div", "fb");
  const body = el("div", "body");
  body.innerHTML = p.html; // sanitized in Rust
  const tools = el("div", "fl-tools");
  if (p.role === "draft") {
    bubble.appendChild(el("div", "fl-what", t("Draft by Claude")));
    tools.appendChild(itemButton(t("Use in the box"), t("Edit and send it yourself"), async () => {
      setEditor(p.html);
      compose.focus();
      await invoke("remove_private", { id: p.id }).catch(() => {});
      loadPrivates(current);
    }));
  }
  tools.append(
    itemButton(t("Copy"), t("Copy the text"), () => { copy(p.markdown); toast(t("Copied")); }),
    itemButton(t("Remove"), t("Remove this line"), async () => {
      await invoke("remove_private", { id: p.id }).catch((e) => toast(String(e)));
      loadPrivates(current);
    }),
  );
  bubble.append(body, tools);
  if (p.role !== "me") row.appendChild(sparkleAvatar());
  row.appendChild(bubble);
  return row;
}

async function openFrame(m) {
  if (!LIVE || !current || !m) return;
  try {
    const f = await invoke("frame_open", { conv: current.id, msg: m.id });
    frames.push(f);
    refreshFrames();
    markClaude(current);
    const foot = footOf(f);
    foot.scrollIntoView({ block: "nearest" });
    foot.querySelector("textarea").focus();
  } catch (e) {
    toast(`✦ ${e}`);
  }
}

// all of a chat's conversations with Claude, ended: frames, lines, its mark
function endClaude(c) {
  confirmDialog(t("End all conversations with Claude in {0}? Their lines go with them.", { 0: c.title }), t("End"), async () => {
    try {
      await invoke("claude_end", { conv: c.id });
    } catch (e) {
      return toast(String(e));
    }
    c.claude = 0;
    if (current === c) {
      for (const f of frames) {
        feet.delete(f.id);
        handles.delete(f.id);
        frameBusy.delete(f.id);
      }
      frames = [];
      privates = [];
      refreshFrames();
      drawPrivates();
    }
    drawChats();
  });
}

function closeFrame(f) {
  const go = async () => {
    await invoke("frame_close", { id: f.id }).catch((e) => toast(String(e)));
    frames = frames.filter((x) => x !== f);
    feet.delete(f.id);
    handles.delete(f.id);
    privates = privates.filter((p) => p.frame !== f.id);
    refreshFrames();
    if (current) markClaude(current);
  };
  if (!privates.some((p) => p.frame === f.id)) return go();
  confirmDialog(t("End this conversation with Claude? Its lines go with it."), t("End"), go);
}

async function frameAsk(f, foot) {
  const input = foot.querySelector("textarea");
  const text = input.value.trim();
  const c = current;
  if (!text || !c) return;
  if (frameBusy.has(f.id)) return toast(t("✦ Claude is still answering"));
  let said;
  try {
    said = await invoke("frame_say", { id: f.id, text });
  } catch (e) {
    return toast(`✦ ${e}`);
  }
  input.value = "";
  input.style.height = "auto";
  if (said.kind === "dir") return toast(t("✦ This chat's conversations with Claude run in {0}", { 0: said.note }));
  if (said.kind === "dirall") return toast(t("✦ Talkbacks without a folder of their own run in {0}", { 0: said.note }));
  if (said.kind === "new") return toast(t("✦ The next question starts a new conversation with Claude"));
  frameBusy.add(f.id);
  frameWork.set(f.id, { start: Date.now(), steps: [] });
  privates.push(said.row);
  fillFoot(foot);
  markClaude(c);
  // what it does, every moment, until it answers
  const watch = setInterval(async () => {
    const steps = await invoke("frame_progress", { id: f.id }).catch(() => null);
    const w = frameWork.get(f.id);
    if (!w || !frameBusy.has(f.id)) return;
    if (steps) w.steps = steps;
    const wait = feet.get(f.id)?.querySelector(".fl.wait");
    if (wait) drawWork(wait, f.id);
  }, 700);
  try {
    const rows = await invoke("frame_answer", { id: f.id, text });
    if (current === c) privates = rows;
    else {
      c.claude = rows.some((p) => p.role === "draft") ? 2 : 1;
      drawChats();
      toast(t("✦ Claude answered about {0}", { 0: c.title }));
    }
  } catch (e) {
    toast(String(e) === "stopped" ? t("✦ Claude stopped") : `✦ ${e}`);
  }
  clearInterval(watch);
  frameBusy.delete(f.id);
  frameWork.delete(f.id);
  if (current === c) {
    fillFoot(foot);
    markClaude(c);
  }
}

// WebKit lets scrollIntoView and focus() scroll a box whose overflow is
// hidden sideways (the whole window slid left, the chat list out of
// sight, after a wide answer of Claude's): such a box goes back at once
document.addEventListener("scroll", (e) => {
  const b = e.target === document ? document.scrollingElement : e.target;
  if (b && b.scrollLeft && getComputedStyle(b).overflowX === "hidden") b.scrollLeft = 0;
}, true);

// Ctrl+T: a frame on the last message (or the box of one already there)
document.addEventListener("keydown", (e) => {
  if (!(e.ctrlKey && !e.altKey && e.key.toLowerCase() === "t") || !current || current.fresh) return;
  e.preventDefault();
  const last = [...msgs].reverse().find((m) => !m.event && !m.pending && !m.failed);
  const f = last && frames.find((x) => inFrame(x, last));
  if (f) footOf(f).querySelector("textarea").focus();
  else openFrame(last);
});

// ---- people ------------------------------------------------------------------
// Presence and the profile card, a group's members, new chats and groups,
// and your status, as the TUI's people panel and status menu.

const AVAIL = {
  Available: [t("Available"), "#6bb700"], AvailableIdle: [t("Available"), "#6bb700"],
  Busy: [t("Busy"), "#c4314b"], BusyIdle: [t("Busy"), "#c4314b"], InACall: [t("In a call"), "#c4314b"], InAMeeting: [t("In a meeting"), "#c4314b"],
  DoNotDisturb: [t("Do not disturb"), "#c4314b"], Presenting: [t("Presenting"), "#c4314b"], Focusing: [t("Focusing"), "#c4314b"],
  Away: [t("Away"), "#ffaa44"], BeRightBack: [t("Be right back"), "#ffaa44"],
  Offline: [t("Offline"), "#8a8886"], PresenceUnknown: [t("Unknown"), "#8a8886"],
};
const availOf = (p) => AVAIL[p && (p.activity in AVAIL ? p.activity : p.availability)] || [p ? p.availability : t("Unknown"), "#8a8886"];

// presence of the 1:1 chats in the list: asked once, then pushed as it
// changes (asked every 2 minutes only while push is down)
const presences = new Map();
let pushUp = false;
async function loadPresences() {
  if (!LIVE) return;
  let mris = [...new Set(chats.filter((c) => c.kind === "one" && c.key.startsWith("8:") && !c.hidden).map((c) => c.key))].slice(0, 150);
  // with push, only people not known yet (new chats); their changes come pushed
  if (pushUp) mris = mris.filter((m) => !presences.has(m));
  if (!mris.length) return;
  for (let i = 0; i < mris.length; i += 50) {
    const got = await invoke("presence", { mris: mris.slice(i, i + 50) }).catch(() => ({}));
    for (const [m, p] of Object.entries(got)) presences.set(m, p);
  }
  drawChats();
}

// the small circle on an avatar's corner
function badge(p) {
  const b = el("span", "badge " + ((p && p.availability) || "PresenceUnknown").replace(/Idle$/, ""));
  b.title = availOf(p)[0];
  return b;
}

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
  $("conv-title").title = "";
  if (!LIVE) return;
  if (c.kind === "one" && c.key.startsWith("8:")) {
    const p = (await invoke("presence", { mris: [c.key] }).catch(() => ({})))[c.key];
    if (current !== c || !p) return;
    presences.set(c.key, p);
    $("conv-avatar").querySelector(".badge")?.remove();
    $("conv-avatar").appendChild(badge(p));
    const line = availOf(p)[0] + (p.out_of_office ? t(" · Out of office") : "") + (p.note ? ` · ${p.note.replace(/<[^>]*>/g, "")}` : "");
    sub.append(dot(p), el("span", null, line));
    // Teams' header shows the name only: the rest on hover
    $("conv-title").title = line;
  }
}

$("conv-title").addEventListener("click", () => current && current.kind === "one" && current.key.startsWith("8:") && profileCard(current.key));

async function profileCard(mri) {
  if (!LIVE) return toast(t("Offline: showing the cache"));
  modal("", async (card, close) => {
    card.classList.add("profile");
    card.appendChild(el("p", "hint", t("Loading…")));
    let p;
    try {
      p = await invoke("profile", { mri });
    } catch (e) {
      card.replaceChildren(el("p", "hint", t("Couldn't read the profile: {0}", { 0: e })));
      return;
    }
    // Teams' profile: a big photo with presence, the name, job • department
    // and actions; then availability, then contact details three across
    card.querySelector("h3")?.remove();
    const x = el("button", "icon-btn pc-x");
    x.title = t("Close (Esc)");
    x.appendChild(icon("x"));
    x.addEventListener("click", close);
    const top = el("div", "pc-top");
    const av = avatar(p.name, "one", null, mri, true);
    av.classList.add("big");
    if (p.presence) av.appendChild(badge(p.presence));
    const id = el("div", "pc-id");
    id.appendChild(el("h2", null, p.name + (p.guest ? t(" (Guest)") : "")));
    const sub = [p.job, p.department].filter(Boolean).join(" • ");
    if (sub) id.appendChild(el("div", "pc-sub", sub));
    const acts = el("div", "pc-acts");
    const act = (name, title, run) => {
      const b = el("button", "icon-btn");
      b.title = title;
      b.appendChild(icon(name));
      b.addEventListener("click", run);
      acts.appendChild(b);
    };
    const chat = async () => {
      close();
      const [cid, title] = await invoke("chat_with", { mri });
      openById(cid, title, mri === window.__TTUYRMSH_ME__ ? "notes" : "one");
    };
    act("chat-circle-text", mri === window.__TTUYRMSH_ME__ ? t("Your notes") : t("Chat"), chat);
    if (p.email) act("copy", t("Copy the address"), () => copy(p.email));
    id.appendChild(acts);
    top.append(av, id);
    const body = el("div", "pc-body");
    if (p.presence) {
      const avail = el("div", "pc-avail");
      const line = el("div", "pc-pres");
      line.append(dot(p.presence), el("b", null, availOf(p.presence)[0] + (p.presence.out_of_office ? t(" · Out of office") : "")));
      avail.appendChild(line);
      if (p.presence.note) avail.appendChild(el("div", "pc-note", p.presence.note.replace(/<[^>]*>/g, "")));
      body.appendChild(avail);
    }
    body.appendChild(el("h4", null, t("Contact information")));
    const grid = el("div", "pc-grid");
    for (const [ico, label, v, link] of [["envelope-simple", t("Email"), p.email, true], ["chat-circle-text", t("Chat"), p.email, true], ["buildings", t("Company"), p.company], ["identification-card", t("Job"), p.job], ["users-three", t("Department"), p.department]]) {
      if (!v) continue;
      const cell = el("div", "pc-cell");
      const txt = el("div");
      txt.append(el("div", "k", label));
      const val = el(link ? "a" : "div", "v", v);
      if (link) {
        val.href = "#";
        val.title = label === t("Chat") ? t("Your chat with them") : t("Copy the address");
        val.addEventListener("click", (e) => {
          e.preventDefault();
          label === t("Chat") ? chat() : copy(v);
        });
      }
      txt.appendChild(val);
      cell.append(icon(ico), txt);
      grid.appendChild(cell);
    }
    body.appendChild(grid);
    card.replaceChildren(x, top, body);
  });
}

// the header's people button: a 1:1's card; a group's members
$("people-btn").addEventListener("click", () => {
  if (!current) return;
  if (current.kind === "one" && current.key.startsWith("8:")) return profileCard(current.key);
  membersDialog(current);
});
$("more-btn").addEventListener("click", (e) => current && chatMenu(current, e.currentTarget));

// a group's people, as Teams': a popover under the button, "People (N)",
// each with presence (a cross to remove on hover), then the group's actions
function membersDialog(c, anchor = $("people-btn")) {
  if (!LIVE) return toast(t("Offline: showing the cache"));
  closeMenu();
  const pop = el("div", "menu people-pop");
  pop.id = "menu";
  const head = el("div", "pp-h", t("People"));
  const list = el("div", "pp-list");
  list.appendChild(el("div", "pp-h", t("Loading…")));
  pop.append(head, list);
  const place = () => {
    const r = anchor.getBoundingClientRect();
    pop.style.left = Math.max(8, Math.min(r.right - pop.offsetWidth, innerWidth - pop.offsetWidth - 8)) + "px";
    pop.style.top = r.bottom + 4 + "px";
  };
  const draw = async () => {
    const i = await invoke("chat_info", { conv: c.id }).catch(() => null);
    if (!i) return list.replaceChildren(el("div", "pp-h", t("Couldn't read the members")));
    if (current === c) info.members = i.members;
    const pres = await invoke("presence", { mris: i.members.map(([m]) => m) }).catch(() => ({}));
    const me = window.__TTUYRMSH_ME__;
    const sorted = [...i.members].sort((a, b) => (a[1] || "").localeCompare(b[1] || ""));
    head.textContent = t("People ({0})", { 0: sorted.length });
    list.replaceChildren(...sorted.map(([mri, name]) => {
      const row = el("button", "mi pp-row");
      const av = avatar(name || "?", "one", null, mri);
      if (pres[mri]) av.appendChild(badge(pres[mri]));
      const txt = el("span", "lbl");
      txt.appendChild(el("span", "pp-name", name || mri));
      if (mri === me) txt.appendChild(el("span", "detail", t("You")));
      row.append(av, txt);
      row.title = name || mri;
      row.addEventListener("click", () => {
        closeMenu();
        profileCard(mri);
      });
      if (c.kind === "group" && mri !== me) {
        const x = el("span", "pp-x");
        x.title = t("Remove {0} from the group", { 0: name });
        x.appendChild(icon("x"));
        x.addEventListener("click", (e) => {
          e.stopPropagation();
          closeMenu();
          confirmDialog(t("Remove {0} from the group?", { 0: name }), t("Remove"), async () => {
            try {
              await invoke("remove_member", { conv: c.id, mri });
              toast(t("Removed {0}", { 0: name }));
            } catch (e) {
              toast(String(e));
            }
          });
        });
        row.appendChild(x);
      }
      return row;
    }));
    place();
  };
  if (c.kind === "group") {
    pop.appendChild(el("div", "sep"));
    for (const it of [
      { icon: "user-plus", label: t("Add people"), act: () => pickPeople(t("Add to the group"), t("Add"), [], async (picked) => {
        for (const p of picked) {
          try {
            await invoke("add_member", { conv: c.id, mri: p.mri });
          } catch (e) {
            toast(String(e));
          }
        }
        toast(t("Added {0}", { 0: picked.map((p) => p.name).join(", ") }));
      }) },
      ...(hasPicture(c) ? [{ icon: "camera", label: t("Change picture"), act: () => groupPicture(c) }] : []),
      { icon: "pencil-simple", label: t("Rename"), act: () => modal(t("Rename the group"), (card2, close2) => {
        const input = el("input", "field");
        input.value = c.real !== c.title ? "" : c.title;
        card2.appendChild(input);
        buttons(card2, close2, t("Save"), async () => {
          try {
            await invoke("rename", { conv: c.id, topic: input.value });
            toast(t("Renamed"));
          } catch (e) {
            toast(String(e));
          }
        });
        setTimeout(() => input.focus(), 0);
      }) },
      { icon: "sign-out", label: t("Leave"), act: () => confirmDialog(t("Leave the group? You stop getting its messages."), t("Leave"), async () => {
        try {
          await invoke("leave", { conv: c.id });
          toast(t("You left the group"));
        } catch (e) {
          toast(String(e));
        }
      }) },
    ]) pop.appendChild(menuItem(it, pop));
  }
  document.body.appendChild(pop);
  place();
  draw();
}

// a people picker: names as you type (known here, then the organization's)
function pickPeople(title, label, start, done, extra, nobodyOk) {
  modal(title, (card, close) => {
    const picked = [...start];
    const chips = el("div", "attachments");
    const input = el("input", "field");
    input.placeholder = t("Type a name or address");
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
          b.append(avatar(p.name, "one", null, p.mri), el("span", null, p.name), el("span", "detail", p.detail));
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
      if (!picked.length && !nobodyOk) return toast(t("Pick someone first"));
      done(picked, more);
    });
    setTimeout(() => input.focus(), 0);
  });
}

// a new chat, as Teams': a draft in the conversation's place with "To:"
// on top; the first message makes it (your 1:1 with one person, a group
// with more)
function newChat() {
  if (!LIVE) return toast(t("Offline: showing the cache"));
  let c = chats.find((x) => x.fresh && x.id.startsWith("new:"));
  if (!c) {
    const id = `new:group:${Date.now()}`;
    c = { id, title: t("New chat"), real: t("New chat"), kind: "group", preview: "", ms: Date.now(), unread: false, muted: false, tags: [], hidden: false, read_ms: 0, key: id, link: "", fresh: { members: [], people: [], topic: "" } };
    chats.unshift(c);
    drawChats();
  }
  openChat(c.id);
}

// the "To:" line of a draft: chips, a box, suggestions under it
function drawToBar(c) {
  $("to-bar")?.remove();
  $("conv").classList.toggle("drafting", !!c.fresh);
  if (!c.fresh) return;
  $("privates").hidden = true;
  $("scheduled").hidden = true;
  const bar = el("div", "to-bar");
  bar.id = "to-bar";
  const chips = el("div", "to-chips");
  const input = el("input");
  input.placeholder = t("Enter a name or email");
  const found = el("div", "menu to-found");
  found.hidden = true;
  const sync = () => {
    c.fresh.members = c.fresh.people.map((p) => p.mri);
    c.title = c.real = c.fresh.people.length ? c.fresh.people.map((p) => p.name.split(" ")[0]).join(", ") : t("New chat");
    drawChats();
  };
  const drawChips = () => chips.replaceChildren(...c.fresh.people.map((p, i) => {
    const chip = el("span", "chip");
    chip.append(avatar(p.name, "one", null, p.mri), el("span", null, p.name));
    const x = el("button", "x");
    x.appendChild(icon("x"));
    x.title = t("Remove");
    x.addEventListener("click", (e) => {
      e.preventDefault();
      c.fresh.people.splice(i, 1);
      drawChips();
      sync();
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
      const rows = list.filter((p) => !c.fresh.people.some((x) => x.mri === p.mri)).map((p) => {
        const b = el("button", "mi");
        const txt = el("span", "lbl");
        txt.append(el("span", null, p.name), el("span", "detail", p.detail || ""));
        b.append(avatar(p.name, "one", null, p.mri), txt);
        b.addEventListener("mousedown", (e) => e.preventDefault());
        b.addEventListener("click", () => {
          c.fresh.people.push(p);
          drawChips();
          sync();
          input.value = "";
          found.hidden = true;
          input.focus();
        });
        return b;
      });
      found.replaceChildren(...rows);
      found.hidden = !rows.length;
    }, 200);
  });
  input.addEventListener("blur", () => setTimeout(() => (found.hidden = true), 150));
  input.addEventListener("keydown", (e) => {
    if (e.key === "Backspace" && !input.value && c.fresh.people.length) {
      c.fresh.people.pop();
      drawChips();
      sync();
    }
  });
  const field = el("label", "to-field");
  field.append(el("span", "to-k", t("To:")), chips, input);
  // as Teams: the caret opens a line above for the group's name
  const name = el("label", "to-name");
  const topic = el("input");
  topic.value = c.fresh.topic || "";
  topic.addEventListener("input", () => {
    c.fresh.topic = topic.value;
    if (topic.value.trim()) c.title = c.real = topic.value.trim();
    else sync();
    drawChats();
  });
  topic.addEventListener("keydown", (e) => {
    if (e.key === "Enter") {
      e.preventDefault();
      input.focus();
    }
  });
  name.append(el("span", "to-k", t("Group name:")), topic);
  const open = el("button", "icon-btn to-open");
  const shown = (on) => {
    name.hidden = !on;
    bar.classList.toggle("named", on);
    open.replaceChildren(icon("caret-down"));
    open.title = on ? t("Hide the group name") : t("Name the group");
  };
  open.addEventListener("click", () => {
    shown(name.hidden);
    (name.hidden ? input : topic).focus();
  });
  shown(!!c.fresh.topic);
  const rows = el("div", "to-rows");
  rows.append(name, field);
  bar.append(rows, open, found);
  $("conv").querySelector(".conv-head").appendChild(bar);
  drawChips();
  const empty = el("div", "fresh-empty");
  empty.append(el("b", null, t("You're starting a new conversation")), el("p", null, t("Type your first message below.")));
  $("msgs").appendChild(empty);
  setTimeout(() => input.focus(), 0);
}

$("new-chat").addEventListener("click", (e) => {
  // the caret: a chat or a meeting, as Teams' menu
  if (e.target.closest("#new-caret")) {
    return showMenu([
      { icon: "chat-circle-text", label: t("New chat"), hint: "Ctrl+N", act: newChat },
      { icon: "calendar-blank", label: t("New meeting"), act: () => newMeeting() },
      "-",
      { icon: "plus", label: t("New section"), act: () => newSection() },
    ], e.currentTarget);
  }
  newChat();
});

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
    foldList(false);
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
  $("me-avatar").replaceWith(Object.assign(avatar(window.__TTUYRMSH_MYNAME__ || t("Me"), "one", null, me), { id: "me-avatar" }));
  myPresence = (await invoke("presence", { mris: [me] }).catch(() => ({})))[me] || null;
  if (typeof sendNotifyPrefs === "function") sendNotifyPrefs(); // settings.js, once loaded
  const d = $("me-dot");
  d.style.background = availOf(myPresence)[1];
  $("me").title = availOf(myPresence)[0] + (myPresence && myPresence.note ? " · " + myPresence.note.replace(/<[^>]*>/g, "") : "") + " — " + t("change your status");
}

// your card, as Teams': who you are, your status, pausing notifications,
// your status message (signing out stays with the terminal app)
const STATUS_ICON = { Available: "Available", Busy: "Busy", DoNotDisturb: "DoNotDisturb", BeRightBack: "BeRightBack", Away: "Away", Offline: "Offline" };
let myCard = null;

$("me").addEventListener("click", async (e) => {
  if ($("menu")) return closeMenu();
  const anchor = e.currentTarget;
  const me = window.__TTUYRMSH_ME__;
  const list = await invoke("statuses").catch(() => []);
  if (!myCard) myCard = await invoke("profile", { mri: me }).catch(() => null);
  const now = myPresence && myPresence.availability;
  const set = (a) => async () => {
    try {
      await invoke("set_status", { availability: a });
      toast(a ? t("Status: {0}", { 0: t(list.find((s) => s[1] === a)[0]) }) : t("Status reset"));
    } catch (err) {
      toast(t("Couldn't: {0}", { 0: err }));
    }
    setTimeout(loadMe, 1500);
  };
  const note = myPresence && myPresence.note;
  const noteDialog = () => modal(t("Status message"), (card, close) => {
    const input = el("textarea", "field");
    input.rows = 3;
    input.value = note ? note.replace(/<[^>]*>/g, "") : "";
    card.appendChild(input);
    buttons(card, close, t("Save"), async () => {
      try {
        await invoke("set_note", { note: input.value });
        toast(input.value.trim() ? t("Status message set") : t("Status message cleared"));
      } catch (err) {
        toast(t("Couldn't: {0}", { 0: err }));
      }
      setTimeout(loadMe, 1500);
    });
    setTimeout(() => input.focus(), 0);
  });
  const paused = pausedUntil();
  const pauseFor = (ms) => () => {
    localStorage.setItem("pausedUntil", String(ms));
    if (typeof sendNotifyPrefs === "function") sendNotifyPrefs();
    toast(ms ? t("Notifications paused until {0}", { 0: dateText(new Date(ms), { weekday: "short", hour: HOUR, minute: "2-digit" }) }) : t("Notifications back on"));
  };
  const in_ = (min) => Date.now() + min * 60e3;
  const tomorrow = new Date();
  tomorrow.setDate(tomorrow.getDate() + 1);
  tomorrow.setHours(8, 0, 0, 0);

  closeMenu();
  const menu = el("div", "menu me-card");
  menu.id = "menu";
  const org = el("div", "mc-org", (myCard && myCard.company) || "");
  const id = el("div", "mc-id");
  const av = avatar(window.__TTUYRMSH_MYNAME__ || t("Me"), "one", null, window.__TTUYRMSH_ME__);
  av.appendChild(badge(myPresence));
  const who = el("div");
  who.append(el("div", "mc-name", window.__TTUYRMSH_MYNAME__ || ""), el("div", "mc-mail", (myCard && myCard.email) || ""));
  const acct = el("button", "mc-acct");
  acct.append(el("span", null, t("View account")), icon("arrow-square-out"));
  acct.addEventListener("click", () => invoke("open_url", { url: "https://myaccount.microsoft.com/" }).catch(() => {}));
  who.appendChild(acct);
  id.append(av, who);
  menu.append(org, id);
  const items = [
    { icon: badge(myPresence), label: availOf(myPresence)[0], sub: () => [
      ...list.map(([label, a]) => ({ icon: badge({ availability: a }), label: (now === a || (now || "").startsWith(a) ? "✓ " : "") + t(label), act: set(a) })),
      "-",
      { icon: "arrows-clockwise", label: t("Reset status"), act: set(null) },
    ] },
    { icon: paused ? "bell-slash" : "bell", label: paused ? t("Notifications paused") : t("Pause notifications"), sub: () => [
      ...(paused ? [{ icon: "bell", label: t("Resume notifications"), act: pauseFor(0) }, "-"] : []),
      { label: t("30 minutes"), act: pauseFor(in_(30)) },
      { label: t("1 hour"), act: pauseFor(in_(60)) },
      { label: t("2 hours"), act: pauseFor(in_(120)) },
      { label: t("Until tomorrow"), act: pauseFor(tomorrow.getTime()) },
    ] },
    { icon: "pencil-line", label: note ? t("Edit status message") : t("Set status message"), sub: () => [
      { icon: "pencil-simple", label: note ? t("Edit…") : t("Set…"), act: noteDialog },
      ...(note ? [{ icon: "x", label: t("Clear status message"), act: async () => {
        await invoke("set_note", { note: "" }).catch((err) => toast(String(err)));
        setTimeout(loadMe, 1500);
      } }] : []),
    ] },
  ];
  for (const it of items) menu.appendChild(menuItem(it, menu));
  document.body.appendChild(menu);
  const r = anchor.getBoundingClientRect();
  menu.style.left = Math.max(8, r.right - menu.offsetWidth) + "px";
  menu.style.top = r.bottom + 4 + "px";
});

function pausedUntil() {
  const ms = Number(localStorage.getItem("pausedUntil") || 0);
  return ms > Date.now() ? ms : 0;
}

// the list's ⋯, as Teams': read everything, fold the sections, settings
function markAllRead() {
  for (const c of chats.filter((c) => c.unread)) chatAct(c, () => { c.unread = false; }, "mark_read", { conv: c.id });
}
function foldAll() {
  for (const sec of sections) collapsed.add(sec.id);
  localStorage.setItem("collapsed", JSON.stringify([...collapsed]));
  drawChats();
}
$("list-more").addEventListener("click", (e) => showMenu([
  { icon: "eyeglasses", label: t("Mark all as read"), hint: "Shift+Esc", act: markAllRead },
  { icon: "arrows-in-line-vertical", label: t("Collapse all sections"), hint: "Alt+Q", act: foldAll },
  "-",
  { icon: "gear-six", label: t("Settings"), hint: "Ctrl+,", act: () => openSettings() },
], e.currentTarget));
document.addEventListener("keydown", (e) => {
  if (e.shiftKey && e.key === "Escape" && !e.ctrlKey && !e.altKey) {
    e.preventDefault();
    markAllRead();
  } else if (e.altKey && !e.ctrlKey && (e.key === "q" || e.key === "Q")) {
    e.preventDefault();
    foldAll();
  }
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
  $("sh-list").replaceChildren(el("li", "nothing", t("Reading the history…")));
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
    $("sh-list").replaceChildren(el("li", "nothing", sharedFiles ? t("No files in the history here") : t("No links in the history here")));
    return;
  }
  $("sh-list").replaceChildren(...shown.map((it) => {
    const li = el("li", "sh");
    const open = el("button", "sh-open");
    open.append(icon(it.file ? "file" : "link-simple"), el("span", "sh-name", it.name));
    open.title = it.file ? t("Download and open") : it.url;
    open.addEventListener("click", () => {
      if (it.file) openFile({ name: it.name, url: it.url });
      else invoke("open_url", { url: it.url }).catch(() => {});
    });
    const when = it.time ? new Date(it.time) : null;
    const meta = el("span", "sh-meta", `${it.who}${when ? " · " + listTime(when.getTime()) : ""}`);
    const go = el("button", "icon-btn");
    go.title = t("Go to the message");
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
  markNewLine();
  atOldest = page.length < PAGE;
  const frag = document.createDocumentFragment();
  msgs.forEach((m, i) => frag.appendChild(item(i)));
  $("msgs").replaceChildren(frag);
  if (landing) land();
  else if (atBottom) box.scrollTop = box.scrollHeight;
}

// one message, with the day line above it when the day changes
// does message i start a run (a new day, sender, or 5 minutes later)?
function startsRun(i) {
  const m = msgs[i], prev = i > 0 ? msgs[i - 1] : null;
  return !prev || !sameDay(new Date(prev.ms), new Date(m.ms)) || !!prev.event || !!m.event || prev.sender !== m.sender || prev.mine !== m.mine || m.ms - prev.ms > 5 * 60e3;
}

function item(i) {
  const m = msgs[i], prev = i > 0 ? msgs[i - 1] : null;
  const d = new Date(m.ms);
  const newDay = !prev || !sameDay(new Date(prev.ms), d);
  const first = startsRun(i) || m.id === newLineId;
  // the run's last bubble gets Teams' round lower corner
  const last = i + 1 >= msgs.length || startsRun(i + 1) || msgs[i + 1].id === newLineId;
  if (!first) $("msgs").children[i - 1]?.querySelector(".msg")?.classList.remove("last");
  const wrap = el("div", "item");
  if (newDay) wrap.appendChild(el("div", "day", dayLabel(d)));
  if (m.id === newLineId) wrap.appendChild(el("div", "newline", t("New messages")));
  const row = m.event ? drawEvent(m) : drawMessage(m, first);
  if (last) row.classList.add("last");
  wrap.appendChild(row);
  if (frames.length) decorate(wrap, i);
  return wrap;
}

function redraw(i) {
  const node = $("msgs").children[i];
  if (!node) return;
  // a card's field being filled in keeps the focus, and where the caret was
  const a = document.activeElement;
  const slot = node.contains(a) && a.dataset ? a.dataset.cardInput : null;
  let sel = null;
  try {
    if (slot && a.selectionStart != null) sel = [a.selectionStart, a.selectionEnd];
  } catch {
    // inputs without a caret (number, date)
  }
  const fresh = item(i);
  node.replaceWith(fresh);
  const back = slot && fresh.querySelector(`[data-card-input="${CSS.escape(slot)}"]`);
  if (back) {
    back.focus({ preventScroll: true });
    try {
      if (sel) back.setSelectionRange(...sel);
    } catch {
      // as above
    }
  }
}

// keeps what the reader looks at in place while nodes come and go
function anchored(change) {
  const box = $("messages");
  const top = box.getBoundingClientRect().top;
  const anchor = [...$("msgs").children].find((n) => n.getBoundingClientRect().bottom > top);
  const before = anchor ? anchor.getBoundingClientRect().top : 0;
  change();
  if (anchor && anchor.isConnected) box.scrollTop += anchor.getBoundingClientRect().top - before;
  if (landing) landing.top = box.scrollTop; // not the reader's scroll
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
    toast(t("Couldn't load older messages: {0}", { 0: e }));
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
const clock = (ms) => dateText(new Date(ms), { hour: HOUR, minute: "2-digit" });

// a thread or call event: a quiet line
// as Teams': its icon where the avatar goes, the time, then the line
function drawEvent(m) {
  const line = el("div", "event");
  const text = el(m.event_url ? "a" : "span", "what", m.event);
  if (m.event_url) text.href = m.event_url;
  line.append(icon(m.event_icon || "info"), el("span", "at", clock(m.ms)), text);
  return line;
}

// ---- bots' cards answered here (a poll, a form) ----------------------------

// by `${conv}:${id}`: the view last drawn ({rev: the message's cards when
// asked, opened: which opening of the chat asked, view}), what is filled
// in and not sent yet ({"<card>/<input>": value}), the ask in flight and
// the clicks in flight ("<key>/<card>")
const cardViews = new Map();
const cardFilled = new Map();
const cardAsking = new Map();
const cardSending = new Set();
let chatOpenings = 0; // Teams refreshes a chat's cards as it opens
let cardSeq = 0;

// Teams asks for a card's view as it is seen, not as the page is built
let cardSeenBy = null;
const cardWatched = new Set(); // bodies waiting to be seen
function cardSeen() {
  cardSeenBy ||= new IntersectionObserver((entries) => {
    for (const e of entries) {
      if (!e.isIntersecting) continue;
      cardSeenBy.unobserve(e.target);
      cardWatched.delete(e.target);
      const { conv, m } = e.target.cardAsk;
      if (e.target.isConnected) askCard(conv, m);
    }
  }, { root: $("messages"), rootMargin: "100px 0px" });
  return cardSeenBy;
}

// the bot's view of message m's cards, then the message drawn again with
// it; one ask at a time per message. `ask`: the menu's "Refresh card"
function askCard(conv, m, ask = false) {
  const key = `${conv}:${m.id}`;
  if (cardAsking.has(key) && !ask) return cardAsking.get(key);
  const rev = m.card_ask, opened = chatOpenings;
  const p = (cardAsking.get(key) || Promise.resolve())
    .then(() => invoke("card_view", { conv, id: m.id, ask }))
    .then(
      (view) => cardViews.set(key, { rev, opened, view }),
      // not now: the last view, if it was of the message as it is
      () => cardViews.set(key, { rev, opened, view: cardViews.get(key)?.rev === rev ? cardViews.get(key).view : null }),
    )
    .finally(() => {
      if (cardAsking.get(key) === p) cardAsking.delete(key);
      redrawCards(conv, m.id);
    });
  cardAsking.set(key, p);
  return p;
}

// message `id` drawn again, where it is now, if its chat is open
function redrawCards(conv, id) {
  if (!current || current.id !== conv) return;
  const m = msgs.find((x) => x.id === id);
  if (m) redrawMsg(m);
}

// a bot's message as its cards, in `body`: the cached view at once, the
// bot's own asked for as it is seen; the text version until there is one
function cardsInto(body, conv, m) {
  const key = `${conv}:${m.id}`;
  const had = cardViews.get(key);
  const same = had && had.rev === m.card_ask;
  if (same && had.view) drawCards(body, conv, m, had.view);
  if (!same || had.opened !== chatOpenings) {
    // those a redraw or another chat took away are let go
    for (const b of cardWatched) {
      if (b.isConnected) continue;
      cardSeen().unobserve(b);
      cardWatched.delete(b);
    }
    body.cardAsk = { conv, m };
    cardWatched.add(body);
    cardSeen().observe(body);
  }
}

function drawCards(body, conv, m, view) {
  const nodes = [];
  if (view.title) {
    const d = el("div");
    d.innerHTML = view.title; // sanitized in Rust (ammonia)
    nodes.push(...d.childNodes);
  }
  view.cards.forEach((c, n) => nodes.push(drawCard(conv, m, n, c)));
  body.replaceChildren(...nodes);
}

// what to say of an input left as it is, or null when it can go
function inputProblem(p, value, control) {
  const bad = p.error || null;
  // half typed (a number as "12-", part of a date): it reads as empty
  if (control && control.validity && control.validity.badInput) return bad || t("This doesn't look right");
  if (p.required && (p.input === "toggle" ? value !== p.on : value === "")) return bad || t("Fill this in");
  if (value === "") return null;
  if (control && control.validity && !control.validity.valid) return bad || t("This doesn't look right");
  if (p.regex) {
    try {
      if (!new RegExp(p.regex).test(value)) return bad || t("This doesn't look right");
    } catch {
      // a pattern this engine can't read: the bot checks it
    }
  }
  return null;
}

// card `n` of message m: its texts, inputs and buttons. A button the card
// answers here checks the inputs, sends them to the bot and draws the card
// it gives back; the others only work in Teams.
function drawCard(conv, m, n, c) {
  const key = `${conv}:${m.id}`, sending = `${key}/${n}`;
  const card = el("div", "botcard");
  const fields = []; // {p, slot, get, focus, error}
  const hidden = []; // [id, value]
  const filled = () => {
    if (!cardFilled.has(key)) cardFilled.set(key, {});
    return cardFilled.get(key);
  };
  c.parts.forEach((p, at) => {
    if (p.kind === "html") {
      const d = el("div");
      d.innerHTML = p.html; // sanitized in Rust (ammonia)
      card.append(...d.childNodes);
      return;
    }
    if (p.kind === "hidden") {
      hidden.push([p.id, p.value]);
      return;
    }
    if (p.kind === "buttons") {
      card.appendChild(drawCardButtons(conv, m, n, c, card, p.buttons, fields, hidden));
      return;
    }
    // an input: as it was left, if it was
    const slot = `${n}/${p.id || "#" + at}`;
    const was = cardFilled.get(key)?.[slot];
    const value = was ?? p.value;
    const box = el("div", "cfield");
    if (p.label) box.appendChild(el("div", "clabel" + (p.required ? " required" : ""), p.label));
    const keep = (get) => () => (filled()[slot] = get());
    let get, focus;
    if (p.input === "choice" || p.input === "toggle") {
      const list = el("div", "choices");
      const name = `card-${++cardSeq}`;
      const options = p.input === "toggle" ? [{ title: p.title, value: p.on }] : p.choices;
      const multi = p.input === "toggle" || p.multi;
      // only a multiple choice joins its values with commas
      const on = p.input === "toggle" ? [value === p.on ? p.on : ""] : !value ? [] : p.multi ? value.split(",") : [value];
      for (const o of options) {
        const label = el("label", "choice");
        const i = el("input");
        i.type = multi ? "checkbox" : "radio";
        i.name = name;
        i.value = o.value;
        i.checked = on.includes(o.value);
        i.dataset.cardInput = `${slot}=${o.value}`;
        label.append(i, el("span", null, o.title));
        list.appendChild(label);
      }
      const checked = () => [...list.querySelectorAll("input:checked")].map((i) => i.value);
      get = p.input === "toggle" ? () => (checked().length ? p.on : p.off) : () => checked().join(",");
      list.addEventListener("change", keep(get));
      focus = () => list.querySelector("input")?.focus();
      box.appendChild(list);
    } else {
      const i = el(p.input === "text" && p.multiline ? "textarea" : "input", "field");
      if (i.tagName === "INPUT") i.type = p.input === "text" ? "text" : p.input;
      i.placeholder = p.placeholder;
      if (p.max_length) i.maxLength = p.max_length;
      if (p.min) i.min = p.min;
      if (p.max) i.max = p.max;
      if (p.input === "number") i.step = "any";
      i.value = value;
      i.dataset.cardInput = slot;
      get = () => i.value;
      i.addEventListener("input", keep(get));
      focus = () => i.focus();
      box.appendChild(i);
      box.control = i;
    }
    const error = el("div", "cerror");
    error.hidden = true;
    box.appendChild(error);
    card.appendChild(box);
    fields.push({ p, get, focus, control: box.control, error });
  });
  if (cardSending.has(sending)) card.querySelectorAll("button").forEach((b) => (b.disabled = true));
  return card;
}

function drawCardButtons(conv, m, n, c, card, buttons, fields, hidden) {
  const key = `${conv}:${m.id}`, sending = `${key}/${n}`;
  const row = el("div", "cardbtns");
  for (const b of buttons) {
    if (b.url) {
      const a = el("a", "cardbtn", b.title);
      a.href = b.url;
      row.appendChild(a);
      continue;
    }
    const btn = el("button", "cardbtn" + (b.positive ? " positive" : ""), b.title);
    btn.disabled = !b.enabled || !b.execute;
    if (!b.execute) btn.title = t("Only in Teams");
    btn.addEventListener("click", async (e) => {
      e.stopPropagation();
      // what it sends, checked first, as Teams does
      let wrong = null;
      if (b.inputs) {
        for (const f of fields) {
          const why = inputProblem(f.p, f.get(), f.control);
          f.error.textContent = why || "";
          f.error.hidden = !why;
          wrong ||= why && f;
        }
      }
      if (wrong) {
        wrong.focus();
        return;
      }
      const inputs = b.inputs ? Object.fromEntries([...hidden, ...fields.filter((f) => f.p.id).map((f) => [f.p.id, f.get()])]) : {};
      const all = [...card.querySelectorAll("button")];
      const before = all.map((x) => x.disabled);
      all.forEach((x) => (x.disabled = true));
      cardSending.add(sending);
      let drawn = false;
      try {
        const r = await invoke("card_action", { conv, id: m.id, card: n, rev: c.rev, key: b.execute, inputs });
        if (r.card) {
          // into the message as it is now, wherever it is drawn
          const had = cardViews.get(key);
          if (had && had.view) {
            had.view.cards[n] = r.card;
            if (!r.changed) {
              const f = cardFilled.get(key) || {};
              for (const k of Object.keys(f)) if (k.startsWith(`${n}/`)) delete f[k];
            }
            cardSending.delete(sending);
            redrawCards(conv, m.id);
            drawn = true;
          }
          if (r.changed) toast(t("The card changed; look at it again"));
        }
        if (r.note) toast(r.note);
      } catch (err) {
        // the error says whether it may have been taken
        toast(t("Sending to the app: {0}", { 0: err }));
      } finally {
        cardSending.delete(sending);
        // the bot said nothing new of the card: as it was left, buttons back
        if (!drawn) {
          if (card.isConnected) all.forEach((x, i) => (x.disabled = before[i]));
          else redrawCards(conv, m.id);
        }
      }
    });
    row.appendChild(btn);
  }
  return row;
}

function drawMessage(m, first) {
  const row = el("div", "msg" + (m.mine ? " mine" : "") + (first ? " first" : "") + (m.pending && !m.sent ? " pending" : "") + (m.failed ? " failed" : ""));
  row.msg = m;
  row.appendChild(avatar(m.sender || "?", "one", null, m.sender_mri));
  const b = el("div", "bubble");
  const meta = el("div", "meta");
  if (!m.mine) {
    const who = el("span", "who", m.sender);
    if (m.sender_mri && m.sender_mri.startsWith("8:")) {
      who.classList.add("link");
      who.title = t("Profile");
      who.addEventListener("click", (e) => {
        e.stopPropagation();
        profileCard(m.sender_mri);
      });
    }
    meta.appendChild(who);
  }
  meta.appendChild(el("span", "at", clock(m.ms)));
  if (m.edited && !m.deleted) meta.appendChild(el("span", "ed", t("Edited")));
  if (info.pinned.has(String(m.id))) meta.appendChild(el("span", "ed", t("📌 Pinned")));
  // as Teams': a pink bookmark when saved, an alarm with a reminder
  for (const [on, name, label] of [[savedIds.has(String(m.id)), "bookmark-simple-fill", t("Saved")], [remindIds.has(String(m.id)), "alarm-fill", t("Reminder set")]]) {
    if (!on) continue;
    const mark = el("span", "ed mark");
    mark.title = label;
    mark.appendChild(icon(name));
    meta.appendChild(mark);
  }
  if (m.pending && !m.sent) meta.appendChild(el("span", "ed", t("Sending…")));
  if (m.failed) {
    const f = el("span", "fail", t("Failed to send"));
    f.title = m.failed;
    const r = el("span", "retry", t("Retry"));
    r.addEventListener("click", () => retry(m));
    meta.append(f, r);
  }
  // as Teams: the name and time above the bubble, not in it; a later
  // message of the same run shows them only when something is to say
  const col = el("div", "col");
  if (first || meta.querySelector(".ed, .fail")) col.appendChild(meta);
  b.title = dateText(new Date(m.ms), { weekday: "short", day: "numeric", month: "short", hour: HOUR, minute: "2-digit" });
  const body = el("div", "body");
  if (m.deleted) body.appendChild(el("span", "deleted", t("This message has been deleted.")));
  else body.innerHTML = m.html; // sanitized in Rust (ammonia); CSP forbids inline script
  body.querySelectorAll("img.pic").forEach(reservePic);
  if (!m.deleted && m.forwards && m.forwards.length) forwardHeads(body, m.forwards);
  if (!m.deleted) quoteTimes(body);
  b.appendChild(body);
  for (const c of m.links || []) b.appendChild(linkCard(c));
  // a link that came without a card: Teams' preview service, once shown
  if (LIVE && m.link_ask && !(m.links || []).length) {
    const slot = el("div");
    b.appendChild(slot);
    invoke("link_preview", { url: m.link_ask }).then((c) => c && slot.replaceWith(linkCard(c))).catch(() => {});
  }
  // a bot's card answered here (a poll): as the bot shows it to you, with
  // its choices and buttons; the text version until then
  if (LIVE && m.card_ask && !m.deleted) cardsInto(body, current.id, m);
  for (const f of m.files || []) b.appendChild(f.preview ? filePic(f) : fileCard(f));
  let reacts = null;
  if (m.reactions.length) {
    const r = el("div", "reacts");
    for (const x of m.reactions) {
      const chip = el("button", "react" + (x.mine ? " mine" : ""), x.n > 1 ? ` ${x.n}` : "");
      chip.prepend(x.picture ? emojiImg(x.key, x.emoji, x.picture) : x.emoji);
      chip.title = (x.who && x.who.length ? x.who.map((w) => (x.mine && w === "You" ? t("You") : w)).join(", ") + "\n" : "") + (x.mine ? t("Click to remove yours") : t("Click to react"));
      chip.addEventListener("click", () => toggleReaction(m, x.key));
      r.appendChild(chip);
    }
    // and a pill to add one, as Teams'
    if (LIVE && !m.pending && !m.failed) {
      const add = el("button", "react add");
      add.title = t("More reactions");
      add.appendChild(icon("smiley"));
      add.addEventListener("click", (e) => emojiPicker(e.currentTarget, (x) => toggleReaction(m, x[0], x[1], x[5])));
      r.appendChild(add);
    }
    reacts = r;
  }
  // the hover bar is made on the first hover (see #msgs' mouseover)
  if (LIVE && !m.pending && !m.failed && !m.deleted) b.dataset.acts = "1";
  col.appendChild(b);
  if (reacts) col.appendChild(reacts);
  row.appendChild(col);
  return row;
}

// a reply's quote: the quoted message's date and time beside its author,
// as Teams' "18/12/2026 10:36" (its id is when it was sent)
function quoteTimes(body) {
  body.querySelectorAll("blockquote.quote[data-mid]").forEach((q) => {
    const ms = Number(q.dataset.mid), who = q.querySelector(":scope > b:first-child, :scope > strong:first-child");
    if (!who || !(ms > 1e12 && ms < 1e13) || q.querySelector(".qtime")) return;
    who.after(el("span", "qtime", `${dateText(new Date(ms), { day: "2-digit", month: "2-digit", year: "numeric" })} ${hm(ms)}`));
  });
}

// a forwarded message's quote: ↪, who wrote it and when, as Teams'
function forwardHeads(body, forwards) {
  body.querySelectorAll("blockquote.fwd").forEach((q, n) => {
    const f = forwards[n];
    if (!f) return;
    const name = f.name || (f.mri === window.__TTUYRMSH_ME__ ? t("You") : t("Someone"));
    const head = el("div", "fwd-head");
    const who = el("span", "who", name);
    if (f.mri && f.mri.startsWith("8:") && f.mri !== window.__TTUYRMSH_ME__) {
      who.classList.add("link");
      who.title = t("Profile");
      who.addEventListener("click", (e) => {
        e.stopPropagation();
        profileCard(f.mri);
      });
    }
    head.append(icon("arrow-bend-up-right"), avatar(name, "one", null, f.mri), who);
    if (f.ms) {
      const d = new Date(f.ms);
      head.appendChild(el("span", "at", dateText(d, { day: "2-digit", month: "2-digit", year: "numeric" }) + " " + clock(f.ms)));
    }
    q.prepend(head);
  });
}

// what shows over a bubble on hover: quick reactions and the ⋯ menu
// a bubble narrower than its bar: the bar starts at the bubble's left
// rather than reaching past the avatar
document.getElementById("msgs").addEventListener("mouseover", (e) => {
  const b = e.target.closest?.(".bubble");
  if (b && b.dataset.acts) {
    delete b.dataset.acts;
    b.appendChild(actions(b.closest(".msg").msg));
  }
  if (b && !b.dataset.w) {
    b.dataset.w = "1";
    b.classList.toggle("narrow", !b.closest(".mine") && b.offsetWidth < 250);
  }
});

function actions(m) {
  const bar = el("div", "actions");
  for (const [key, emoji] of QUICK.slice(0, 4)) {
    const btn = el("button", "qr");
    btn.appendChild(emojiImg(key, emoji, reactionUrl(key)));
    btn.title = key;
    btn.addEventListener("click", () => toggleReaction(m, key, emoji));
    bar.appendChild(btn);
  }
  const all = el("button", "qr");
  all.title = t("More reactions");
  all.appendChild(icon("smiley"));
  all.addEventListener("click", (e) => emojiPicker(e.currentTarget, (x) => toggleReaction(m, x[0], x[1], x[5])));
  bar.appendChild(all);
  bar.appendChild(el("span", "sep"));
  // as Teams': yours offer Edit here, others' a quoted reply
  const quote = el("button", "qr");
  quote.title = m.mine ? t("Edit") : t("Reply with quote");
  quote.appendChild(icon(m.mine ? "pencil-simple" : "quotes"));
  quote.addEventListener("click", () => setContext(m.mine ? "edit" : "reply", m));
  bar.appendChild(quote);
  const ask = el("button", "qr ai");
  ask.title = t("Ask Claude about this");
  ask.appendChild(icon("sparkle"));
  ask.addEventListener("click", () => openFrame(m));
  bar.appendChild(ask);
  const more = el("button", "qr more");
  more.title = t("More options");
  more.appendChild(icon("dots-three"));
  more.addEventListener("click", (e) => messageMenu(m, e.currentTarget));
  bar.appendChild(more);
  return bar;
}

function redrawMsg(m) {
  const i = msgs.indexOf(m);
  if (i >= 0) redraw(i);
}

// the reaction "like" shows the thumb, the emoji "yes" (as Rust's reaction_src)
const reactionUrl = (key) => emojiUrl(key === "like" ? "yes" : key);

async function toggleReaction(m, key, emoji = key, picture = reactionUrl(key)) {
  const had = m.reactions.find((r) => r.key === key);
  const add = !(had && had.mine);
  const before = m.reactions.map((r) => ({ ...r }));
  if (had) {
    had.mine = add;
    had.n += add ? 1 : -1;
    if (had.n <= 0) m.reactions = m.reactions.filter((r) => r !== had);
  } else {
    m.reactions.push({ key, emoji, picture, n: 1, mine: true });
  }
  redrawMsg(m);
  try {
    await invoke("react", { conv: current.id, id: String(m.id), key, add });
  } catch (e) {
    m.reactions = before;
    redrawMsg(m);
    toast(t("Couldn't react: {0}", { 0: e }));
  }
}

// ---- the message menu --------------------------------------------------------

const msgLink = (conv, id) =>
  `https://teams.microsoft.com/l/message/${conv}/${id}?context=%7B%22contextType%22%3A%22chat%22%7D`;

// Teams' order, icons and keys (Q, F, S, Del, P, U); what Teams has and we
// don't (Outlook, translation, report) is left out
function messageMenu(m, anchor) {
  const id = String(m.id), conv = current.id;
  const saved = savedIds.has(id), pinned = info.pinned.has(id);
  const items = [
    m.mine && { icon: "quotes", label: t("Reply with quote"), hint: "Q", act: () => setContext("reply", m) },
    { icon: "arrow-bend-up-right", label: t("Forward"), hint: "F", act: () => forwardDialog(m) },
    { icon: "link-simple", label: t("Copy link"), act: () => copy(msgLink(conv, id)) },
    { icon: saved ? "bookmark-simple-fill" : "bookmark-simple", label: saved ? t("Remove from saved") : t("Save this message"), hint: "S", act: () => act(saved ? t("Removed from saved") : t("Saved 🔖"), "save", { conv, id, save: !saved }, () => {
      saved ? savedIds.delete(id) : savedIds.add(id);
      saved ? unsaving.set(id, Date.now()) : unsaving.delete(id);
      redrawMsg(m);
      quickRows();
      if (side === "saved") loadSaved();
    }) },
    { icon: "alarm", label: t("Remind me"), sub: () => remindItems(m) },
    { icon: "sparkle", label: t("Ask Claude about this"), act: () => openFrame(m) },
    m.mine && { icon: "trash", label: t("Delete"), hint: "Del", act: () => confirmDialog(t("Delete this message?"), t("Delete"), () => act(t("Deleted"), "delete", { conv, id }, () => {
      m.deleted = true;
      redrawMsg(m);
    })) },
    { icon: pinned ? "push-pin-fill" : "push-pin", label: pinned ? t("Unpin") : t("Pin for everyone"), hint: "P", act: () => act(pinned ? t("Unpinned") : t("📌 Pinned for everyone"), "pin", { conv, id, pin: !pinned }, () => {
      pinned ? info.pinned.delete(id) : info.pinned.add(id);
      redrawMsg(m);
    }) },
    m.mine && readBy(m),
    // a card Teams doesn't refresh on its own: from here, as in Teams
    m.card_ask && cardViews.get(`${conv}:${m.id}`)?.view?.cards.some((c) => c.refresh) && { icon: "arrows-clockwise", label: t("Refresh card"), act: () => askCard(conv, m, true) },
    "-",
    { icon: "eye-slash", label: t("Mark as unread"), hint: "U", act: () => act(t("Marked as unread"), "mark_unread", { conv, id: m.id }, () => {
      const c = chats.find((x) => x.id === conv);
      if (c) c.unread = true;
      drawChats();
    }) },
    "-",
    { label: t("More actions"), sub: () => [
      !m.mine && { icon: "arrow-bend-up-left", label: t("Reply"), act: () => setContext("reply", m) },
      m.mine && { icon: "pencil-simple", label: t("Edit"), act: () => setContext("edit", m) },
      { icon: "file", label: t("Copy text"), act: () => copy(textOf(m)) },
      (m.edited || m.deleted) && { icon: "clock", label: t("Edit history"), act: () => historyDialog(m) },
    ].filter(Boolean) },
  ];
  showMenu(items.filter(Boolean), anchor);
}

// "Read by 5 of 8", with who has and who hasn't in its submenu
function readBy(m) {
  const me = window.__TTUYRMSH_ME__;
  const others = info.horizons.filter(([mri]) => mri !== me);
  if (!others.length) return null;
  const name = (mri) => (info.members.find(([x]) => x === mri) || [mri, t("Someone")])[1];
  const read = others.filter(([, ms]) => ms >= m.id);
  return { icon: "eye", label: t("Read by {0} of {1}", { 0: read.length, 1: others.length }), sub: () => others.map(([mri, ms]) => ({
    icon: ms >= m.id ? "check-circle" : "clock", label: name(mri), act: () => {},
  })) };
}

function countReminders() {
  invoke("reminders_list").then(setReminders, () => {});
}

function remindItems(m) {
  const at = (ms) => () => act(t("I'll remind you {0}", { 0: dateText(new Date(ms), { weekday: "short", hour: HOUR, minute: "2-digit" }) }), "remind", { conv: current.id, id: String(m.id), atMs: ms }, () => {
    remindersOpen++;
    remindIds.add(String(m.id));
    redrawMsg(m);
    quickRows();
    setTimeout(countReminders, 5000);
  });
  const now = Date.now();
  const tomorrow = new Date();
  tomorrow.setDate(tomorrow.getDate() + 1);
  tomorrow.setHours(9, 0, 0, 0);
  return [
    { label: t("In 20 minutes"), act: at(now + 20 * 60e3) },
    { label: t("In 1 hour"), act: at(now + 60 * 60e3) },
    { label: t("In 3 hours"), act: at(now + 3 * 60 * 60e3) },
    { label: t("Tomorrow at 9:00"), act: at(tomorrow.getTime()) },
  ];
}

// runs a command, says how it went
async function act(done, cmd, args, after) {
  try {
    await invoke(cmd, args);
    if (after) after();
    toast(done);
  } catch (e) {
    toast(t("Couldn't do it: {0}", { 0: e }));
  }
}

// the text of a message, lines kept; parsed inert (no image loads)
function textOf(m) {
  const doc = new DOMParser().parseFromString(m.html, "text/html");
  doc.querySelectorAll("img.emoji").forEach((b) => b.replaceWith(b.alt));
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
  toast(ok ? t("Copied") : t("Couldn't copy"));
}

function fileCard(f) {
  const card = el("button", "file");
  card.title = f.url ? t("Download and open") : t("No link to this file");
  card.append(icon("paperclip"), el("span", "fname", f.name), el("span", "fkind", (f.kind || "").toUpperCase()));
  card.addEventListener("click", () => openFile(f));
  return card;
}
// an image sent as a file: Teams' reduced copy in its place, the file
// itself on a click; the card if the copy doesn't come
function filePic(f) {
  const [src, size] = f.preview;
  const b = el("button", "filepic");
  b.title = f.name;
  const img = el("img");
  img.alt = f.name;
  img.loading = "lazy";
  img.decoding = "async";
  if (size) {
    // as big as it shows, so the chat doesn't jump when it comes
    const k = Math.min(1, 240 / size[1], 360 / size[0]);
    img.style.width = `${Math.round(size[0] * k)}px`;
    img.style.height = `${Math.round(size[1] * k)}px`;
  }
  img.addEventListener("error", () => b.replaceWith(fileCard(f)));
  img.src = src;
  b.appendChild(img);
  b.addEventListener("click", () => openFile(f));
  return b;
}
function openFile(f) {
  if (!f.url) return toast(t("No link to this file"));
  toast(t("Downloading {0}…", { 0: f.name }));
  invoke("open_file", { url: f.url, name: f.name }).then(
    (path) => toast(t("Saved to {0}", { 0: path })),
    (e) => toast(t("Couldn't open it: {0}", { 0: e })),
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
    menu.appendChild(it instanceof Node ? it : menuItem(it, menu));
  }
  document.body.appendChild(menu);
  // an element, or the point where the mouse was (a right click)
  const point = anchor.getBoundingClientRect === undefined;
  const r = point ? { left: anchor.x, right: anchor.x, top: anchor.y, bottom: anchor.y } : anchor.getBoundingClientRect();
  const w = menu.offsetWidth, h = menu.offsetHeight;
  menu.style.left = Math.max(8, Math.min(point ? r.left : r.right - w, innerWidth - w - 8)) + "px";
  menu.style.top = (r.bottom + h + 8 > innerHeight ? Math.max(8, r.top - h - 4) : r.bottom + 4) + "px";
}

// a menu's row: an icon (or a presence badge), the text, a shortcut, and a
// chevron when it opens a submenu beside it (it.sub: () => items), as Teams'
function menuItem(it, menu) {
  const b = el("button", "mi" + (it.danger ? " danger" : ""));
  b.disabled = !!it.off;
  if (it.icon) b.appendChild(typeof it.icon === "string" ? icon(it.icon) : it.icon);
  b.appendChild(el("span", "lbl", it.label));
  if (it.hint) b.appendChild(el("span", "hint", it.hint));
  if (it.sub) b.appendChild(Object.assign(icon("caret-right"), { classList: "ico chev" }));
  const open = () => {
    $("submenu")?.remove();
    for (const o of menu.querySelectorAll(".mi.open")) o.classList.remove("open");
    if (!it.sub || it.off) return;
    b.classList.add("open");
    const sub = el("div", "menu sub");
    sub.id = "submenu";
    for (const s of it.sub()) sub.appendChild(s instanceof Node ? s : s === "-" ? el("div", "sep") : menuItem(s, sub));
    document.body.appendChild(sub);
    const r = b.getBoundingClientRect(), w = sub.offsetWidth, h = sub.offsetHeight;
    sub.style.left = (r.right + w + 4 > innerWidth ? r.left - w - 4 : r.right + 4) + "px";
    sub.style.top = Math.max(8, Math.min(r.top - 4, innerHeight - h - 8)) + "px";
  };
  if (menu.id === "menu") b.addEventListener("mouseenter", open);
  b.addEventListener("click", (e) => {
    e.stopPropagation();
    if (it.sub) return open();
    closeMenu();
    it.act();
  });
  return b;
}

// a menu's keys, as Teams': the letter shown at the row's right
document.addEventListener("keydown", (e) => {
  const menu = $("submenu") || $("menu");
  if (!menu || e.ctrlKey || e.altKey || e.metaKey) return;
  const key = e.key === "Delete" ? "DEL" : e.key.toUpperCase();
  const row = [...menu.querySelectorAll(".mi")].find((b) => b.querySelector(".hint")?.textContent.toUpperCase() === key);
  if (row && key.length > 0 && (key.length === 1 || key === "DEL")) {
    e.preventDefault();
    e.stopPropagation();
    row.click();
  }
}, true);

// ---- a group's picture, as Teams' "Change avatar" -----------------------------------

// a group chat; a meeting's chat keeps the meeting's
const hasPicture = (c) => c && c.kind === "group" && /@thread\.v2$/.test(c.id) && !c.id.startsWith("19:meeting_");
function headAvatar(c) {
  const a = Object.assign(avatar(c.title, c.kind, c.id), { id: "conv-avatar" });
  if (LIVE && hasPicture(c)) {
    a.classList.add("changeable");
    a.title = t("Change picture");
    a.setAttribute("role", "button");
    const cam = el("span", "cam");
    cam.appendChild(icon("camera"));
    a.appendChild(cam);
    a.addEventListener("click", () => groupPicture(c));
  }
  $("conv-avatar").replaceWith(a);
}
let pictureChoices = null;
// the lavender of Teams' own pictures, behind an emoji
const EMOJI_BACK = [232, 235, 250];
async function groupPicture(c) {
  if (!pictureChoices) pictureChoices = await invoke("group_picture_choices").catch(() => null);
  modal(t("Group picture"), (card, close) => {
    card.classList.add("gpic");
    const x = el("button", "gpic-x");
    x.title = t("Close");
    x.appendChild(icon("x"));
    x.addEventListener("click", close);
    const preview = el("div", "gpic-preview");
    const grid = el("div", "gpic-grid");
    const save = el("button", "btn primary", t("Save"));
    save.disabled = true;
    let chosen = null;
    const big = (src) => {
      const a = el("div", "avatar big");
      if (src) putPhoto(a, src);
      return a;
    };
    const emojiFace = (e) => {
      const a = el("div", "avatar big gpic-emoji");
      a.style.background = `rgb(${EMOJI_BACK.join(",")})`;
      a.appendChild(emojiImg(e[0], e[1]));
      return a;
    };
    const choose = (b, choice, face) => {
      chosen = choice;
      for (const o of grid.children) o.classList.toggle("on", o === b);
      preview.replaceChildren(face());
      save.disabled = !choice;
    };
    const present = () => Object.assign(avatar(c.title, c.kind, c.id), { className: "avatar big" });
    const mine = el("button", "gpic-opt on");
    mine.title = t("Current picture");
    mine.appendChild(avatar(c.title, c.kind, c.id));
    mine.addEventListener("click", () => choose(mine, null, present));
    grid.appendChild(mine);
    for (const [file, name, src] of pictureChoices || []) {
      const b = el("button", "gpic-opt");
      b.title = t(name);
      const img = el("img");
      img.alt = t(name);
      img.loading = "lazy";
      img.src = src;
      b.appendChild(img);
      b.addEventListener("click", () => choose(b, { illustration: file }, () => big(src)));
      grid.appendChild(b);
    }
    preview.appendChild(present());
    const row = el("div", "gpic-row");
    const up = el("button", "gpic-act");
    up.title = t("Upload an image from your computer. For the best result, choose an image of at least 1600 x 1600 px. Maximum size 4 MB.");
    up.append(icon("upload-simple"), el("span", null, t("Upload")));
    up.addEventListener("click", async () => {
      try {
        const src = await invoke("pick_group_picture");
        if (src) choose(null, { picked: src }, () => big(src));
      } catch (e) {
        toast(String(e));
      }
    });
    const emo = el("button", "gpic-act");
    emo.title = t("Choose an emoji for the group's picture");
    emo.append(icon("smiley"), el("span", null, t("Emoji")));
    emo.addEventListener("click", async () => {
      await emojiPicker(emo, (e) => {
        if (e[5]) return toast(t("Only Teams' own emoji can be the picture")); // the organization's own
        choose(null, { emoji: { id: e[0], background: EMOJI_BACK } }, () => emojiFace(e));
      });
      const pop = $("menu");
      if (pop) pop.style.zIndex = 31; // over this dialog
    });
    save.addEventListener("click", async () => {
      save.disabled = true;
      save.textContent = t("Saving…");
      try {
        c.picture = await invoke("set_group_picture", { conv: c.id, choice: chosen });
        close();
        toast(t("Picture changed"));
        if (current && current.id === c.id) headAvatar(current);
        drawChats();
      } catch (e) {
        toast(String(e));
        save.textContent = t("Save");
        save.disabled = false;
      }
    });
    row.append(up, emo, el("span", "grow"), save);
    card.append(x, preview, el("div", "sep"), grid, row);
  });
}

function closeMenu() {
  $("menu")?.remove();
  $("submenu")?.remove();
}

document.addEventListener("mousedown", (e) => {
  if (!e.target.closest("#menu, #submenu, #me")) closeMenu();
});

// A click whose mouse slipped a pixel or two marks the letter under it
// (WebKit has no least distance for marking text): it is still a click.
// Not in a text field, nor for a double click or Shift.
let pressed = null;
document.addEventListener("mousedown", (e) => {
  pressed = e.button === 0 && e.detail === 1 && !e.shiftKey ? { x: e.clientX, y: e.clientY } : null;
}, true);
document.addEventListener("mouseup", (e) => {
  const from = pressed;
  pressed = null;
  if (!from || Math.hypot(e.clientX - from.x, e.clientY - from.y) >= 4) return;
  if (e.target.closest?.("input, textarea, [contenteditable]")) return;
  const sel = getSelection();
  if (!sel.isCollapsed) sel.removeAllRanges();
}, true);

// Teams' apps by hand: what their pages would send, from our own dialogs
$("apps-btn").addEventListener("click", (e) => {
  const c = current;
  if (!c) return;
  showMenu([{ icon: "chart-bar", label: t("Poll"), act: () => pollDialog(c) }], e.currentTarget);
});

// as Polls' (Microsoft Forms) dialog: a question, 2 to 10 options, one or
// more answers, whether names are kept and results shared
function pollDialog(c) {
  const MAX = 10;
  modal(t("Poll"), (card, close) => {
    card.classList.add("poll-dialog");
    const question = el("input", "poll-q");
    question.placeholder = t("Question");
    question.maxLength = 400;
    const list = el("div", "poll-opts");
    const multi = Object.assign(el("input", "switch"), { type: "checkbox" });
    const add = el("button", "poll-add");
    add.append(icon("plus"), el("span", null, t("Add option")));
    const send = el("button", "btn primary", t("Send"));
    const options = () => [...list.querySelectorAll("input")];
    const check = () => {
      const filled = options().map((i) => i.value.trim()).filter(Boolean);
      send.disabled = !question.value.trim() || filled.length < 2 || new Set(filled.map((o) => o.toLowerCase())).size < filled.length;
      add.disabled = options().length >= MAX;
      list.classList.toggle("multi", multi.checked);
      options().forEach((i, n) => (i.placeholder = t("Option {n}", { n: n + 1 })));
      for (const x of list.querySelectorAll(".poll-x")) x.hidden = options().length <= 2;
    };
    const option = () => {
      const row = el("div", "poll-opt");
      const input = el("input");
      input.maxLength = 200;
      input.addEventListener("input", check);
      input.addEventListener("keydown", (e) => {
        if (e.key !== "Enter") return;
        e.preventDefault();
        const all = options(), at = all.indexOf(input);
        if (at < all.length - 1) all[at + 1].focus();
        else if (all.length < MAX) add.click();
      });
      const x = el("button", "icon-btn poll-x");
      x.title = t("Remove option");
      x.appendChild(icon("trash"));
      x.addEventListener("click", () => {
        row.remove();
        check();
      });
      row.append(el("span", "poll-mark"), input, x);
      list.appendChild(row);
      return input;
    };
    add.addEventListener("click", () => {
      if (options().length >= MAX) return;
      option().focus();
      check();
    });
    question.addEventListener("input", check);
    question.addEventListener("keydown", (e) => {
      if (e.key === "Enter") {
        e.preventDefault();
        options()[0].focus();
      }
    });
    multi.addEventListener("change", check);
    option();
    option();
    const row = el("div", "poll-row");
    const multiLabel = el("label", "poll-multi");
    multiLabel.append(multi, el("span", null, t("Multiple answers")));
    row.append(add, multiLabel);
    const box = (text, on) => {
      const l = el("label", "poll-check");
      const i = Object.assign(el("input"), { type: "checkbox", checked: on });
      l.append(i, el("span", null, text));
      return [l, i];
    };
    const [namesLabel, names] = box(t("Record names of respondents (visible only to you)"), false);
    const [shareLabel, share] = box(t("Share aggregate results with respondents"), true);
    const btns = el("div", "btns");
    const cancel = el("button", "btn", t("Cancel"));
    cancel.addEventListener("click", close);
    send.addEventListener("click", async () => {
      send.disabled = true;
      send.textContent = t("Sending…");
      const poll = { question: question.value, options: options().map((i) => i.value), multi: multi.checked, names: names.checked, share: share.checked };
      try {
        await invoke("create_poll", { conv: c.id, poll, lang: LANG });
        close();
      } catch (e) {
        toast(t("The poll wasn't sent: {why}", { why: String(e) }));
        send.textContent = t("Send");
        check();
      }
    });
    btns.append(cancel, send);
    card.append(question, list, row, namesLabel, shareLabel, btns);
    check();
    setTimeout(() => question.focus());
  });
}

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
  const cancel = el("button", "btn", t("Cancel"));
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

// as Teams': recipients (chats and people) as chips, a message of your
// own above the forwarded one, and the preview
function forwardDialog(m) {
  modal(t("Forward this message"), (card, close) => {
    card.classList.add("fwd-dialog");
    card.appendChild(el("p", "hint", t("You can forward it to any chat or person.")));
    const label = el("div", "fd-label");
    label.append(t("Add recipients"), el("span", "req", " *"));
    const field = el("div", "fd-field");
    const chips = el("div", "to-chips");
    const input = el("input");
    input.placeholder = t("Enter a name, email or chat");
    field.append(chips, input);
    field.addEventListener("click", () => input.focus());
    const found = el("div", "menu fd-found");
    found.hidden = true;
    const wrap = el("div", "fd-wrap");
    wrap.append(field, found);
    const picked = []; // { chat } or { person }
    const name = (p) => (p.chat ? p.chat.title : p.person.name);
    const drawChips = () => {
      chips.replaceChildren(...picked.map((p, i) => {
        const chip = el("span", "chip");
        chip.append(avatar(name(p), p.chat ? p.chat.kind : "one", p.chat?.id, p.person?.mri), el("span", null, name(p)));
        const x = el("button", "x", "×");
        x.title = t("Remove");
        x.addEventListener("click", (e) => {
          e.stopPropagation();
          picked.splice(i, 1);
          drawChips();
        });
        chip.appendChild(x);
        return chip;
      }));
      ok.disabled = !picked.length;
    };
    const add = (p) => {
      picked.push(p);
      drawChips();
      input.value = "";
      found.hidden = true;
      input.focus();
    };
    const row = (title, kind, detail, p) => {
      const b = el("button", "mi");
      const txt = el("span", "lbl");
      txt.append(el("span", null, title), el("span", "detail", detail || ""));
      b.append(avatar(title, kind, p.chat?.id, p.person?.mri), txt);
      b.addEventListener("mousedown", (e) => e.preventDefault());
      b.addEventListener("click", () => add(p));
      return b;
    };
    let timer, asked = 0;
    const search = () => {
      const q = input.value.trim();
      const f = fold(q);
      const mine = picked.filter((p) => p.chat).map((p) => p.chat.id);
      const local = q ? chats.filter((c) => !c.fresh && !mine.includes(c.id) && (fold(c.title).includes(f) || fold(c.real).includes(f))).slice(0, 6) : [];
      const draw = (people) => {
        const rows = local.map((c) => row(c.title, c.kind, c.kind === "one" ? t("Chat") : c.kind === "meeting" ? t("Meeting chat") : c.kind === "notes" ? "" : t("Group chat"), { chat: c }));
        // people with no chat in the list above
        const shown = new Set(local.filter((c) => c.kind === "one").map((c) => c.key));
        for (const p of people) if (!shown.has(p.mri) && !picked.some((x) => (x.person ? x.person.mri : x.chat.kind === "one" && x.chat.key) === p.mri)) rows.push(row(p.name, "one", p.detail || p.email || "", { person: p }));
        found.replaceChildren(...rows);
        found.hidden = !rows.length;
      };
      draw([]);
      clearTimeout(timer);
      if (!q || !LIVE) return;
      const n = ++asked;
      timer = setTimeout(async () => {
        const people = await invoke("people_search", { q }).catch(() => []);
        if (n === asked) draw(people);
      }, 200);
    };
    input.addEventListener("input", search);
    input.addEventListener("blur", () => setTimeout(() => (found.hidden = true), 150));
    input.addEventListener("keydown", (e) => {
      if (e.key === "Enter" && !found.hidden && found.firstChild) {
        e.preventDefault();
        found.firstChild.click();
      } else if (e.key === "Backspace" && !input.value && picked.length) {
        picked.pop();
        drawChips();
      } else if (e.key === "Escape" && !found.hidden) {
        e.stopPropagation();
        found.hidden = true;
      }
    });
    const preview = el("div", "fd-preview");
    const note = el("textarea", "fd-note");
    note.rows = 1;
    note.placeholder = t("Add a message (optional)");
    note.addEventListener("input", () => {
      note.style.height = "auto";
      note.style.height = Math.min(note.scrollHeight, 120) + "px";
    });
    const body = el("div", "body");
    const q = el("blockquote", "fwd");
    q.innerHTML = m.html; // sanitized in Rust
    body.appendChild(q);
    forwardHeads(body, [{ name: m.mine ? "" : m.sender, mri: m.sender_mri, ms: m.ms }]);
    preview.append(note, body);
    card.append(label, wrap, el("div", "fd-label", t("Message preview")), preview);
    const conv = current.id;
    const ok = buttons(card, close, t("Forward"), async () => {
      try {
        const targets = [];
        for (const p of picked) targets.push(p.chat ? p.chat.id : (await invoke("chat_with", { mri: p.person.mri }))[0]);
        await invoke("forward", { conv, id: String(m.id), targets, comment: note.value.trim() || null });
        toast(targets.length > 1 ? t("Forwarded to {0} chats", { 0: targets.length }) : t("Forwarded to 1 chat"));
      } catch (e) {
        toast(t("Couldn't forward: {0}", { 0: e }));
      }
    });
    ok.disabled = true;
    setTimeout(() => input.focus(), 0);
  });
}

async function historyDialog(m) {
  let versions = [];
  try {
    versions = await invoke("versions", { conv: current.id, id: m.id });
  } catch (e) {
    return toast(t("Couldn't read the history: {0}", { 0: e }));
  }
  modal(t("Edit history"), (card, close) => {
    const list = el("div", "history");
    if (!versions.length) list.appendChild(el("p", "hint", t("No earlier version was seen by this app.")));
    for (const v of versions) {
      const item = el("div", "version");
      item.appendChild(el("div", "meta", v.edited ? t("Earlier version") : t("First version")));
      const body = el("div", "body");
      body.innerHTML = v.html; // sanitized in Rust
      item.appendChild(body);
      list.appendChild(item);
    }
    const now = el("div", "version");
    now.appendChild(el("div", "meta", t("Now")));
    const body = el("div", "body");
    if (m.deleted) body.appendChild(el("span", "deleted", t("Deleted")));
    else body.innerHTML = m.html;
    now.appendChild(body);
    list.appendChild(now);
    card.appendChild(list);
    const row = el("div", "btns");
    const ok = el("button", "btn primary", t("Close"));
    ok.addEventListener("click", close);
    row.appendChild(ok);
    card.appendChild(row);
  });
}

// a link's card: title, site, description, picture; opens the link
function linkCard(c) {
  const card = el("button", "linkcard");
  card.title = c.url;
  if (c.image) {
    const img = el("img", "lc-pic");
    img.src = c.image;
    img.loading = "lazy";
    img.addEventListener("error", () => img.remove());
    card.appendChild(img);
  }
  const text = el("div", "lc-text");
  if (c.site) text.appendChild(el("div", "lc-site", c.site));
  if (c.title) text.appendChild(el("div", "lc-title", c.title));
  if (c.description) text.appendChild(el("div", "lc-desc", c.description));
  card.appendChild(text);
  card.addEventListener("click", () => invoke("open_url", { url: c.url }).catch(() => {}));
  return card;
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
  t.onclick = null;
  t.style.cursor = "";
  t.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => (t.hidden = true), 3500);
}

// images: the thumbnail is in the bubble, the original opens on a click;
// one that fails to load becomes a placeholder
$("msgs").addEventListener("click", (e) => {
  const img = e.target.closest("img.pic");
  if (!img || !img.dataset.full) return; // still on its way out
  toast(t("Opening the image…"));
  invoke("open_image", { full: img.dataset.full }).catch((err) => toast(t("Couldn't open it: {0}", { 0: err })));
});
$("msgs").addEventListener("error", (e) => {
  if (e.target.tagName !== "IMG" || e.target.matches(".emoji, .photo") || e.target.closest(".filepic")) return; // emoji.js, putPhoto and filePic have those
  if (BENCH) invoke("ready", { what: "image failed", at: Date.now() });
  e.target.replaceWith(el("span", "imgph", t("Image unavailable")));
}, true);
$("msgs").addEventListener("load", (e) => {
  if (e.target.matches("img.pic")) rememberPic(e.target);
  if (BENCH && e.target.tagName === "IMG") invoke("ready", { what: "image shown", at: Date.now() });
}, true);

new ResizeObserver(() => {
  if (landing) land();
  else if (stuck) $("messages").scrollTop = $("messages").scrollHeight;
}).observe(document.querySelector(".composer"));
const grown = new ResizeObserver(land);
for (const id of ["msgs", "privates", "scheduled"]) grown.observe($(id));
$("messages").addEventListener("pointerdown", () => { landing = null; });

$("messages").addEventListener("scroll", (e) => {
  const box = e.target;
  stuck = box.scrollHeight - box.scrollTop - box.clientHeight < 40;
  // moved by someone else than land(): at the bottom it stays there
  if (landing && Math.abs(box.scrollTop - landing.top) > 2) {
    if (stuck) Object.assign(landing, { line: false, top: box.scrollTop });
    else landing = null;
  }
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
  listed = true;
  chats = payload.chats;
  if (current) current = chats.find((c) => c.id === current.id) || current;
  // from here, not a listener of its own: Tauri calls the listeners of one
  // event in any order, and the count needs the new chats (activity.js)
  if (typeof drawBell === "function") drawBell();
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
  pushUp = up;
  if (up) noPhoto.clear(); // what failed offline may come now
  if (BENCH && up) invoke("ready", { what: "push up", at: Date.now() });
});

// who is typing, by chat: name -> timer (Teams repeats the signal while
// typing goes on; silence for a while means it stopped)
const typing = new Map();

// at the keyboard: told at most every half minute (presence: away after
// 5 minutes without any)
let lastActive = 0;
for (const ev of ["keydown", "mousedown", "wheel", "focus"]) {
  addEventListener(ev, () => {
    if (!LIVE || Date.now() - lastActive < 30e3) return;
    lastActive = Date.now();
    invoke("active").catch(() => {});
  }, { capture: true, passive: true });
}

// someone calling us: a banner while it rings; answering is in Teams web
// ---- "Meeting started": the bar across the top, as Teams' ---------------------------

// meetings whose call is on, by chat; the ones closed by their start
const meetingsOn = new Map();
const meetbarClosed = new Set();
const MEETING_ON_MS = 4 * 3600e3; // as Rust's: the end may never come
function drawMeetbar() {
  for (const [k, m] of meetingsOn) if (Date.now() - m.at > MEETING_ON_MS) meetingsOn.delete(k);
  const m = [...meetingsOn.values()].filter((x) => !meetbarClosed.has(x.conv + x.at)).sort((a, b) => b.at - a.at)[0];
  const bar = $("meetbar");
  bar.hidden = !m;
  document.body.classList.toggle("meeting-on", !!m);
  if (!m) return;
  bar.meeting = m;
  $("meetbar-title").textContent = t("Meeting started: {0}", { 0: m.title });
  $("meetbar-title").title = t("Open the meeting's chat");
}
$("meetbar-title").addEventListener("click", () => openChat($("meetbar").meeting.conv));
$("meetbar-join").textContent = t("Join");
$("meetbar-join").addEventListener("click", () => {
  const m = $("meetbar").meeting;
  invoke("join", { conv: m.conv }).catch((e) => toast(t("Couldn't join: {0}", { 0: e })));
  meetbarClosed.add(m.conv + m.at); // as Teams: joining puts it away
  drawMeetbar();
});
$("meetbar-x").title = t("Close");
$("meetbar-x").addEventListener("click", () => {
  const m = $("meetbar").meeting;
  meetbarClosed.add(m.conv + m.at);
  drawMeetbar();
});
listen("meeting_call", ({ payload: m }) => {
  if (m.on) meetingsOn.set(m.conv, m);
  else meetingsOn.delete(m.conv);
  drawMeetbar();
});
if (LIVE) {
  invoke("meetings_on").then((list) => {
    for (const m of list) if (!meetingsOn.has(m.conv)) meetingsOn.set(m.conv, m);
    drawMeetbar();
  }).catch(() => {});
  setInterval(drawMeetbar, 60e3);
}

listen("ring", ({ payload: { name, video, conv } }) => {
  toast(video ? t("📞 {0} is calling you (video): answer in Teams", { 0: name }) : t("📞 {0} is calling you: answer in Teams", { 0: name }));
  const tt = $("toast");
  if (conv && tt) {
    tt.style.cursor = "pointer";
    tt.onclick = () => {
      tt.hidden = true;
      tt.onclick = null;
      invoke("open_url", { url: "https://teams.microsoft.com/l/chat/" + encodeURIComponent(conv) + "/0" }).catch(() => {});
    };
  }
});

listen("presence", ({ payload: got }) => {
  for (const [m, p] of Object.entries(got)) presences.set(m, p);
  drawChats();
  if (current && current.kind === "one" && current.key in got) drawSub(current);
});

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
  const text =
    names.length === 0 ? "" :
    names.length === 1 ? t("{0} is typing…", { 0: names[0] }) :
    names.length === 2 ? t("{0} and {1} are typing…", { 0: names[0], 1: names[1] }) :
    t("Several people are typing…");
  // Teams' three bouncing dots before it
  const dots = el("span", "dots");
  dots.append(el("i"), el("i"), el("i"));
  $("typing").replaceChildren(...(names.length ? [dots, el("span", null, text)] : []));
}

// ---- composer --------------------------------------------------------------
// A rich editor (contenteditable): Teams' formatting, @mentions as chips,
// attachments listed under it (their bytes stay in Rust), scheduled send.
// Each chat keeps its draft while the app runs, as in the TUI.

const compose = $("compose");
let typingSent = 0;
let attachments = []; // { path, name, image }
const drafts = new Map(); // chat id -> { html, attachments }
const pasted = new Map(); // the src of an image in the text -> its attachment

if (LIVE) {
  compose.contentEditable = "true";
  compose.dataset.placeholder = t("Type a message");
  for (const b of document.querySelectorAll(".composer .tools button")) b.disabled = false;
}

// textContent, not innerText: that one depends on layout
// "\u200b": what holds the caret in or after a piece of code (code.js)
const isEmpty = () => !compose.textContent.replace(/\u200b/g, "").trim() && !compose.querySelector(".mention, img");
// an emptied box is emptied for real: WebKit leaves <br>, <div><br></div>
// and the like behind, which kept the box two lines tall and pushed the
// placeholder below the tools
// the placeholder is an element of its own over the box's line, not the
// editor's ::before: WebKit drew that one a line low, under the tools
const composePh = $("compose-ph");
const placeholder = () => {
  const empty = isEmpty() && !compose.querySelector("pre, code, h1, h2, h3, table, hr")
    && ![...compose.querySelectorAll("span")].some((s) => s.textContent);
  if (empty && compose.firstChild && !compose.querySelector("img, .mention, li, blockquote, pre")) compose.replaceChildren();
  compose.classList.toggle("blank", empty);
  composePh.textContent = compose.dataset.placeholder || "";
  composePh.hidden = !empty;
};
new MutationObserver(placeholder).observe(compose, { attributes: true, attributeFilter: ["data-placeholder"] });
placeholder();

// One line has the tools at its side; more go over them, at full width.
// Always measured beside the tools: text that fits one line only at full
// width would otherwise flip between the two.
const composeBox = compose.closest(".box");
function fitBox() {
  if (composeBox.classList.contains("expanded")) return composeBox.classList.add("tall");
  const lines = () => compose.scrollHeight > 50; // one line: 44 px
  if (composeBox.classList.contains("tall") && lines()) return;
  composeBox.classList.remove("tall");
  composeBox.classList.toggle("tall", lines());
}
new MutationObserver(fitBox).observe(compose, { childList: true, characterData: true, subtree: true });
new ResizeObserver(fitBox).observe(composeBox);

function setEditor(html) {
  compose.innerHTML = html || "";
  if (compose.querySelector("pre")) tidyCode();
  placeholder();
  compose.dispatchEvent(new Event("reset"));
}

// the composer's HTML for sending: chips become "@Name" (the core makes
// them Teams mentions), with the people they stand for; pasted images a
// mark of their place, with the images
function composed() {
  const copy = compose.cloneNode(true);
  const people = [];
  const images = [];
  const shown = compose.querySelectorAll("img.att");
  copy.querySelectorAll("img.att").forEach((img, i) => {
    const a = pasted.get(img.getAttribute("src"));
    if (!a) return img.remove();
    const mark = el("img");
    mark.dataset.at = images.length;
    images.push({ ...a, at: images.length, w: shown[i].naturalWidth, h: shown[i].naturalHeight });
    img.replaceWith(mark);
  });
  for (const chip of copy.querySelectorAll(".mention")) {
    if (!copy.contains(chip)) continue; // joined to the one before
    let name = chip.textContent.replace(/^@/, "");
    for (let next; (next = besideMention(chip, "nextSibling")); ) {
      name += " " + next.chip.textContent;
      next.between.forEach((n) => n.remove());
      next.chip.remove();
    }
    if (chip.dataset.mri) people.push({ name, mri: chip.dataset.mri });
    // letters stuck to the name would make it another word, no mention
    const stuck = chip.nextSibling && /^[\u200b]*[\p{L}\p{N}]/u.test(chip.nextSibling.textContent) && !chip.nextSibling.matches?.(".mention");
    chip.replaceWith(document.createTextNode("@" + name + (stuck ? " " : "")));
  }
  tidyMessage(copy);
  for (const c of copy.querySelectorAll("code")) if (!c.textContent.replace(/\u200b/g, "")) c.remove();
  // the empty line kept after a block is only to write on
  const last = copy.lastElementChild;
  if (last && !last.nextSibling && !last.textContent.trim() && !last.querySelector("img") && last.previousSibling && /^(PRE|TABLE|HR)$/.test(last.previousSibling.nodeName)) last.remove();
  return { html: copy.innerHTML.replace(/\u200b/g, ""), people, images };
}

// a message on its way out shows its pasted images from here
function withPasted(html, images) {
  if (!images.length) return html;
  const box = document.createElement("template");
  box.innerHTML = html; // sanitized in Rust
  for (const img of box.content.querySelectorAll("img[data-at]")) {
    const a = images[img.dataset.at];
    if (!a) continue;
    img.setAttribute("src", a.src);
    if (a.w && a.h) {
      img.setAttribute("width", a.w);
      img.setAttribute("height", a.h);
    }
  }
  return box.innerHTML;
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
  if ((e.key === "Backspace" || e.key === "Delete") && !e.altKey && !e.shiftKey && trimMention(e)) return;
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

// pasting: an image goes in the text, as in Teams, other files are
// attached, anything else is plain text
compose.addEventListener("paste", async (e) => {
  e.preventDefault();
  let text = e.clipboardData.getData("text/plain");
  const pics = [...(e.clipboardData.files || [])].filter((f) => f.type.startsWith("image/"));
  // WebKitGTK hides from the page an image, a text beside one (a
  // spreadsheet's cells) and a file's path, and some copy a file with its
  // path as the text: Rust looks.
  const look = !text || e.clipboardData.types.includes("text/uri-list") || /^(\/|file:)/.test(text);
  const chat = current;
  // cells of a spreadsheet or a page's table: a table, as Teams (not in a code block)
  const rows = !upTo(codeNode(), "pre") && pastedRows(text, e.clipboardData.getData("text/html"));
  if (rows && !pics.length) return pasteTable(rows);
  if (!look) return pasteText(text);
  let got = [];
  try {
    for (const f of pics) got.push(await invoke("paste_image", { data: await base64Of(f) }));
    if (!got.length) {
      const more = await invoke("paste_files");
      got = more.files;
      text = more.text || text;
    }
  } catch (err) {
    return toast(t("Couldn't paste it: {0}", { 0: err }));
  }
  if (current !== chat) return;
  if (!got.length) {
    const cells = text && !upTo(codeNode(), "pre") && pastedRows(text, "");
    return cells ? pasteTable(cells) : text && pasteText(text);
  }
  putPasted(got);
});

const base64Of = (file) => new Promise((ok, no) => {
  const r = new FileReader();
  r.onload = () => ok(String(r.result).split(",")[1]);
  r.onerror = () => no(r.error);
  r.readAsDataURL(file);
});

function pasteText(text) {
  // a link: over marked text it links that text; else it goes in as a link
  if (/^https?:\/\/\S+$/i.test(text.trim())) {
    const url = text.trim();
    const sel = window.getSelection();
    if (sel.rangeCount && !sel.isCollapsed && compose.contains(sel.anchorNode)) document.execCommand("createLink", false, url);
    else document.execCommand("insertHTML", false, `<a href="${escapeHtml(url)}">${escapeHtml(url)}</a>&nbsp;`);
    placeholder();
    return;
  }
  document.execCommand("insertText", false, text);
}

// files dropped anywhere on the window go to the open chat. The page gets
// no drop of its own: Tauri takes it and says the paths.
const canDrop = () => LIVE && current && !$("conv").hidden && !document.querySelector(".modal");
listen("tauri://drag-enter", ({ payload }) => {
  if (!canDrop() || !(payload.paths || []).length) return;
  $("drop-text").textContent = t("Drop the files here");
  $("drop").hidden = false;
});
listen("tauri://drag-leave", () => ($("drop").hidden = true));
listen("tauri://drag-drop", async ({ payload }) => {
  $("drop").hidden = true;
  if (!canDrop() || !(payload.paths || []).length) return;
  const chat = current;
  try {
    const got = await invoke("drop_files", { paths: payload.paths });
    if (current === chat && got.length) putPasted(got);
  } catch (err) {
    toast(t("Couldn't attach: {0}", { 0: err }));
  }
});

function putPasted(got) {
  const pics = got.filter((a) => a.image);
  let files = got.filter((a) => !a.image);
  if (files.length && ((context && context.kind === "edit") || schedEdit)) {
    files = []; // an edit changes the text only: they would be lost
    toast(t("Only images can be added to a message being edited"));
  }
  if (files.length) {
    attachments.push(...files);
    drawAttachments();
  }
  if (!pics.length) return;
  for (const a of pics) pasted.set(a.src, a);
  compose.focus();
  const pre = caretBlock();
  if (pre) { // not into code: after it
    const line = el("div");
    line.appendChild(el("br"));
    pre.after(line);
    putCaret(line);
  }
  // as an edit, so Ctrl+Z takes it out
  document.execCommand("insertHTML", false, pics.map((a) => `<img class="att" src="${escapeHtml(a.src)}" alt="${escapeHtml(a.name)}">`).join(""));
  placeholder();
}
// its height is known only now
compose.addEventListener("load", (e) => {
  if (!e.target.matches("img.att")) return;
  fitBox();
  compose.scrollTop = compose.scrollHeight;
}, true);

const escapeHtml = (t) => t.replace(/[&<>"]/g, (c) => `&#${c.charCodeAt(0)};`);
$("send").addEventListener("click", () => sendNow());

// ---- formatting --------------------------------------------------------------

// the bar itself: format.js
function showFmt(on) {
  if (on && !$("fmt").childElementCount) buildFmt();
  $("fmt").hidden = !on;
  $("fmt-toggle").classList.toggle("on", on);
  $("fmt").parentElement.classList.toggle("expanded", on);
  fitBox();
}
$("fmt-toggle").addEventListener("click", () => {
  showFmt($("fmt").hidden);
  compose.focus();
});
// the bar's trash: nothing of the message stays, and the box is simple again
function discard() {
  setEditor("");
  attachments = [];
  drawAttachments();
  if (current) drafts.delete(current.id);
  clearSched();
  setContext(null);
  closeMention();
  showFmt(false);
  compose.focus();
}

function linkDialog() {
  const sel = window.getSelection();
  const range = sel.rangeCount ? sel.getRangeAt(0).cloneRange() : null;
  modal(t("Insert link"), (card, close) => {
    const url = el("input", "field");
    url.placeholder = "https://";
    card.appendChild(url);
    buttons(card, close, t("Insert"), () => {
      const href = url.value.trim();
      if (!/^(https?:|mailto:)/.test(href)) return toast(t("Only web and mail links"));
      compose.focus();
      if (range) {
        sel.removeAllRanges();
        sel.addRange(range);
      }
      if (range && !range.collapsed) document.execCommand("createLink", false, href);
      else document.execCommand("insertHTML", false, `<a href="${escapeHtml(href)}">${escapeHtml(href)}</a>`);
      changed();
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
  const m = before.match(/(?:^|[\s\u200b])@([^\s@]{0,30})$/);
  return m ? { node, start: sel.anchorOffset - m[1].length - 1, q: m[1].toLowerCase(), end: sel.anchorOffset } : null;
}

function mentionPopup() {
  closeMention();
  const q = mentionQuery();
  if (!q) return;
  const list = info.members
    .filter(([mri, , real]) => real && mri !== window.__TTUYRMSH_ME__)
    // a nickname finds them too; the mention carries their own name
    .filter(([, name, real]) => !q.q || [name, real].some((n) => n.toLowerCase().includes(q.q)))
    .slice(0, 8);
  if (!list.length) return;
  const pop = el("div", "menu mention-pop");
  pop.id = "mention-pop";
  pop.appendChild(el("div", "mention-h", t("Suggestions")));
  list.forEach(([mri, name, real], i) => {
    const b = el("button", "mi" + (i === 0 ? " sel" : ""));
    b.append(avatar(real, "one", null, mri), el("span", null, real));
    if (name !== real) b.appendChild(el("span", "detail", name)); // what you call them, only here
    b.addEventListener("mousedown", (e) => {
      e.preventDefault();
      pickMention(i);
    });
    pop.appendChild(b);
  });
  document.body.appendChild(pop);
  // as Teams': on the box's top edge, a little in from its left
  const r = $("compose").closest(".box").getBoundingClientRect();
  pop.style.left = r.left + 15 + "px";
  pop.style.top = r.top - pop.offsetHeight + "px";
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
    [...$("mention-pop").querySelectorAll(".mi")].forEach((b, i) => b.classList.toggle("sel", i === mention.at));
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

// A mention as the box keeps it: a chip for each word of the name, so that
// any of them can go and the others still mention ("Ana Souza Lima" can be
// "Ana Lima" or "Souza"), as in Teams; never a part of a word. The chips of
// one mention share `data-of`, and are sent as one while side by side.
let mentionsMade = 0;
function mentionChips(mri, name) {
  const all = document.createDocumentFragment();
  const of = `${Date.now()}-${++mentionsMade}`;
  name.trim().split(/\s+/).forEach((word, i) => {
    if (i) all.append(" ");
    const chip = el("span", "mention", word);
    chip.contentEditable = "false";
    chip.dataset.mri = mri;
    chip.dataset.of = of;
    all.append(chip);
  });
  return all;
}

// the same mention's chip on that side, only spaces between: { chip, between }
function besideMention(chip, side) {
  const between = [];
  let n = chip[side];
  for (; n && n.nodeType === 3 && !n.textContent.replace(/\u200b/g, "").trim(); n = n[side]) between.push(n);
  const same = n && n.nodeType === 1 && n.matches(".mention") && chip.dataset.of && n.dataset.of === chip.dataset.of;
  return same ? { chip: n, between } : null;
}

// an edited message's mentions, chips again: Teams writes a name's parts as
// mentions of their own ("Ana", "Souza"), side by side, one chip here
function chipMentions(mentions) {
  const who = new Map(mentions);
  for (const span of [...compose.querySelectorAll("span.mention[data-item]")]) {
    if (!span.isConnected) continue;
    const mri = who.get(span.dataset.item);
    if (!mri) continue;
    const parts = [span.textContent.trim()];
    // the next parts: only spaces between, the same person
    let next = span.nextSibling;
    const gone = [];
    while (next) {
      if (next.nodeType === 3 && !next.textContent.trim()) {
        gone.push(next);
        next = next.nextSibling;
        continue;
      }
      if (next.nodeType === 1 && next.matches("span.mention[data-item]") && who.get(next.dataset.item) === mri) {
        parts.push(next.textContent.trim());
        gone.push(next);
        next = next.nextSibling;
        continue;
      }
      break;
    }
    // the spaces after the last part stay
    while (gone.length && gone[gone.length - 1].nodeType === 3) gone.pop();
    gone.forEach((n) => n.remove());
    span.replaceWith(mentionChips(mri, parts.filter(Boolean).join(" ")));
  }
  placeholder();
}

// Backspace and Delete beside a word of a mention take that word and the
// space that tied it to the others. By a command, so that it can be undone.
function trimMention(e) {
  const sel = window.getSelection();
  if (!sel.rangeCount || !sel.isCollapsed) return false;
  const side = e.key === "Backspace" ? "previousSibling" : "nextSibling";
  const back = e.key === "Backspace";
  const { startContainer: node, startOffset: at } = sel.getRangeAt(0);
  let n;
  if (node.nodeType === 3) {
    const rest = (back ? node.data.slice(0, at) : node.data.slice(at)).replace(/\u200b/g, "");
    if (rest.trim()) return false;
    n = node[side];
    // a space is only skipped inside a name; elsewhere it goes first
    const after = back ? node.nextSibling : node.previousSibling;
    if (rest && !(n && n.nodeType === 1 && n.matches(".mention") && besideMention(n, back ? "nextSibling" : "previousSibling")?.chip === after)) return false;
  } else n = node.childNodes[back ? at - 1 : at];
  while (n && n.nodeType === 3 && !n.data.replace(/\u200b/g, "")) n = n[side];
  if (!n || n.nodeType !== 1 || !n.matches(".mention")) return false;
  e.preventDefault();
  const range = document.createRange();
  const before = besideMention(n, "previousSibling"), next = besideMention(n, "nextSibling");
  if (before) range.setStartAfter(before.chip);
  else range.setStartBefore(n);
  if (!before && next) range.setEndBefore(next.chip);
  else range.setEndAfter(n);
  sel.removeAllRanges();
  sel.addRange(range);
  document.execCommand("delete");
  placeholder();
  return true;
}
// a click on a name puts the caret at the near edge of the word
compose.addEventListener("click", (e) => {
  const chip = e.target.closest?.(".mention");
  const sel = window.getSelection();
  if (!chip || !sel.isCollapsed) return;
  const r = chip.getBoundingClientRect();
  const range = document.createRange();
  if (e.clientX < r.left + r.width / 2) range.setStartBefore(chip);
  else range.setStartAfter(chip);
  compose.focus();
  sel.removeAllRanges();
  sel.addRange(range);
});

// HTML with mentions in it. The engines put what can't be edited out of the
// line it goes at the end of, on one of its own: the chips can be, meanwhile
// (WebKit goes by the style sheet after, Chromium by the attribute)
function insertHtml(html) {
  compose.classList.add("putting");
  try {
    document.execCommand("insertHTML", false, html.replace(/(<span class="mention"[^>]*?) contenteditable="false"/g, "$1"));
  } finally {
    compose.classList.remove("putting");
  }
  const open = [...compose.querySelectorAll(".mention")].filter((c) => c.isContentEditable);
  if (!open.length) return;
  const same = history_.now && history_.now.html === compose.innerHTML;
  for (const c of open) c.contentEditable = "false";
  if (same) history_.now = editorState(); // not a step to undo
}

// Right after a chip with no text following, WebKit draws the caret at the
// far right of the box: a "\u200b" there holds it
function holdCaret() {
  const sel = window.getSelection();
  if (!sel.rangeCount || !sel.isCollapsed) return;
  const { startContainer: node, startOffset: at } = sel.getRangeAt(0);
  if (node.nodeType !== 1 || !compose.contains(node)) return;
  const chip = node.childNodes[at - 1], next = node.childNodes[at];
  if (!chip || !chip.matches?.(".mention") || (next && next.nodeType === 3 && next.data)) return;
  const hold = document.createTextNode("\u200b");
  const same = history_.now && history_.now.html === compose.innerHTML;
  chip.after(hold);
  sel.collapse(hold, 1);
  if (same) history_.now = editorState(); // not a step to undo
}

function pickMention(i) {
  const { node, start, end, list } = mention;
  const [mri, , name] = list[i];
  closeMention();
  const range = document.createRange();
  range.setStart(node, start);
  range.setEnd(node, end);
  const sel = window.getSelection();
  sel.removeAllRanges();
  sel.addRange(range);
  // by a command, so that undo knows it (and what comes after it)
  const box = el("div");
  box.append(mentionChips(mri, name), "\u00a0");
  insertHtml(box.innerHTML);
  placeholder();
}

// emoji: emoji.js

// ---- attachments -------------------------------------------------------------

$("attach").addEventListener("click", async () => {
  try {
    attachments.push(...(await invoke("pick_files")));
    drawAttachments();
  } catch (e) {
    toast(t("Couldn't attach: {0}", { 0: e }));
  }
});

function drawAttachments() {
  const box = $("attachments");
  box.hidden = !attachments.length;
  box.replaceChildren(...attachments.map((a, i) => {
    const chip = el("span", "chip");
    chip.append(icon(a.image ? "smiley" : "paperclip"), el("span", null, a.name));
    const x = el("button", "x", "×");
    x.title = t("Remove");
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
  $("context-text").textContent = kind === "edit" ? t("Editing your message") : t("Replying to {0}: {1}", { 0: m.sender || t("yourself"), 1: textOf(m).slice(0, 120) });
  if (kind === "edit") {
    setEditor(m.html); // sanitized in Rust
    chipMentions(m.mentions || []);
  }
  compose.focus();
  if (kind === "edit") caretAtEnd();
}
// the caret after the text, inside its last paragraph, as Teams: focus
// leaves it before the first <p>, where WebKitGTK draws a line of its own
// and what is typed lands outside the paragraphs
function caretAtEnd() {
  let n = compose;
  while (n.lastChild && n.lastChild.nodeType === 1 && !/^(BR|IMG|HR)$/.test(n.lastChild.nodeName) && n.lastChild.contentEditable !== "false") n = n.lastChild;
  const r = document.createRange();
  r.selectNodeContents(n);
  r.collapse(false);
  const sel = getSelection();
  sel.removeAllRanges();
  sel.addRange(r);
}
$("context-x").addEventListener("click", () => {
  if (context && context.kind === "edit") setEditor("");
  setContext(null);
});

// ---- sending -----------------------------------------------------------------

// Scheduled send, as Teams': a right click on Send asks the day and the
// time; the box then says when it goes, and Send schedules it.
let schedAt = 0;      // when what is in the box goes, if set
let schedEdit = null; // the scheduled message the box is changing

const longDay = (ms) => dateText(new Date(ms), { weekday: "long", day: "numeric", month: "short" });
const hm = (ms) => dateText(new Date(ms), { hour: HOUR, minute: "2-digit" });

function drawSched() {
  $("sched-bar").hidden = !schedAt;
  $("send-clock").toggleAttribute("hidden", !schedAt);
  $("send").classList.toggle("timed", !!schedAt);
  if (!schedAt) return;
  // "Select Send to deliver …", Send in bold
  const [a, b] = t("Select {0} to deliver {1} at {2}", { 1: longDay(schedAt), 2: hm(schedAt) }).split("{0}");
  $("sched-text").replaceChildren(document.createTextNode(a), el("b", null, t("Send")), document.createTextNode(b || ""));
}

function clearSched() {
  if (schedEdit) setEditor("");
  schedAt = 0;
  schedEdit = null;
  drawSched();
}

$("send").addEventListener("contextmenu", (e) => {
  e.preventDefault();
  if (!$("send").disabled) schedPopover();
});
$("sched-more").addEventListener("click", (e) => showMenu([
  { icon: "clock", label: t("Change the time"), act: () => schedPopover() },
  { icon: "x", label: schedEdit ? t("Stop editing") : t("Send now instead"), act: clearSched },
], e.currentTarget));

// the day (a month to pick from) and the time, every half hour
function schedPopover() {
  $("sched-pop")?.remove();
  const pop = el("div", "sched-pop");
  pop.id = "sched-pop";
  const start = new Date(schedAt || Date.now() + 864e5);
  if (!schedAt) start.setHours(8, 0, 0, 0);
  let day = new Date(start.getFullYear(), start.getMonth(), start.getDate());
  let month = new Date(day.getFullYear(), day.getMonth(), 1);
  const dayBtn = el("button", "field sp-day");
  const cal = el("div", "sp-cal");
  cal.hidden = true;
  const time = el("select", "field sp-time");
  const today = new Date();
  today.setHours(0, 0, 0, 0);
  const drawTimes = () => {
    const keep = time.value || `${start.getHours()}:${start.getMinutes()}`;
    time.replaceChildren();
    for (let k = 0; k < 48; k++) {
      const at = new Date(day);
      at.setHours(Math.floor(k / 2), (k % 2) * 30, 0, 0);
      if (at.getTime() < Date.now() + 60e3) continue;
      const o = el("option", null, hm(at.getTime()));
      o.value = `${at.getHours()}:${at.getMinutes()}`;
      time.appendChild(o);
    }
    if ([...time.options].some((o) => o.value === keep)) time.value = keep;
  };
  const drawCal = () => {
    const head = el("div", "sp-month");
    const prev = el("button", "icon-btn", "‹");
    const next = el("button", "icon-btn", "›");
    prev.disabled = month <= new Date(today.getFullYear(), today.getMonth(), 1);
    prev.addEventListener("click", () => { month = new Date(month.getFullYear(), month.getMonth() - 1, 1); drawCal(); });
    next.addEventListener("click", () => { month = new Date(month.getFullYear(), month.getMonth() + 1, 1); drawCal(); });
    head.append(prev, el("span", null, dateText(month, { month: "long", year: "numeric" })), next);
    const grid = el("div", "sp-grid");
    for (let k = 0; k < 7; k++) grid.appendChild(el("span", "sp-wd", dateText(new Date(2023, 0, 1 + k), { weekday: "narrow" })));
    for (let k = 0; k < month.getDay(); k++) grid.appendChild(el("span"));
    for (let d = new Date(month); d.getMonth() === month.getMonth(); d.setDate(d.getDate() + 1)) {
      const b = el("button", "sp-d" + (sameDay(d, day) ? " on" : "") + (sameDay(d, today) ? " today" : ""), String(d.getDate()));
      const pick = new Date(d);
      b.disabled = pick < today;
      b.addEventListener("click", () => {
        day = pick;
        cal.hidden = true;
        dayBtn.firstChild.textContent = longDay(day.getTime());
        drawTimes();
      });
      grid.appendChild(b);
    }
    cal.replaceChildren(head, grid);
  };
  dayBtn.append(document.createTextNode(longDay(day.getTime())), icon("calendar-blank"));
  dayBtn.addEventListener("click", () => {
    cal.hidden = !cal.hidden;
    if (!cal.hidden) drawCal();
  });
  drawTimes();
  const go = el("button", "btn primary", t("Continue"));
  go.addEventListener("click", () => {
    if (!time.value) return toast(t("That time has passed"));
    const [h, m] = time.value.split(":").map(Number);
    const at = new Date(day);
    at.setHours(h, m, 0, 0);
    schedAt = at.getTime();
    pop.remove();
    drawSched();
    compose.focus();
  });
  pop.append(el("div", "sp-title", t("Send this message at")), dayBtn, cal, time, go);
  document.body.appendChild(pop);
  const r = $("send").getBoundingClientRect();
  pop.style.right = Math.max(8, innerWidth - r.right) + "px";
  pop.style.bottom = innerHeight - r.top + 8 + "px";
  const away = (e) => {
    if (pop.contains(e.target) || e.target.closest("#sched-more, #menu")) return;
    pop.remove();
    document.removeEventListener("mousedown", away, true);
  };
  setTimeout(() => document.addEventListener("mousedown", away, true), 0);
  pop.addEventListener("keydown", (e) => {
    if (e.key === "Escape") pop.remove();
  });
  dayBtn.focus();
}

// a scheduled message back in the box, its time kept
function editScheduled(s) {
  if (!current || current.id !== s.conv) return;
  schedEdit = s;
  schedAt = s.at_ms;
  setContext(null);
  setEditor(s.html); // sanitized in Rust
  drawSched();
  compose.focus();
}

async function cancelScheduled(s) {
  scheduledList = scheduledList.filter((x) => x !== s);
  drawScheduled();
  try {
    await invoke("scheduled_cancel", { id: s.id });
    toast(t("Deleted"));
  } catch (e) {
    toast(t("Couldn't: {0}", { 0: e }));
  }
  loadScheduled();
}

async function sendNow(atMs) {
  if (!LIVE || !current || (isEmpty() && !attachments.length)) return;
  if (!atMs && schedAt) {
    if (schedAt < Date.now() + 30e3) {
      clearSched();
      return toast(t("That time has passed"));
    }
    atMs = schedAt;
  }
  const editing = schedEdit;
  schedAt = 0;
  schedEdit = null;
  drawSched();
  const chat = current;
  const ctx = context;
  const { html: raw, people, images } = composed();
  const written = compose.innerHTML; // back in the box if it can't be scheduled
  const files = attachments;
  setEditor("");
  attachments = [];
  drawAttachments();
  drafts.delete(chat.id);
  typingSent = 0;
  setContext(null);
  closeMention();
  showFmt(false);
  if (ctx && ctx.kind === "edit") {
    const m = ctx.m;
    const before = m.html;
    m.html = withPasted((await invoke("draft", { html: raw })).html, images);
    m.edited = true;
    redrawMsg(m);
    try {
      m.html = await invoke("edit", { conv: chat.id, id: String(m.id), html: raw, people, images });
      redrawMsg(m);
    } catch (e) {
      m.html = before;
      redrawMsg(m);
      toast(t("Couldn't edit: {0}", { 0: e }));
    }
    return;
  }
  const sent = await invoke("draft", { html: raw });
  const cmid = sent.cmid;
  const html = withPasted(sent.html, images);
  const reply = ctx && ctx.kind === "reply"
    ? { id: String(ctx.m.id), mri: ctx.m.sender_mri, name: ctx.m.sender, html: ctx.m.html } // Rust sends their own name, not this one
    : null;
  if (editing) {
    try {
      await invoke("scheduled_edit", { id: editing.id, html: raw, people, images, atMs });
      toast(t("Changed"));
    } catch (e) {
      toast(t("Couldn't: {0}", { 0: e }));
      setEditor(written);
      attachments = files;
      drawAttachments();
    }
    return loadScheduled();
  }
  if (atMs) {
    try {
      await invoke("send", { conv: chat.id, html: raw, people, cmid, reply, attachments: [...images, ...files], atMs });
      toast(t("Scheduled for {0}", { 0: dateText(new Date(atMs), { weekday: "short", hour: HOUR, minute: "2-digit" }) }));
      loadScheduled();
    } catch (e) {
      toast(t("Couldn't schedule: {0}", { 0: e }));
      setEditor(written);
      attachments = files;
      drawAttachments();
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
    pending: true, raw, people, reply, attachments: [...images, ...files],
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
      // a new chat: one person is your 1:1 with them; more, a group made now
      // with its first message
      if (!chat.fresh.members.length) throw t("Pick someone first");
      // a name makes it a group, even with one person (as Teams)
      const one = chat.fresh.members.length === 1 && !(chat.fresh.topic || "").trim();
      const id = one ? (await invoke("chat_with", { mri: chat.fresh.members[0] }))[0] : await invoke("create_group", { members: chat.fresh.members, topic: chat.fresh.topic || null });
      if (one) {
        chat.kind = "one";
        chat.key = chat.fresh.members[0];
      }
      delete chat.fresh;
      const dup = chats.findIndex((x) => x.id === id && x !== chat);
      if (dup >= 0) chats.splice(dup, 1);
      chat.id = id;
      if (!one) chat.key = id;
      drawChats();
      if (current === chat) drawToBar(chat);
    }
    await invoke("send", { conv: chat.id, html: echo.raw, people: echo.people, cmid: echo.cmid, reply: echo.reply, attachments: echo.attachments, atMs: null });
    // Teams has it; still an echo until the sync brings Teams' own copy
    echo.sent = true;
    redrawEcho(chat, echo);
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
  if (current) invoke("join", { conv: current.id }).catch((e) => toast(t("Couldn't join: {0}", { 0: e })));
});

// ---- start -----------------------------------------------------------------

foldList(localStorage.getItem("listShut") === "1");

(async () => {
  invoke("ready", { what: "script start", at: Date.now() });
  // the first screen's chats come with the page (no IPC round trip while
  // WebKit is still busy loading it); later refreshes ask for them
  chats = window.__TTUYRMSH_CHATS__ || (await invoke("chats"));
  delete window.__TTUYRMSH_CHATS__;
  drawChats();
  invoke("icons").then((got) => {
    icons = got || {};
    if (Object.keys(icons).length) drawChats();
  }, () => {});
  if (LIVE) invoke("saved_ids").then((ids) => {
    savedIds = new Set(ids);
    quickRows();
  }, () => {});
  report("chat list");
  loadSections();
  setInterval(loadSections, 5 * 60e3); // moved in another client meanwhile
  loadScheduled();
  setInterval(loadScheduled, 60e3);
  loadMe();
  loadPresences();
  setInterval(loadPresences, 2 * 60e3);
  setInterval(loadMe, 5 * 60e3);
  // benchmark: read every panel once, as a check against the real account
  if (Number(new URLSearchParams(location.search).get("panels"))) {
    for (const [cmd, args] of [["saved_list", {}], ["reminders_list", {}], ["scheduled_list", {}],
      ["agenda", { fromMs: Date.now(), toMs: Date.now() + 7 * 864e5 }],
      ["presence", { mris: [window.__TTUYRMSH_ME__] }], ["profile", { mri: window.__TTUYRMSH_ME__ }], ["people_search", { q: "a" }]]) {
      const t = Date.now();
      await invoke(cmd, args).then((l) => report(`${cmd}: ${Array.isArray(l) ? l.length : Object.keys(l).length} in ${Date.now() - t} ms`), (e) => report(`${cmd} failed: ${e}`));
    }
  }
  if (LIVE) {
    countReminders();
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
