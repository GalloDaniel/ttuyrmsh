// The formatting bar: Teams' buttons, its ⋯ menu, and what they do. The
// editor's own commands do the marks and lists; colors, sizes, indents and
// tables are ours, as classes (src/marks.rs writes Teams' styles from
// them). Undo is ours too: the engine's knows only its own commands.

"use strict";

// ---- undo --------------------------------------------------------------------

const history_ = { past: [], next: [], now: null, typed: 0, held: false };

// the selection as places in the tree, to find it again in the same HTML
function caretPath() {
  const s = getSelection();
  if (!s.rangeCount || !compose.contains(s.anchorNode)) return null;
  const r = s.getRangeAt(0);
  const path = (node, at) => {
    const p = [at];
    for (let n = node; n !== compose; n = n.parentNode) p.unshift([...n.parentNode.childNodes].indexOf(n));
    return p;
  };
  return [path(r.startContainer, r.startOffset), path(r.endContainer, r.endOffset)];
}
const editorState = () => ({ html: compose.innerHTML, caret: caretPath() });

function goTo(state) {
  compose.innerHTML = state.html;
  compose.focus();
  const find = (path) => {
    let n = compose;
    for (const i of path.slice(0, -1)) n = n.childNodes[i] || n;
    return [n, Math.min(path[path.length - 1], n.nodeType === 3 ? n.length : n.childNodes.length)];
  };
  if (state.caret) selectRange(find(state.caret[0]), find(state.caret[1]));
  else putCaret(compose);
  history_.now = editorState();
  history_.typed = 0;
  placeholder();
}
function selectRange([a, i], [b, j]) {
  const r = document.createRange();
  r.setStart(a, i);
  r.setEnd(b, j);
  const s = getSelection();
  s.removeAllRanges();
  s.addRange(r);
}
function undo() {
  const last = history_.past.pop();
  if (!last) return;
  history_.next.push(history_.now);
  goTo(last);
}
function redo() {
  const next = history_.next.pop();
  if (!next) return;
  history_.past.push(history_.now);
  goTo(next);
}

compose.addEventListener("input", (e) => {
  if (e.isComposing || history_.held) return;
  const now = editorState(), old = history_.now;
  if (old && old.html === now.html) return;
  // what is typed in a row is one step; a space starts another
  const typing = e.inputType === "insertText" && e.data !== " ";
  if (old && !(typing && Date.now() - history_.typed < 1500)) {
    history_.past.push(old);
    if (history_.past.length > 200) history_.past.shift();
  }
  history_.typed = typing ? Date.now() : 0;
  history_.next = [];
  history_.now = now;
});
// the box got another text (another chat, sent, an edit): from here on
function forgetSteps() {
  Object.assign(history_, { past: [], next: [], now: editorState(), typed: 0 });
}
compose.addEventListener("reset", forgetSteps);
forgetSteps();
document.addEventListener("selectionchange", () => {
  holdCaret();
  const at = caretPath();
  if (!at) return;
  // where an undo comes back to
  if (history_.now && history_.now.html === compose.innerHTML) history_.now.caret = at;
  markState();
});
// the engine's own undo (its context menu)
compose.addEventListener("beforeinput", (e) => {
  if (e.inputType !== "historyUndo" && e.inputType !== "historyRedo") return;
  e.preventDefault();
  if (e.inputType === "historyUndo") undo();
  else redo();
});

// what `act` does with several of the engine's commands is one step
function oneStep(act) {
  history_.held = true;
  try {
    act();
  } finally {
    history_.held = false;
  }
}

// after a change of ours: a step to undo, and what typing also does
function changed() {
  const last = compose.lastChild;
  if (last && /^(PRE|TABLE|HR)$/.test(last.nodeName)) last.after(blankLine()); // somewhere to go on
  compose.dispatchEvent(new InputEvent("input", { inputType: "formatSet" }));
}

// ---- color, highlight, size ------------------------------------------------------

