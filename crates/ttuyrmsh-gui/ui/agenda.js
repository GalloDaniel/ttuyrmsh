// The calendar, on the right, as the Teams app's "agenda" view: a week
// strip, then the days with their events (time and length on the left, a
// bar coloured by your answer), the meeting going on or next as a card
// with Join; an event opens its details (answer, people and theirs,
// chat, Outlook, delete). From Outlook through Graph; the cache when
// offline.

"use strict";

const agenda = {
  // bench runs say (?agenda=0|1), else what you chose
  open: new URLSearchParams(location.search).has("agenda") ? new URLSearchParams(location.search).get("agenda") === "1" : localStorage.getItem("agenda") !== "0",
  day: startOfDay(new Date()), // the day the strip and list are on
  from: 0, // what is loaded: [from, to)
  to: 0,
  events: [],
  detail: null, // the event shown
  loading: false,
};

function startOfDay(d) {
  const x = new Date(d);
  x.setHours(0, 0, 0, 0);
  return x;
}
const addDays = (d, n) => {
  const x = new Date(d);
  x.setDate(x.getDate() + n);
  return x;
};
const sunday = (d) => addDays(startOfDay(d), -startOfDay(d).getDay());

const length = (ev) => span(ev.end_ms - ev.start_ms);
function span(ms) {
  const min = Math.round(ms / 60e3);
  if (min < 60) return t("{n} min", { n: min });
  const h = Math.floor(min / 60), m = min % 60;
  return m ? t("{h} h {m} min", { h, m }) : t("{h} h", { h });
}

// all-day events have no time zone: their date is the UTC one
const evDay = (ev) => (ev.all_day ? new Date(new Date(ev.start_ms).toISOString().slice(0, 10) + "T00:00") : startOfDay(ev.start_ms));
const busy = (ev) => !ev.cancelled && ev.response !== "declined";

function setAgenda(open) {
  agenda.open = open;
  localStorage.setItem("agenda", open ? "1" : "0");
  document.body.classList.toggle("agenda-shut", !open);
  closeFly();
  if (!open) {
    // the strip is about what comes next
    agenda.detail = null;
    agenda.day = startOfDay(new Date());
  }
  return loadAgenda();
}

// the calendar on an event's day, and its details when it is found there
async function showEvent(a) {
  agenda.detail = null;
  if (a.start_ms) agenda.day = startOfDay(a.start_ms);
  await setAgenda(true);
  const ev = agenda.events.find((e) => e.id === a.event) || agenda.events.find((e) => e.start_ms === a.start_ms && e.subject.trim() === a.preview);
  if (ev) openDetail(ev);
}

async function loadAgenda(force) {
  if (!agenda.open) agenda.day = startOfDay(new Date());
  const from = sunday(agenda.day).getTime();
  // read again: as far as it was scrolled to, the list staying in its place
  const again = force && agenda.from === from && agenda.events.length > 0;
  const to = Math.max(addDays(new Date(from), 14).getTime(), again ? agenda.to : 0);
  if (!force && agenda.from <= from && to <= agenda.to && agenda.events.length) return drawAgenda();
  agenda.loading = true;
  if (!again) drawAgenda();
  try {
    agenda.events = await invoke("agenda", { fromMs: from, toMs: to });
    agenda.from = from;
    agenda.to = to;
  } catch (e) {
    agenda.error = String(e);
  }
  agenda.loading = false;
  if (BENCH) report(`agenda drawn: ${agenda.events.length} events, ${agenda.events.filter((e) => e.recurring).length} recurring, ${agenda.events.reduce((n, e) => n + e.guests.length, 0)} guests, ${agenda.events.filter((e) => e.all_day).length} all day`);
  if (agenda.detail) agenda.detail = agenda.events.find((e) => e.id === agenda.detail.id) || null;
  if (again && !agenda.detail) tickAgenda();
  else drawAgenda();
}

