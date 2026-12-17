// Code in the composer, as Teams' two: a piece of code in a line of text,
// and a block with its language. The block is a <pre class="language-x">
// of plain text; its colors are painted over the text (CSS highlights, the
// page is not changed by them) and written into the message by Rust when
// it goes (code.rs), which also says what to color.

"use strict";

const codeNode = () => {
  const s = getSelection();
  return s.rangeCount && compose.contains(s.anchorNode) ? s.anchorNode : null;
};
const upTo = (node, tag) => {
  const e = node && (node.nodeType === 1 ? node : node.parentElement);
  const found = e && e.closest(tag);
  return found && compose.contains(found) && found !== compose ? found : null;
};
const caretBlock = () => upTo(codeNode(), "pre");
const codeLang = (pre) => (/(?:^|\s)language-(?!was-)([\w-]+)/.exec(pre.className) || [])[1] || "plaintext";

// the block's text, and where each text node starts in it
function codeText(pre) {
  const walk = document.createTreeWalker(pre, NodeFilter.SHOW_TEXT | NodeFilter.SHOW_ELEMENT);
  const nodes = [];
  let text = "";
  for (let n = walk.nextNode(); n; n = walk.nextNode()) {
    if (n.nodeType === 3) {
      nodes.push([n, text.length]);
      text += n.nodeValue.replace(/\u00a0/g, " "); // WebKit types some as no-break
    } else if (n.tagName === "BR") text += "\n";
  }
  // the last break only holds the last line open (Chrome's a <br>,
  // WebKit's a "\n")
  return { text: text.replace(/\n$/, ""), nodes };
}

function putCaret(node, at) {
  const r = document.createRange();
  if (at === undefined) {
    r.selectNodeContents(node);
    if (node.lastChild && node.lastChild.nodeName === "BR") r.setEndBefore(node.lastChild);
    r.collapse(false);
  } else {
    r.setStart(node, at);
    r.collapse(true);
  }
  const s = getSelection();
  s.removeAllRanges();
  s.addRange(r);
}

const blankLine = () => {
  const d = el("div");
  d.appendChild(el("br"));
  return d;
};

// every block: plain text, and a line after it to go on
function tidyCode() {
  for (const pre of compose.querySelectorAll("pre")) {
    const { text } = codeText(pre);
    if (!text || [...pre.childNodes].some((n) => n.nodeType === 1 && n.nodeName !== "BR")) {
      pre.textContent = text;
      if (!text || text.endsWith("\n")) pre.appendChild(el("br"));
    }
    pre.className = "language-" + codeLang(pre);
    pre.spellcheck = false;
    if (!pre.nextSibling) pre.after(blankLine());
  }
}

// ---- the two buttons -----------------------------------------------------------

function codeBlock() {
  const old = caretBlock();
  if (old) { // back to lines of text
    const lines = codeText(old).text.split("\n").map((l) => {
      const d = blankLine();
      if (l) d.textContent = l;
      return d;
    });
    old.replaceWith(...lines);
    return putCaret(lines[lines.length - 1]);
  }
  const sel = getSelection();
  if (sel.isCollapsed) {
    // on a line with text, the block goes under it
    const line = upTo(codeNode(), "div, p, li, blockquote") || compose;
    const here = line === compose ? (codeNode() && codeNode().nodeType === 3 ? codeNode().nodeValue : "") : line.textContent;
    if (here.replace(/\u200b/g, "").trim()) {
      sel.modify("move", "forward", "paragraphboundary");
      document.execCommand("insertParagraph");
    }
  }
  document.execCommand("formatBlock", false, "pre");
  const pre = caretBlock();
  if (!pre) return;
  pre.className = "language-" + (localStorage.codeLang || "plaintext");
  tidyCode();
  putCaret(pre);
  langPicker();
}

// out of a piece of code: the caret after it, in text of its own
function leaveCode(code) {
  let next = code.nextSibling;
  if (!next || next.nodeType !== 3 || !next.nodeValue) {
    next = document.createTextNode("\u200b");
    code.after(next);
    return putCaret(next, 1);
  }
  if (next.nodeValue[0] !== "\u200b") next.insertData(0, "\u200b");
  putCaret(next, 1);
}

