import { ago, anyPlaced, api, auth, brief, count, focusButton, folder, go, h, headline, icon, inside, keepTip, keysOf, kindOf, label, name, path, placeUrl, renameButton, renameIn, renamed, route, sessionUrl, setNames, statusOf } from "./base.js";
import * as canvas from "./canvas.js";
import { dragRows, setSpots } from "./drag.js";
import * as pages from "./pages.js";
import * as panel from "./panel.js";

const $ = (id) => document.getElementById(id);
let box = null; // the inbox
let nodes = [];
let current = null; // the session being looked at
let queueOpen = false;
let showAll = false;
let shownOnly = ""; // the focus the map was last cut down to
let zoomTo = null; // what to move the map to after the next draw
let skipped = 0; // how far "next" has moved through the queue

// ---------- data ----------

async function load() {
  [box, nodes] = await Promise.all([api("/inbox"), api("/overview" + (showAll ? "?all=true" : ""))]);
  setNames(box.names);
  setSpots(nodes);
  // By project number, so a new session never moves the other projects around.
  const order = new Map(box.names.projects.map((p, i) => [p.key, i]));
  const at = (n) => order.get(keysOf(n).project) ?? 0;
  nodes.sort((a, b) => at(a) - at(b));
}

const onMap = (r) => !r.parts.length || !!r.session || !!r.place;

async function draw(refresh) {
  const r = route();
  try {
    if (!refresh) await enter(r.session);
    await load();
    sidebar(r);
    if (!r.session && !r.place) $("panel").hidden = true; // before drawing, so the map gets its full width back
    const only = box.focus && box.focus_hides ? box.focus : ""; // the map shows nothing else
    canvas.draw(only ? nodes.filter((n) => inside(only, n)) : nodes, { focus: box.focus, selected: r.session ? "session:" + r.session : r.place });
    zoom(r);
    next(r);
    title();
    if (r.parts[0] in pages.PAGES) await pages.render(r.parts[0], box, refresh);
    else if (nodes.length || r.session || r.place) $("page").hidden = true;
    else blank("No agents right now", "Start Claude Code in any project and it appears here. If it does not, check that ", h("code", {}, "sb install"), " has been run.");
    await panel.render(r, refresh);
    if (only !== shownOnly) canvas.fit();
    shownOnly = only;
    if (zoomTo) canvas.toFrame(zoomTo);
    else if (!refresh) reveal(r);
    zoomTo = null;
    keepTip();
  } catch (e) {
    if (e.status === 401) blank("This browser is not signed in", "Run ", h("code", {}, "sb url"), " in a terminal and open the address it prints.");
    else if (e.status === 404) go("#/");
    else toast(e.message);
  }
}
const reveal = (r) => canvas.reveal(r.session ? "session:" + r.session : r.place);
let timer;
let pressed = false; // redrawing between press and release would lose the click
for (const [type, v] of [["pointerdown", true], ["pointerup", false], ["pointercancel", false]]) addEventListener(type, () => { pressed = v; }, true);
const soon = () => { clearTimeout(timer); timer = setTimeout(() => (pressed ? soon() : draw(true)), 250); };
const set = async (s) => { await api("/settings", s); draw(true); };

async function enter(session) {
  if (session === current) return;
  current = session;
  if (session) await api(`/sessions/${encodeURIComponent(session)}/open`, {}).catch(() => {});
}

async function clear(item) {
  await api(`/events/${item.event.id}/clear`, {});
  if (route().session) go("#/");
  else draw(true);
}
async function archive(session) {
  try {
    const { id } = await api("/archive", { session_id: session });
    toast(["Saved. ", h("a", { href: "#/archive/" + id }, "Open the Archive")]);
    draw(true);
  } catch (e) { toast(e.message); }
}

