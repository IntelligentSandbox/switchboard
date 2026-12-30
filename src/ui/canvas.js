// The map: a frame per project, a card per session, and its subagents wired underneath.
// Everything has a fixed place, so a card can change state without moving.
import { ago, brief, folder, h, icon, name, sessionUrl, statusOf } from "./base.js";

const W = 264, H = 124, GAP = 20, PAD = 20, HEAD = 48, SUB_H = 38, SUB_GAP = 8, SUB_IN = 34, FRAME_GAP = 36, MAX_SUBS = 5;

const root = document.getElementById("canvas");
const world = h("div", { className: "world" });
root.append(world);
let view = { x: 0, y: 0, k: 1 };
let bounds = { w: 0, h: 0 };
let frames = new Map(); // project -> rectangle
let places = new Map(); // session -> rectangle
let touched = false; // the user has moved the map, so leave it where it is

function apply(smooth) {
  world.classList.toggle("smooth", !!smooth);
  world.style.transform = `translate(${view.x}px, ${view.y}px) scale(${view.k})`;
  root.style.setProperty("--k", view.k);
  root.style.backgroundPosition = `${view.x}px ${view.y}px`;
  root.style.backgroundSize = `${24 * view.k}px ${24 * view.k}px`;
}

function wires(session, x, y) {
  // An elbow from the parent's left edge to each child.
  return session.lines.map(([fromY, toX, toY]) => `M${x + 18} ${y + fromY} V${y + toY - 8} q0 8 8 8 H${x + toX}`).join(" ");
}

/** Subagents in parent-first order with their depth. */
function tree(agents) {
  const out = [];
  const known = new Set(agents.map((a) => a.agent_id));
  const add = (parent, depth) => agents.filter((a) => (known.has(a.parent) ? a.parent : null) === parent).forEach((a) => { out.push({ ...a, depth }); if (depth < 3) add(a.agent_id, depth + 1); });
  add(null, 0);
  return out;
}

function measure(s) {
  const all = tree(s.agents);
  const subs = all.slice(0, MAX_SUBS);
  const rows = subs.length + (all.length > subs.length ? 1 : 0);
  const at = (i) => H + 12 + i * (SUB_H + SUB_GAP);
  const lines = subs.map((a, i) => [H, SUB_IN + a.depth * 14, at(i) + SUB_H / 2]);
  return { s, subs, hidden: all.length - subs.length, at, lines, height: H + (rows ? 12 + rows * (SUB_H + SUB_GAP) - SUB_GAP : 0) };
}

/** One project: each new card goes under the shortest column. */
function block(sessions) {
  const cols = Math.min(3, Math.ceil(Math.sqrt(sessions.length)));
  const heights = Array(cols).fill(HEAD);
  const placed = sessions.map((m) => {
    const c = heights.indexOf(Math.min(...heights));
    const top = heights[c];
    heights[c] += m.height + GAP;
    return { m, left: PAD + c * (W + GAP), top };
  });
  return { placed, w: PAD * 2 + cols * W + (cols - 1) * GAP, height: Math.max(...heights) - GAP + PAD };
}

/** Projects in rows no wider than `limit`. */
function shelves(blocks, limit) {
  let [x, y, row, w] = [0, 0, 0, 0];
  const spots = blocks.map((b) => {
    if (x && x + b.w > limit) [x, y, row] = [0, y + row + FRAME_GAP, 0];
    const spot = { x, y };
    x += b.w + FRAME_GAP;
    row = Math.max(row, b.height);
    w = Math.max(w, x - FRAME_GAP);
    return spot;
  });
  return { spots, w, h: y + row };
}

/** The row width that lets everything fit on screen at the largest size. */
function bestWidth(blocks) {
  const v = room();
  let best = { k: 0, limit: 0 };
  let limit = 0;
  for (const b of blocks) {
    limit += b.w + FRAME_GAP;
    const s = shelves(blocks, limit);
    const k = Math.min(1, v.w / s.w, v.h / s.h);
    if (k > best.k + 0.01) best = { k, limit };
  }
  return best.limit;
}
let arranged = { members: "", limit: 0 };

