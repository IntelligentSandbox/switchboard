// Full pages shown over the map: Archive, Trash, Rules, Settings and "Is it helping?".
import { ago, api, count, duration, fold, go, h, icon, kindOf, label, name, open, placeUrl, route, sessionUrl, since } from "./base.js";
import { formatting, words } from "./markdown.js";

const page = document.getElementById("page");
let context = {}; // what app.js offers, such as refresh and set
export const setup = (c) => { context = c; };

/** Typing or selecting text on the page must not be undone by a redraw. */
const busy = () => (page.contains(document.activeElement) && document.activeElement.matches("input, textarea, select")) || (!getSelection().isCollapsed && page.contains(getSelection().anchorNode));

export const PAGES = { archive, trash, rules, settings, stats };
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
    h("section", { className: "rows" }, h("h2", {}, "Appearance"),
      row("Theme", "System follows your computer's setting. Remembered in this browser.", h("div", { className: "seg", role: "group", "aria-label": "Theme" }, ["", "light", "dark"].map((t) => h("button", { "aria-pressed": String(t === (localStorage.getItem("theme") || "")), onclick: () => { t ? localStorage.setItem("theme", t) : localStorage.removeItem("theme"); window.applyTheme(); settings(box); } }, { "": "System", light: "Light", dark: "Dark" }[t])))),
      row("Format messages", "Show headings, lists, tables and code in messages the way they are meant to look. When this is off, you see them exactly as they were written. Remembered in this browser.", toggle("format-messages", "Format messages", formatting(), () => { localStorage.setItem("markdown", formatting() ? "off" : "on"); settings(box); }))),
    h("section", { className: "rows" }, h("h2", {}, "Notifications"),
      row("Critical approvals", "Tell me at once when an agent wants to do something that is hard to undo, even while everything is muted. Needs a Switchboard tab open in this browser.", toggle("notify-critical", "Critical approvals", notify("notify_critical"), () => context.setNotify("notify_critical", !notify("notify_critical")))),
      row("Breaks", "Tell me when a break starts and something is waiting.", toggle("notify-breaks", "Breaks", notify("notify_breaks"), () => context.setNotify("notify_breaks", !notify("notify_breaks"))))),
    h("section", { className: "rows" }, h("h2", {}, "Attention"),
      row("Minutes between breaks", "A break also starts when you finish the item you are on.", number("break-min", "Minutes between breaks", a.break_minutes, 1, 480, "break_minutes")),
      row("Reviews before a reminder", "When more finished sessions than this are waiting, the queue suggests clearing some first. It never blocks.", number("review-max", "Reviews before a reminder", box.review_limit, 1, 100, "review_limit")),
      row("Hide what is not in focus", "While you focus on a project, group or session, take everything else off the map. When this is off, the rest stays but is faded. Critical approvals always appear above the map.", toggle("focus-hides", "Hide what is not in focus", box.focus_hides, () => context.set({ focus_hides: !box.focus_hides })))),
    h("section", { className: "rows" }, h("h2", {}, "Projects"),
      row("Make projects for new folders", "When a session starts in a folder that no project has yet, make a project for it. When this is off, the session goes to Unsorted. In a folder that a project already has, it always joins that project.", toggle("auto-projects", "Make projects for new folders", box.auto_projects, () => context.set({ auto_projects: !box.auto_projects })))),
    h("section", { className: "rows" }, h("h2", {}, "Archive"),
      row("Save all sessions", "From now on, keep a copy of what is said in every session in the Archive and update it after each turn. To save an earlier one, open its session and press the archive button.", toggle("archive-all", "Save all sessions", box.archive_all, () => context.set({ archive_all: !box.archive_all })))),
    h("section", { className: "rows" }, h("h2", {}, "Trash"),
      row("Ask before deleting", "When this is off, projects, groups and sessions go straight to the Trash. Either way you can undo it, or restore them for 30 days.", toggle("confirm-delete", "Ask before deleting", box.confirm_delete, () => context.set({ confirm_delete: !box.confirm_delete })))),
    h("p", { className: "dim small" }, "Everything Switchboard records stays on this machine, in ", h("code", {}, "~/.switchboard"), ".")));
}