// the selected text as nodes of their own, not the people mentioned
function cutSelection(skip) {
  const range = getSelection().getRangeAt(0);
  const walk = document.createTreeWalker(compose, NodeFilter.SHOW_TEXT);
  const picked = [];
  for (let n = walk.nextNode(); n; n = walk.nextNode()) {
    if (!range.intersectsNode(n) || n.parentElement.closest(skip)) continue;
    const from = n === range.startContainer ? range.startOffset : 0;
    const to = n === range.endContainer ? range.endOffset : n.length;
    if (to > from) picked.push([n, from, to]);
  }
  return picked.map(([n, from, to]) => {
    if (to < n.length) n.splitText(to);
    return from ? n.splitText(from) : n;
  });
}

// kind: "fc", "hl" or "fs"; value 0 is none
function setMark(kind, value) {
  const sel = getSelection();
  if (!codeNode() || caretBlock()) return;
  const cls = `${kind}-${value}`;
  if (sel.isCollapsed) { // what is typed from here on
    const s = el("span", cls, "\u200b");
    sel.getRangeAt(0).insertNode(s);
    return putCaret(s.firstChild, 1);
  }
  const parts = cutSelection("pre, .mention");
  for (const part of parts) {
    const over = part.parentNode;
    if (over.nodeName === "SPAN" && over.childNodes.length === 1) {
      over.className = [...over.classList].filter((c) => !c.startsWith(kind + "-")).concat(cls).join(" ");
      continue;
    }
    const s = el("span", cls);
    part.replaceWith(s);
    s.appendChild(part);
  }
  const last = parts[parts.length - 1];
  if (last) selectRange([parts[0], 0], [last, last.length]);
}

function clearFormat() {
  document.execCommand("removeFormat");
  for (const b of lines()) b.classList.remove(...[...b.classList].filter((c) => c.startsWith("ind-")));
  document.execCommand("formatBlock", false, "div");
  if (!getSelection().isCollapsed || inMark()) for (const kind of ["fc", "hl", "fs"]) setMark(kind, 0);
}
const inMark = () => !!upTo(codeNode(), "span[class]");

// ---- lines ------------------------------------------------------------------------

const BLOCK = "p, div, h1, h2, h3, li, ul, ol, pre, blockquote, table, hr";
const MAX_INDENT = 6;

// the box's first line has no element of its own: give it one
function wrapLoose(root = compose) {
  const s = getSelection();
  const at = s.rangeCount ? s.getRangeAt(0) : null;
  const keep = at && [[at.startContainer, at.startOffset], [at.endContainer, at.endOffset]];
  let line = null;
  for (const n of [...root.childNodes]) {
    if (n.nodeType === 1 && n.matches(BLOCK)) {
      line = null;
      continue;
    }
    if (!line) n.before(line = el("div"));
    line.appendChild(n);
    if (n.nodeName === "BR") line = null;
  }
  if (!root.firstChild) root.appendChild(blankLine());
  if (keep && compose.contains(root)) {
    if (keep[0][0] === root) putCaret(root.lastChild);
    else selectRange(...keep);
  }
}

// the lines the selection touches
function lines() {
  wrapLoose();
  const r = getSelection().getRangeAt(0);
  return [...compose.querySelectorAll("p, div, h1, h2, h3, li")].filter((b) => r.intersectsNode(b) && !b.querySelector("p, div, h1, h2, h3, li"));
}

function indent(by) {
  if (upTo(codeNode(), "li")) return void document.execCommand(by > 0 ? "indent" : "outdent");
  for (const b of lines()) {
    const now = Number((/\bind-(\d)/.exec(b.className) || [])[1] || 0);
    const to = Math.max(0, Math.min(MAX_INDENT, now + by));
    b.classList.remove("ind-" + now);
    if (to) b.classList.add("ind-" + to);
    if (!b.className) b.removeAttribute("class");
  }
}