/** Rearranges sessions, then offers to take it back. Returns where they are now, or null. */
async function rearrange(path, body, { say = (into) => `Moved to ${into}. `, visit, at } = {}) {
  try {
    const { into, undo } = await api(path, body);
    // Once projects have been placed by hand, a new one goes where it was dropped.
    if (at && body.to === "new" && anyPlaced()) await api("/positions", { at: [[Number(into.split(":")[1]), at.x, at.y]] });
    if (visit) {
      const there = new Promise((done) => addEventListener("hashchange", done, { once: true })); // which clears old messages
      go(placeUrl(into));
      await there;
    }
    await draw(true);
    undoable(say(name(into)), "/moves/undo", undo);
    return into;
  } catch (e) { toast(e.message); return null; }
}
function undoable(text, path, body) {
  const back = async () => { toast(""); await api(path, body).catch((e) => toast(e.message)); draw(true); };
  toast([text, h("button", { className: "undo", onclick: back }, "Undo")]);
}
const move = (key, to, at) => rearrange("/moves", { key, to }, to === "apart" ? { say: () => "Group removed. " } : { at });
/** Puts projects somewhere on the map, or with `clear` back into the automatic arrangement. */
async function place(at, text, clear = false) {
  try {
    const { before } = await api("/positions", { at, clear });
    await draw(true);
    if (clear) canvas.fit();
    undoable(text, "/positions", { clear: true, at: before });
    return true;
  } catch (e) { toast(e.message); return false; }
}
const gather = (project, sessions, name) => rearrange("/groups", { project, sessions, name }, { say: (into) => `Made ${into}. `, visit: true });

// ---------- sidebar ----------

const allowed = () => "Notification" in window && Notification.permission === "granted";

async function setNotify(key, on) {
  if (on && !allowed() && (!("Notification" in window) || (await Notification.requestPermission()) !== "granted")) {
    toast("Your browser is blocking notifications for this page. Allow them in the site settings, then turn this on again.");
    return draw(true);
  }
  set({ [key]: on });
}

const ORDER = ["critical", "ask", "bad", "done", "busy", "calm"];

const folded = new Set(JSON.parse(localStorage.getItem("folded") || "[]")); // projects and groups closed in the sidebar

/** One row of the tree: a project, a group or a session. `kids` are the rows under it. */
function treeRow(key, list, r, kids) {
  const kind = kindOf(key);
  const one = kind === "session" ? list[0] : null;
  const text = one ? label(one) : name(key);
  const worst = list.map((n) => statusOf(n.status, n.level)).sort((x, y) => ORDER.indexOf(x.tone) - ORDER.indexOf(y.tone))[0];
  const away = box.focus && !list.some((n) => inside(box.focus, n));
  const shut = folded.has(key);
  const url = one ? sessionUrl(one.session_id) : placeUrl(key);
  const here = one ? r.session === one.session_id : r.place === key || (shut && list.some((n) => n.session_id === r.session));
  const visit = () => { zoomTo = one ? null : key; location.hash === url ? draw(true) : go(url); };
  const fold = () => { shut ? folded.delete(key) : folded.add(key); localStorage.setItem("folded", JSON.stringify([...folded])); sidebar(route()); };
  const row = h("div", { className: `side-row ${kind}${one?.group ? " deep" : ""}${away ? " dim" : ""}${box.focus === key ? " focused" : ""}`, "data-key": key },
    !one && h("button", { className: "twist", "aria-expanded": String(!shut), title: shut ? "Show what is inside" : "Hide what is inside", "aria-label": `${shut ? "Open" : "Close"} ${text}`, onclick: fold }, icon("chevron")),
    h("button", { className: "side-item", onclick: visit, "aria-current": here ? "page" : null },
      h("i", { className: "tile tiny " + worst.tone, title: one ? worst.label : `Most urgent here: ${worst.label.toLowerCase()}` }, icon(worst.icon)),
      h("span", { className: "two", title: one ? text : path(key) }, h("span", {}, text), !one && folder(key) && h("small", { className: "dim" }, folder(key))), !one && h("span", { className: "dim n", title: count(list.length, "session") }, list.length)),
    h("div", { className: "side-tools" },
      kind === "project" && h("button", { className: "icon-btn", title: "New group in this project", "aria-label": `New group in ${text}`, onclick: () => { panel.pick(key); visit(); } }, icon("plus")),
      renameButton(key, () => renameIn(row, key, one ? one.name || "" : renamed(key) ? text : "", text, () => draw(true))), focusButton(key, box.focus, set)));
  return [row, !shut && kids];
}

/** Always visible while something is held back, whatever is focused. */
function focusNote() {
  const one = nodes.find((n) => keysOf(n).session === box.focus);
  const what = kindOf(box.focus) === "session" ? (one ? label(one, 40) : "one session") : name(box.focus);
  return h("button", { className: "focus-note", title: "Everything else is held back, except critical approvals. Click to stop focusing", "aria-label": `Stop focusing on ${what}`, onclick: () => set({ focus: "" }) }, icon("target"), h("span", {}, "Only ", what), icon("x"));
}

