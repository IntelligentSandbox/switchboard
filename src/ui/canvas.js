// The map: a frame per project, groups inside it, a card per session, and its subagents wired underneath.
// Everything has a fixed place, so a card can change state without moving.
import { ago, colorOf, description, folder, go, h, icon, inFocus, keysOf, kindOf, label, name, placeUrl, position, sessionTip, sessionUrl, size, statusOf } from "./base.js";
import * as dnd from "./drag.js";

const W = 264, H = 124, GAP = 20, PAD = 20, HEAD = 48, SUB_H = 38, SUB_GAP = 8, SUB_IN = 34, FRAME_GAP = 36, GROUP_PAD = 14, GROUP_HEAD = 42, MAX_SUBS = 5, SNAP = 18, EMPTY_H = 64;

const root = document.getElementById("canvas");
const world = h("div", { className: "world" });
root.append(world);
let view = { x: 0, y: 0, k: 1 };
let bounds = { x: 0, y: 0, w: 0, h: 0 };
let frames = new Map(); // project or group -> rectangle
let places = new Map(); // session -> rectangle
let pieces = []; // every element, with the keys it moves along with
let touched = false; // the user has moved the map, so leave it where it is

function apply(smooth) {
  world.classList.toggle("smooth", !!smooth);
  world.style.transform = `translate(${view.x}px, ${view.y}px) scale(${view.k})`;
  root.style.setProperty("--k", view.k);
  root.style.backgroundPosition = `${view.x}px ${view.y}px`;
  root.style.backgroundSize = `${24 * view.k}px ${24 * view.k}px`;
}

