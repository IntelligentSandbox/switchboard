// Full pages shown over the map: Archive, Settings and "Is it helping?".
import { api, count, duration, fold, go, h, icon, name, open, route, since } from "./base.js";

const page = document.getElementById("page");
let context = {}; // { refresh, set, setNotify, allowed, toast }
export const setup = (c) => { context = c; };

/** Typing or selecting text on the page must not be undone by a redraw. */
const busy = () => (page.contains(document.activeElement) && document.activeElement.matches("input, textarea")) || (!getSelection().isCollapsed && page.contains(getSelection().anchorNode));

export const PAGES = { archive, settings, stats };
export async function render(which, box, refresh) {
  page.hidden = false;
  if (refresh && !page.dataset.stale && busy()) return;
  await PAGES[which](box, refresh);
}

// ---------- settings ----------

function settings(box) {
  const a = box.attention;
  // On in the settings but blocked in this browser would silently do nothing, so show it as off.
  const notify = (key) => a[key] && context.allowed();
  const row = (label, about, control) => h("div", { className: "row" }, h("div", {}, h("strong", {}, label), h("p", { className: "dim" }, about)), control);
  const toggle = (id, label, on, change) => h("button", { id, className: "switch", role: "switch", "aria-checked": String(!!on), "aria-label": label, onclick: change }, h("i", {}));
  const number = (id, label, value, min, max, key) => h("input", { id, type: "number", min, max, value, "aria-label": label, onchange: (e) => context.set({ [key]: Number(e.target.value) || value }) });
  page.dataset.view = "settings";
  page.replaceChildren(h("div", { className: "sheet" }, h("h1", {}, "Settings"),
    h("section", { className: "rows" }, h("h2", {}, "Notifications"),
      row("Critical approvals", "Tell me at once when an agent wants to do something that is hard to undo. Needs a Switchboard tab open in this browser.", toggle("notify-critical", "Critical approvals", notify("notify_critical"), () => context.setNotify("notify_critical", !notify("notify_critical")))),
      row("Breaks", "Tell me when a break starts and something is waiting.", toggle("notify-breaks", "Breaks", notify("notify_breaks"), () => context.setNotify("notify_breaks", !notify("notify_breaks"))))),
    h("section", { className: "rows" }, h("h2", {}, "Attention"),
      row("Minutes between breaks", "A break also starts when you finish the item you are on.", number("break-min", "Minutes between breaks", a.break_minutes, 1, 480, "break_minutes")),
      row("Reviews before a reminder", "When more finished sessions than this are waiting, the queue suggests clearing some first. It never blocks.", number("review-max", "Reviews before a reminder", box.review_limit, 1, 100, "review_limit")),
      row("Hide what is not in focus", "While you focus on a project, group or session, take everything else off the map. When this is off, the rest stays but is faded. Critical approvals always appear above the map.", toggle("focus-hides", "Hide what is not in focus", box.focus_hides, () => context.set({ focus_hides: !box.focus_hides })))),
    h("section", { className: "rows" }, h("h2", {}, "Archive"),
      row("Save all sessions", "From now on, keep a copy of what is said in every session in the Archive and update it after each turn. To save an earlier one, open its session and press the archive button.", toggle("archive-all", "Save all sessions", box.archive_all, () => context.set({ archive_all: !box.archive_all })))),
    h("p", { className: "dim small" }, "Everything Switchboard records stays on this machine, in ", h("code", {}, "~/.switchboard"), ".")));
}

// ---------- is it helping? ----------

