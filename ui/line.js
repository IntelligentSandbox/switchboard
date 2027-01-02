// The timeline as a line: time runs left to right, you are above it, subagents branch off below.
import { ago, brief, clock, describe, h, icon } from "./base.js";

const TOP = 34, YOU = 62, MAIN = 108, LANE = 42, LEFT = 42, LONG = 5 * 60_000;

function shape(tag, attrs) {
  const el = document.createElementNS("http://www.w3.org/2000/svg", tag);
  for (const [k, v] of Object.entries(attrs)) el.setAttribute(k, v);
  return el;
}

/** Steps can overlap, which makes the pause negative. Longer pauses take more room, but only up to a point, so a lunch break does not push everything off screen. */
const step = (ms) => (ms <= 0 ? 34 : ms > LONG ? 104 : 34 + Math.min(34, 8 * Math.log2(1 + ms / 2000)));

export function drawLine(turns, { key, picked, pick, lastReviewed }) {
  // ---- place every row ----
  const dots = [];
  const bands = [];
  const gaps = [];
  let x = LEFT;
  for (const [i, turn] of turns.entries()) {
    for (const [j, row] of turn.rows.entries()) {
      const e = row.type === "reads" ? row.rows[0].event : row.event;
      const last = dots.at(-1);
      if (last) {
        const wait = e.ts - last.end;
        const from = x;
        x += step(wait) + (j ? 0 : 20);
        if (wait > LONG) gaps.push({ from, to: x, ms: wait });
      }
      if (!j) bands.push({ x: x - 20, turn, first: e, n: i });
      dots.push({ x, row, e, ts: e.ts, end: row.end?.ts || (row.type === "reads" ? row.rows.at(-1).end?.ts || row.rows.at(-1).event.ts : e.ts), k: describe(e) });
    }
  }
  const right = x;
  const width = right + 60;

  // ---- one lane per subagent, in order of appearance ----
  const agents = [...new Set(dots.map((d) => d.e.agent_id).filter(Boolean))];
  const labels = new Map();
  for (const d of dots) {
    const id = d.row.end?.detail?.spawned_agent_id;
    if (id) labels.set(id, d.e.detail.description);
  }
  const laneY = (a) => (a ? MAIN + LANE * (agents.indexOf(a) + 1) : MAIN);
  const bottom = MAIN + LANE * agents.length + 26;
  const height = bottom + 24;

  const svg = shape("svg", { width, height, "aria-hidden": "true" });
  const path = (d, cls) => svg.append(shape("path", { d, class: cls }));
  path(`M${LEFT} ${MAIN} H${right}`, "main");
  for (const g of gaps) path(`M${g.from + 16} ${MAIN} H${g.to - 16}`, "pause");
  for (const a of agents) {
    const own = dots.filter((d) => d.e.agent_id === a);
    const [from, to, y] = [own[0].x, own.at(-1).x, laneY(a)];
    const start = Math.max(LEFT, from - 26);
    path(`M${start} ${MAIN} C${start + 18} ${MAIN} ${from - 18} ${y} ${from} ${y} H${to}` + (own.at(-1).e.kind === "subagent_stop" ? ` C${to + 18} ${y} ${to + 8} ${MAIN} ${to + 26} ${MAIN}` : ""), "branch");
  }
  // Time the agent spent waiting for the user.
  for (const d of dots.filter((d) => d.e.kind === "approval_requested" || d.e.kind === "question_asked")) {
    const answer = dots.find((o) => o.e.ref_id === d.e.id);
    path(`M${d.x} ${laneY(d.e.agent_id)} H${answer ? answer.x : right + 26}`, "waiting");
  }
  for (const d of dots.filter((d) => d.k.mine)) path(`M${d.x} ${YOU} V${laneY(d.e.agent_id)}`, "stem");

  // ---- labels and points ----
  const at = (left, top, more = {}) => ({ left: left + "px", top: top + "px", ...more });
  const els = bands.map((b, i) => {
    const to = bands[i + 1]?.x ?? width;
    const words = b.first.kind === "prompt" ? b.first.detail.text || b.first.summary : b.n ? "Continued" : "Session start";
    return h("div", { className: "band" + (b.n % 2 ? " odd" : ""), style: at(b.x, 0, { width: to - b.x + "px", height: height + "px" }) }, h("span", { title: words }, brief(words, 120)));
  });
  let labelled = -100;
  for (const [i, d] of dots.entries()) {
    if (d.x - labelled < 74 || (i && d.x < right && !bands.some((b) => b.first === d.e) && !gaps.some((g) => g.to === d.x))) continue;
    els.push(h("time", { style: at(d.x, bottom) }, clock(d.ts)));
    labelled = d.x;
  }
  for (const g of gaps) els.push(h("span", { className: "gap", title: "Nothing happened here", style: at((g.from + g.to) / 2, MAIN - 24) }, ago(Date.now() - g.ms)));
  const fresh = lastReviewed ? dots.findIndex((d) => d.ts > lastReviewed) : -1;
  if (fresh > 0) els.push(h("div", { className: "looked", style: at((dots[fresh - 1].x + dots[fresh].x) / 2, TOP - 6, { height: bottom - TOP + "px" }), title: "Everything to the right is new since you last reviewed" }));
  els.push(...dots.map((d) => {
    const { row, e, k } = d;
    const failed = row.end?.kind === "tool_error" || (e.kind === "turn_end" && e.detail.outcome === "failed");
    const asks = e.kind === "approval_requested" || e.kind === "question_asked";
    const words = row.type === "reads" ? row.label[0].toUpperCase() + row.label.slice(1) : `${k.verb}${k.text ? " " + brief(k.text, 160) : ""}`;
    const tone = e.risk.level === "critical" && row.type !== "reads" ? " critical" : failed ? " bad" : asks ? " ask" : k.mine ? " mine" : "";
    return h("button", { className: "point" + tone + (key(row) === picked ? " picked" : ""), style: at(d.x, k.mine ? YOU : laneY(e.agent_id)), title: `${words}\n${clock(d.ts)}${failed ? ", failed" : ""}`, "aria-label": words, "aria-pressed": String(key(row) === picked), onclick: () => pick(row) },
      icon(row.type === "reads" ? "eye" : k.icon), row.type === "reads" && h("b", {}, row.rows.length));
  }));
  const lane = (y, text, hint) => h("span", { style: { top: y + "px" }, title: hint }, text);
  return h("div", { className: "lineview" },
    h("div", { className: "lanes", style: { height: height + "px" } }, dots.some((d) => d.k.mine) && lane(YOU, "You", "Your prompts, answers and approvals"), lane(MAIN, "Agent", "What the main agent did"),
      agents.map((a, i) => lane(laneY(a), labels.get(a) || `Subagent ${i + 1}`, labels.get(a) || "A helper the agent started"))),
    h("div", { className: "track", onkeydown: move }, h("div", { className: "drawing", style: { width: width + "px", height: height + "px" } }, els.slice(0, bands.length), svg, els.slice(bands.length))));
}

function move(e) {
  const points = [...e.currentTarget.querySelectorAll(".point")];
  const to = points[points.indexOf(document.activeElement) + { ArrowLeft: -1, ArrowRight: 1 }[e.key]];
  if (!to) return;
  e.preventDefault();
  to.focus();
  to.scrollIntoView({ inline: "center", block: "nearest" });
}
