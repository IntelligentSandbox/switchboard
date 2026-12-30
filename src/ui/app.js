import { ago, api, auth, brief, count, folder, go, h, headline, icon, keepTip, name, renamed, route, sessionUrl, setNames, statusOf } from "./base.js";
import * as canvas from "./canvas.js";
import * as pages from "./pages.js";
import * as panel from "./panel.js";

const $ = (id) => document.getElementById(id);
let box = null; // the inbox
let nodes = [];
let current = null; // the session being looked at
let queueOpen = false;
let showAll = false;
let renaming = null; // the project whose name is being edited
let skipped = 0; // how far "next" has moved through the queue

// ---------- data ----------

async function load() {
  [box, nodes] = await Promise.all([api("/inbox"), api("/overview" + (showAll ? "?all=true" : ""))]);
  setNames(box.projects);
  // By project number, so a new session never moves the other projects around.
  const order = new Map(box.projects.map((p, i) => [p.path, i]));
  nodes.sort((a, b) => (order.get(a.project) ?? 0) - (order.get(b.project) ?? 0));
}

const onMap = (r) => !r.parts.length || !!r.session;

async function draw(refresh) {
  const r = route();
  try {
    if (!refresh) await enter(r.session);
    await load();
    sidebar(r);
    if (!r.session) $("panel").hidden = true; // before drawing, so the map gets its full width back
    canvas.draw(nodes, { focus: box.focus, selected: r.session });
    zoom(r);
    next(r);
    title();
    if (r.parts[0] in pages.PAGES) await pages.render(r.parts[0], box, refresh);
    else if (nodes.length || r.session) $("page").hidden = true;
    else blank("No agents right now", "Start Claude Code in any project and it appears here. If it does not, check that ", h("code", {}, "sb install"), " has been run.");
    await panel.render(r, refresh);
    if (r.session && !refresh) canvas.reveal(r.session);
    keepTip();
  } catch (e) {
    if (e.status === 401) blank("This browser is not signed in", "Run ", h("code", {}, "sb url"), " in a terminal and open the address it prints.");
    else if (e.status === 404) go("#/");
    else toast(e.message);
  }
}
let timer;
let pressed = false; // redrawing between press and release would lose the click
for (const [type, v] of [["pointerdown", true], ["pointerup", false], ["pointercancel", false]]) addEventListener(type, () => { pressed = v; }, true);
const soon = () => { clearTimeout(timer); timer = setTimeout(() => (pressed ? soon() : draw(true)), 250); };
const set = async (s) => { await api("/settings", s); draw(true); };