// a block under the caret's line, or in its place when the line is empty
function place(node) {
  wrapLoose();
  let line = codeNode();
  while (line !== compose && line.parentNode !== compose) line = line.parentNode;
  if (line === compose) line = compose.lastChild;
  line.after(node);
  if (!line.textContent.replace(/\u200b/g, "").trim() && /^(DIV|P)$/.test(line.nodeName)) line.remove();
  if (!node.nextSibling) node.after(blankLine());
}

function insertRule() {
  const hr = el("hr");
  place(hr);
  putCaret(hr.nextSibling);
}

// ---- tables ----------------------------------------------------------------------

const caretCell = () => upTo(codeNode(), "td, th");
const newCell = (tag = "td") => {
  const c = el(tag);
  c.appendChild(el("br"));
  return c;
};

function insertTable(rows, cols) {
  const table = el("table"), body = el("tbody");
  table.appendChild(body);
  for (let r = 0; r < rows; r++) {
    const tr = el("tr");
    for (let c = 0; c < cols; c++) tr.appendChild(newCell());
    body.appendChild(tr);
  }
  place(table);
  putCaret(table.rows[0].cells[0]);
}

// cells pasted from a spreadsheet or a page: their rows of texts, or null.
// A page's table comes as HTML (not on Linux, where WebKitGTK hides it);
// a spreadsheet's cells as lines of tab-separated texts, a cell with a line
// break in quotes, as Excel and LibreOffice write them.
function pastedRows(text, html) {
  if (html && /<table[\s>]/i.test(html)) {
    const table = new DOMParser().parseFromString(html, "text/html").querySelector("table");
    const rows = table ? [...table.rows].map((r) => [...r.cells].map((c) => c.innerText.trim())).filter((r) => r.length) : [];
    if (rows.length && rows.some((r) => r.length > 1)) return rows;
  }
  if (!text || !text.includes("\t")) return null;
  const rows = [];
  let row = [], cell = "", quoted = false;
  const s = text.replace(/\r\n?/g, "\n").replace(/\n$/, "");
  for (let i = 0; i < s.length; i++) {
    const ch = s[i];
    if (quoted) {
      if (ch === '"' && s[i + 1] === '"') { cell += '"'; i++; }
      else if (ch === '"') quoted = false;
      else cell += ch;
    } else if (ch === '"' && cell === "") quoted = true;
    else if (ch === "\t") { row.push(cell); cell = ""; }
    else if (ch === "\n") { row.push(cell); rows.push(row); row = []; cell = ""; }
    else cell += ch;
  }
  row.push(cell);
  rows.push(row);
  // a table: every line as many cells, two or more (code indented with tabs isn't)
  const cols = rows[0].length;
  return cols > 1 && rows.every((r) => r.length === cols) ? rows : null;
}
function pasteTable(rows) {
  const table = el("table"), body = el("tbody");
  table.appendChild(body);
  const cols = Math.max(...rows.map((r) => r.length));
  for (const r of rows) {
    const tr = el("tr");
    for (let c = 0; c < cols; c++) {
      const td = el("td");
      const lines = (r[c] || "").split("\n");
      lines.forEach((l, i) => {
        if (i) td.appendChild(el("br"));
        if (l) td.appendChild(document.createTextNode(l));
      });
      if (!td.childNodes.length) td.appendChild(el("br"));
      tr.appendChild(td);
    }
    body.appendChild(tr);
  }
  place(table);
  putCaret(table.nextSibling || table.rows[0].cells[0]);
  changed();
}