async function stats() {
  const midnight = new Date().setHours(0, 0, 0, 0);
  const s = await api("/stats?today=" + midnight);
  if (route().parts[0] !== "stats") return;
  const known = s.recording_for_days == null ? 0 : Math.min(14, s.recording_for_days + 1);
  const days = Array.from({ length: 14 }, (_, i) => {
    const days_ago = 13 - i;
    const date = new Date(midnight);
    date.setDate(date.getDate() - days_ago);
    return { date, prompts: 0, project_switches: 0, ...s.days.find((d) => d.days_ago === days_ago), days_ago };
  });
  const shown = days.slice(14 - known);
  const switches = shown.reduce((n, d) => n + d.project_switches, 0);
  const prompts = shown.reduce((n, d) => n + d.prompts, 0);
  const max = Math.max(1, ...days.map((d) => d.project_switches));
  const long = (d) => (d.days_ago === 0 ? "Today" : d.date.toLocaleDateString([], { weekday: "long", month: "short", day: "numeric" }));
  const times = (n) => (n === 1 ? "1 switch" : `${n} switches`);
  const today = days.at(-1);
  const note = !known ? "Nothing recorded yet. This fills in once you use Claude Code with Switchboard running."
    : !prompts ? "No prompts in this period, so there is nothing to count."
    : !switches ? "No switches so far. Every prompt went to the project you were already in." : "";
  page.dataset.view = "stats";
  page.replaceChildren(h("div", { className: "sheet" }, h("h1", {}, "Is it helping?"), h("p", { className: "dim" }, "Switchboard is working if both of these go down over time."),
    h("div", { className: "figures" },
      h("div", {}, h("strong", {}, today.project_switches), h("span", {}, today.project_switches === 1 ? "project switch today" : "project switches today"), h("span", { className: "dim small" }, `across ${count(today.prompts, "prompt")}`)),
      h("div", {}, h("strong", {}, s.open_to_act.count ? duration(s.open_to_act.median_ms) : "—"), h("span", {}, "from opening a session here to acting on it"),
        h("span", { className: "dim small" }, s.open_to_act.count ? `median of ${count(s.open_to_act.count, "visit")} in the last 4 weeks` : "Appears after you open a session here and then answer it"))),
    h("section", { className: "chart" }, h("h2", {}, "Project switches per day"), h("p", { className: "dim small" }, "One switch is a prompt sent to a different project than your last one."),
      note && h("p", { className: "note" }, icon(switches || !prompts ? "clock" : "check"), note),
      h("div", { className: "columns" + (switches ? "" : " flat") },
        known < 14 && h("div", { className: "unknown", title: "Switchboard was not recording yet, so these days are unknown rather than zero", style: { "grid-column": `1 / span ${14 - known}` } }, h("span", {}, 14 - known > 2 ? "Not recording yet" : "")),
        shown.map((d) => h("div", { className: "day" + (d.project_switches ? "" : " zero"), tabIndex: 0, title: `${long(d)}\n${times(d.project_switches)}, ${count(d.prompts, "prompt")}`, "aria-label": `${long(d)}: ${times(d.project_switches)}, ${count(d.prompts, "prompt")}` },
          h("span", {}, d.project_switches), h("i", { style: { height: `${(d.project_switches / max) * 80}%` } })))),
      h("div", { className: "axis dim" }, days.map((d) => h("span", { className: d.days_ago ? "" : "today" }, d.days_ago ? d.date.toLocaleDateString([], { weekday: "short" }) : "Today", h("br"), d.date.getDate()))),
      known > 0 && fold("stats-table", "As a table", () => h("table", {}, h("tr", {}, ["Day", "Prompts", "Switches"].map((t) => h("th", {}, t))), [...shown].reverse().map((d) => h("tr", {}, h("td", {}, long(d)), h("td", {}, d.prompts), h("td", {}, d.project_switches))))))));
}

// ---------- archive ----------

let query = "";
let adding = false;
let editing = false; // the title of the open entry
let deleting = false;
let whole = 0; // the long entry shown in full
let drawn = ""; // what is on screen, to skip redraws that would change nothing
const LIMIT = 400;

const redraw = () => { drawn = ""; page.dataset.stale = "1"; return context.refresh(); };