// folds the calendar to a strip and back: the same button, same place
function foldAgenda() {
  const b = el("button", "icon-btn agenda-fold");
  b.title = agenda.open ? t("Hide the calendar") : t("Show the calendar");
  b.appendChild(icon("sidebar-simple"));
  b.addEventListener("click", () => setAgenda(!agenda.open));
  return b;
}

// folded: the days from today with the times of their events, as many as
// are scrolled to, and where now is; the event under the mouse shows its
// card (FLY.ev), a click its details
const evKey = (ev) => ev.id + "@" + ev.start_ms;

function agendaStrip() {
  const box = el("div", "strip");
  box.id = "ag-list";
  box.more = stripDays;
  stripDays(box, startOfDay(new Date()), 7);
  return box;
}

function stripDays(box, from, days) {
  const now = Date.now(), today = startOfDay(now);
  box.shownTo = +addDays(from, days);
  for (let i = 0; i < days; i++) {
    const d = addDays(from, i), isToday = +d === +today;
    const evs = agenda.events
      .filter((e) => busy(e) && !e.all_day && (+evDay(e) === +d || (isToday && e.start_ms < now && e.end_ms > now))) // on since yesterday: today's
      .sort((a, b) => a.start_ms - b.start_ms);
    if (!evs.length && !isToday) continue;
    // another month than the day above
    const above = box.lastElementChild && new Date(Number(box.lastElementChild.dataset.day));
    if (above && above.getMonth() !== d.getMonth()) {
      const m = el("span", "strip-month", dateText(d, { month: "short" }).replace(".", ""));
      m.dataset.day = +d;
      box.appendChild(m);
    }
    const group = el("div", "strip-group");
    group.dataset.day = +d;
    const head = el("button", "strip-day" + (isToday ? " today" : ""));
    head.title = dateText(d, { weekday: "long", day: "numeric", month: "long" });
    head.append(el("span", null, dateText(d, { weekday: "short" }).replace(".", "")), el("b", null, String(d.getDate())));
    head.addEventListener("click", () => {
      agenda.day = d;
      setAgenda(true);
    });
    group.appendChild(head);
    const next = evs.find((e) => e.start_ms > now);
    let line = isToday && !evs.some((e) => goingOn(e, now)) && stripNow(now, next);
    for (const ev of evs) {
      if (line && ev === next) {
        group.appendChild(line);
        line = null;
      }
      group.appendChild(stripEvent(ev, now));
    }
    if (line) group.appendChild(line);
    box.appendChild(group);
  }
}

function stripEvent(ev, now) {
  const on = goingOn(ev, now);
  const soon = ev.start_ms > now && ev.start_ms - 15 * 60e3 <= now;
  const b = el("button", "strip-ev " + ev.response + (on ? " live" : ev.end_ms <= now ? " past" : soon ? " soon" : ""));
  b.appendChild(el("span", null, hm(ev.start_ms)));
  if (on) b.append(el("span", "to", hm(ev.end_ms)), nowDot(ev, now));
  b.setAttribute("aria-label", ev.subject);
  b.dataset.fly = "ev:" + evKey(ev);
  b.addEventListener("click", () => openFolded(ev));
  return b;
}

// between two events: the time, a line, and how long to the next when it is
// within the hour
function stripNow(now, next) {
  const row = el("div", "strip-now");
  const rule = el("span", "strip-rule");
  rule.appendChild(el("span", "ag-dot"));
  row.append(el("b", null, hm(now)), rule);
  if (next) {
    const left = Math.ceil((next.start_ms - now) / 60e3) * 60e3;
    row.title = t("in {time}", { time: span(left) });
    if (left < 36e5) row.appendChild(el("span", null, span(left)));
  }
  return row;
}

// where now is, in the strip's upper third, when the day's past pushed it down
function showNow(list) {
  const at = list.querySelector(".strip-now, .strip-ev.live");
  list.scrollTop = at ? Math.max(0, at.offsetTop - list.clientHeight / 3) : 0;
  list.at = list.auto = list.scrollTop;
}