function addRow(after) {
  const cell = caretCell();
  const row = cell.parentNode, tr = el("tr");
  for (let i = 0; i < row.cells.length; i++) tr.appendChild(newCell());
  if (after) row.after(tr);
  else row.before(tr);
  putCaret(tr.cells[Math.min(cell.cellIndex, tr.cells.length - 1)]);
}
function addColumn(after) {
  const cell = caretCell(), at = cell.cellIndex;
  for (const row of cell.closest("table").rows) {
    const c = row.cells[Math.min(at, row.cells.length - 1)];
    const fresh = newCell(c.nodeName.toLowerCase());
    if (after) c.after(fresh);
    else c.before(fresh);
    if (c === cell) putCaret(fresh);
  }
}
function removeTable() {
  const table = caretCell().closest("table"), line = blankLine();
  table.replaceWith(line);
  putCaret(line);
}
function removeRow() {
  const cell = caretCell(), row = cell.parentNode, table = cell.closest("table"), at = row.rowIndex;
  if (table.rows.length === 1) return removeTable();
  row.remove();
  const next = table.rows[Math.min(at, table.rows.length - 1)];
  putCaret(next.cells[Math.min(cell.cellIndex < 0 ? 0 : cell.cellIndex, next.cells.length - 1)]);
}
function removeColumn() {
  const cell = caretCell(), row = cell.parentNode, table = cell.closest("table"), at = cell.cellIndex;
  if (row.cells.length === 1) return removeTable();
  for (const r of [...table.rows]) {
    if (r.cells[at]) r.cells[at].remove();
    if (!r.cells.length) r.remove();
  }
  putCaret(row.cells[Math.min(at, row.cells.length - 1)]);
}
function nextCell(by) {
  const cell = caretCell(), cells = [...cell.closest("table").querySelectorAll("td, th")];
  const to = cells[cells.indexOf(cell) + by];
  if (to) return putCaret(to);
  if (by < 0) return;
  addRow(true);
  putCaret(caretCell().parentNode.cells[0]);
  changed();
}

// as many squares as rows and columns
function tableGrid() {
  const box = el("div", "tgrid"), says = el("div", "tsize", t("Insert table"));
  const cells = [];
  for (let i = 0; i < 64; i++) {
    const b = el("button", "tcell"), r = Math.floor(i / 8) + 1, c = (i % 8) + 1;
    b.title = `${c} × ${r}`;
    b.addEventListener("mouseenter", () => {
      says.textContent = `${c} × ${r}`;
      cells.forEach((x, k) => x.classList.toggle("on", k % 8 < c && Math.floor(k / 8) < r));
    });
    b.addEventListener("click", () => run(() => insertTable(r, c)));
    cells.push(b);
    box.appendChild(b);
  }
  const all = el("div");
  all.append(says, box);
  return all;
}

// ---- the bar ----------------------------------------------------------------------

function run(act) {
  closeMenu();
  compose.focus();
  oneStep(act);
  changed();
}
// a click in a menu leaves the caret where it is
document.addEventListener("mousedown", (e) => {
  if (document.activeElement === compose && e.target.closest(".menu")) e.preventDefault();
});

// squares of the palette; the first clears it
function swatches(kind, none, names) {
  const box = el("div", "swatches");
  [none, ...names].forEach((name, i) => {
    const b = el("button", `swatch ${kind}-${i}`, kind === "fc" ? "A" : i ? "" : "⃠");
    b.title = name;
    b.setAttribute("aria-label", name);
    b.addEventListener("click", () => run(() => setMark(kind, i)));
    box.appendChild(b);
  });
  return box;
}
const fmtItem = (iconName, label, act, more) => ({ icon: iconName, label, act: () => run(act), ...more });

const STYLES = [
  ["h1", "text-h-one", t("Heading 1")],
  ["h2", "text-h-two", t("Heading 2")],
  ["h3", "text-h-three", t("Heading 3")],
  ["div", "paragraph", t("Paragraph")],
];