async function archive(box, refresh) {
  const id = Number(route().parts[1]) || 0;
  const [list, entry] = await Promise.all([api("/archive?q=" + encodeURIComponent(query)), id ? api("/archive/" + id).catch(() => null) : null]);
  if (route().parts[0] !== "archive" || (Number(route().parts[1]) || 0) !== id) return;
  if (!refresh) [adding, editing, deleting] = [adding && !id, false, false];
  const state = JSON.stringify([list, entry?.updated, entry?.title, id, adding, editing, deleting, whole, box.archive_all, box.names]);
  if (refresh && state === drawn) return;
  const scroll = page.dataset.view === "archive" + id ? page.querySelector(".reader")?.scrollTop : 0;
  const shelf = page.querySelector(".entries")?.scrollTop;
  const searching = document.activeElement?.id === "archive-q";
  drawn = state;
  delete page.dataset.stale;
  page.dataset.view = "archive" + id;
  page.replaceChildren(h("div", { className: "archive" + (id || adding ? " reading" : "") },
    h("div", { className: "shelf" },
      h("div", { className: "shelf-head" }, h("h1", {}, "Archive"), h("button", { onclick: () => { adding = true; id ? go("#/archive") : redraw(); }, title: "Paste or write something worth keeping, such as notes or context for another agent" }, icon("plus"), "Add")),
      h("input", { id: "archive-q", type: "search", placeholder: "Search titles and text", "aria-label": "Search the archive", value: query, oninput: search }),
      h("div", { className: "entries" }, list.map((e) => h("a", { href: "#/archive/" + e.id, "aria-current": e.id === id ? "page" : null }, h("span", { className: "tile small calm", title: e.session_id ? "A session" : "Added by you" }, icon(e.session_id ? "agents" : "note")),
        h("div", {}, h("strong", {}, e.title), h("div", { className: "dim small" }, [e.project && name("project:" + e.project), e.session_id && count(e.messages, "message"), since(e.updated)].filter(Boolean).join(" · "))))),
        !list.length && query && h("p", { className: "dim" }, "Nothing matches."))),
    h("article", { className: "reader" }, adding ? form() : entry ? reader(entry) : id ? h("p", { className: "dim" }, "This entry is gone.") : intro(list.length || query, box.archive_all))));
  if (scroll) page.querySelector(".reader").scrollTop = scroll;
  if (shelf) page.querySelector(".entries").scrollTop = shelf;
  if (searching) { const q = document.getElementById("archive-q"); q.focus(); q.setSelectionRange(query.length, query.length); }
  page.querySelector("[data-focus]")?.focus();
}
let typing;
function search(e) {
  query = e.target.value;
  clearTimeout(typing);
  typing = setTimeout(redraw, 200);
}

const intro = (some, all) => h("div", { className: "empty" }, h("span", { className: "tile calm big" }, icon("archive")), h("h2", {}, some ? "Pick something to read" : "Nothing saved yet"),
  !some && h("p", { className: "dim" }, "Agents delete what was said in old sessions. Copies here stay until you delete them."),
  !some && h("ul", {}, h("li", {}, icon("archive"), h("span", {}, "Open a session and press the archive button to save what was said.")), h("li", {}, icon("plus"), h("span", {}, "Press Add to keep notes or context of your own.")),
    h("li", {}, icon("gear"), h("span", {}, all ? "Saving all sessions is on, so new ones appear after their next turn." : ["Or save every session automatically in ", h("a", { href: "#/settings" }, "Settings"), "."]))));

function form() {
  const save = async (e) => {
    e.preventDefault();
    const [title, text] = ["archive-title", "archive-text"].map((i) => document.getElementById(i).value);
    try {
      const { id } = await api("/archive", { title, text });
      adding = false;
      drawn = "";
      go("#/archive/" + id);
    } catch (err) { context.toast(err.message); }
  };
  return h("form", { onsubmit: save }, h("h1", {}, "Add to the Archive"),
    h("label", {}, "Title", h("input", { id: "archive-title", maxLength: 120, placeholder: "Optional: the first line is used if empty", "data-focus": true })),
    h("label", {}, "Text", h("textarea", { id: "archive-text", rows: 14, placeholder: "Notes, decisions, something from another tool…" })),
    h("div", { className: "row-actions" }, h("button", { className: "primary", type: "submit" }, "Save"), h("button", { type: "button", onclick: () => { adding = false; redraw(); } }, "Cancel"), h("span", { className: "dim small" }, "Known secret formats are removed before saving.")));
}

const WHO = { user: "You", agent: "Agent", tool: "Action", summary: "Compaction summary", note: "Note" };

/** A plain Markdown copy, for pasting into another agent. */
const markdown = (e) => `# ${e.title}\n\n` + e.body.map((m) => (m.role === "note" ? m.text : m.role === "tool" ? `- ${m.text}` : `**${WHO[m.role]}:**\n\n${m.text}`)).join("\n\n") + "\n";