function sidebar(r) {
  if ($("side").contains(document.activeElement) && document.activeElement.matches("input")) return;
  const a = box.attention;
  const leaf = (n) => treeRow(keysOf(n).session, [n], r);
  const scroll = $("side").querySelector(".projects")?.scrollTop;
  const focused = [...$("side").querySelectorAll("a, button")].indexOf(document.activeElement);
  const projects = Map.groupBy(nodes, (n) => keysOf(n).project);
  const groups = (list) => [...Map.groupBy(list.filter((n) => n.group), (n) => keysOf(n).group)].sort(([a], [b]) => a.localeCompare(b, "en", { numeric: true }));
  const here = "#/" + (r.session || r.place ? "" : r.parts[0] || "");
  const item = (href, ico, label, hint, badge) => h("a", { className: "side-item", href, title: hint, "aria-current": href === here ? "page" : null }, icon(ico), h("span", {}, label), badge > 0 && h("b", { title: `${count(badge, "session")} waiting for you` }, badge));
  const left = Math.max(0, a.break_minutes - Math.floor((Date.now() - a.working_since) / 60_000));
  $("side").replaceChildren(...[
    h("div", { className: "brand" }, h("span", { className: "logo" }, icon("agents")), h("span", {}, "Switchboard")),
    h("nav", {}, item("#/", "grid", "Agents", "The map of everything that is running", box.items.length), item("#/archive", "archive", "Archive", "Saved sessions and notes"), item("#/stats", "chart", "Is it helping?", "How often you switch projects, and how fast you get back into one")),
    h("div", { className: "side-title" }, h("span", { title: "Drag a session or group onto a project to move it there, or a session onto a group to add it" }, "Projects")),
    box.focus && focusNote(),
    h("div", { className: "projects" }, [...projects].map(([p, list]) => treeRow(p, list, r, [groups(list).map(([g, some]) => treeRow(g, some, r, some.map(leaf))), list.filter((n) => !n.group).map(leaf)])), !projects.size && h("p", { className: "dim small" }, "None yet")),
    h("div", { className: "grow" }),
    h("div", { className: "break", title: a.on_break ? "You finished an item, or the timer ran out. Opening a session starts the next stretch" : "Until then only critical approvals may interrupt. Change the length in Settings" },
      h("div", { className: "ring small", role: "img", "aria-label": a.on_break ? "On a break" : `${left} minutes to the next break`, style: { "--p": `${a.on_break ? 100 : 100 - (left / a.break_minutes) * 100}%` } }, a.on_break ? icon("check") : h("strong", {}, left)),
      h("div", {}, h("strong", {}, a.on_break ? "Good time to switch" : "Heads down"), h("div", { className: "dim small" }, a.on_break ? "Open anything to start again" : `${count(left, "minute")} to a break`))),
    item("#/settings", "gear", "Settings", "Notifications, breaks, focus and saving sessions"),
  ].flat(Infinity).filter(Boolean));
  if (scroll) $("side").querySelector(".projects").scrollTop = scroll;
  if (focused >= 0) $("side").querySelectorAll("a, button")[focused]?.focus({ preventScroll: true });
}

// ---------- next up ----------

/** What tells this item apart from others like it. */
const about = (it) => (it.kind === "approval" ? it.event.detail.command || it.event.detail.path : it.kind === "failure" ? label(it) : "");