function openFolded(ev) {
  agenda.detail = ev;
  agenda.day = startOfDay(ev.start_ms);
  setAgenda(true);
}

FLY.ev = (key) => {
  const ev = agenda.events.find((e) => evKey(e) === key);
  if (!ev || agenda.open) return null;
  const card = el("div", "fly-ev");
  const d = startOfDay(ev.start_ms);
  const when = +d === +startOfDay(new Date()) ? t("Today") : dateText(d, { weekday: "short", day: "numeric", month: "short" });
  card.append(el("b", null, ev.subject), el("div", "ag-sub", `${when}, ${hm(ev.start_ms)}–${hm(ev.end_ms)} · ${length(ev)}`));
  const where = subtitle(ev);
  if (where) card.appendChild(el("div", "ag-sub", where));
  const [label, cls] = ANSWER()[ev.response] || ANSWER().none;
  card.appendChild(el("div", "ag-resp " + cls, label));
  if (ev.guests.length) {
    const people = el("div", "ag-people");
    for (const [name, email] of ev.guests.slice(0, 5)) {
      const a = avatar(name || "?", "one", null, email);
      a.title = name;
      people.appendChild(a);
    }
    if (ev.guests.length > 5) people.appendChild(el("span", "more", "+" + (ev.guests.length - 5)));
    card.appendChild(people);
  }
  const acts = el("div", "ag-line-acts");
  meetingButtons(ev, acts, "small");
  if (acts.childElementCount) card.appendChild(acts);
  card.addEventListener("click", (e) => !e.target.closest(".ag-line-acts") && openFolded(ev));
  return [card];
};

function drawAgenda() {
  if (!agenda.open) {
    const head = el("div", "ag-head");
    head.appendChild(foldAgenda());
    const list = agendaStrip();
    const back = el("button", "ag-today", "↑");
    back.id = "ag-today";
    back.title = t("Today");
    back.addEventListener("click", () => showNow(list));
    $("agenda").replaceChildren(head, list, back);
    showNow(list);
    // the weeks under it may make the room it needs
    followDays(list).then(() => list.at === list.auto && showNow(list));
    if (flyKey) fillFly();
    return;
  }
  if (agenda.detail) return drawDetail(agenda.detail);
  const box = $("agenda");
  const head = el("div", "ag-head");
  const m = dateText(agenda.day, { month: "long", year: agenda.day.getFullYear() === new Date().getFullYear() ? undefined : "numeric" });
  const month = el("h2", null, m.charAt(0).toUpperCase() + m.slice(1));
  const nav = el("div", "ag-nav");
  const btn = (ic, title, run) => {
    const b = el("button", "icon-btn");
    b.title = title;
    b.appendChild(ic.length > 1 ? icon(ic) : document.createTextNode(ic));
    b.addEventListener("click", run);
    return b;
  };
  nav.append(
    btn("‹", t("Previous week"), () => goDay(addDays(agenda.day, -7))),
    btn("›", t("Next week"), () => goDay(addDays(agenda.day, 7))),
    btn("plus", t("New meeting"), newMeeting),
    foldAgenda(),
  );
  head.append(month, nav);
  // the week strip
  const strip = el("div", "ag-week");
  const s0 = sunday(agenda.day);
  const today = startOfDay(new Date());
  for (let i = 0; i < 7; i++) {
    const d = addDays(s0, i);
    const b = el("button", "ag-day" + (+d === +today ? " today" : "") + (+d === +agenda.day ? " on" : ""));
    b.append(el("span", "wd", dateText(d, { weekday: "narrow" })), el("span", "n", String(d.getDate())));
    if (agenda.events.some((e) => busy(e) && +evDay(e) === +d)) b.appendChild(el("span", "has"));
    b.addEventListener("click", () => goDay(d));
    strip.appendChild(b);
  }
  const list = el("div", "ag-list");
  list.id = "ag-list";
  list.more = drawDays;
  if (agenda.loading && !agenda.events.length) list.appendChild(el("p", "nothing", t("Loading…")));
  else if (agenda.error && !agenda.events.length) list.appendChild(el("p", "nothing", t("Couldn't read the calendar: {e}", { e: agenda.error })));
  else drawDays(list);
  const back = el("button", "ag-today", "↑ " + t("Today"));
  back.id = "ag-today";
  back.hidden = true;
  back.addEventListener("click", () => goDay(today));
  box.replaceChildren(head, strip, list, back);
  followDays(list);
}