function moreMenu(anchor) {
  const heading = upTo(codeNode(), "h1, h2, h3");
  const now = STYLES.find((s) => s[0] === (heading ? heading.nodeName.toLowerCase() : "div"));
  const off = !caretCell();
  showMenu([
    { icon: now[1], label: now[2], sub: () => STYLES.map(([tag, ic, label]) => fmtItem(ic, label, () => document.execCommand("formatBlock", false, tag))) },
    fmtItem("code", t("Code"), inlineCode, { hint: "Ctrl+Alt+Shift+C" }),
    fmtItem("text-t-slash", t("Clear all formatting"), clearFormat),
    "-",
    fmtItem("text-outdent", t("Decrease indent"), () => indent(-1)),
    fmtItem("text-indent", t("Increase indent"), () => indent(1)),
    "-",
    fmtItem("minus", t("Insert horizontal rule"), insertRule),
    "-",
    { icon: "table", label: t("Insert table"), sub: () => [tableGrid()] },
    { icon: "rows-plus-bottom", label: t("Insert column or row"), off, sub: () => [
      fmtItem("rows-plus-top", t("Row above"), () => addRow(false)),
      fmtItem("rows-plus-bottom", t("Row below"), () => addRow(true)),
      fmtItem("columns-plus-left", t("Column to the left"), () => addColumn(false)),
      fmtItem("columns-plus-right", t("Column to the right"), () => addColumn(true)),
    ] },
    { icon: "trash", label: t("Delete column, row or table"), off, sub: () => [
      fmtItem("columns", t("Delete column"), removeColumn),
      fmtItem("rows", t("Delete row"), removeRow),
      fmtItem("table", t("Delete table"), removeTable),
    ] },
    "-",
    { icon: "arrow-u-up-left", label: t("Undo"), hint: "Ctrl+Z", off: !history_.past.length, act: undo },
    { icon: "arrow-u-up-right", label: t("Redo"), hint: "Ctrl+Y", off: !history_.next.length, act: redo },
  ], anchor);
}

// Teams' groups: marks, lists, colors, blocks and links; discard at the far
// right. The last column: the command whose state the button shows, or
// "menu" when it opens one
const FORMAT = [
  ["text-b", t("Bold (Ctrl+B)"), () => document.execCommand("bold"), "bold"],
  ["text-italic", t("Italic (Ctrl+I)"), () => document.execCommand("italic"), "italic"],
  ["text-underline", t("Underline (Ctrl+U)"), () => document.execCommand("underline"), "underline"],
  ["text-strikethrough", t("Strikethrough"), () => document.execCommand("strikeThrough"), "strikeThrough"],
  "|",
  ["list-bullets", t("Bulleted list"), () => document.execCommand("insertUnorderedList"), "insertUnorderedList"],
  ["list-numbers", t("Numbered list"), () => document.execCommand("insertOrderedList"), "insertOrderedList"],
  "|",
  ["highlighter", t("Highlight color"), (b) => showMenu([swatches("hl", t("No highlight"), [t("Red"), t("Orange"), t("Yellow"), t("Lime"), t("Green"), t("Blue"), t("Pink")])], b), "menu"],
  ["text-a-underline", t("Font color"), (b) => showMenu([swatches("fc", t("Automatic"), [t("Red"), t("Orange"), t("Yellow"), t("Lime"), t("Green"), t("Teal"), t("Blue"), t("Purple")])], b), "menu"],
  ["text-t", t("Font size"), (b) => showMenu([
    { label: t("Small"), act: () => run(() => setMark("fs", "small")) },
    { label: t("Medium"), act: () => run(() => setMark("fs", "0")) },
    { label: t("Large"), act: () => run(() => setMark("fs", "large")) },
  ], b), "menu"],
  "|",
  ["quotes", t("Quote"), () => toggleQuote()],
  ["link-simple", t("Insert link"), () => linkDialog(), "menu"],
  ["code-block", t("Code block"), () => codeBlock()],
  ["dots-three", t("More options"), (b) => moreMenu(b), "menu"],
  "<>",
  ["trash", t("Discard"), () => discard(), "menu"],
];

function toggleQuote() {
  const q = upTo(codeNode(), "blockquote");
  if (!q) return void document.execCommand("formatBlock", false, "blockquote");
  wrapLoose(q);
  const r = getSelection().getRangeAt(0), keep = [[r.startContainer, r.startOffset], [r.endContainer, r.endOffset]];
  q.replaceWith(...q.childNodes);
  if (keep[0][0] !== q) selectRange(...keep);
}