export function draw(nodes, { focus, selected }) {
  const projects = new Map();
  for (const n of nodes) projects.set(n.project || "", [...(projects.get(n.project || "") || []), measure(n)]);
  frames = new Map();
  places = new Map();
  const els = [];
  let d = "";
  const blocks = [...projects].map(([project, sessions]) => ({ project, ...block(sessions) }));
  // The arrangement changes only when sessions come or go, never because one changed state.
  const members = innerWidth + "x" + innerHeight + nodes.map((n) => n.session_id).join();
  if (members !== arranged.members) arranged = { members, limit: bestWidth(blocks) };
  const { spots, w: width, h: total } = shelves(blocks, arranged.limit);
  bounds = { w: width, h: total };

  for (const [i, { project, placed, w, height }] of blocks.entries()) {
    const { x, y } = spots[i];
    const dim = focus && focus !== project;
    frames.set(project, { x, y, w, h: height });
    els.push(h("div", { className: "frame" + (dim ? " dim" : ""), style: { left: x + "px", top: y + "px", width: w + "px", height: height + "px" } },
      h("div", { className: "frame-name" }, h("span", { title: project }, name(project), name(project) !== folder(project) && h("span", { className: "folder" }, folder(project))))));
    for (const { m, left, top } of placed) {
      const [nx, ny] = [x + left, y + top];
      places.set(m.s.session_id, { x: nx, y: ny, w: W, h: m.height });
      d += wires(m, nx, ny);
      els.push(card(m.s, nx, ny, dim && m.s.level !== "critical", selected === m.s.session_id));
      m.subs.forEach((a, i) => els.push(sub(m.s, a, nx + SUB_IN + a.depth * 14, ny + m.at(i), dim)));
      if (m.hidden) els.push(h("div", { className: "sub more", style: { left: nx + SUB_IN + "px", top: ny + m.at(m.subs.length) + "px", width: W - SUB_IN + "px" } }, `${m.hidden} more subagents`));
    }
  }

  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("class", "wires");
  svg.setAttribute("width", bounds.w || 1);
  svg.setAttribute("height", bounds.h || 1);
  const path = document.createElementNS(ns, "path");
  path.setAttribute("d", d);
  svg.append(path);
  const active = document.activeElement?.dataset?.node; // keep keyboard focus across redraws
  world.replaceChildren(...els.slice(0), svg);
  if (active) world.querySelector(`[data-node="${CSS.escape(active)}"]`)?.focus({ preventScroll: true });
  if (!touched && !selected) fit(false);
  else if (!drawn) fit(false);
  drawn = true;
}
let drawn = false;

function card(s, x, y, dim, selected) {
  const st = statusOf(s.status, s.level);
  return h("a", { className: `node ${st.tone}${dim ? " dim" : ""}${selected ? " selected" : ""}`, href: sessionUrl(s.session_id), "data-node": s.session_id, title: brief(s.goal, 80) === s.goal.trim() ? "" : s.goal,
    "aria-label": `${st.label}: ${s.goal}, ${name(s.project)}`, style: { left: x + "px", top: y + "px", width: W + "px", height: H + "px" } },
    h("div", { className: "node-title" }, brief(s.goal, 80) || "New session"),
    h("div", { className: "node-foot" }, h("span", { className: "chip " + st.tone, title: st.hint }, icon(st.icon), st.label), h("span", { className: "dim" }, ago(s.since))));
}

