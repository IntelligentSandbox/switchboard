// Turns the Markdown that people and agents write into elements. Messages are untrusted, so there is no HTML
// anywhere: every word ends up in a text node, and tags in a message show as they were typed.
import { h } from "./base.js";

/** The user's choice in Settings, kept per browser. */
export const formatting = () => localStorage.getItem("markdown") !== "off";
/** A message, formatted or exactly as it was written. */
export const words = (text) => (formatting() ? h("div", { className: "md" }, blocks(text.split(/\r?\n/))) : text);

const DEEP = 8; // nesting past this shows as plain text, so no message can exhaust the stack

// ---------- lines ----------

const FENCE = /^\s*(`{3,}|~{3,})([^`]*)$/;
const HEADING = /^ {0,3}(#{1,6})\s+(\S.*)$/;
const RULE = /^ {0,3}([-*_])(\s*\1){2,}\s*$/;
const QUOTE = /^ {0,3}> ?/;
const ITEM = /^(\s*)([-*+]|\d{1,9}[.)])(\s+(?=\S)|\s*$)/;
const DASHES = /^\s*\|?\s*:?-+:?\s*(\|\s*:?-+:?\s*)*\|?\s*$/;

const blank = (line) => !line.trim();
const indent = (line) => line.match(/^\s*/)[0].replace(/\t/g, "    ").length;
/** Takes up to `n` columns of indentation off. */
const dedent = (line, n) => " ".repeat(Math.max(0, indent(line) - n)) + line.trimStart();
const isTable = (lines, i) => lines[i].includes("|") && lines[i + 1]?.includes("|") && DASHES.test(lines[i + 1]) && cells(lines[i]).length === cells(lines[i + 1]).length;
/** Whether a line ends the paragraph before it. A number other than 1 is more likely part of a sentence. */
const starts = (lines, i) => FENCE.test(lines[i]) || HEADING.test(lines[i]) || RULE.test(lines[i]) || QUOTE.test(lines[i]) || /^\s*([-*+]|1[.)])\s+\S/.test(lines[i]) || isTable(lines, i);

function cells(line) {
  const row = line.trim().replace(/^\|/, "").replace(/(^|[^\\])\|$/, "$1");
  const out = [""];
  let code = false;
  for (let i = 0; i < row.length; i++) {
    if (row[i] === "`") code = !code;
    if (row[i] === "\\" && row[i + 1] === "|") { out[out.length - 1] += "|"; i++; }
    else if (row[i] === "|" && !code) out.push("");
    else out[out.length - 1] += row[i];
  }
  return out.map((c) => c.trim());
}