const stateful = [];
// built the first time it shows: its icons cost memory (~3 MB in WebKit)
// that most sessions never use
function buildFmt() {
  for (const f of FORMAT) {
    if (f === "|" || f === "<>") {
      $("fmt").appendChild(el("span", f === "|" ? "fsep" : "spacer"));
      continue;
    }
    const [name, title, act, state] = f;
    const b = el("button", "fbtn");
    b.appendChild(icon(name));
    b.title = title;
    b.setAttribute("aria-label", title);
    b.addEventListener("mousedown", (e) => e.preventDefault()); // keep the selection
    b.addEventListener("click", () => {
      compose.focus();
      if (state === "menu") act(b);
      else {
        oneStep(act);
        changed();
      }
      markState();
    });
    if (state && state !== "menu") stateful.push([b, state]);
    $("fmt").appendChild(b);
  }
}
function markState() {
  if ($("fmt").hidden) return;
  for (const [b, state] of stateful) b.classList.toggle("on", document.queryCommandState(state));
}

// before the composer's own keys
compose.addEventListener("keydown", (e) => {
  if (e.isComposing) return;
  const ctrl = e.ctrlKey || e.metaKey, key = e.key.toLowerCase();
  const take = (act) => {
    e.preventDefault();
    e.stopImmediatePropagation();
    act();
  };
  if (ctrl && !e.altKey && key === "z") take(e.shiftKey ? redo : undo);
  else if (ctrl && !e.altKey && !e.shiftKey && key === "y") take(redo);
  else if (ctrl && e.altKey && e.shiftKey && e.code === "KeyC") take(() => run(inlineCode));
  else if (key === "tab" && !ctrl && !e.altKey && !mention) {
    if (caretCell()) take(() => nextCell(e.shiftKey ? -1 : 1));
    else if (upTo(codeNode(), "li")) take(() => run(() => indent(e.shiftKey ? -1 : 1)));
  }
}, true);

// ---- on its way out ----------------------------------------------------------------

// the composer's copy as a message: one span for each run of text, blocks
// not inside lines, a list in the item it goes under
function tidyMessage(copy) {
  const walk = document.createTreeWalker(copy, NodeFilter.SHOW_TEXT);
  const texts = [];
  for (let n = walk.nextNode(); n; n = walk.nextNode()) texts.push(n);
  const runs = texts.map((n) => {
    const of = (kind) => {
      const over = n.parentElement && n.parentElement.closest(`span[class*="${kind}-"]`);
      const cls = over && copy.contains(over) && [...over.classList].find((c) => c.startsWith(kind + "-"));
      return cls && !cls.endsWith("-0") ? cls : null;
    };
    return [n, ["fc", "hl", "fs"].map(of).filter(Boolean).join(" ")];
  });
  for (const s of [...copy.querySelectorAll("span")]) s.replaceWith(...s.childNodes);
  for (const [n, cls] of runs) {
    if (!n.nodeValue.replace(/\u200b/g, "")) {
      n.remove();
      continue;
    }
    if (!cls) continue;
    const before = n.previousSibling;
    if (before && before.nodeName === "SPAN" && before.className === cls) {
      before.appendChild(n);
      continue;
    }
    const s = el("span", cls);
    n.replaceWith(s);
    s.appendChild(n);
  }
  for (const list of copy.querySelectorAll("ul > ul, ul > ol, ol > ul, ol > ol")) {
    const item = list.previousElementSibling;
    if (item && item.nodeName === "LI") item.appendChild(list);
  }
  for (let d; (d = [...copy.querySelectorAll("div, p")].find((x) => x.querySelector(BLOCK)));) {
    wrapLoose(d);
    d.replaceWith(...d.childNodes);
  }
}
