// Dragging sessions and groups, on the map or in the sidebar: what a drop would do, and how that looks.
import { UNSORTED, h, keysOf, kindOf, name } from "./base.js";

const spots = new Map(); // anything -> the project and group it is in
export function setSpots(nodes, projects) {
  spots.clear();
  spots.set(UNSORTED, { project: UNSORTED, group: null }); // even while it is empty
  for (const project of projects) spots.set(project, { project, group: null });
  for (const { session, group, project } of nodes.map(keysOf)) {
    spots.set(session, { project, group });
    if (group) spots.set(group, { project, group });
    spots.set(project, { project, group: null });
  }
}

/** What dropping `key` here would do. Null if nothing. `free` means that it lands on the empty map, where the pointer is. */
export function aim(key, e) {
  const hit = document.elementFromPoint(e.clientX, e.clientY);
  const onMap = hit?.closest("#canvas");
  if (!onMap && !hit?.closest("#side")) return null;
  const over = hit.closest("[data-key]")?.dataset.key;
  const me = spots.get(key);
  if (!over && !(onMap && me)) return null;
  if (!over) {
    if (kindOf(key) === "group") return { to: "new", text: "Start a new project", free: true }; // a group is always in a project
    return me.project === UNSORTED ? { to: "here", text: "Put it here", free: true } : { to: UNSORTED, text: `Take out of ${name(me.project)}`, free: true };
  }
  const there = spots.get(over);
  if (!me || !there || over === key) return null;
  const project = there.project === me.project ? null : { to: there.project, text: `Move to ${name(there.project)}` };
  if (kindOf(key) === "group") return there.project === UNSORTED ? null : project;
  if (there.group) return there.group === me.group ? null : { to: there.group, text: `Add to ${name(there.group)}` };
  if (there.project === UNSORTED && project && !onMap) return project;
  if (kindOf(over) === "session") return { to: over, text: there.project === UNSORTED ? "Group these two in a new project" : "Group these two" };
  return project || (me.group && { to: me.project, text: `Take out of ${name(me.group)}` });
}

const hint = h("div", { className: "drop-hint", hidden: true });
document.body.append(hint);

/** Marks the target and says what will happen. `otherwise` is shown while there is no target. */
export function show(target, e, otherwise = "") {
  for (const el of document.querySelectorAll("[data-key]")) el.classList.toggle("drop", el.dataset.key === target?.to);
  hint.textContent = target?.text || otherwise;
  hint.hidden = !hint.textContent;
  hint.classList.toggle("idle", !target);
  hint.style.left = Math.min(e.clientX + 16, innerWidth - hint.offsetWidth - 8) + "px";
  hint.style.top = Math.min(e.clientY + 18, innerHeight - hint.offsetHeight - 8) + "px";
}
export function hide() {
  hint.hidden = true;
  for (const el of document.querySelectorAll(".drop")) el.classList.remove("drop");
}

/** Lets the rows of a list be dragged. On the map the thing itself moves; here a label follows the pointer. */
export function dragRows(root, { drop, text }) {
  let grip = null;
  let moved = false;
  const stop = (use) => {
    const g = grip;
    grip = null;
    if (!g?.live) return;
    hide();
    g.row.classList.remove("lifted");
    document.body.classList.remove("carrying-row");
    setTimeout(() => { moved = false; });
    if (use && g.target) drop(g.key, g.target, g.at);
  };
  root.addEventListener("pointerdown", (e) => {
    const row = e.target.closest("[data-key]");
    if (e.button || !row || !["session", "group"].includes(kindOf(row.dataset.key)) || e.target.closest("input, .side-tools, .twist")) return;
    grip = { row, key: row.dataset.key, x: e.clientX, y: e.clientY, live: false };
  });
  addEventListener("pointermove", (e) => {
    if (!grip || (!grip.live && Math.hypot(e.clientX - grip.x, e.clientY - grip.y) < 5)) return;
    if (!grip.live) {
      grip.live = moved = true;
      grip.row.classList.add("lifted");
      document.body.classList.add("carrying-row");
    }
    const list = grip.row.closest(".projects");
    const box = list.getBoundingClientRect();
    if (e.clientX < box.right) list.scrollTop += e.clientY < box.top + 24 ? -10 : e.clientY > box.bottom - 24 ? 10 : 0;
    grip.at = e;
    grip.target = aim(grip.key, e);
    show(grip.target, e, text(grip.key));
  });
  addEventListener("pointerup", () => stop(true));
  addEventListener("pointercancel", () => stop(false));
  addEventListener("blur", () => stop(false));
  addEventListener("keydown", (e) => { if (e.key === "Escape" && grip?.live) { e.stopImmediatePropagation(); stop(false); } }, true);
  root.addEventListener("click", (e) => { if (moved) { e.preventDefault(); e.stopPropagation(); } }, true); // the end of a drag is not a click
}