function blocks(lines, depth = 0) {
  if (depth > DEEP) return [h("p", {}, lines.join("\n"))];
  const out = [];
  let i = 0;
  while (i < lines.length) {
    const line = lines[i];
    const [fence, heading, item] = [line.match(FENCE), line.match(HEADING), line.match(ITEM)];
    if (blank(line)) i++;
    else if (fence) {
      const [, mark] = fence;
      const pad = indent(line);
      const code = [];
      const ends = (l) => { const t = l.trim(); return t.length >= mark.length && t === mark[0].repeat(t.length); };
      for (i++; i < lines.length && !ends(lines[i]); i++) code.push(pad ? dedent(lines[i], pad) : lines[i]);
      i++; // the closing fence, if there is one
      out.push(h("pre", {}, h("code", {}, code.join("\n"))));
    } else if (heading) {
      out.push(h("h" + Math.min(6, heading[1].length + 2), {}, inline(heading[2].trim().replace(/ #+$/, ""))));
      i++;
    } else if (RULE.test(line)) { out.push(h("hr")); i++; }
    else if (QUOTE.test(line)) {
      const inner = [];
      for (; i < lines.length && QUOTE.test(lines[i]); i++) inner.push(lines[i].replace(QUOTE, ""));
      out.push(h("blockquote", {}, blocks(inner, depth + 1)));
    } else if (isTable(lines, i)) {
      const align = cells(lines[i + 1]).map((c) => (/^:.*:$/.test(c) ? "center" : c.endsWith(":") ? "right" : null));
      const row = (tag, l) => { const c = cells(l); return h("tr", {}, align.map((a, k) => h(tag, { style: a && { "text-align": a } }, inline(c[k] || "")))); };
      const head = row("th", line);
      const body = [];
      for (i += 2; i < lines.length && !blank(lines[i]) && lines[i].includes("|"); i++) body.push(row("td", lines[i]));
      out.push(h("div", { className: "table" }, h("table", {}, h("thead", {}, head), h("tbody", {}, body))));
    } else if (item && indent(line) < 4) {
      const [el, next] = list(lines, i, depth);
      out.push(el);
      i = next;
    } else if (indent(line) >= 4) {
      const code = [];
      for (; i < lines.length && (blank(lines[i]) || indent(lines[i]) >= 4); i++) code.push(dedent(lines[i], 4));
      out.push(h("pre", {}, h("code", {}, code.join("\n").trimEnd())));
    } else {
      const text = [];
      do text.push(lines[i++].trim()); while (i < lines.length && !blank(lines[i]) && !starts(lines, i));
      out.push(h("p", {}, inline(text.join("\n"))));
    }
  }
  return out;
}

/** The list that starts at line `i`, and the line after it. */
function list(lines, i, depth) {
  const kind = (m) => (/\d/.test(m[2]) ? "ol" : "ul");
  const first = lines[i].match(ITEM);
  const tag = kind(first);
  const base = indent(lines[i]);
  const items = [];
  while (i < lines.length) {
    const m = lines[i].match(ITEM);
    if (!m || kind(m) !== tag || RULE.test(lines[i]) || indent(lines[i]) > base + 1) break;
    const width = indent(lines[i]) + m[2].length + 1;
    const inner = [lines[i].slice(m[0].length)];
    for (i++; i < lines.length; i++) {
      if (blank(lines[i])) {
        // A gap stays in the item only if something indented follows it.
        let next = i + 1;
        while (next < lines.length && blank(lines[next])) next++;
        if (next === lines.length || indent(lines[next]) <= base + 1) { if (next < lines.length && ITEM.test(lines[next])) i = next; break; }
        for (; i < next; i++) inner.push("");
        i--; // the loop steps on to the line after the gap
      } else if (indent(lines[i]) > base + 1) inner.push(dedent(lines[i], width));
      else if (blank(lines[i - 1]) || ITEM.test(lines[i]) || starts(lines, i)) break;
      else inner.push(lines[i].trim()); // a wrapped line that was not indented
    }
    const task = inner[0].match(/^\[([ xX])\]\s+/);
    if (task) inner[0] = inner[0].slice(task[0].length);
    items.push(h("li", { className: task ? "task" : "" }, task && h("input", { type: "checkbox", checked: task[1] !== " ", disabled: true }), task ? h("div", {}, blocks(inner, depth + 1)) : blocks(inner, depth + 1)));
  }
  return [h(tag, { start: tag === "ol" ? parseInt(first[2], 10) : null }, items), i];
}

// ---------- words ----------

const LINK = /!?\[((?:[^[\]\\]|\\.|\[[^[\]]*\])*)\]\(\s*<?([^\s()<>]*(?:\([^\s()<>]*\)[^\s()<>]*)*)>?(?:\s+"[^"]*")?\s*\)/y;
const URL_ = /https?:\/\/[^\s<>"`|]+/y;
const WORD = /[\p{L}\p{N}_]/u;
const TAGS = { 1: ["em"], 2: ["strong"], 3: ["strong", "em"] };

/** Only web and mail addresses can be clicked. The address shows on hover, since the words may claim something else. */
function link(url, content) {
  if (!/^(https?:\/\/|mailto:)/i.test(url)) return h("span", { title: url }, content);
  return h("a", { href: url, target: "_blank", rel: "noopener noreferrer", title: url }, content);
}

function inline(text, depth = 0) {
  if (depth > DEEP) return [text];
  const out = [];
  let plain = "";
  const add = (...els) => { if (plain) out.push(plain); plain = ""; out.push(...els); };

  // Where each run of backticks is closed by one of the same length.
  const ticks = new Map();
  const seen = new Map();
  for (const m of [...text.matchAll(/`+/g)].reverse()) {
    if (seen.has(m[0].length)) ticks.set(m.index, seen.get(m[0].length));
    seen.set(m[0].length, m.index);
  }
  const run = (i) => { let n = 1; while (text[i + n] === text[i]) n++; return n; };
  const unclosed = new Set(); // markers with no end from here on, so a long message is not searched again and again

  /** Where emphasis opened at `i` by `n` of `c` ends, or -1. */
  const closing = (c, n, i) => {
    if (unclosed.has(c + n)) return -1;
    for (let j = i + n; j < text.length; j++) {
      if (text[j] === "\\") j++;
      else if (text[j] === "`") { const k = run(j); j = (ticks.get(j) ?? j) + k - 1; }
      else if (text[j] === c) {
        const k = run(j);
        const [before, after] = [text[j - 1], text[j + k] || " "];
        // A single mark inside a word or a path, as in snake_case or src/*.rs, is not emphasis.
        const fits = !/\s/.test(before) && (n === 1 ? !WORD.test(after) && !(after === "." && WORD.test(text[j + k + 1] || " ")) : before !== "/");
        if (fits && (k === n || k === 3)) return j + k - n;
        j += k - 1;
      }
    }
    unclosed.add(c + n);
    return -1;
  };
  const opens = (n, i) => {
    const [before, after] = [text[i - 1] || " ", text[i + n] || " "];
    return !/\s/.test(after) && (n === 1 ? /[\s([{"'“‘*_~—–-]/.test(before) : after !== "/");
  };

  for (let i = 0; i < text.length; ) {
    const c = text[i];
    if (c === "\\" && /[!-/:-@[-`{-~]/.test(text[i + 1] || "")) { plain += text[i + 1]; i += 2; continue; }
    if (c === "`") {
      const n = run(i);
      const end = ticks.get(i);
      if (end == null) plain += text.slice(i, i + n);
      else add(h("code", {}, text.slice(i + n, end).replace(/^ (.*\S.*) $/s, "$1")));
      i = (end ?? i) + n;
      continue;
    }
    if (c === "*" || c === "_" || c === "~") {
      const n = run(i);
      // Two underscores stay as they are: in code talk they are names, such as __init__.
      const can = c === "*" ? n <= 3 : c === "_" ? n === 1 : n === 2;
      const end = can && opens(n, i) ? closing(c, n, i) : -1;
      if (end > 0) {
        const tags = c === "~" ? ["s"] : TAGS[n];
        add(tags.reduceRight((inner, tag) => [h(tag, {}, inner)], inline(text.slice(i + n, end), depth + 1))[0]);
        i = end + n;
      } else { plain += text.slice(i, i + n); i += n; }
      continue;
    }
    if (c === "[" || (c === "!" && text[i + 1] === "[")) {
      LINK.lastIndex = i;
      const m = LINK.exec(text);
      if (m) { add(link(m[2], inline(m[1] || m[2], depth + 1))); i += m[0].length; continue; }
    }
    if (c === "h" && !WORD.test(text[i - 1] || " ")) {
      URL_.lastIndex = i;
      let url = URL_.exec(text)?.[0];
      if (url) {
        url = url.replace(/[.,;:!?'*_~]+$/, "");
        if (url.endsWith(")") && !url.includes("(")) url = url.replace(/\)+[.,;:!?'*_~]*$/, "");
        add(link(url, url));
        i += url.length;
        continue;
      }
    }
    plain += c;
    i++;
  }
  add();
  return out;
}