// ---------- trash ----------

async function trash() {
  const list = await api("/trash");
  if (route().parts[0] !== "trash") return;
  const title = (s) => label(s, 110);
  const entry = (e) => {
    const kind = kindOf(e.key);
    const one = kind === "session" ? e.sessions[0] : null;
    const left = Math.max(1, Math.ceil((e.until - Date.now()) / 86_400_000));
    const restore = async () => {
      try {
        await api(`/trash/${e.id}/restore`, {});
        await context.redraw();
        context.toast(["Restored. ", h("a", { href: one ? sessionUrl(one.session_id) : placeUrl(e.key) }, "Show it")]);
      } catch (err) { context.toast(err.message); }
    };
    return h("li", {}, h("span", { className: "tile calm" }, icon({ project: "grid", group: "layers", session: "agents" }[kind])),
      h("div", { className: "grow" }, h("strong", { title: one?.cwd && `Started in ${one.cwd}` }, one ? title(one) : name(e.key)),
        h("div", { className: "dim small" }, [kind[0].toUpperCase() + kind.slice(1), !one && (e.sessions.length ? count(e.sessions.length, "session") : "empty"), e.auto ? `moved here ${since(e.deleted)} for being inactive` : `deleted ${since(e.deleted)}`, `erased in ${count(left, "day")}`].filter(Boolean).join(" · ")),
        !one && e.sessions.length > 0 && fold("trash" + e.id, h("span", { className: "small" }, "What is in it"), () => h("ul", { className: "lines" }, e.sessions.map((s) => h("li", { title: s.cwd && `Started in ${s.cwd}` }, h("a", { href: sessionUrl(s.session_id) }, title(s))))))),
      h("button", { className: "with-icon", "aria-label": `Restore ${one ? title(one) : name(e.key)}`, onclick: restore }, icon("undo"), "Restore"));
  };
  page.dataset.view = "trash";
  page.replaceChildren(h("div", { className: "sheet" }, h("h1", {}, "Trash"),
    h("p", { className: "dim" }, "What you delete stays here for 30 days. Sessions without any activity for 14 days move here too, and come back if they become active again. After 30 days here, everything Switchboard recorded about them is erased. Copies in the Archive and your agent's own sessions are kept."),
    list.length ? h("ul", { className: "trash" }, list.map(entry)) : h("div", { className: "empty" }, h("span", { className: "tile calm big" }, icon("trash")), h("h2", {}, "The Trash is empty"))));
}

// ---------- rules ----------

// What each condition of a rule means. The names are those of rules/default.toml.
const WHEN = {
  category: "Kind of action", program: "Program", args: "Followed by", flags: "With any of", arg_regex: "An argument matches", from: "Fed by the output of", wrapper: "Run through",
  any_path: "Reads or writes a file matching", write_path: "Writes or deletes a file matching", outside: "Writes or deletes", added: "Adds text matching",
};
const LEVEL_NAMES = { critical: "Critical", high: "High", normal: "Ordinary", quiet: "Read-only", off: "Off" };
let draft = null; // the rule being written, kept across redraws
let naming = null; // the name of a ruleset being written: { add, name }
let trying = ""; // the command being tried out
let tries = 0;