/** An elbow from the card's left edge to each subagent. */
function wires({ lines, height }, x, y) {
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  for (const [k, v] of Object.entries({ class: "wires", width: W, height })) svg.setAttribute(k, v);
  Object.assign(svg.style, { left: x + "px", top: y + "px" });
  const path = document.createElementNS(ns, "path");
  path.setAttribute("d", lines.map(([from, toX, toY]) => `M18 ${from} V${toY - 8} q0 8 8 8 H${toX}`).join(" "));
  svg.append(path);
  return svg;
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

/** Cards in columns: each new one goes under the shortest. */
function columns(list, pad, head) {
  const cols = Math.min(3, Math.ceil(Math.sqrt(list.length)));
  const heights = Array(cols).fill(head);
  const cards = list.map((m) => {
    const c = heights.indexOf(Math.min(...heights));
    const y = heights[c];
    heights[c] += m.height + GAP;
    return { m, x: pad + c * (W + GAP), y };
  });
  return { cards, w: pad * 2 + cols * W + (cols - 1) * GAP, h: Math.max(...heights) - GAP + pad };
}

/** Boxes in rows no wider than `limit`. */
function shelves(boxes, limit, gap) {
  let [x, y, row, w] = [0, 0, 0, 0];
  const spots = boxes.map((b) => {
    if (x && x + b.w > limit) [x, y, row] = [0, y + row + gap, 0];
    const spot = { x, y };
    x += b.w + gap;
    row = Math.max(row, b.h);
    w = Math.max(w, x - gap);
    return spot;
  });
  return { spots, w, h: y + row };
}

/** The row width that scores best. */
function bestShelves(boxes, gap, score) {
  let best = null;
  let limit = 0;
  for (const b of boxes) {
    limit += b.w + gap;
    const value = score(shelves(boxes, limit, gap));
    if (!best || value > best.value * 1.01) best = { value, limit };
  }
  return best?.limit || 0;
}

/** One project: its groups first, then the sessions in no group. */
function block({ key, groups, loose }) {
  const parts = [...groups].sort(([a], [b]) => a.localeCompare(b, "en", { numeric: true })).map(([k, list]) => ({ key: k, ...columns(list, GROUP_PAD, GROUP_HEAD) }));
  if (loose.length) parts.push(columns(loose, 0, 0));
  if (!parts.length) return { key, parts, w: PAD * 2 + W, h: HEAD + EMPTY_H + PAD };
  const { spots, w, h } = shelves(parts, bestShelves(parts, GAP, (s) => 1 / Math.max(s.w, s.h * 1.5)), GAP);
  return { key, parts: parts.map((p, i) => ({ ...p, x: PAD + spots[i].x, y: HEAD + spots[i].y })), w: PAD * 2 + w, h: HEAD + h + PAD };
}
let arranged = { members: "", limit: 0 };

/** Moves boxes down until none overlap. Earlier ones keep their place. */
function settle(boxes) {
  const out = [];
  for (const b of boxes) {
    const s = { ...b };
    const near = (o) => s.x < o.x + o.w + 12 && o.x < s.x + s.w + 12 && s.y < o.y + o.h + 12 && o.y < s.y + s.h + 12;
    for (let hit; (hit = out.find(near)); ) s.y = hit.y + hit.h + FRAME_GAP;
    out.push(s);
  }
  return out;
}
const readingOrder = (a, b) => a.y - b.y || a.x - b.x;

/** Projects where the user put them, or all arranged automatically until one has been moved. */
function arrange(blocks, limit) {
  const spots = new Map();
  const fixed = blocks.filter((b) => position(b.key)).map(({ key, w, h }) => { const [x, y] = position(key); return { key, x, y, w, h }; });
  // A project that has grown since then pushes down the ones it would cover.
  for (const b of settle(fixed.sort(readingOrder))) spots.set(b.key, b);
  const done = [...spots.values()];
  const left = done.length ? Math.min(...done.map((b) => b.x)) : 0;
  const under = done.length ? Math.max(...done.map((b) => b.y + b.h)) + FRAME_GAP : 0;
  const rest = blocks.filter((b) => !spots.has(b.key));
  shelves(rest, limit, FRAME_GAP).spots.forEach(({ x, y }, i) => spots.set(rest[i].key, { x: left + x, y: under + y, w: rest[i].w, h: rest[i].h }));
  return spots;
}
function around(boxes) {
  if (!boxes.length) return { x: 0, y: 0, w: 0, h: 0 };
  const [x, y] = [Math.min(...boxes.map((b) => b.x)), Math.min(...boxes.map((b) => b.y))];
  return { x, y, w: Math.max(...boxes.map((b) => b.x + b.w)) - x, h: Math.max(...boxes.map((b) => b.y + b.h)) - y };
}

/** `shown` lists the projects in order, because an empty one has no sessions to tell of it. */
export function draw(nodes, shown, { focus, selected }) {
  const projects = new Map(shown.map((key) => [key, { key, groups: new Map(), loose: [] }]));
  for (const n of nodes) {
    const { project, group } = keysOf(n);
    const p = projects.get(project);
    (group ? p.groups.get(group) || p.groups.set(group, []).get(group) : p.loose).push(measure(n));
  }
  [frames, places, pieces] = [new Map(), new Map(), []];
  const blocks = [...projects.values()].map(block);
  // The arrangement changes only when sessions come, go or are moved, never because one changed state.
  const members = innerWidth + "x" + innerHeight + shown.join() + nodes.map((n) => Object.values(keysOf(n))).join();
  if (members !== arranged.members) {
    const v = room();
    arranged = { members, limit: bestShelves(blocks, FRAME_GAP, (s) => Math.min(1, v.w / s.w, v.h / s.h)) };
  }
  const spots = arrange(blocks, arranged.limit);
  bounds = around([...spots.values()]);

  // `keys` is what the piece belongs to, so that dragging one thing takes its parts along.
  const add = (el, ...keys) => pieces.push({ el, keys });
  const held = (n) => !inFocus(focus, n);
  for (const b of blocks) {
    const { x, y } = spots.get(b.key);
    const cards = b.parts.flatMap((p) => p.cards.map((c) => c.m.s));
    add(frame(b.key, x, y, b, focus.length > 0 && !focus.includes(b.key) && cards.every(held), selected), b.key);
    if (!b.parts.length) add(h("div", { className: "vacant", "data-key": b.key, style: { left: x + PAD + "px", top: y + HEAD + "px", width: W + "px", height: EMPTY_H + "px" } }, size(b.key) ? "Only older sessions" : "Drag sessions here"), b.key);
    for (const p of b.parts) {
      const [px, py] = [x + p.x, y + p.y];
      if (p.key) {
        add(frame(p.key, px, py, p, p.cards.every((c) => held(c.m.s)), selected), p.key, b.key);
      }
      for (const { m, x: cx, y: cy } of p.cards) {
        const [nx, ny] = [px + cx, py + cy];
        const key = "session:" + m.s.session_id;
        const dim = held(m.s);
        places.set(key, { x: nx, y: ny, w: W, h: m.height });
        if (m.lines.length) add(wires(m, nx, ny), key, p.key, b.key);
        add(card(m.s, nx, ny, dim && m.s.level !== "critical", selected === key), key, p.key, b.key);
        add(bin(key, label(m.s), { left: nx + W - 38 + "px", top: ny + 8 + "px" }), key, p.key, b.key);
        m.subs.forEach((a, i) => add(sub(m.s, a, nx + SUB_IN + a.depth * 14, ny + m.at(i), dim), key, p.key, b.key));
        if (m.hidden) add(h("div", { className: "sub more", "data-key": key, style: { left: nx + SUB_IN + "px", top: ny + m.at(m.subs.length) + "px", width: W - SUB_IN + "px" } }, `${m.hidden} more subagents`), key, p.key, b.key);
      }
    }
  }
  const active = document.activeElement?.dataset?.node; // keep keyboard focus across redraws
  world.replaceChildren(...pieces.map((p) => p.el));
  if (active) world.querySelector(`[data-node="${CSS.escape(active)}"]`)?.focus({ preventScroll: true });
  if ((!touched && !selected) || !drawn) fit(false);
  drawn = true;
}
let drawn = false;

function frame(key, x, y, { w, h: height }, dim, selected) {
  const kind = kindOf(key);
  const url = placeUrl(key);
  frames.set(key, { x, y, w, h: height });
  return h("div", { className: `frame ${kind}${dim ? " dim" : ""}${selected === key ? " selected" : ""}`, "data-key": key, "data-tint": colorOf(key), onclick: () => go(url), style: { left: x + "px", top: y + "px", width: w + "px", height: height + "px" } },
    h("a", { className: "frame-name", href: url, "data-node": key, title: description(key) || `Click to rename this ${kind}, describe it or focus on it` }, name(key), folder(key) && h("span", { className: "folder" }, folder(key))),
    bin(key, name(key)));
}
/** Appears while the pointer is on the thing it deletes. */
function bin(key, text, style = {}) {
  return h("button", { className: "icon-btn bin", "data-key": key, "data-node": "bin-" + key, title: `Delete this ${kindOf(key)}`, "aria-label": `Delete ${text}`, style, onclick: (e) => { e.stopPropagation(); context.remove(key); } }, icon("trash"));
}

function card(s, x, y, dim, selected) {
  const st = statusOf(s.status, s.level);
  return h("a", { className: `node ${st.tone}${dim ? " dim" : ""}${selected ? " selected" : ""}`, href: sessionUrl(s.session_id), "data-node": s.session_id, "data-key": "session:" + s.session_id, "data-tint": s.color, title: sessionTip(s, label(s)),
    "aria-label": `${st.label}: ${label(s)}, ${name("project:" + s.project)}`, style: { left: x + "px", top: y + "px", width: W + "px", height: H + "px" } },
    h("div", { className: "node-title" }, label(s)),
    h("div", { className: "node-foot" }, h("span", { className: "chip " + st.tone, title: st.hint }, icon(st.icon), st.label), h("span", { className: "dim" }, ago(s.since))));
}

function sub(s, a, x, y, dim) {
  const [i, text] = { waiting: ["shield", "needs you"], working: ["spark", "working"], done: ["check", "done"] }[a.status];
  return h("a", { className: `sub ${a.status}${dim ? " dim" : ""}`, href: sessionUrl(s.session_id, "timeline", { agent: a.agent_id }), title: `${a.label} (${text})`, "aria-label": `Subagent ${a.label}, ${text}`,
    "data-node": s.session_id + a.agent_id, "data-key": "session:" + s.session_id, style: { left: x + "px", top: y + "px", width: W - (x - places.get("session:" + s.session_id).x) + "px" } }, icon(i), h("span", {}, a.label));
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
  if (bounds.w) show(bounds, smooth);
  touched = false;
}
export function toFrame(key) {
  if (!frames.has(key)) return;
  touched = true;
  show(frames.get(key), true);
}
/** Moves the map only if the card or frame is hidden, for example behind the panel. */
export function reveal(key) {
  const p = places.get(key) || frames.get(key);
  if (!p) return;
  const v = room();
  const [l, t] = [p.x * view.k + view.x, p.y * view.k + view.y];
  const [r, b] = [l + p.w * view.k, t + (places.has(key) ? H : p.h) * view.k];
  const [right, bottom] = [v.left + v.w + 20, root.clientHeight - 20];
  // If it does not fit, its top left corner matters most.
  const dx = l < 20 ? 20 - l : r > right ? Math.max(right - r, 20 - l) : 0;
  const dy = t < v.top ? v.top - t : b > bottom ? Math.max(bottom - b, v.top - t) : 0;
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

let drag = null; // moving the map
let moved = false;
root.addEventListener("pointerdown", (e) => {
  if (e.button) return;
  moved = false;
  const key = e.target.closest("[data-key]")?.dataset.key;
  if ((editing || e.altKey) && key) grip = { key, sx: e.clientX, sy: e.clientY, from: toWorld(e), live: false, target: null };
  else drag = { x: e.clientX - view.x, y: e.clientY - view.y, sx: e.clientX, sy: e.clientY };
});
addEventListener("pointermove", (e) => {
  const d = drag || grip;
  if (!d || (!moved && Math.hypot(e.clientX - d.sx, e.clientY - d.sy) < 5)) return;
  moved = true;
  if (grip) return carry(e);
  touched = true;
  root.classList.add("dragging");
  view.x = e.clientX - drag.x;
  view.y = e.clientY - drag.y;
  apply();
});
const stop = () => { drag = null; root.classList.remove("dragging"); };
addEventListener("pointerup", () => { stop(); release(true); setTimeout(() => { moved = false; }); });
addEventListener("pointercancel", () => { stop(); release(false); });
root.addEventListener("click", (e) => {
  if (moved) { e.preventDefault(); e.stopPropagation(); } // the end of a drag is not a click
  else if (e.altKey) { // browsers download a link that is clicked with Alt held
    const href = e.target.closest("a")?.getAttribute("href");
    e.preventDefault();
    if (href) go(href);
  }
}, true);
root.addEventListener("dragstart", (e) => e.preventDefault());

// ---------- arranging: drag a session or group onto something, or a project anywhere ----------

let context = {}; // { move, place, remove }
export const setup = (c) => { context = c; };
let editing = false;
let grip = null; // what is being dragged

const toWorld = (e) => { const b = root.getBoundingClientRect(); return { x: (e.clientX - b.left - view.x) / view.k, y: (e.clientY - b.top - view.y) / view.k }; };
export const isEditing = () => editing;
export function edit(on) { editing = on; arranging(on); document.body.classList.toggle("editing", on); }
const arranging = (on) => document.body.classList.toggle("arranging", on);
const idOf = (key) => Number(key.split(":")[1]);
const projectFrames = () => [...frames].filter(([k]) => kindOf(k) === "project").map(([key, f]) => ({ key, ...f }));

/** Lines a project up with its neighbours: the same edges, or the usual gap beside them. */
function snap(me, x, y) {
  const others = projectFrames().filter((o) => o.key !== me.key);
  const nearest = (v, edges) => edges.reduce((best, x) => (Math.abs(x - v) < Math.abs(best - v) ? x : best), Infinity);
  const pull = (v, edges) => { const to = nearest(v, edges); return Math.abs(to - v) * view.k < SNAP ? to : v; };
  return [pull(x, others.flatMap((o) => [o.x, o.x + o.w - me.w, o.x + o.w + FRAME_GAP, o.x - me.w - FRAME_GAP])),
    pull(y, others.flatMap((o) => [o.y, o.y + o.h - me.h, o.y + o.h + FRAME_GAP, o.y - me.h - FRAME_GAP]))];
}

function carry(e) {
  const at = toWorld(e);
  const mine = pieces.filter((p) => p.keys.includes(grip.key));
  if (!grip.live) { grip.live = true; root.classList.add("carrying"); for (const p of mine) p.el.classList.add("lifted"); }
  let [dx, dy] = [at.x - grip.from.x, at.y - grip.from.y];
  const start = frames.get(grip.key) || places.get(grip.key);
  if (kindOf(grip.key) === "project") {
    const [x, y] = snap({ key: grip.key, ...start }, start.x + dx, start.y + dy);
    [dx, dy] = [x - start.x, y - start.y];
  } else {
    grip.target = dnd.aim(grip.key, e);
    dnd.show(grip.target, e);
  }
  grip.at = { x: start.x + dx, y: start.y + dy };
  for (const p of mine) p.el.style.transform = `translate(${dx}px, ${dy}px)`;
}

async function release(drop) {
  const g = grip;
  grip = null;
  if (!g?.live) return;
  dnd.hide();
  root.classList.remove("carrying");
  let done = false; // the redraw put everything in its new place
  if (drop && kindOf(g.key) === "project") {
    // The dropped project stays where it is and the others make room. All are saved, so nothing else shifts later.
    const all = projectFrames();
    touched = true;
    done = await context.place(settle([{ ...all.find((f) => f.key === g.key), ...g.at }, ...all.filter((f) => f.key !== g.key).sort(readingOrder)]).map((b) => [idOf(b.key), b.x, b.y]), `Moved ${name(g.key)}. `);
  } else if (drop && g.target) done = await context.move(g.key, g.target.to, { x: g.at.x - PAD, y: g.at.y - HEAD });
  if (done) return;
  for (const p of pieces) { p.el.classList.remove("lifted"); p.el.style.transform = ""; }
}
/** Where on the map a pointer is, for something dropped from outside it. */
export const spotAt = (e) => { const p = toWorld(e); return { x: p.x - PAD - W / 2, y: p.y - HEAD - H / 2 }; };

// Holding Alt (Option on a Mac) arranges without turning edit mode on.
addEventListener("keydown", (e) => {
  if (e.key === "Alt" && root.clientWidth) { e.preventDefault(); arranging(true); }
  else if (e.key === "Escape" && grip) { e.stopImmediatePropagation(); release(false); }
}, true);
addEventListener("keyup", (e) => { if (e.key === "Alt") arranging(editing); });
addEventListener("blur", () => { arranging(editing); release(false); });
// Only the window changing size refits the map. Opening the panel leaves it where it was.
addEventListener("resize", () => { if (!touched && document.getElementById("panel").hidden) fit(false); });