// more days as the list is scrolled to its end; "Today" when it is out of view
function followDays(list) {
  list.addEventListener("scroll", () => {
    list.at = list.scrollTop; // gone once the list is out of the page
    todayButton();
    moreDays(list);
  });
  todayButton();
  return moreDays(list);
}

// a week at a time while the end is in view; weeks with nothing fill no
// room, so up to two months of them at once
async function moreDays(list) {
  if (list.busy || !list.shownTo || !agenda.to || agenda.loading) return;
  list.busy = true;
  for (let n = 0; n < 8 && $("ag-list") === list && list.clientHeight && list.scrollTop + list.clientHeight >= list.scrollHeight - 80; n++) {
    if (+addDays(new Date(list.shownTo), 7) > agenda.to && !(await loadMore())) break;
    if ($("ag-list") !== list) break;
    list.more(list, new Date(list.shownTo), 7);
  }
  list.busy = false;
}

// the next two weeks from Outlook; false: couldn't
let loadingMore = null;
function loadMore() {
  return (loadingMore ||= (async () => {
    const from = agenda.to, to = +addDays(new Date(from), 14);
    try {
      const more = await invoke("agenda", { fromMs: from, toMs: to });
      if (agenda.to !== from) return true; // read again meanwhile
      const have = new Set(agenda.events.map(evKey));
      agenda.events.push(...more.filter((e) => !have.has(evKey(e))));
      agenda.to = to;
      return true;
    } catch {
      return false;
    }
  })().finally(() => (loadingMore = null)));
}

// the day's heading sticks to the top: its end is where the next day begins
function todayButton() {
  const list = $("ag-list"), b = $("ag-today");
  if (!list || !b) return;
  const days = [...list.querySelectorAll("[data-day]")];
  const at = days.findIndex((x) => x.dataset.day === String(+startOfDay(new Date())));
  const lr = list.getBoundingClientRect(), rect = (n) => n.getBoundingClientRect();
  const end = at < 0 ? 0 : days[at + 1] ? rect(days[at + 1]).top : Infinity;
  b.hidden = at >= 0 && end > Math.max(lr.top, rect(days[at]).top) + 1 && rect(days[at]).top < lr.bottom;
}

function goDay(d) {
  agenda.day = startOfDay(d);
  loadAgenda();
}

