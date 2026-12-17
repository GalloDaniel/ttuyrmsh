// The columns' widths: the line between two of them drags, a double click
// puts it back. Each has a least width, and so has the conversation
// (style.css, --min-*): with little room the grid narrows the columns
// before the conversation, and what you chose comes back with the room.
// Dragged well past its least, the chats or the calendar fold to their
// strip; the strip's line, dragged out, brings them back.
// Kept in localStorage.

"use strict";

(() => {
  const root = document.documentElement;
  const PANES = ["list", "side", "agenda"];
  const least = (name) => parseFloat(getComputedStyle(root).getPropertyValue("--min-" + name));
  // the used width in CSS px, whatever the zoom
  const widthOf = (node) => parseFloat(getComputedStyle(node).width) || 0;
  const paneOf = (name) => document.querySelector("body > ." + name);
  const shown = () => PANES.filter((n) => getComputedStyle(paneOf(n)).display !== "none");
  // folded to a strip: a width of its own, not one you chose
  const folded = (n) => document.body.classList.contains(n + "-shut");

  const fold = { list: (shut) => foldList(shut), agenda: (shut) => setAgenda(!shut) }; // app.js, agenda.js
  const PAST = 50; // how far past

  let widths = {};
  try { widths = JSON.parse(localStorage.getItem("widths")) || {}; } catch { /* the defaults */ }
  const apply = (name, w) => (w > 0 ? root.style.setProperty("--w-" + name, w + "px") : root.style.removeProperty("--w-" + name));
  const save = () => localStorage.setItem("widths", JSON.stringify(widths));
  for (const n of PANES) apply(n, widths[n]);

  for (const line of document.querySelectorAll(".split")) {
    const name = line.dataset.pane;
    const way = name === "agenda" ? -1 : 1; // the calendar grows to the left
    line.addEventListener("pointerdown", (e) => {
      if (e.button !== 0) return;
      e.preventDefault();
      const x0 = e.clientX;
      const zoom = parseFloat(root.style.zoom) || 1;
      const now = Object.fromEntries(shown().map((n) => [n, widthOf(paneOf(n))]));
      const start = now[name];
      const conv = widthOf(document.body) - Object.values(now).reduce((a, b) => a + b, 0);
      const min = least(name), max = Math.max(min, start + conv - least("conv"));
      // one width folds and opens in a drag, so that it does not flicker
      const edge = folded(name) ? start + PAST : min - PAST;
      let moved = false;
      const move = (ev) => {
        if (!moved) {
          if (Math.abs(ev.clientX - x0) < 3) return;
          // the others stay as they are on screen, so the line follows the mouse
          moved = true;
          for (const n in now) if (!folded(n)) apply(n, now[n]);
        }
        const to = start + (way * (ev.clientX - x0)) / zoom;
        if (fold[name] && to < edge !== folded(name)) fold[name](to < edge);
        now[name] = Math.round(Math.min(max, Math.max(min, to)));
        apply(name, now[name]);
      };
      const up = () => {
        line.removeEventListener("pointermove", move);
        line.removeEventListener("lostpointercapture", up);
        document.body.classList.remove("split-drag");
        if (!moved) return;
        for (const n in now) if (!folded(n)) widths[n] = now[n];
        if (folded(name)) apply(name, widths[name]); // it comes back as it was
        save();
      };
      document.body.classList.add("split-drag");
      line.addEventListener("pointermove", move);
      line.addEventListener("lostpointercapture", up); // let go, or taken away
      line.setPointerCapture(e.pointerId);
    });
    line.addEventListener("dblclick", () => {
      if (folded(name)) return fold[name](false);
      delete widths[name];
      apply(name, 0);
      save();
    });
  }
})();
