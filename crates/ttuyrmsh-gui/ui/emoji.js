// Emoji, with Teams' own pictures: one file each for messages, reactions
// and the picker, kept on disk by Rust (teams/src/emoji.rs). The picker
// shows a group at a time, and only the pictures on screen are asked for.
// The box keeps an emoji as its picture; Rust writes Teams' markup.

"use strict";

const emojiUrl = (id) => (window.__TTUYRMSH_EMOJI__ || "").replace("ID", id);

function emojiImg(id, glyph, src) {
  const img = el("img", "emoji");
  img.alt = glyph;
  img.loading = "lazy";
  if (id) img.dataset.id = id;
  // its own listener too: one that fails before it is in the page (a
  // known miss) never reaches the document's
  img.addEventListener("error", () => emojiFailed(img));
  img.src = src || emojiUrl(id);
  return img;
}
// no picture (offline, or Teams has none): the system's glyph, and the
// picture in its place if it comes on a later try
document.addEventListener("error", (e) => {
  const img = e.target;
  if (img.matches && img.matches("img.emoji")) emojiFailed(img);
}, true);
function emojiFailed(img) {
  if (img.dataset.failed) return; // once; the tries again have their own
  img.dataset.failed = "1";
  if (img.closest("#compose")) return img.replaceWith(img.alt); // it is sent as Teams' anyway
  const glyph = el("span", "", img.alt);
  if (img.parentNode) img.replaceWith(glyph);
  else setTimeout(() => img.parentNode && img.replaceWith(glyph)); // being put in its place
  emojiAgain(img, glyph, 0);
}
function emojiAgain(img, glyph, n) {
  const wait = [2, 10, 60][n];
  if (wait) setTimeout(() => {
    if (!glyph.isConnected) return;
    img.loading = "eager"; // it is out of the page
    img.onload = () => glyph.replaceWith(img);
    img.onerror = () => emojiAgain(img, glyph, n + 1);
    img.src = `${img.src.split("?")[0]}?${n}`;
  }, wait * 1000);
}

// [id, glyph, name, code, tones]: in the skin tone chosen (1 to 5)
const emojiTone = () => Number(localStorage.emojiTone || 0);
function toned(e, tone = emojiTone()) {
  if (!e[4] || !tone) return e;
  const [first, ...rest] = [...e[1].replace(/\ufe0f/g, "")];
  return [`${e[0]}-tone${tone}`, first + String.fromCodePoint(0x1f3fa + tone) + rest.join(""), e[2], e[3], false];
}

// the last ones used, the organization's too: [id, glyph, name, code, false, picture]
function recentEmoji() {
  try {
    if (localStorage.recentEmojis) return JSON.parse(localStorage.recentEmojis);
    return JSON.parse(localStorage.recentEmoji || "[]").map(([id, glyph]) => [id, glyph, id, id, false]); // as kept before
  } catch {
    return [];
  }
}
// the recents of the picker before Teams' own emoji were kept by name
// ("eyes"): Teams' keys for them, once (else they go out as reactions and
// emoji no Teams shows)
if (LIVE && !localStorage.recentKeys) {
  const old = recentEmoji();
  invoke("emoji_keys", { ids: old.map((e) => e[0]) }).then((keys) => {
    localStorage.recentEmojis = JSON.stringify(old.map((e, i) => [keys[i], ...e.slice(1)]));
    localStorage.recentKeys = "1";
  }).catch(() => {});
}
function usedEmoji(e) {
  localStorage.recentEmojis = JSON.stringify([e, ...recentEmoji().filter((x) => x[0] !== e[0])].slice(0, 36));
}

// ---- the picker ------------------------------------------------------------------