// From the chosen day, a week at a time: more as the list is scrolled to
// its end (fewer rows than the three weeks loaded: they cost memory)
function drawDays(list, from, days) {
  const now = Date.now();
  const today = startOfDay(new Date());
  from = from || agenda.day;
  days = days || 7;
  list.shownTo = +addDays(from, days);
  // the card: the meeting starting within 15 minutes, else the one that
  // started last, while in its first 30 minutes (a 10:00-12:30 block does
  // not keep it all morning; it keeps its Join on its line)
  const on = agenda.events.filter((e) => busy(e) && !e.all_day && !e.cancelled && now < e.end_ms);
  const soon = on.filter((e) => e.start_ms > now && e.start_ms - 15 * 60e3 <= now).sort((a, b) => a.start_ms - b.start_ms)[0];
  const started = on.filter((e) => e.start_ms <= now && now - e.start_ms < 30 * 60e3);
  const live = soon || (started.length ? started.reduce((a, b) => (b.start_ms > a.start_ms ? b : a)) : null);
  for (let i = 0; i < days; i++) {
    const d = addDays(from, i);
    const evs = agenda.events.filter((e) => +evDay(e) === +d).sort((a, b) => b.all_day - a.all_day || a.start_ms - b.start_ms);
    if (!evs.length && +d !== +today) continue;
    const head = el("div", "ag-date");
    head.dataset.day = +d;
    const rel = +d === +today ? t("Today") : +d === +addDays(today, 1) ? t("Tomorrow") : +d === +addDays(today, -1) ? t("Yesterday") : "";
    head.append(el("b", null, dateText(d, { day: "numeric", month: "short", weekday: rel ? undefined : "short" })), el("span", null, rel));
    list.appendChild(head);
    if (!evs.length) list.appendChild(el("p", "ag-free", t("Nothing scheduled")));
    // where now is: a mark on what is on, else a line between two events
    const timed = evs.filter((e) => busy(e) && !e.all_day);
    const free = +d === +today && timed.length && !timed.some((e) => goingOn(e, now));
    const next = free && timed.find((e) => e.start_ms > now);
    let line = free && nowLine(now, next);
    for (const ev of evs) {
      if (line && !ev.all_day && ev.start_ms > now) {
        list.appendChild(line);
        line = null;
      }
      list.appendChild(ev === live ? liveCard(ev) : eventLine(ev));
    }
    if (line) list.appendChild(line); // the day's last one is over
  }
}

const goingOn = (ev, now) => busy(ev) && !ev.all_day && ev.start_ms <= now && now < ev.end_ms;

function nowLine(now, next) {
  const row = el("div", "ag-now");
  row.append(el("b", null, hm(now)), el("span", "ag-dot"), el("span", "ag-rule"));
  // rounded up: "in 0 min" says nothing
  if (next) row.appendChild(el("span", "ag-in", t("in {time}", { time: span(Math.ceil((next.start_ms - now) / 60e3) * 60e3) })));
  return row;
}

// on its bar (or its card's edge), as far down as the event has gone
function nowDot(ev, now) {
  const dot = el("span", "ag-dot");
  dot.style.top = Math.round(((now - ev.start_ms) / (ev.end_ms - ev.start_ms)) * 100) + "%";
  return dot;
}

// the hours of an event: how long it takes; while it is on, until when
function hours(ev, now) {
  const when = el("div", "ag-when");
  if (ev.all_day) when.appendChild(el("span", null, t("All day")));
  else when.append(el("span", null, hm(ev.start_ms)), goingOn(ev, now) ? el("span", "until", t("until {time}", { time: hm(ev.end_ms) })) : el("span", "len", length(ev)));
  return when;
}

function eventLine(ev) {
  const now = Date.now(), on = goingOn(ev, now);
  const row = el("button", "ag-ev " + ev.response + (ev.cancelled ? " cancelled" : "") + (on ? " on" : !ev.all_day && ev.end_ms <= now ? " past" : ""));
  const what = el("div", "ag-what");
  const title = el("div", "ag-title");
  title.appendChild(el("span", null, ev.subject));
  if (ev.recurring) title.appendChild(icon("arrows-clockwise"));
  what.append(title, el("div", "ag-sub", subtitle(ev)));
  const bar = el("span", "ag-bar");
  if (on) bar.appendChild(nowDot(ev, now));
  row.append(hours(ev, now), bar, what);
  // going on now, without the card: its Join and chat on its line
  if (!ev.all_day && !ev.cancelled && ev.start_ms <= now && now < ev.end_ms && (ev.join_url || meetingChat(ev))) {
    const acts = el("div", "ag-line-acts");
    meetingButtons(ev, acts, "small");
    what.appendChild(acts);
  }
  // cancelled: off the calendar from its line, as Teams' mobile app
  if (ev.cancelled) {
    const acts = el("div", "ag-line-acts");
    acts.appendChild(removeButton(ev, "small"));
    what.appendChild(acts);
  }
  row.addEventListener("click", () => openDetail(ev));
  return row;
}