async function enter(session) {
  if (session === current) return;
  const old = current;
  current = session;
  if (old) await api(`/sessions/${encodeURIComponent(old)}/leave`, {}).catch(() => {});
  if (session) await api(`/sessions/${encodeURIComponent(session)}/open`, {}).catch(() => {});
}
// Closing the page leaves the session too, but a reload does not. Only the next load can tell them apart.
addEventListener("pagehide", () => { if (current) localStorage.setItem("left", JSON.stringify({ session: current, at: Date.now() })); });
async function reportEarlierLeave() {
  const left = JSON.parse(localStorage.getItem("left") || "null");
  localStorage.removeItem("left");
  if (!left) return;
  if (left.session === route().session && Date.now() - left.at < 10_000) current = left.session;
  else await api(`/sessions/${encodeURIComponent(left.session)}/leave?at=${left.at}`, {}).catch(() => {});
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

function projectRow(path, list) {
  if (renaming === path) {
    const save = async (e) => {
      if (renaming !== path) return;
      renaming = null;
      await api("/projects", { path, name: e.target.value }).catch((err) => toast(err.message));
      draw(true);
    };
    const keys = (e) => {
      if (e.key === "Enter") e.target.blur();
      else if (e.key === "Escape") { e.stopPropagation(); renaming = null; sidebar(route(), true); }
    };
    return h("div", { className: "side-row" }, h("input", { id: "rename", value: renamed(path) ? name(path) : "", placeholder: name(path), maxLength: 60, "aria-label": `New name for ${name(path)}`, onblur: save, onkeydown: keys }));
  }
  const worst = list.map((n) => statusOf(n.status, n.level)).sort((x, y) => ORDER.indexOf(x.tone) - ORDER.indexOf(y.tone))[0];
  const focused = box.focus === path;
  return h("div", { className: "side-row" + (box.focus && !focused ? " dim" : "") + (focused ? " focused" : "") },
    h("button", { className: "side-item", onclick: () => { if (!onMap(route())) go("#/"); canvas.toProject(path); } },
      h("i", { className: "tile tiny " + worst.tone, title: `Most urgent here: ${worst.label.toLowerCase()}` }, icon(worst.icon)),
      h("span", { className: "two", title: path }, h("span", {}, name(path)), name(path) !== folder(path) && h("small", { className: "dim" }, folder(path))), h("span", { className: "dim n", title: count(list.length, "session") }, list.length)),
    h("div", { className: "side-tools" },
      h("button", { className: "icon-btn", title: "Rename. Leave it empty to go back to the default name", "aria-label": `Rename ${name(path)}`, onclick: () => { renaming = path; sidebar(route(), true); $("rename").focus(); $("rename").select(); } }, icon("pencil")),
      h("button", { className: "icon-btn" + (focused ? " on" : ""), "aria-pressed": String(focused), title: focused ? "Stop focusing on this project" : "Focus on this project. Everything else is held back, except critical approvals", "aria-label": `Focus on ${name(path)}`, onclick: () => set({ focus: focused ? "" : path }) }, icon("target"))));
}

function sidebar(r, force) {
  if (!force && $("side").contains(document.activeElement) && document.activeElement.matches("input")) return;
  const a = box.attention;
  const projects = new Map();
  for (const n of nodes) projects.set(n.project, [...(projects.get(n.project) || []), n]);
  const here = "#/" + (r.session ? "" : r.parts[0] || "");
  const item = (href, ico, label, hint, badge) => h("a", { className: "side-item", href, title: hint, "aria-current": href === here ? "page" : null }, icon(ico), h("span", {}, label), badge > 0 && h("b", { title: `${count(badge, "session")} waiting for you` }, badge));
  const left = Math.max(0, a.break_minutes - Math.floor((Date.now() - a.working_since) / 60_000));
  $("side").replaceChildren(
    h("div", { className: "brand" }, h("span", { className: "logo" }, icon("agents")), h("span", {}, "Switchboard")),
    h("nav", {}, item("#/", "grid", "Agents", "The map of everything that is running", box.items.length), item("#/archive", "archive", "Archive", "Saved conversations and notes"), item("#/stats", "chart", "Is it helping?", "How often you switch projects, and how fast you get back into one")),
    h("div", { className: "side-title" }, h("span", {}, "Projects")),
    h("div", { className: "projects" }, [...projects].map(([p, list]) => projectRow(p, list)), !projects.size && h("p", { className: "dim small" }, "None yet")),
    h("div", { className: "grow" }),
    h("div", { className: "break", title: a.on_break ? "You finished an item, or the timer ran out. Opening a session starts the next stretch" : "Until then only critical approvals may interrupt. Change the length in Settings" },
      h("div", { className: "ring small", role: "img", "aria-label": a.on_break ? "On a break" : `${left} minutes to the next break`, style: { "--p": `${a.on_break ? 100 : 100 - (left / a.break_minutes) * 100}%` } }, a.on_break ? icon("check") : h("strong", {}, left)),
      h("div", {}, h("strong", {}, a.on_break ? "Good time to switch" : "Heads down"), h("div", { className: "dim small" }, a.on_break ? "Open anything to start again" : `${count(left, "minute")} to a break`))),
    item("#/settings", "gear", "Settings", "Notifications, breaks and saving conversations"),
  );
}

// ---------- next up ----------

/** What tells this item apart from others like it. */
const about = (it) => (it.kind === "approval" ? it.event.detail.command || it.event.detail.path : it.kind === "failure" ? brief(it.goal) : "");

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
      h("a", { className: "grow", href: sessionUrl(top.event.session_id) }, h("div", { className: "small dim" }, `${st.label} · ${name(top.event.project)} · ${ago(top.since)}`), h("strong", {}, headline(top)), what && h("code", {}, what)),
      h("button", { className: "primary", onclick: () => go(sessionUrl(top.event.session_id)) }, "Open", h("kbd", {}, "↵")),
      items.length > 1 && h("button", { className: "more", title: "Everything else waiting for you, in order. Press n to skip to the next one", "aria-label": `${items.length - 1} more waiting`, "aria-expanded": String(queueOpen), onclick: () => { queueOpen = !queueOpen; next(route()); } }, `+${items.length - 1}`)),
    queueOpen && items.length > 1 ? h("div", { className: "queue" },
      box.to_review > box.review_limit && h("p", { className: "small dim" }, `${box.to_review} sessions are waiting for review. Clearing some first keeps this manageable.`),
      items.filter((_, j) => j !== i).map((it) => { const s = statusOf(it.kind, it.level); return h("a", { href: sessionUrl(it.event.session_id) }, h("span", { className: "tile small " + s.tone, title: s.label }, icon(s.icon)), h("span", { className: "grow" }, headline(it), about(it) && [" ", h("span", { className: "dim" }, about(it))]), h("span", { className: "dim small" }, `${name(it.event.project)} · ${ago(it.since)}`)); }),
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
  $("zoom").replaceChildren(button("plus", "Zoom in", () => canvas.zoomBy(1.25)), button("minus", "Zoom out", () => canvas.zoomBy(0.8)), button("fit", "Fit everything (0)", () => canvas.fit()),
    h("button", { className: "text-btn", title: showAll ? "Show only the last day and what still needs you" : "Add sessions from before the last day", "aria-pressed": String(showAll), onclick: () => { showAll = !showAll; draw(true).then(() => canvas.fit()); } }, showAll ? "Hide older" : "Show older"));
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
panel.setup({ refresh: () => panel.render(route(), true).then(() => { if (route().session) canvas.reveal(route().session); }), clear, archive });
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
  else return;
  e.preventDefault();
});

addEventListener("hashchange", () => { queueOpen = false; if (!$("toast").dataset.sticky) toast(""); draw(); });
setInterval(() => { if (!document.hidden && !route().session) draw(true); }, 60_000); // keeps "5 min" and the break ring honest
await reportEarlierLeave();
await draw();
listen();