let emojiGroups = null;  // names, in Teams' order
// the organization's own, asked once: [key, ":name:", name, name, false, picture]
let customList = null;
async function customEmoji() {
  if (!LIVE) return [];
  if (!customList) {
    const list = await invoke("custom_emoji").catch(() => null); // asked again next time
    if (!list) return [];
    customList = list.map(([key, name, pic]) => [key, `:${name}:`, name, name, false, pic]);
  }
  return customList;
}
const GROUP_ICONS = ["smiley", "hand", "users-three", "paw-print", "pizza", "buildings", "lightbulb", "soccer-ball", "hash"];

// `pick` gets [id, glyph, name, code, tones, picture]
async function emojiPicker(anchor, pick) {
  if (!emojiGroups || emojiGroups.length < 2) emojiGroups = await invoke("emoji_groups", { lang: LANG }).catch(() => []);
  const org = await customEmoji();
  closeMenu();
  const pop = el("div", "menu emoji-pop");
  pop.id = "menu";
  const head = el("div", "emoji-head");
  const qbox = el("label", "emoji-q");
  const q = el("input");
  q.placeholder = t("Search emoji");
  qbox.append(q, icon("magnifying-glass"));
  const tone = el("button", "emoji-tone");
  tone.title = t("Skin tone");
  head.append(qbox, tone);
  const body = el("div", "emoji-body");
  const bar = el("div", "emoji-bar");
  pop.append(head, body, bar);

  let turn = 0; // answers may come late
  // a picture is asked for when its place shows (the engine's own "lazy"
  // asks for most of a group at once)
  const seen = new IntersectionObserver((found) => {
    for (const x of found) {
      if (!x.isIntersecting) continue;
      seen.unobserve(x.target);
      x.target.appendChild(emojiImg(...x.target.emoji));
    }
  }, { root: body, rootMargin: "46px" });
  const show = (title, list) => {
    seen.disconnect();
    const grid = el("div", "emoji-grid");
    for (const raw of list) {
      const e = toned(raw);
      const b = el("button", "emo");
      b.emoji = [e[0], e[1], e[5]];
      b.title = e[2];
      seen.observe(b);
      b.addEventListener("mousedown", (ev) => ev.preventDefault());
      b.addEventListener("click", () => {
        closeMenu();
        usedEmoji(e);
        pick(e);
      });
      grid.appendChild(b);
    }
    body.replaceChildren(el("div", "emoji-h", title), list.length ? grid : el("div", "emoji-none", t("Nothing found")));
    body.scrollTop = 0;
  };
  const recent = recentEmoji;
  const tabs = [
    ["clock", t("Recent"), async () => recent()],
    ...emojiGroups.map((title, n) => [emojiGroups.length > 1 ? GROUP_ICONS[n] || "smiley" : "smiley", title, () => invoke("emoji_group", { lang: LANG, n })]),
    ...(org.length ? [["smiley-sticker", t("Your organization"), async () => org]] : []),
  ];
  let at = recent().length ? 0 : 1;
  const open = async (i) => {
    at = i;
    [...bar.children].forEach((b, k) => b.classList.toggle("on", k === i));
    const mine = ++turn, [, title, get] = tabs[i];
    const list = await get().catch(() => []);
    if (mine === turn) show(title, list);
  };
  tabs.forEach(([ic, title], i) => {
    const b = el("button");
    b.title = title;
    b.setAttribute("aria-label", title);
    b.appendChild(icon(ic));
    b.addEventListener("mousedown", (e) => e.preventDefault());
    b.addEventListener("click", () => {
      q.value = "";
      open(i);
    });
    bar.appendChild(b);
  });
  const search = async () => {
    const typed = q.value.trim();
    if (!typed) return open(at);
    [...bar.children].forEach((b) => b.classList.remove("on"));
    const mine = ++turn;
    const found = await invoke("emoji_find", { lang: LANG, q: typed, most: 90 }).catch(() => []);
    const low = typed.toLowerCase();
    if (mine === turn) show(t("Results"), [...org.filter((e) => e[2].toLowerCase().includes(low)), ...found]);
  };
  q.addEventListener("input", search);

  const drawTone = () => {
    const hand = toned(["yes", "👍", "", "", true]);
    tone.replaceChildren(emojiImg(hand[0], hand[1]));
  };
  drawTone();
  tone.addEventListener("mousedown", (e) => e.preventDefault());
  tone.addEventListener("click", () => {
    const old = pop.querySelector(".emoji-tones");
    if (old) return old.remove();
    const row = el("div", "emoji-tones");
    for (let n = 0; n <= 5; n++) {
      const hand = toned(["yes", "👍", "", "", true], n);
      const b = el("button", n === emojiTone() ? "on" : "");
      b.appendChild(emojiImg(hand[0], hand[1]));
      b.addEventListener("mousedown", (e) => e.preventDefault());
      b.addEventListener("click", () => {
        localStorage.emojiTone = n;
        row.remove();
        drawTone();
        search();
      });
      row.appendChild(b);
    }
    head.appendChild(row);
  });

  // arrows walk the grid, from the search down; Enter takes the first found
  pop.addEventListener("keydown", (e) => {
    const all = [...body.querySelectorAll(".emo")];
    const i = all.indexOf(document.activeElement);
    if (e.key === "Enter" && e.target === q && q.value.trim() && all[0]) {
      e.preventDefault();
      return all[0].click();
    }
    const step = { ArrowRight: 1, ArrowLeft: -1, ArrowDown: 6, ArrowUp: -6 }[e.key];
    if (!step || (i < 0 && e.key !== "ArrowDown")) return;
    e.preventDefault();
    if (i < 0) return all[0] && all[0].focus();
    if (i + step < 0) return q.focus();
    if (all[i + step]) all[i + step].focus();
  });

  document.body.appendChild(pop);
  const r = anchor.getBoundingClientRect();
  pop.style.left = Math.max(8, Math.min(r.right - pop.offsetWidth, innerWidth - pop.offsetWidth - 8)) + "px";
  const above = r.top - pop.offsetHeight - 6;
  pop.style.top = (above > 8 ? above : Math.max(8, Math.min(r.bottom + 6, innerHeight - pop.offsetHeight - 8))) + "px";
  q.focus();
  open(at);
}