/** One item at a time. The rest is a number that opens into a list. */
function next(r) {
  const items = box.items;
  const el = $("next");
  const hide = r.parts.length || (!items.length && !nodes.length);
  el.hidden = !!hide;
  if (hide) return;
  if (!items.length) {
    el.replaceChildren(h("div", { className: "next calm" }, h("span", { className: "tile done" }, icon("check")), h("div", { className: "grow" }, h("strong", {}, "Nothing needs you"), h("div", { className: "dim small" }, [box.working && `${count(box.working, "agent")} working`, box.held && `${box.held} held by focus`].filter(Boolean).join(" · ") || "All quiet"))));
    return;
  }
  const i = skipped % items.length;
  const top = items[i];
  const st = statusOf(top.kind, top.level);
  const what = top.kind === "approval" ? top.event.detail.command || top.event.detail.path : null;
  el.replaceChildren(
    h("div", { className: "next " + st.tone },
      h("span", { className: "tile " + st.tone, title: st.hint }, icon(st.icon)),
      h("a", { className: "grow", href: sessionUrl(top.event.session_id) }, h("div", { className: "small dim" }, `${st.label} · ${name("project:" + top.project)} · ${ago(top.since)}`), h("strong", {}, headline(top)), what && h("code", {}, what)),
      h("button", { className: "primary", onclick: () => go(sessionUrl(top.event.session_id)) }, "Open", h("kbd", {}, "↵")),
      items.length > 1 && h("button", { className: "more", title: "Everything else waiting for you, in order. Press n to skip to the next one", "aria-label": `${items.length - 1} more waiting`, "aria-expanded": String(queueOpen), onclick: () => { queueOpen = !queueOpen; next(route()); } }, `+${items.length - 1}`)),
    queueOpen && items.length > 1 ? h("div", { className: "queue" },
      box.to_review > box.review_limit && h("p", { className: "small dim" }, `${box.to_review} sessions are waiting for review. Clearing some first keeps this manageable.`),
      items.filter((_, j) => j !== i).map((it) => { const s = statusOf(it.kind, it.level); return h("a", { href: sessionUrl(it.event.session_id) }, h("span", { className: "tile small " + s.tone, title: s.label }, icon(s.icon)), h("span", { className: "grow" }, headline(it), about(it) && [" ", h("span", { className: "dim" }, about(it))]), h("span", { className: "dim small" }, `${name("project:" + it.project)} · ${ago(it.since)}`)); }),
      box.held > 0 && h("p", { className: "small dim" }, `${box.held} held by focus`)) : "",
  );
}

/** The tab title changes only for critical items, or for everything during a break. */
function title() {
  const waiting = box.items.filter((i) => i.kind !== "finished").length;
  document.title = box.items.some((i) => i.kind === "approval" && i.level === "critical") ? "(!) Critical approval" : box.attention.on_break && waiting ? `(${waiting}) Switchboard` : "Switchboard";
}

function zoom(r) {
  $("zoom").hidden = !onMap(r) || !nodes.length;
  const button = (ico, label, onclick) => h("button", { className: "icon-btn", title: label, "aria-label": label, onclick }, icon(ico));
  const editing = canvas.isEditing();
  $("zoom").replaceChildren(...[
    h("div", { className: "edit-hint" }, h("strong", {}, "Drag a session or group"), h("ul", {}, h("li", {}, "onto a session to group them"), h("li", {}, "into a project to move it there"), h("li", {}, "onto empty space to start a new project")), h("strong", {}, "Drag a project"), h("ul", {}, h("li", {}, "anywhere; it lines up with its neighbours"))),
    h("button", { className: "text-btn" + (editing ? " on" : ""), title: "Arrange sessions into groups and projects (e).\nOr hold Alt (Option on a Mac) while you drag, without turning this on", "aria-pressed": String(editing), onclick: () => arrange(!editing) }, icon(editing ? "check" : "move"), editing ? "Done" : "Edit"),
    button("plus", "Zoom in", () => canvas.zoomBy(1.25)), button("minus", "Zoom out", () => canvas.zoomBy(0.8)), button("fit", "Fit everything (0)", () => canvas.fit()),
    anyPlaced() && h("button", { className: "text-btn", title: "Put all projects back into neat rows. Groups and names stay as they are", onclick: () => place([], "Tidied up. ", true) }, icon("grid"), "Tidy up"),
    h("button", { className: "text-btn", title: showAll ? "Show only the last day and what still needs you" : "Add sessions from before the last day", "aria-pressed": String(showAll), onclick: () => { showAll = !showAll; draw(true).then(() => canvas.fit()); } }, showAll ? "Hide older" : "Show older")].filter(Boolean));
}

function arrange(on) {
  canvas.edit(on);
  zoom(route());
}

function blank(head, ...text) {
  $("zoom").hidden = true;
  $("page").hidden = false;
  $("page").dataset.view = "blank";
  $("page").replaceChildren(h("div", { className: "empty" }, h("div", { className: "ghost" }, h("span", { className: "tile calm" }, icon("agents")), h("i", {}), h("i", {})), h("h1", {}, head), h("p", { className: "dim" }, text)));
}