async function rules() {
  const { rules: all, file, sets, using, touched } = await api("/rules");
  const { parts, query } = route();
  if (parts[0] !== "rules") return;
  const active = document.activeElement?.id;
  const top = page.dataset.view === "rules" ? page.scrollTop : 0;
  const asked = query.get("rule");
  const change = async (path, body, method) => {
    try { const reply = await api(path, body, method); await rules(); return reply; } catch (e) { context.toast(e.message); return null; }
  };
  /** The same, then offers to take it back. */
  const undoable = async (text, ...what) => {
    const reply = await change(...what);
    if (reply) context.toast([text, h("button", { className: "undo", onclick: () => { context.toast(""); change("/rulesets", { do: "undo", before: reply.before }); } }, "Undo")]);
  };

  const pick = (r) => h("select", { id: "level-" + r.id, className: "level " + (r.level || "off"), "aria-label": `Level of “${r.why}”`, onchange: (e) => change(`/rules/${encodeURIComponent(r.id)}/level`, { level: e.target.value === r.standard ? "standard" : e.target.value }) },
    [...new Set(["critical", "high", r.standard, "off"])].map((l) => h("option", { value: l, selected: l === (r.level || "off") }, LEVEL_NAMES[l])));
  const values = (k, v) => (k === "outside" ? "outside the project's folder" : [v].flat().map((x, i) => [i > 0 && " ", h("code", {}, x)]));
  const row = (r) => h("li", { id: "rule-" + r.id, className: r.id === asked ? "asked" : "" },
    h("div", { className: "grow" }, h("strong", { className: r.level ? "" : "dim" }, r.why),
      r.own ? h("p", { className: "small dim" }, r.own.command ? "Runs " : r.own.reads ? "Reads, changes or deletes " : "Changes or deletes ", h("code", {}, r.own.command || r.own.file))
        : fold("rule-" + r.id, h("span", { className: "small" }, "When it applies"), () => h("dl", {}, Object.entries(r.when).map(([k, v]) => [h("dt", {}, WHEN[k] || k), h("dd", {}, values(k, v))])), r.id === asked)),
    !r.own && (r.level || "off") !== r.standard && h("button", { className: "link small", title: `Back to ${LEVEL_NAMES[r.standard]}`, onclick: () => change(`/rules/${encodeURIComponent(r.id)}/level`, { level: "standard" }) }, "Reset"),
    r.own && h("button", { className: "icon-btn", title: "Edit this rule", "aria-label": `Edit “${r.why}”`, onclick: () => { draft = { ...r.own, kind: r.own.file ? "file" : "command", what: r.own.command || r.own.file }; rules().then(() => document.getElementById("rule-what")?.focus()); } }, icon("pencil")),
    h("button", { className: "icon-btn", title: r.own ? "Delete this rule" : "Delete this rule from the ruleset. “Reload” brings it back", "aria-label": `Delete “${r.why}”`, onclick: () => undoable("Rule deleted. ", `/rules/${encodeURIComponent(r.id)}`, {}, "DELETE") }, icon("trash")),
    pick(r));

  const form = () => {
    const d = draft;
    const files = d.kind === "file";
    const kind = (k, text) => h("button", { type: "button", "aria-pressed": String(d.kind === k), onclick: () => { d.kind = k; rules(); } }, text);
    const submit = async (e) => {
      e.preventDefault();
      draft = null;
      if (!(await change("/rules", { id: d.id, why: d.why, level: d.level, reads: files && d.reads, [d.kind]: d.what }))) { draft = d; rules(); }
    };
    return h("form", { className: "rule-form", onsubmit: submit },
      h("div", { className: "seg", role: "group", "aria-label": "What the rule is about" }, kind("command", "A command"), kind("file", "Files")),
      h("label", {}, files ? "File or folder" : "Command", h("input", { id: "rule-what", required: true, maxLength: 300, spellcheck: false, autocomplete: "off", placeholder: files ? "*.sql or migrations/" : "docker system prune", value: d.what, oninput: (e) => { d.what = e.target.value; } }),
        h("small", { className: "dim" }, files ? "* stands for any name. End with / for a folder and everything in it. Matches anywhere, unless it starts with / or ~/." : "Matches this and anything after it. If you add flags, any one of them is enough.")),
      files && h("label", { className: "check" }, h("input", { id: "rule-reads", type: "checkbox", checked: d.reads, onchange: (e) => { d.reads = e.target.checked; } }), "Also when it only reads them"),
      h("label", {}, "Reason, shown to you with the request", h("input", { id: "rule-why", maxLength: 120, autocomplete: "off", placeholder: "Optional", value: d.why, oninput: (e) => { d.why = e.target.value; } })),
      h("label", {}, "Level", h("select", { id: "rule-level", onchange: (e) => { d.level = e.target.value; } }, ["critical", "high"].map((l) => h("option", { value: l, selected: l === d.level }, LEVEL_NAMES[l])))),
      h("div", { className: "row-actions" }, h("button", { className: "primary", type: "submit" }, d.id ? "Save" : "Add rule"), h("button", { type: "button", onclick: () => { draft = null; rules(); } }, "Cancel")));
  };

  const result = h("div", { id: "try-result", role: "status" });
  const attempt = async () => {
    const mine = ++tries;
    const risk = trying.trim() && (await api("/rules/try", { command: trying }).catch(() => null));
    if (mine !== tries) return;
    result.replaceChildren(...(risk ? [h("strong", { className: risk.level }, LEVEL_NAMES[risk.level]), " ", h("span", { className: "dim" }, risk.rules.length ? risk.rules.map((r) => r.why).join(" · ") : "No rule matched. That does not mean it is safe.")] : []));
  };
  const own = all.filter((r) => r.own);
  const given = all.filter((r) => !r.own);
  const section = (level, about) => { const some = given.filter((r) => (level === "critical") === (r.standard === "critical")); return some.length > 0 && [h("h3", {}, about), h("ul", { className: "rules" }, some.map(row))]; };
  const from = file ? "your rules.toml" : "the built-in rules";
  const chooser = () => {
    const name = (add) => () => { naming = { add, name: add ? "" : using }; rules().then(() => document.getElementById("ruleset-name")?.select()); };
    const tool = (ico, hint, onclick) => h("button", { className: "icon-btn", title: hint, "aria-label": hint, onclick }, icon(ico));
    if (!naming) return h("div", { className: "ruleset" },
      h("select", { id: "ruleset", "aria-label": "Ruleset in use", onchange: (e) => change("/rulesets", { do: "use", name: e.target.value }) }, sets.map((s) => h("option", { value: s, selected: s === using }, s))),
      tool("pencil", "Rename this ruleset", name(false)), sets.length > 1 && tool("trash", "Delete this ruleset", () => undoable(`Deleted “${using}”. `, "/rulesets", { do: "delete" })),
      h("button", { id: "add-ruleset", className: "with-icon", title: `Starts as a copy of “${using}”`, onclick: name(true) }, icon("plus"), "New ruleset"));
    const submit = async (e) => {
      e.preventDefault();
      const n = naming;
      naming = null;
      if (!(await change("/rulesets", { do: n.add ? "add" : "rename", name: n.name }))) { naming = n; rules(); }
    };
    return h("form", { className: "ruleset", onsubmit: submit }, h("input", { id: "ruleset-name", required: true, maxLength: 60, autocomplete: "off", placeholder: "Name", "aria-label": "Name of the ruleset", value: naming.name, oninput: (e) => { naming.name = e.target.value; } }),
      h("button", { className: "primary", type: "submit" }, naming.add ? "Create" : "Save"), h("button", { type: "button", onclick: () => { naming = null; rules(); } }, "Cancel"));
  };
  const missing = asked && !all.some((r) => r.id === asked);
  page.dataset.view = "rules";
  page.replaceChildren(h("div", { className: "sheet" }, h("h1", {}, "Rules"),
    h("p", { className: "dim" }, "Rules decide what gets flagged. ", h("strong", {}, "Critical"), " requests come first and may notify you; ", h("strong", {}, "High"), " ones are only marked. Rules never stop an agent."),
    h("p", { className: "note" }, icon("refresh"), "Changes apply at once: to every running session's next action, and to requests waiting for you now. What already happened keeps its level."),
    missing && h("p", { className: "note" }, icon("shield"), asked === "unparseable-shell" ? "This flag is not a rule you can change. A command that Switchboard cannot read is always High." : `The rule ${asked} is not in this ruleset. It was deleted, or belongs to another one.`),
    h("section", {}, h("h2", {}, "Ruleset"), chooser(), h("p", { className: "small dim" }, naming?.add ? `Starts as a copy of “${using}”.` : "One ruleset is in use at a time, for all sessions. What you change below is saved in it.")),
    h("section", {}, h("h2", {}, "Try a command"), h("input", { id: "try", maxLength: 2000, spellcheck: false, autocomplete: "off", placeholder: "git push --force", "aria-label": "Command to try. It is not run", value: trying, oninput: (e) => { trying = e.target.value; attempt(); } }),
      h("p", { className: "small dim" }, "This only checks it against the rules. Nothing is run."), result),
    h("section", {}, h("h2", {}, "Your rules"), own.length > 0 && h("ul", { className: "rules" }, own.map(row)),
      draft ? form() : h("div", { className: "row-actions" }, h("button", { id: "add-rule", className: "with-icon", onclick: () => { draft = { id: "", kind: "command", what: "", why: "", level: "critical", reads: false }; rules().then(() => document.getElementById("rule-what")?.focus()); } }, icon("plus"), "Add a rule"))),
    h("section", {}, h("div", { className: "ruleset" }, h("h2", { className: "grow" }, file ? "From your rules.toml" : "Built-in rules"),
      touched && h("button", { id: "reload-rules", className: "with-icon", title: `Brings back everything from ${from} at its original level. Your own rules stay`, onclick: () => undoable("Rules reloaded. ", "/rulesets", { do: "reload" }) }, icon("undo"), "Reload"),
      given.length > 0 && h("button", { id: "clear-rules", className: "with-icon", title: "Leaves only your own rules in this ruleset", onclick: () => undoable("Rules deleted. ", "/rulesets", { do: "clear" }) }, icon("trash"), "Delete all")),
      given.length ? [section("critical", "Critical"), section("high", file ? "Other levels" : "High")] : h("p", { className: "dim" }, "None in this ruleset, so only your own rules flag anything. The one exception: a command that Switchboard cannot read is always High."))));
  page.scrollTop = top;
  if (active) document.getElementById(active)?.focus({ preventScroll: true });
  attempt();
  if (asked && page.dataset.asked !== asked) document.getElementById("rule-" + asked)?.scrollIntoView({ block: "center" });
  page.dataset.asked = asked || "";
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
  const note = !known ? "Nothing recorded yet. This fills in once you use an agent with Switchboard running."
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
  const state = JSON.stringify([list, entry && { ...entry, body: 0 }, id, adding, editing, deleting, whole, box.archive_all, box.names]);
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
  const live = e.session_id && !e.deleted;
  const actions = e.body.filter((m) => m.role === "tool").length;
  const rows = whole === e.id ? e.body : e.body.slice(0, LIMIT);
  return [
    h("a", { className: "back", href: "#/archive" }, "All saved items"),
    editing ? h("input", { id: "entry-title", className: "retitle", value: e.title, maxLength: 120, "aria-label": "Title", "data-focus": true, onblur: rename, onkeydown: (ev) => { if (ev.key === "Enter") ev.target.blur(); else if (ev.key === "Escape") { editing = false; redraw(); } } })
      : h("h1", {}, e.title, " ", h("button", { className: "icon-btn", title: "Rename", "aria-label": "Rename", onclick: () => { editing = true; redraw(); } }, icon("pencil"))),
    h("p", { className: "dim small" }, [e.project && name("project:" + e.project), `saved ${since(e.saved)}`, e.updated !== e.saved && `updated ${since(e.updated)}`].filter(Boolean).join(" · "), e.session_id && [" · ", e.deleted === "erased" ? "the session itself was deleted" : e.deleted ? ["the session is in the ", h("a", { href: "#/trash" }, "Trash")] : h("a", { href: sessionUrl(e.session_id) }, "Open the session")]),
    e.session_id && h("p", { className: "small resume" }, icon("terminal"), e.resume
      ? [h("span", {}, "Your agent still has this session."), h("button", { className: "link", title: e.resume, onclick: act(async () => { await navigator.clipboard.writeText(e.resume); context.toast("Copied. Paste it into a terminal."); }) }, "Copy the command to resume it")]
      : h("span", { className: "dim" }, "Your agent no longer has this session, so you can read it here but not resume it.")),
    deleting ? h("div", { className: "confirm" }, h("span", {}, "Delete this copy? ", h("span", { className: "dim" }, e.session_id ? "The session's timeline is not affected." : "This cannot be undone.")), h("button", { className: "danger", onclick: act(async () => { await api(at, undefined, "DELETE"); deleting = false; drawn = ""; go("#/archive"); }) }, "Delete"), h("button", { onclick: () => { deleting = false; redraw(); } }, "Keep"))
      : h("div", { className: "row-actions" }, button("copy", "Copy", "Copy as Markdown, for example to paste into another agent", act(async () => { await navigator.clipboard.writeText(markdown(e)); context.toast("Copied as Markdown."); })), button("download", "Download", "Save as a Markdown file", download),
          live && (e.on_canvas
            ? button("hide", "Hide from canvas", "Take this session off the canvas and out of the sidebar. It comes back when something new happens in it, and “Show all” still lists it", act(async () => { await api(at + "/canvas", { show: false }); context.toast("Hidden from the canvas."); redraw(); }))
            : button("eye", "Unhide from canvas", "Put this session back on the canvas and in the sidebar. It stays until you hide it, or until it goes to the Trash after 14 days without activity", act(async () => { await api(at + "/canvas", { show: true }); context.toast("Back on the canvas."); redraw(); }))),
          live && button("refresh", "Update", "Save the session again, with anything said since", act(async () => { await api("/archive", { session_id: e.session_id }); context.toast("Updated."); redraw(); })), button("trash", "Delete", "Remove this copy from the Archive", () => { deleting = true; redraw(); })),
    h("section", { className: "convo", "aria-labelledby": "convo-head" },
      h("header", {}, h("h2", { id: "convo-head" }, e.session_id ? "Conversation" : "Your note"), e.session_id && h("span", { className: "dim small" }, [count(e.messages, "message"), actions > 0 && count(actions, "action")].filter(Boolean).join(" · "))),
      h("div", { className: "talk" }, talk(e, rows)),
      rows.length < e.body.length && h("button", { onclick: () => { whole = e.id; redraw(); } }, `Show ${e.body.length - rows.length} more`)),
  ];
}

/** Words as bubbles: yours on the right, the agent's on the left. Runs of actions fold into one line. */
function talk(e, rows) {
  const out = [];
  for (let i = 0; i < rows.length; i++) {
    const m = rows[i];
    if (m.role === "tool") {
      const from = i;
      while (rows[i + 1]?.role === "tool") i++;
      const run = rows.slice(from, i + 1);
      out.push(fold(`a${e.id}-${from}`, count(run.length, "action"), () => h("ul", { className: "lines" }, run.map((t) => h("li", { title: t.text.length > 90 ? t.text : "" }, h("code", {}, t.text))))));
    } else if (m.role === "summary") out.push(fold(`a${e.id}-${i}`, "The session was compacted here. Read the summary", () => (formatting() ? h("div", { className: "words" }, words(m.text)) : h("pre", {}, m.text))));
    else out.push(h("div", { className: "msg " + m.role }, m.role !== "note" && rows[i - 1]?.role !== m.role && h("div", { className: "who" }, icon(m.role === "user" ? "user" : "agents"), WHO[m.role]), h("div", { className: "quote" }, words(m.text))));
  }
  return out;
}
