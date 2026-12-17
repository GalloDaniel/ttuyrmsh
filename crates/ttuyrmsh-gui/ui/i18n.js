// The page's languages: English (the source), Brazilian Portuguese and
// Spanish. `t("Saved")` gives the chosen language's text, English when a
// translation is missing; `{n}` in a text is filled from `vars`. Dates
// follow LOCALE. The choice is kept here (localStorage); the first time,
// the system's language picks it.

"use strict";

// a script error, in a bench run (the URL has a hash): to the log
if (location.hash) {
  const tell = (what) => window.__TAURI__ && window.__TAURI__.core.invoke("ready", { what: "page error: " + what, at: Date.now() });
  addEventListener("error", (e) => tell(`${e.message} at ${(e.filename || "").split("/").pop()}:${e.lineno}`));
  addEventListener("unhandledrejection", (e) => tell(String(e.reason)));
}

const LANGS = { en: "English", pt: "Português", es: "Español" };
const LOCALES = { en: "en", pt: "pt-BR", es: "es" };

let LANG = localStorage.getItem("lang") || (navigator.language || "en").slice(0, 2);
if (!(LANG in LANGS)) LANG = "en";
const LOCALE = LOCALES[LANG];
document.documentElement.lang = LOCALE;
// "9:05 AM" in English, "09:05" in Portuguese and Spanish, as Teams
const HOUR = LANG === "en" ? "numeric" : "2-digit";

// A date in the app's language. One formatter per shape, kept: each
// `toLocaleString` makes its own, with every name of the calendar in it, and
// a start made hundreds (tens of MB).
const formatters = new Map();
function dateText(d, shape) {
  const key = JSON.stringify(shape);
  let f = formatters.get(key);
  if (!f) formatters.set(key, (f = new Intl.DateTimeFormat(LOCALE, shape)));
  return f.format(d);
}

const DICT = {}; // filled by i18n-*.js: DICT.pt = { "Saved": "Salvos", … }

function t(text, vars) {
  let out = (DICT[LANG] && DICT[LANG][text]) || text;
  if (vars) out = out.replace(/\{(\w+)\}/g, (m, k) => (k in vars ? String(vars[k]) : m));
  return out;
}

// the page's own texts (index.html): its text nodes, titles, placeholders
function translatePage(root) {
  const walk = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  for (let n = walk.nextNode(); n; n = walk.nextNode()) {
    const s = n.nodeValue.trim();
    if (s && DICT[LANG] && DICT[LANG][s]) n.nodeValue = n.nodeValue.replace(s, DICT[LANG][s]);
  }
  for (const e of root.querySelectorAll("[title], [placeholder], [data-placeholder], [aria-label]")) {
    for (const a of ["title", "placeholder", "data-placeholder", "aria-label"]) if (e.hasAttribute(a)) e.setAttribute(a, t(e.getAttribute(a)));
  }
}

// the theme: light, dark or the system's, before anything is drawn
const THEMES = ["system", "light", "dark"];
let THEME = localStorage.getItem("theme") || "system";
function applyTheme() {
  const dark = THEME === "dark" || (THEME === "system" && matchMedia("(prefers-color-scheme: dark)").matches);
  document.documentElement.dataset.theme = dark ? "dark" : "light";
}
applyTheme();
matchMedia("(prefers-color-scheme: dark)").addEventListener("change", applyTheme);