function reader(e) {
  const at = "/archive/" + e.id;
  const act = (work) => async () => { try { await work(); } catch (err) { context.toast(err.message); } };
  const rename = async (ev) => {
    if (!editing) return;
    editing = false;
    const title = ev.target.value.trim();
    if (title && title !== e.title) await api(at, { title }).catch((err) => context.toast(err.message));
    redraw();
  };
  const download = () => {
    const a = h("a", { href: URL.createObjectURL(new Blob([markdown(e)], { type: "text/markdown" })), download: e.title.replace(/[^\p{L}\p{N}]+/gu, "-").replace(/^-|-$/g, "").slice(0, 60) + ".md" });
    a.click();
    setTimeout(() => URL.revokeObjectURL(a.href), 1000);
  };
  const button = (ico, label, hint, onclick) => h("button", { title: hint, onclick }, icon(ico), label);
  const rows = whole === e.id ? e.body : e.body.slice(0, LIMIT);
  return [
    h("a", { className: "back", href: "#/archive" }, "All saved items"),
    editing ? h("input", { id: "entry-title", className: "retitle", value: e.title, maxLength: 120, "aria-label": "Title", "data-focus": true, onblur: rename, onkeydown: (ev) => { if (ev.key === "Enter") ev.target.blur(); else if (ev.key === "Escape") { editing = false; redraw(); } } })
      : h("h1", {}, e.title, " ", h("button", { className: "icon-btn", title: "Rename", "aria-label": "Rename", onclick: () => { editing = true; redraw(); } }, icon("pencil"))),
    h("p", { className: "dim small" }, [e.project && name("project:" + e.project), `saved ${since(e.saved)}`, e.updated !== e.saved && `updated ${since(e.updated)}`].filter(Boolean).join(" · "), e.session_id && [" · ", h("a", { href: `#/s/${encodeURIComponent(e.session_id)}` }, "Open the session")]),
    deleting ? h("div", { className: "confirm" }, h("span", {}, "Delete this copy? ", h("span", { className: "dim" }, e.session_id ? "The session's timeline is not affected." : "This cannot be undone.")), h("button", { className: "danger", onclick: act(async () => { await api(at, undefined, "DELETE"); deleting = false; drawn = ""; go("#/archive"); }) }, "Delete"), h("button", { onclick: () => { deleting = false; redraw(); } }, "Keep"))
      : h("div", { className: "row-actions" }, button("copy", "Copy", "Copy as Markdown, for example to paste into another agent", act(async () => { await navigator.clipboard.writeText(markdown(e)); context.toast("Copied as Markdown."); })), button("download", "Download", "Save as a Markdown file", download),
          e.session_id && button("refresh", "Update", "Save the session again, with anything said since", act(async () => { await api("/archive", { session_id: e.session_id }); context.toast("Updated."); redraw(); })), button("trash", "Delete", "Remove this copy from the Archive", () => { deleting = true; redraw(); })),
    h("div", { className: "talk" }, talk(e, rows)),
    rows.length < e.body.length && h("button", { onclick: () => { whole = e.id; redraw(); } }, `Show ${e.body.length - rows.length} more`),
  ];
}

/** Words as bubbles. Runs of actions fold into one line. */
function talk(e, rows) {
  const out = [];
  for (let i = 0; i < rows.length; i++) {
    const m = rows[i];
    if (m.role === "tool") {
      const from = i;
      while (rows[i + 1]?.role === "tool") i++;
      const run = rows.slice(from, i + 1);
      out.push(fold(`a${e.id}-${from}`, count(run.length, "action"), () => h("ul", { className: "lines" }, run.map((t) => h("li", { title: t.text.length > 90 ? t.text : "" }, h("code", {}, t.text))))));
    } else if (m.role === "summary") out.push(fold(`a${e.id}-${i}`, "The session was compacted here. Read the summary", () => h("pre", {}, m.text)));
    else out.push(h("div", { className: "msg " + m.role }, m.role !== "note" && rows[i - 1]?.role !== m.role && h("div", { className: "who" }, WHO[m.role]), h("p", { className: "quote" }, m.text)));
  }
  return out;
}