function subtitle(ev) {
  if (ev.cancelled) return t("Cancelled");
  const parts = [];
  if (ev.join_url) parts.push(t("Microsoft Teams meeting"));
  // Outlook writes the meeting into the place too: "Microsoft Teams Meeting; Room 3"
  for (const p of (ev.location || "").split(";").map((x) => x.trim())) {
    if (p && !/^(microsoft teams|reuni[ãa]o d[eo] microsoft teams|reuniones? de microsoft teams)/i.test(p)) parts.push(p);
  }
  return parts.join("; ");
}

function liveCard(ev) {
  const card = el("div", "ag-live");
  const now = Date.now();
  const body = el("button", "ag-card");
  const acts = el("div", "ag-line-acts");
  meetingButtons(ev, acts, "small");
  const people = el("div", "ag-people");
  for (const [name, email] of ev.guests.slice(0, 3)) people.appendChild(avatar(name || "?", "one", null, email));
  if (ev.guests.length > 3) people.appendChild(el("span", "more", "+" + (ev.guests.length - 3)));
  body.append(el("div", "ag-title", ev.subject), el("div", "ag-sub", subtitle(ev)));
  if (acts.childElementCount) body.appendChild(acts); // under the title, which keeps the whole width
  body.appendChild(people);
  body.addEventListener("click", () => openDetail(ev));
  if (goingOn(ev, now)) body.appendChild(nowDot(ev, now));
  card.append(hours(ev, now), body);
  return card;
}