// ---------- messages ----------

let fade;
function toast(text, sticky) {
  const t = $("toast");
  clearTimeout(fade);
  t.hidden = !text;
  t.dataset.sticky = sticky ? "1" : "";
  t.replaceChildren(h("span", {}, text), text && !sticky ? h("button", { className: "icon-btn", "aria-label": "Dismiss", onclick: () => toast("") }, icon("x")) : "");
  if (text && !sticky) fade = setTimeout(() => toast(""), 8000);
}

// A wider panel can cover the open session's card, so bring it back into view.
panel.setup({ refresh: () => panel.render(route(), true).then(() => reveal(route())), clear, archive, move, gather, set, nodes: () => nodes, focus: () => box.focus, redraw: () => draw(true) });
canvas.setup({ move, place });
dragRows($("side"), { drop: (key, to, e) => move(key, to, canvas.spotAt(e)), text: (key) => { const n = nodes.find((n) => keysOf(n).session === key); return n ? label(n, 40) : name(key); } });
pages.setup({ refresh: () => pages.render(route().parts[0], box, true), set, setNotify, allowed, toast });

function notify(head, body, tag, hash) {
  if (!allowed()) return;
  const n = new Notification(head, { body, tag });
  n.onclick = () => { focus(); go(hash); n.close(); };
}

function receive(m) {
  if (m.type === "change") soon();
  if (m.type === "critical" && box?.attention.notify_critical) notify("Critical approval needed", `${m.why || ""}: ${m.summary}`, "event-" + m.event_id, sessionUrl(m.session_id));
  if (m.type === "break") {
    if (box?.attention.notify_breaks) notify("Good time to switch", `${m.waiting} waiting for you`, "break", "#/");
    soon();
  }
}

async function listen() {
  for (let wait = 500, lost = false; ; wait = Math.min(wait * 2, 10_000)) {
    try {
      const r = await fetch("/api/v1/stream", { headers: auth });
      if (r.status === 401) return;
      if (lost) { toast(""); draw(true); }
      [wait, lost] = [500, false];
      const reader = r.body.pipeThrough(new TextDecoderStream()).getReader();
      for (let buf = ""; ; ) {
        const { value, done } = await reader.read();
        if (done) break;
        const parts = (buf + value).split("\n\n");
        buf = parts.pop();
        for (const p of parts) if (p.startsWith("data:")) receive(JSON.parse(p.slice(5)));
      }
    } catch { /* the daemon stopped; try again */ }
    lost = true;
    toast("Disconnected, so this may be out of date. Your agents are not affected. Restart with: sb daemon", true);
    await new Promise((r) => setTimeout(r, wait));
  }
}

// ---------- keyboard ----------

addEventListener("keydown", (e) => {
  if (e.metaKey || e.ctrlKey || e.altKey || !box) return;
  if (e.target.matches("input, select, textarea")) { if (e.key === "Escape") e.target.blur(); return; }
  const r = route();
  const top = box.items[skipped % (box.items.length || 1)];
  const mine = r.session ? box.items.find((i) => i.event.session_id === r.session) : top;
  if (e.key === "Escape" && (r.parts.length || queueOpen)) { queueOpen = false; r.parts.length ? go("#/") : next(r); }
  else if (e.key === "t" && r.session) go(sessionUrl(r.session, r.view === "timeline" ? "" : "timeline"));
  else if (e.key === "Enter" && !r.parts.length && top && !e.target.matches("a, button, summary")) go(sessionUrl(top.event.session_id));
  else if (e.key === "n" && !r.parts.length && box.items.length > 1) { skipped++; next(r); }
  else if (e.key === "d" && mine && onMap(r) && !r.view) clear(mine);
  else if (e.key === "0" && onMap(r)) canvas.fit();
  else if (e.key === "e" && onMap(r) && nodes.length) arrange(!canvas.isEditing());
  else if (e.key === "Escape" && canvas.isEditing()) arrange(false);
  else return;
  e.preventDefault();
});

addEventListener("hashchange", () => {
  if (location.hash.startsWith("#token=")) return location.reload(); // a new address was pasted into this tab
  queueOpen = false; if (!$("toast").dataset.sticky) toast("");
  draw();
});
setInterval(() => { if (!document.hidden && !route().session) soon(); }, 60_000); // keeps "5 min" and the break ring honest
await draw();
listen();