// ---- in the box --------------------------------------------------------------------

// at the caret, as a picture; in code, as text
function insertEmoji(e) {
  const sel = getSelection();
  if (upTo(codeNode(), "pre, code")) return void document.execCommand("insertText", false, e[1]);
  const range = sel.rangeCount && compose.contains(sel.anchorNode) ? sel.getRangeAt(0) : null;
  const img = emojiImg(e[0], e[1], e[5]);
  if (range) {
    range.deleteContents();
    range.insertNode(img);
  } else {
    compose.appendChild(img);
  }
  const after = document.createRange();
  after.setStartAfter(img);
  sel.removeAllRanges();
  sel.addRange(after);
  changed();
}

let savedRange = null;
document.addEventListener("selectionchange", () => {
  const sel = window.getSelection();
  if (sel.rangeCount && compose.contains(sel.anchorNode)) savedRange = sel.getRangeAt(0).cloneRange();
});
$("emoji-btn").addEventListener("click", (e) => emojiPicker(e.currentTarget, (picked) => {
  compose.focus();
  if (savedRange && compose.contains(savedRange.startContainer)) {
    const sel = window.getSelection();
    sel.removeAllRanges();
    sel.addRange(savedRange);
  }
  insertEmoji(picked);
}));

// ---- ":smi" ------------------------------------------------------------------------

// as Teams': from the second letter after a ":", what it may be; ↑ ↓ and
// Enter or Tab take one, and so does closing its name with another ":"
let emojiHint = null; // { node, start, end, list, at }
let hintTurn = 0;