// a Teams meeting's chat: Outlook's, else from its join link (…/meetup-join/19:meeting_…@thread.v2/…)
function meetingChat(ev) {
  if (ev.chat) return ev.chat;
  let url = ev.join_url || "";
  try {
    url = decodeURIComponent(url);
  } catch {}
  const m = /(19:meeting_[^/?#@]+@thread\.v2)/.exec(url);
  return m ? m[1] : null;
}

// the meeting's chat and Join, as buttons in `box`
function meetingButtons(ev, box, size) {
  const conv = meetingChat(ev);
  if (conv) {
    const chat = el("span", "btn " + size + " ag-chat");
    chat.title = t("Open the meeting's chat");
    chat.append(icon("chat-circle-text"), el("span", null, t("Chat")));
    chat.addEventListener("click", (e) => {
      e.stopPropagation();
      openById(conv, ev.subject, "meeting");
    });
    box.appendChild(chat);
  }
  if (ev.join_url && !ev.cancelled) {
    const join = el("span", "btn primary " + size, t("Join"));
    join.addEventListener("click", (e) => {
      e.stopPropagation();
      joinEvent(ev);
    });
    box.appendChild(join);
  }
}

// a cancelled meeting stays in the calendar until taken away (Outlook's
// "Remove from calendar"): only yours, the organizer already told everyone
function removeButton(ev, size) {
  const b = el("span", "btn " + size, t("Remove from calendar"));
  b.setAttribute("role", "button");
  b.addEventListener("click", async (e) => {
    e.stopPropagation();
    try {
      await invoke("delete_event", { id: ev.id });
      toast(t("Removed from your calendar"));
      agenda.events = agenda.events.filter((x) => x !== ev);
      if (agenda.detail === ev) agenda.detail = null;
      drawAgenda();
      loadAgenda(true);
    } catch (err) {
      toast(t("Couldn't: {e}", { e: err }));
    }
  });
  return b;
}

function joinEvent(ev) {
  invoke("open_url", { url: ev.join_url }).catch((e) => toast(String(e)));
}

// ---- an event's details --------------------------------------------------------

const ANSWER = () => ({
  accepted: [t("Accepted"), "ok"], tentativelyAccepted: [t("Tentative"), "maybe"], tentative: [t("Tentative"), "maybe"],
  declined: [t("Declined"), "no"], organizer: [t("Organizer"), "org"], none: [t("No answer"), "none"], notResponded: [t("No answer"), "none"],
});

function openDetail(ev) {
  agenda.detail = ev;
  drawDetail(ev);
}

function drawDetail(ev) {
  const box = $("agenda");
  const head = el("div", "ag-head");
  const back = el("button", "icon-btn");
  back.title = t("Back");
  back.appendChild(document.createTextNode("←"));
  back.addEventListener("click", () => {
    agenda.detail = null;
    drawAgenda();
  });
  head.append(back, el("h2", "ag-dtitle", ev.subject), foldAgenda());
  const body = el("div", "ag-detail");
  body.appendChild(el("h3", null, ev.subject));
  const d = new Date(ev.start_ms);
  body.appendChild(el("p", "ag-line", dateText(d, { weekday: "short", day: "numeric", month: "short", year: "numeric" })));
  const time = el("p", "ag-line", ev.all_day ? t("All day") : `${hm(ev.start_ms)}–${hm(ev.end_ms)}`);
  if (ev.recurring) {
    const r = icon("arrows-clockwise");
    r.setAttribute("aria-label", t("Recurring"));
    time.appendChild(r);
  }
  body.appendChild(time);
  const sub = subtitle(ev);
  if (sub) body.appendChild(el("p", "ag-line", sub));
  const acts = el("div", "ag-acts");
  meetingButtons(ev, acts, "");
  if (ev.response !== "organizer" && !ev.cancelled) {
    const [label, cls] = ANSWER()[ev.response] || ANSWER().none;
    const rsvp = el("button", "btn rsvp " + cls);
    rsvp.append(el("span", "pdot"), el("span", null, ev.response === "none" ? t("Answer") : label), el("span", "caret", "▾"));
    rsvp.addEventListener("click", (e) => showMenu(["accepted", "tentative", "declined"].flatMap((a) => [
      { label: { accepted: t("Accept"), tentative: t("Tentative"), declined: t("Decline") }[a], act: () => answer(ev, a, null) },
      { label: { accepted: t("Accept, with a message…"), tentative: t("Tentative, with a message…"), declined: t("Decline, with a message…") }[a], act: () => answerDialog(ev, a) },
    ]), e.currentTarget));
    acts.appendChild(rsvp);
  }
  if (ev.cancelled && ev.response !== "organizer") acts.appendChild(removeButton(ev, ""));
  if (acts.childNodes.length) body.appendChild(acts);
  if (ev.preview.trim()) {
    const desc = el("p", "ag-desc clamp", ev.preview.trim());
    body.appendChild(desc);
    if (ev.preview.length > 160) {
      const more = el("button", "ag-more", t("See more"));
      more.addEventListener("click", () => {
        const shut = desc.classList.toggle("clamp");
        more.textContent = shut ? t("See more") : t("See less");
      });
      body.appendChild(more);
    }
  }
  // the people and their answers; the organizer first
  const people = [];
  if (ev.organizer) people.push([ev.organizer, ev.guests.find((g) => g[0] === ev.organizer)?.[1] || "", "organizer"]);
  for (const g of ev.guests) if (g[0] !== ev.organizer) people.push(g);
  if (people.length) {
    body.appendChild(el("h4", null, t("Participants ({n})", { n: people.length })));
    const ul = el("ul", "ag-guests");
    for (const [name, email, resp] of people) {
      const li = el("li");
      const [label, cls] = ANSWER()[resp] || ANSWER().none;
      const who = el("div", "ag-who");
      who.append(el("span", null, name || email), el("span", "ag-resp " + cls, label));
      li.append(avatar(name || email || "?", "one", null, email), who);
      ul.appendChild(li);
    }
    body.appendChild(ul);
  }
  const more = el("div", "ag-links");
  const link = (ic, label, run, cls) => {
    const b = el("button", "ag-link" + (cls ? " " + cls : ""));
    b.append(icon(ic), el("span", null, label));
    b.addEventListener("click", run);
    more.appendChild(b);
  };
  if (ev.chat) link("chat-circle-text", t("Meeting chat"), () => openById(ev.chat, ev.subject, "meeting"));
  if (ev.web_link) link("arrow-square-out", t("Open in Outlook"), () => invoke("open_url", { url: ev.web_link }).catch(() => {}));
  const organizer = ev.response === "organizer";
  link("trash", organizer && !ev.cancelled ? t("Cancel the meeting") : t("Delete"), () =>
    confirmDialog(organizer && !ev.cancelled ? t("Cancel this meeting? Outlook tells the attendees.") : t("Delete it from your calendar? Others are not affected."), t("Delete"), async () => {
      try {
        await invoke("delete_event", { id: ev.id });
        toast(t("Deleted"));
        agenda.detail = null;
        loadAgenda(true);
      } catch (e) {
        toast(t("Couldn't: {e}", { e }));
      }
    }), "danger");
  body.appendChild(more);
  box.replaceChildren(head, body);
}

async function answer(ev, a, comment) {
  try {
    await invoke("respond", { id: ev.id, answer: a, comment });
    toast(t("Answered: the organizer is told"));
    loadAgenda(true);
  } catch (e) {
    toast(t("Couldn't answer: {e}", { e }));
  }
}

function answerDialog(ev, a) {
  modal(t("A message to the organizer"), (card, close) => {
    const input = el("textarea", "field");
    input.rows = 3;
    card.appendChild(input);
    buttons(card, close, t("Send"), () => answer(ev, a, input.value));
    setTimeout(() => input.focus(), 0);
  });
}

function newMeeting() {
  if (!LIVE) return toast(t("Offline: showing the cache"));
  pickPeople(t("New meeting"), t("Send invitation"), [], async (picked, f) => {
    const ms = new Date(f.when.value).getTime();
    const minutes = Number(f.minutes.value);
    if (!f.title.value.trim()) return toast(t("A title first"));
    if (!(ms > Date.now() - 60e3)) return toast(t("That time has passed"));
    const emails = picked.map((p) => p.email).filter(Boolean);
    const without = picked.filter((p) => !p.email).map((p) => p.name);
    try {
      await invoke("create_meeting", { subject: f.title.value, startMs: ms, minutes, attendees: emails });
      toast(without.length ? t("Meeting made; no address for {who}", { who: without.join(", ") }) : t("Meeting made"));
      loadAgenda(true);
    } catch (e) {
      toast(t("Couldn't: {e}", { e }));
    }
  }, (card) => {
    const title = el("input", "field");
    title.placeholder = t("Title");
    const when = el("input", "field");
    when.type = "datetime-local";
    const d = new Date(Date.now() + 60 * 60e3);
    d.setMinutes(0, 0, 0);
    when.value = new Date(d - d.getTimezoneOffset() * 60e3).toISOString().slice(0, 16);
    const minutes = el("select", "field");
    for (const m of [15, 30, 45, 60, 90, 120]) minutes.appendChild(Object.assign(el("option", null, t("{n} minutes", { n: m })), { value: m, selected: m === 30 }));
    card.prepend(title, when, minutes);
    setTimeout(() => title.focus(), 0);
    return { title, when, minutes };
  }, true);
}

document.body.classList.toggle("agenda-shut", !agenda.open);
// a bench run without the calendar does not read it either
const AGENDA_OFF = new URLSearchParams(location.search).get("agenda") === "0";
if (AGENDA_OFF) drawAgenda();
else loadAgenda();
// the card of the meeting on now and the mark of now move with the clock,
// the list staying where it was scrolled to; Outlook is read again
function tickAgenda() {
  if (agenda.detail) return;
  const was = $("ag-list");
  drawAgenda();
  const list = $("ag-list");
  if (!was || !list || !was.shownTo || !list.shownTo) return;
  const more = Math.round((was.shownTo - list.shownTo) / 864e5);
  if (more > 0) list.more(list, new Date(list.shownTo), more);
  // the strip follows now till it is scrolled
  if (was.auto === undefined || was.at !== was.auto) list.at = list.scrollTop = was.at || 0;
  else showNow(list);
}
setInterval(tickAgenda, 60e3);
setInterval(() => !AGENDA_OFF && loadAgenda(true), 10 * 60e3);