function sub(s, a, x, y, dim) {
  const [i, label] = { waiting: ["shield", "needs you"], working: ["spark", "working"], done: ["check", "done"] }[a.status];
  return h("a", { className: `sub ${a.status}${dim ? " dim" : ""}`, href: sessionUrl(s.session_id, "timeline", { agent: a.agent_id }), title: `${a.label} (${label})`, "aria-label": `Subagent ${a.label}, ${label}`,
    "data-node": s.session_id + a.agent_id, style: { left: x + "px", top: y + "px", width: W - (x - places.get(s.session_id).x) + "px" } }, icon(i), h("span", {}, a.label));
}

// ---------- moving around ----------

// On narrow windows the panel lies over the map instead of beside it.
const room = () => {
  const pad = innerWidth > 900 ? 40 : 16;
  return { left: pad, top: 136, w: root.clientWidth - 2 * pad, h: root.clientHeight - 136 - 68 };
};

function show(r, smooth, max = 1) {
  const v = room();
  const k = Math.max(0.35, Math.min(max, v.w / r.w, v.h / r.h));
  view = { k, x: v.left + Math.max(0, (v.w - r.w * k) / 2) - r.x * k, y: v.top + Math.max(0, (v.h - r.h * k) / 2) - r.y * k };
  apply(smooth);
}
export function fit(smooth = true) {
  if (bounds.w) show({ x: 0, y: 0, ...bounds }, smooth);
  touched = false;
}
export function toProject(p) {
  if (!frames.has(p)) return;
  touched = true;
  show(frames.get(p), true);
}
/** Moves the map only if the card is hidden, for example behind the panel. */
export function reveal(session) {
  const p = places.get(session);
  if (!p) return;
  const v = room();
  const [l, t] = [p.x * view.k + view.x, p.y * view.k + view.y];
  const [r, b] = [l + p.w * view.k, t + H * view.k];
  const dx = l < 20 ? 20 - l : r > v.left + v.w + 20 ? v.left + v.w + 20 - r : 0;
  const dy = t < v.top ? v.top - t : b > root.clientHeight - 20 ? root.clientHeight - 20 - b : 0;
  if (!dx && !dy) return;
  view.x += dx;
  view.y += dy;
  apply(true);
}
export function zoomBy(f, cx = root.clientWidth / 2, cy = root.clientHeight / 2, smooth = true) {
  const k = Math.max(0.35, Math.min(1.6, view.k * f));
  view = { k, x: cx - ((cx - view.x) * k) / view.k, y: cy - ((cy - view.y) * k) / view.k };
  touched = true;
  apply(smooth);
}

root.addEventListener("wheel", (e) => {
  e.preventDefault();
  if (e.ctrlKey || e.metaKey) {
    const b = root.getBoundingClientRect();
    return zoomBy(Math.exp(-e.deltaY / 200), e.clientX - b.left, e.clientY - b.top, false);
  }
  view.x -= e.deltaX;
  view.y -= e.deltaY;
  touched = true;
  apply();
}, { passive: false });

let drag = null;
let moved = false;
root.addEventListener("pointerdown", (e) => {
  if (e.button) return;
  drag = { x: e.clientX - view.x, y: e.clientY - view.y, sx: e.clientX, sy: e.clientY };
  moved = false;
});
addEventListener("pointermove", (e) => {
  if (!drag) return;
  if (!moved && Math.hypot(e.clientX - drag.sx, e.clientY - drag.sy) < 5) return;
  moved = touched = true;
  root.classList.add("dragging");
  view.x = e.clientX - drag.x;
  view.y = e.clientY - drag.y;
  apply();
});
const drop = () => { drag = null; root.classList.remove("dragging"); };
addEventListener("pointerup", drop);
addEventListener("pointercancel", drop);
root.addEventListener("click", (e) => { if (moved) { e.preventDefault(); moved = false; } }, true); // the end of a drag is not a click
root.addEventListener("dragstart", (e) => e.preventDefault());
// Only the window changing size refits the map. Opening the panel leaves it where it was.
addEventListener("resize", () => { if (!touched && document.getElementById("panel").hidden) fit(false); });