function inlineCode() {
  const sel = getSelection();
  if (!codeNode() || caretBlock()) return;
  const code = upTo(codeNode(), "code");
  if (code) {
    if (sel.isCollapsed) return leaveCode(code);
    const text = document.createTextNode(code.textContent);
    code.replaceWith(text);
    sel.selectAllChildren(text.parentNode === compose ? text : text.parentNode);
    sel.collapseToEnd();
    return;
  }
  const range = sel.getRangeAt(0);
  if (sel.isCollapsed) {
    const c = el("code", null, "\u200b");
    range.insertNode(c);
    return putCaret(c.firstChild, 1);
  }
  // each piece of text marked (not the people mentioned), line by line
  const walk = document.createTreeWalker(compose, NodeFilter.SHOW_TEXT);
  const picked = [];
  for (let n = walk.nextNode(); n; n = walk.nextNode()) {
    if (!range.intersectsNode(n) || n.parentElement.closest("code, pre, .mention")) continue;
    const from = n === range.startContainer ? range.startOffset : 0;
    const to = n === range.endContainer ? range.endOffset : n.length;
    if (to > from) picked.push([n, from, to]);
  }
  let last = null;
  for (const [n, from, to] of picked) {
    if (to < n.length) n.splitText(to);
    const part = from ? n.splitText(from) : n;
    if (!part.nodeValue.trim()) continue;
    last = el("code");
    part.replaceWith(last);
    last.appendChild(part);
  }
  if (last) leaveCode(last);
}

// ---- writing in a block ----------------------------------------------------------

// before the composer's own keys: there Enter sends
document.addEventListener("keydown", (e) => {
  if (e.target !== compose || e.isComposing) return;
  const plain = !e.ctrlKey && !e.altKey && !e.metaKey;
  const take = () => {
    e.preventDefault();
    e.stopPropagation();
  };
  const pre = caretBlock();
  const sel = getSelection();
  if (!pre) {
    const code = upTo(codeNode(), "code");
    if (code && plain && e.key === "ArrowRight" && sel.isCollapsed && atEnd(code)) {
      take();
      leaveCode(code);
    }
    return;
  }
  if (e.key === "Enter" && plain) {
    take();
    // a new line starts where this one does
    const indent = /^[ \t]*/.exec(textBefore(pre).split("\n").pop())[0];
    document.execCommand("insertLineBreak");
    if (indent) document.execCommand("insertText", false, indent);
  } else if (e.key === "Tab" && plain && !e.shiftKey) {
    take();
    document.execCommand("insertText", false, "  ");
  } else if (e.key === "ArrowDown" && plain && !e.shiftKey && !pre.nextSibling && !textAfter(pre).includes("\n")) {
    take();
    pre.after(blankLine());
    putCaret(pre.nextSibling);
  } else if (e.key === "ArrowUp" && plain && !e.shiftKey && !textBefore(pre).includes("\n")) {
    // not "edit your last message"; from the top of the box, a line over it
    e.stopPropagation();
    if (!pre.previousSibling) {
      take();
      pre.before(blankLine());
      putCaret(pre.previousSibling);
    }
  } else if (e.key === "Backspace" && sel.isCollapsed && !codeText(pre).text) {
    take();
    codeBlock();
  }
}, true);

function textBefore(node) {
  const s = getSelection().getRangeAt(0);
  const r = document.createRange();
  r.selectNodeContents(node);
  r.setEnd(s.startContainer, s.startOffset);
  return partText(r);
}
function textAfter(pre) {
  const s = getSelection().getRangeAt(0);
  const r = document.createRange();
  r.selectNodeContents(pre);
  r.setStart(s.endContainer, s.endOffset);
  return partText(r).replace(/\n$/, "");
}
const partText = (range) => {
  const d = el("div");
  d.appendChild(range.cloneContents());
  for (const b of d.querySelectorAll("br")) b.replaceWith("\n");
  return d.textContent.replace(/\u00a0/g, " ");
};
const atEnd = (code) => {
  const s = getSelection().getRangeAt(0);
  const r = document.createRange();
  r.selectNodeContents(code);
  r.setStart(s.endContainer, s.endOffset);
  return !r.toString();
};

