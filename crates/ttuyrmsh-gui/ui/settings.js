// Settings, as Teams' (Settings and more > Settings): a page with its
// sections on the left. What applies here: language, the calendar pane,
// theme, chat density and zoom, notifications, the keyboard shortcuts, and
// about. Kept in localStorage; notifications go to Rust (alerts.rs).

"use strict";

const PREF = {
  get: (k, d) => localStorage.getItem(k) ?? d,
  set: (k, v) => localStorage.setItem(k, v),
};

// ---- applied at start ------------------------------------------------------------

function applyLook() {
  document.body.classList.toggle("compact", PREF.get("density", "comfy") === "compact");
  document.body.classList.toggle("previews", PREF.get("previews", "0") === "1");
  document.documentElement.style.zoom = PREF.get("zoom", "1");
}

function sendNotifyPrefs() {
  const dnd = (!!myPresence && /^(DoNotDisturb|Presenting|Focusing)$/.test(myPresence.availability)) || pausedUntil() > 0;
  invoke("notify_prefs", {
    chats: PREF.get("notify", "all"),
    meetings: PREF.get("notifyMeetings", "1") === "1",
    preview: PREF.get("notifyPreview", "1") === "1",
    dnd,
  }).catch(() => {});
}

applyLook();
sendNotifyPrefs();
setInterval(sendNotifyPrefs, 60e3); // the status may change elsewhere

// Ctrl+= / Ctrl+- / Ctrl+0: zoom, as Teams
const ZOOMS = ["0.8", "0.9", "1", "1.1", "1.25", "1.5"];
document.addEventListener("keydown", (e) => {
  if (!e.ctrlKey || e.altKey) return;
  const at = ZOOMS.indexOf(PREF.get("zoom", "1"));
  let z = null;
  if (e.key === "=" || e.key === "+") z = ZOOMS[Math.min(ZOOMS.length - 1, at + 1)];
  else if (e.key === "-") z = ZOOMS[Math.max(0, at - 1)];
  else if (e.key === "0") z = "1";
  else if (e.key === ",") {
    e.preventDefault();
    return openSettings();
  }
  if (z === null) return;
  e.preventDefault();
  PREF.set("zoom", z);
  applyLook();
  toast(t("Zoom: {0}%", { 0: Math.round(Number(z) * 100) }));
});

// ---- the page --------------------------------------------------------------------

const SECTIONS = [
  ["general", "gear-six", t("General")],
  ["look", "paint-brush", t("Appearance and accessibility")],
  ["notify", "bell", t("Notifications and activity")],
  ["keys", "keyboard", t("Keyboard shortcuts")],
  ["about", "info", t("About ttuyrmsh")],
];

// as Teams': a page under the top bar, the sections on a grey pane at the
// left (About at its foot), the chosen one's title on top, its groups as
// cards
function openSettings(at) {
  closeMenu();
  document.querySelector(".settings-page")?.remove();
  const back = el("div", "settings-page");
  const card = back;
  const nav = el("nav", "set-nav");
  const navHead = el("div", "set-nav-head");
  navHead.appendChild(el("h2", null, t("Settings")));
  const head = el("div", "set-head");
  const title = el("h2");
  head.appendChild(title);
  const x = el("button", "icon-btn");
  x.appendChild(icon("x"));
  x.title = t("Close (Esc)");
  const close = () => {
    back.remove();
    document.removeEventListener("keydown", esc, true);
  };
  const esc = (e) => e.key === "Escape" && (e.stopPropagation(), close());
  document.addEventListener("keydown", esc, true);
  x.addEventListener("click", close);
  head.appendChild(x);
  const body = el("div", "set-body");
  const show = (id) => {
    for (const b of nav.querySelectorAll(".set-tab")) b.classList.toggle("on", b.dataset.id === id);
    title.textContent = SECTIONS.find(([s]) => s === id)[2];
    body.replaceChildren(...SECTION_BODY[id]());
    body.scrollTop = 0;
  };
  nav.appendChild(navHead);
  for (const [id, ic, label] of SECTIONS) {
    const b = el("button", "set-tab" + (id === "about" ? " foot" : ""));
    b.dataset.id = id;
    b.append(icon(ic), el("span", null, label));
    b.addEventListener("click", () => show(id));
    nav.appendChild(b);
  }
  const main = el("div", "set-main");
  main.append(head, body);
  card.append(nav, main);
  document.body.appendChild(back);
  show(at || "general");
}

// a titled group of settings
function group(title, hint, ...rows) {
  const g = el("section", "set-group");
  g.appendChild(el("h3", null, title));
  if (hint) g.appendChild(el("p", "hint", hint));
  g.append(...rows);
  return g;
}

// radio choices: [[value, label, hint?]], the current one, what a change does
function choices(name, items, now, change) {
  const box = el("div", "set-choices");
  for (const [v, label, hint] of items) {
    const row = el("label", "set-choice");
    const r = el("input");
    r.type = "radio";
    r.name = name;
    r.checked = v === now;
    r.addEventListener("change", () => change(v));
    const txt = el("span");
    txt.appendChild(el("span", null, label));
    if (hint) txt.appendChild(el("span", "hint", hint));
    row.append(r, txt);
    box.appendChild(row);
  }
  return box;
}