function emojiQuery() {
  const sel = getSelection();
  if (!sel.rangeCount || !sel.isCollapsed) return null;
  const node = sel.anchorNode;
  if (!node || node.nodeType !== 3 || !compose.contains(node) || upTo(node, "pre, code")) return null;
  const m = node.nodeValue.slice(0, sel.anchorOffset).match(/(?:^|[\s\u200b(])(:([\p{L}\d_+-]{2,30}))$/u);
  return m ? { node, start: sel.anchorOffset - m[1].length, end: sel.anchorOffset, q: m[2] } : null;
}

function closeHint() {
  hintTurn++;
  $("emoji-hint")?.remove();
  emojiHint = null;
}

async function hintPopup() {
  const q = emojiQuery();
  if (!q) return closeHint();
  const mine = ++hintTurn;
  const [found, org] = await Promise.all([invoke("emoji_find", { lang: LANG, q: q.q, most: 30 }).catch(() => []), customEmoji()]);
  if (mine !== hintTurn) return;
  // the organization's after an exact name of Teams', before the rest
  const typed = q.q.toLowerCase();
  const ours = org.filter((e) => e[3].toLowerCase().startsWith(typed)).slice(0, 10);
  const exact = found.filter((e) => e[3] === typed);
  const list = [...exact, ...ours, ...found.filter((e) => e[3] !== typed)];
  closeHint();
  if (!list.length) return;
  const pop = el("div", "menu emoji-hint");
  pop.id = "emoji-hint";
  pop.appendChild(el("div", "mention-h", t("Emoji")));
  const low = q.q.toLowerCase();
  list.forEach((raw, i) => {
    const e = toned(raw);
    const b = el("button", "mi" + (i ? "" : " sel"));
    b.appendChild(emojiImg(e[0], e[1], e[5]));
    const name = el("span", "code"), hit = e[3].toLowerCase().indexOf(low);
    if (hit < 0) name.textContent = `:${e[3]}:`;
    else name.append(":" + e[3].slice(0, hit), el("b", null, e[3].slice(hit, hit + low.length)), e[3].slice(hit + low.length) + ":");
    b.appendChild(name);
    if (hit < 0) b.appendChild(el("span", "detail", e[2])); // found by its name or by a word
    b.addEventListener("mousedown", (ev) => {
      ev.preventDefault();
      pickHint(i);
    });
    pop.appendChild(b);
  });
  document.body.appendChild(pop);
  const r = composeBox.getBoundingClientRect();
  pop.style.left = r.left + 15 + "px";
  pop.style.top = r.top - pop.offsetHeight + "px";
  emojiHint = { ...q, list, at: 0 };
}

function pickHint(i) {
  const { node, start, end, list } = emojiHint;
  closeHint();
  const e = toned(list[i]);
  selectRange([node, start], [node, end]);
  usedEmoji(e);
  insertEmoji(e);
}

// before the box's other keys: there Enter sends
document.addEventListener("keydown", (e) => {
  if (!emojiHint || e.target !== compose || e.isComposing || e.ctrlKey || e.altKey || e.metaKey) return;
  const n = emojiHint.list.length;
  if (e.key === "ArrowDown" || e.key === "ArrowUp") {
    emojiHint.at = (emojiHint.at + (e.key === "ArrowDown" ? 1 : n - 1)) % n;
    $("emoji-hint").querySelectorAll(".mi").forEach((b, i) => {
      b.classList.toggle("sel", i === emojiHint.at);
      if (i === emojiHint.at) b.scrollIntoView({ block: "nearest" });
    });
  } else if ((e.key === "Enter" && !e.shiftKey) || e.key === "Tab") pickHint(emojiHint.at);
  else if (e.key === ":" && emojiHint.list[0][3].toLowerCase() === emojiHint.q.toLowerCase()) pickHint(0);
  else if (e.key === "Escape") closeHint();
  else return;
  e.preventDefault();
  e.stopImmediatePropagation();
}, true);
compose.addEventListener("input", (e) => {
  if (!e.isComposing) hintPopup();
});
compose.addEventListener("blur", closeHint);
compose.addEventListener("reset", closeHint);