// into a block, what was copied as it is: no links, its lines its own
document.addEventListener("paste", (e) => {
  const pre = compose.contains(e.target) && caretBlock();
  const text = pre && e.clipboardData.getData("text/plain");
  if (!text) return;
  e.preventDefault();
  e.stopPropagation();
  document.execCommand("insertHTML", false, escapeHtml(text.replace(/\r\n?/g, "\n").replace(/\u00a0/g, " ").replace(/\n$/, "")));
  tidyCode();
}, true);

// ---- the language -----------------------------------------------------------------

let langBox = null, langPre = null, langRange = null;

// over the block the caret is in, at its right
async function langPicker() {
  const pre = document.activeElement === langBox && langPre && langPre.isConnected ? langPre : caretBlock();
  if (!pre) {
    if (langBox) langBox.hidden = true;
    return;
  }
  if (!langBox) {
    langBox = el("select", "code-lang");
    langBox.title = t("Language of the code");
    langBox.hidden = true;
    composeBox.appendChild(langBox);
    langBox.addEventListener("change", () => {
      langPre.className = "language-" + langBox.value;
      localStorage.codeLang = langBox.value;
      compose.focus();
      if (langRange) {
        const s = getSelection();
        s.removeAllRanges();
        s.addRange(langRange);
      }
    });
    const langs = await invoke("code_langs");
    for (const [id, name] of langs) langBox.appendChild(Object.assign(el("option", null, id === "plaintext" ? t("Plain text") : name), { value: id }));
    return langPicker();
  }
  langPre = pre;
  if (codeNode()) langRange = getSelection().getRangeAt(0).cloneRange();
  if (document.activeElement !== langBox) langBox.value = codeLang(pre);
  const box = composeBox.getBoundingClientRect(), p = pre.getBoundingClientRect(), c = compose.getBoundingClientRect();
  const top = Math.max(p.top, c.top);
  langBox.hidden = p.bottom < c.top + 24 || p.top > c.bottom - 24;
  langBox.style.top = top - box.top + 3 + "px";
  langBox.style.right = box.right - p.right + 4 + "px";
}
document.addEventListener("selectionchange", langPicker);
compose.addEventListener("scroll", langPicker);

// ---- the colors ------------------------------------------------------------------

const CODE_CLASSES = ["hljs-keyword", "hljs-string", "hljs-function", "hljs-comment"];
let painted = 0;

async function paintCode() {
  const turn = ++painted;
  const blocks = [...compose.querySelectorAll("pre")].map((pre) => ({ lang: codeLang(pre), ...codeText(pre) }));
  if (!window.CSS || !CSS.highlights) return;
  const found = await Promise.all(blocks.map((b) => invoke("code_colors", { lang: b.lang, text: b.text }).catch(() => [])));
  if (turn !== painted) return; // written on since
  const ranges = Object.fromEntries(CODE_CLASSES.map((c) => [c, []]));
  blocks.forEach((b, i) => {
    for (const [from, to, cls] of found[i] || []) {
      // a node at a time: a range may go over lines
      for (const [n, at] of b.nodes) {
        const a = Math.max(from - at, 0), z = Math.min(to - at, n.length);
        if (a >= z || !ranges[cls]) continue;
        const r = document.createRange();
        r.setStart(n, a);
        r.setEnd(n, z);
        ranges[cls].push(r);
      }
    }
  });
  for (const c of CODE_CLASSES) {
    if (ranges[c].length) CSS.highlights.set(c, new Highlight(...ranges[c]));
    else CSS.highlights.delete(c);
  }
}

let hadCode = false;
new MutationObserver(() => {
  const has = !!compose.querySelector("pre");
  if (has || hadCode) {
    paintCode();
    langPicker();
  }
  hadCode = has;
}).observe(compose, { childList: true, characterData: true, subtree: true, attributes: true, attributeFilter: ["class"] });