function toggle(label, hint, on, change) {
  const row = el("label", "set-toggle");
  const txt = el("span");
  txt.appendChild(el("span", null, label));
  if (hint) txt.appendChild(el("span", "hint", hint));
  const sw = el("input", "switch");
  sw.type = "checkbox";
  sw.checked = on;
  // Teams says the state by the switch
  const state = el("span", "set-state", on ? t("On") : t("Off"));
  sw.addEventListener("change", () => {
    state.textContent = sw.checked ? t("On") : t("Off");
    change(sw.checked);
  });
  row.append(txt, state, sw);
  return row;
}

// a theme as a small picture of the page
function themeCard(v, label) {
  const b = el("button", "theme-card" + (THEME === v ? " on" : ""));
  const pic = el("div", "theme-pic " + v);
  pic.append(el("span", "tp-r"), el("span", "tp-l"), el("span", "tp-c"));
  b.append(pic, el("span", null, label));
  b.addEventListener("click", () => {
    THEME = v;
    PREF.set("theme", v);
    applyTheme();
    for (const c of b.parentElement.children) c.classList.toggle("on", c === b);
  });
  return b;
}

const SECTION_BODY = {
  general: () => [
    group(t("Language"), t("The app's language; dates follow it. Messages are not translated."),
      choices("lang", Object.entries(LANGS).map(([k, n]) => [k, n]), LANG, (v) => {
        PREF.set("lang", v);
        location.reload();
      })),
    group(t("Chat list"), null,
      toggle(t("Show message previews"), t("The last message under each chat's name"), PREF.get("previews", "0") === "1", (on) => {
        PREF.set("previews", on ? "1" : "0");
        applyLook();
      })),
    group(t("Calendar"), null,
      toggle(t("Show the calendar on the right"), t("Your agenda from Outlook, next to the chat"), agenda.open, (on) => setAgenda(on))),
  ],
  look: () => {
    const themes = el("div", "theme-cards");
    themes.append(themeCard("light", t("Light")), themeCard("dark", t("Dark")), themeCard("system", t("Follow the system")));
    const zoom = el("select", "field");
    for (const z of ZOOMS) zoom.appendChild(Object.assign(el("option", null, Math.round(Number(z) * 100) + "%"), { value: z, selected: z === PREF.get("zoom", "1") }));
    zoom.addEventListener("change", () => {
      PREF.set("zoom", zoom.value);
      applyLook();
    });
    return [
      group(t("Theme"), null, themes),
      group(t("Chat density"), null, choices("density", [
        ["comfy", t("Comfy"), t("More space between messages")],
        ["compact", t("Compact"), t("More messages on the screen")],
      ], PREF.get("density", "comfy"), (v) => {
        PREF.set("density", v);
        applyLook();
      })),
      group(t("Zoom"), t("Also Ctrl+= and Ctrl+-; Ctrl+0 goes back to 100%."), zoom),
    ];
  },
  notify: () => {
    const set = (k) => (v) => {
      PREF.set(k, v);
      sendNotifyPrefs();
    };
    return [
      group(t("Chat messages"), t("Desktop notifications, when the chat isn't the one in front of you. Muted chats only notify @mentions."),
        choices("notify", [
          ["all", t("All messages")],
          ["mentions", t("Only @mentions and calls")],
          ["off", t("Off")],
        ], PREF.get("notify", "all"), set("notify")),
        toggle(t("Show message preview"), t("The text of the message in the notification"), PREF.get("notifyPreview", "1") === "1", (on) => set("notifyPreview")(on ? "1" : "0"))),
      group(t("Meetings"), null,
        toggle(t("Meeting reminders"), t("At the reminder time Outlook has for each meeting"), PREF.get("notifyMeetings", "1") === "1", (on) => set("notifyMeetings")(on ? "1" : "0"))),
      group(t("Do not disturb"), t("With your status on Do not disturb, Presenting or Focusing, only @mentions notify, as in Teams."), el("span")),
    ];
  },
  keys: () => {
    const rows = [
      ["Ctrl+E", t("Search")], ["Ctrl+F", t("Search in this chat")], ["Ctrl+N", t("New chat")],
      ["Alt+↑ / Alt+↓", t("Previous or next chat")], ["Ctrl+Alt+G", t("Go to a chat")],
      ["Enter", t("Send")], ["Shift+Enter", t("New line")], ["↑", t("Edit your last message")],
      ["Ctrl+B / I / U", t("Bold, italic, underline")], ["Esc", t("Close, or cancel the reply")],
      ["Ctrl+= / Ctrl+- / Ctrl+0", t("Zoom")], ["Ctrl+,", t("Settings")],
    ];
    const tbl = el("table", "keys");
    for (const [k, what] of rows) {
      const tr = el("tr");
      const kd = el("td");
      kd.appendChild(el("kbd", null, k));
      tr.append(kd, el("td", null, what));
      tbl.appendChild(tr);
    }
    return [group(t("Keyboard shortcuts"), null, tbl)];
  },
  about: () => {
    const v = el("p", null, "…");
    invoke("about").then((a) => (v.textContent = t("Version {0}", { 0: a.version }))).catch(() => {});
    return [group("ttuyrmsh", t("A light Teams client: chats, calendar and people, from the same core as the terminal app."), v)];
  },
};

