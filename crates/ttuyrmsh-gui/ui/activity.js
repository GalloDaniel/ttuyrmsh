// Activity, Teams' bell: mentions of you, reactions, replies and calendar
// changes, in a panel under the bell by your picture. The bell counts what
// came since you last looked, here or in Teams; a line stays bold until it
// is opened. What is read here is kept here (localStorage): Teams' own
// Activity is not told.

"use strict";

const feed = {
  items: null, // null: not read yet
  seen: Number(localStorage.getItem("activitySeen") || 0),
  read: new Set(JSON.parse(localStorage.getItem("activityRead") || "[]")),
  only: null, // "unread" | "mentions"
  error: null,
};

// more of the same (another reaction) makes a line news again
const feedKey = (a) => a.id + "@" + a.at_ms;

function feedUnread(a) {
  if (a.read || feed.read.has(feedKey(a))) return false;
  // its message was read in its chat
  const c = (a.kind === "mention" || a.kind === "reply") && chats.find((x) => x.id === a.conv);
  return !(c && a.msg && c.read_ms >= Number(a.msg));
}

function feedRead(list) {
  for (const a of list) feed.read.add(feedKey(a));
  const here = new Set(feed.items.map(feedKey));
  for (const k of feed.read) if (!here.has(k)) feed.read.delete(k); // gone from the feed
  localStorage.setItem("activityRead", JSON.stringify([...feed.read]));
}

async function loadFeed() {
  try {
    const got = await invoke("activity_list");
    feed.items = got.items;
    feed.seen = Math.max(feed.seen, got.seen_ms);
    feed.error = null;
  } catch (e) {
    feed.error = String(e);
  }
  if (BENCH) report(feed.error ? "activity failed: " + feed.error : `activity read: ${feed.items.length} entries, ${feed.items.filter(feedUnread).length} unread`);
  drawBell();
  if (!$("activity").hidden) drawFeed();
}

function drawBell() {
  const n = (feed.items || []).filter((a) => a.at_ms > feed.seen && feedUnread(a)).length;
  $("bell-n").hidden = !n;
  $("bell-n").textContent = n > 99 ? "99+" : n;
  setMentions((feed.items || []).filter((a) => a.kind === "mention")); // the quick view (app.js)
}

// "Ana +2" and what they did
function feedText(a) {
  if (a.kind === "mention") {
    if (a.sub === "person") return t("mentioned you");
    return a.sub === "tag" ? t("mentioned a tag of yours") : t("mentioned everyone");
  }
  if (a.kind === "reaction") return t("reacted to your message");
  if (a.kind === "reply") return t("replied to you");
  if (a.kind === "meeting") return { privateMeetingCreated: t("invited you to a meeting"), privateMeetingCanceled: t("cancelled a meeting") }[a.sub] || t("changed a meeting");
  return "";
}

function feedBadge(a) {
  const b = el("span", "act-badge " + a.kind);
  if (a.picture) b.appendChild(emojiImg("", a.emoji || "", a.picture));
  else if (a.emoji) b.textContent = a.emoji;
  else b.appendChild(icon({ mention: a.sub === "person" ? "at" : "users-three", reply: "arrow-bend-up-left", meeting: "calendar-blank" }[a.kind] || "bell"));
  return b;
}

function feedRow(a) {
  const li = el("li", "act" + (feedUnread(a) ? " unread" : ""));
  const row = el("button");
  const av = avatar(a.name || "?", "one", null, a.mri);
  av.appendChild(feedBadge(a));
  const what = el("span", "act-what");
  what.append(el("b", null, a.name + (a.count > 1 ? " +" + (a.count - 1) : "")), " " + feedText(a));
  const when = el("span", "when", listTime(a.at_ms));
  when.title = dateLabel(a.at_ms);
  const where = a.kind === "meeting" ? t("Calendar") : /@unq\.gbl\.spaces$/.test(a.conv || "") ? t("Chat with you") : a.title || "";
  row.append(av, what, when, el("span", "act-prev", a.preview), el("span", "act-where", where));
  row.addEventListener("click", () => openActivity(a));
  li.appendChild(row);
  return li;
}

function drawFeed() {
  const box = $("activity");
  const list = el("ul");
  const was = box.querySelector("ul");
  const head = el("div", "act-head");
  const all = el("button", "icon-btn");
  all.title = t("Mark all as read");
  all.appendChild(icon("eyeglasses"));
  all.disabled = !(feed.items || []).some(feedUnread);
  all.addEventListener("click", () => {
    feedRead(feed.items);
    drawBell();
    drawFeed();
  });
  head.append(el("h2", null, t("Activity")), all);
  const chips = el("div", "chips");
  for (const [only, label] of [["unread", t("Unread")], ["mentions", t("@Mentions")]]) {
    const b = el("button", feed.only === only ? "on" : "", label);
    b.addEventListener("click", () => {
      feed.only = feed.only === only ? null : only;
      drawFeed();
      box.querySelector("ul").scrollTop = 0;
    });
    chips.appendChild(b);
  }
  const shown = (feed.items || []).filter((a) => (feed.only === "unread" ? feedUnread(a) : feed.only !== "mentions" || a.kind === "mention"));
  if (shown.length) list.append(...shown.map(feedRow));
  else list.appendChild(el("li", "nothing", feed.items ? t("Nothing here") : feed.error ? t("Couldn't read them: {0}", { 0: feed.error }) : t("Loading…")));
  const top = was ? was.scrollTop : 0;
  box.replaceChildren(head, chips, list);
  list.scrollTop = top;
  // on screen: no longer news
  if (feed.items && feed.items.length) {
    feed.seen = Math.max(feed.seen, feed.items[0].at_ms);
    localStorage.setItem("activitySeen", String(feed.seen));
    drawBell();
  }
}

function showFeed(on) {
  $("activity").hidden = !on;
  $("bell").classList.toggle("on", on);
  if (!on) return $("activity").replaceChildren(); // its rows cost memory
  closeMenu();
  feed.only = null;
  drawFeed();
  if (!feed.items || feed.error) loadFeed();
}

async function openActivity(a) {
  feedRead([a]);
  showFeed(false);
  drawBell();
  if (a.kind === "meeting") return showEvent(a);
  if (!a.conv) return;
  // a channel: not here, Teams web has it
  if (/@thread\.(tacv2|skype)$/.test(a.conv)) return invoke("open_url", { url: `https://teams.microsoft.com/l/message/${a.conv}/${a.msg || ""}` }).catch((e) => toast(String(e)));
  document.querySelector(".settings-page")?.remove();
  await openById(a.conv, a.title || a.name, /@unq\.gbl\.spaces$/.test(a.conv) ? "one" : a.conv.startsWith("19:meeting_") ? "meeting" : "group");
  if (a.msg) await jumpTo(Number(a.msg));
}

if (LIVE) {
  $("bell").hidden = false;
  $("bell").addEventListener("click", () => showFeed($("activity").hidden));
  document.addEventListener("mousedown", (e) => {
    if (!$("activity").hidden && !e.target.closest("#activity, #bell")) showFeed(false);
  });
  document.addEventListener("keydown", (e) => {
    if (e.key !== "Escape" || $("activity").hidden) return;
    e.stopPropagation();
    showFeed(false);
  }, true);
  listen("activity", loadFeed);
  // "synced" comes through app.js: a chat read takes its mentions off the count
  loadFeed();
}
