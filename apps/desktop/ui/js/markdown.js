// Untrusted Markdown to DOM (screen contract 4.6). Report text comes from notes and goals, so no
// part of it is ever parsed as HTML: every character lands in a text node. The only elements made
// are the fixed ones below, and the only links that navigate are routes of this attempt, built from
// parsed IDs rather than copied from the text. Anything else that looks like a link, an image or
// markup stays literal text. External URLs are inert with a copy action.

import { h } from "./dom.js";

const UUID = "[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}";
const CITATION = new RegExp(`^\\[(${UUID}):L([1-9][0-9]{0,8})\\]`);
const RUN_LINK = new RegExp(`^#/runs/(${UUID})(?:/(report|evidence)/(${UUID})(?:\\?line=([1-9][0-9]{0,8}))?)?$`);
const EXTERNAL = /https?:\/\/[^\s<>"'`]+/g;
const PUNCT = /[!-/:-@[-`{-~]/;

/**
 * Render `text` for one attempt. `scope` is `{runId, reportRef, evidenceRefs: Set, copy(url, k)}`.
 * `copy` makes the button for an external URL. `headingShift` is how many levels the report's
 * headings move down, one by default. Returns the block nodes.
 */
export function renderMarkdown(text, scope) {
  const counters = { cite: 0, link: 0, url: 0 };
  const ctx = { ...scope, counters };
  const lines = text.replace(/\r\n?/g, "\n").split("\n");
  const blocks = [];
  let paragraph = [];
  let list = null;

  const flushParagraph = () => {
    if (!paragraph.length) return;
    blocks.push(h("p", { class: "md-p" }, inline(paragraph.join("\n"), ctx)));
    paragraph = [];
  };
  const flushList = () => {
    if (!list) return;
    blocks.push(list.node);
    list = null;
  };

  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i];
    const fence = /^ {0,3}(`{3,}|~{3,})/.exec(line);
    if (fence) {
      flushParagraph();
      flushList();
      const body = [];
      let j = i + 1;
      while (j < lines.length && !lines[j].trimStart().startsWith(fence[1])) body.push(lines[j++]);
      blocks.push(h("pre", { class: "md-pre" }, h("code", {}, body.join("\n"))));
      i = j;
      continue;
    }
    if (!line.trim()) {
      flushParagraph();
      flushList();
      continue;
    }
    const heading = /^ {0,3}(#{1,6})[ \t]+(.*?)(?:[ \t]+#+)?[ \t]*$/.exec(line);
    if (heading) {
      flushParagraph();
      flushList();
      // The page title is the h1, so the report's own levels move down at least one.
      const level = Math.min(heading[1].length + (ctx.headingShift ?? 1), 6);
      blocks.push(h(`h${level}`, { class: "md-h" }, inline(heading[2], ctx)));
      continue;
    }
    if (/^ {0,3}([-*_])( *\1){2,} *$/.test(line)) {
      flushParagraph();
      flushList();
      blocks.push(h("hr", { class: "md-hr" }));
      continue;
    }
    const item = /^ {0,3}([-+*]|[0-9]{1,9}[.)])[ \t]+(.*)$/.exec(line);
    if (item) {
      flushParagraph();
      const ordered = /[0-9]/.test(item[1]);
      if (!list || list.ordered !== ordered) {
        flushList();
        list = { ordered, node: h(ordered ? "ol" : "ul", { class: "md-list" }) };
      }
      // The marker is shown as written: in a comparison, `-` and `+` mean removed and added.
      list.node.append(h("li", {}, h("span", { class: "md-mark mono" }, item[1]), " ", inline(item[2], ctx)));
      continue;
    }
    const quote = /^ {0,3}>[ ]?(.*)$/.exec(line);
    if (quote) {
      flushParagraph();
      flushList();
      blocks.push(h("blockquote", { class: "md-quote" }, inline(quote[1], ctx)));
      continue;
    }
    flushList();
    paragraph.push(line);
  }
  flushParagraph();
  flushList();
  return blocks;
}

/** The next `token` at or after `from`, or -1. `misses` remembers tokens absent past a point. */
function next(text, token, from, misses) {
  const miss = misses.get(token);
  if (miss !== undefined && from >= miss) return -1;
  const at = text.indexOf(token, from);
  if (at < 0) misses.set(token, Math.min(miss ?? Infinity, from));
  return at;
}

/** Inline content: code spans, citations, links, strong and emphasis. Everything else is text. */
function inline(text, ctx, misses = new Map()) {
  const out = [];
  let plain = "";
  const flush = () => {
    if (plain) out.push(...external(plain, ctx));
    plain = "";
  };
  let i = 0;
  while (i < text.length) {
    const c = text[i];
    if (c === "\\" && i + 1 < text.length && PUNCT.test(text[i + 1])) {
      plain += text[i + 1];
      i += 2;
      continue;
    }
    if (c === "`") {
      let run = 1;
      while (text[i + run] === "`") run += 1;
      const fence = "`".repeat(run);
      const end = next(text, fence, i + run, misses);
      if (end >= 0) {
        flush();
        out.push(h("code", { class: "md-code" }, text.slice(i + run, end)));
        i = end + run;
        continue;
      }
      plain += fence;
      i += run;
      continue;
    }
    if (c === "[") {
      const cite = CITATION.exec(text.slice(i, i + 52));
      if (cite) {
        flush();
        out.push(citation(cite[0], cite[1].toLowerCase(), Number(cite[2]), ctx));
        i += cite[0].length;
        continue;
      }
      const link = parseLink(text, i, misses);
      if (link) {
        flush();
        out.push(...anchor(link, ctx));
        i = link.end;
        continue;
      }
    }
    if (c === "!" && text[i + 1] === "[") {
      // An image is never loaded. Its source stays visible as text.
      const link = parseLink(text, i + 1, misses);
      if (link) {
        flush();
        out.push(h("span", { class: "md-inert", "data-inert-image": "" }, text.slice(i, link.end)));
        i = link.end;
        continue;
      }
    }
    if (c === "*") {
      const strong = text[i + 1] === "*";
      const mark = strong ? "**" : "*";
      const end = next(text, mark, i + mark.length + 1, misses);
      if (end >= 0 && !/\s/.test(text[i + mark.length]) && !/\s/.test(text[end - 1])) {
        flush();
        out.push(h(strong ? "strong" : "em", {}, inline(text.slice(i + mark.length, end), ctx, new Map())));
        i = end + mark.length;
        continue;
      }
      plain += mark;
      i += mark.length;
      continue;
    }
    plain += c;
    i += 1;
  }
  flush();
  return out;
}

/** `[label](target)` starting at `start`, with a target that has no spaces. */
function parseLink(text, start, misses) {
  const close = next(text, "]", start + 1, misses);
  if (close < 0 || text[close + 1] !== "(") return null;
  const end = next(text, ")", close + 2, misses);
  if (end < 0) return null;
  const target = text.slice(close + 2, end);
  if (!target || /\s/.test(target)) return null;
  return { label: text.slice(start + 1, close), target, raw: text.slice(start, end + 1), end: end + 1 };
}

/** A link of this attempt navigates. Its `href` is rebuilt from the parsed IDs. */
function anchor(link, ctx) {
  const route = RUN_LINK.exec(link.target);
  const href = route && ownRoute(route[1].toLowerCase(), route[2], route[3]?.toLowerCase(), route[4], ctx);
  if (!href) return [h("span", { class: "md-inert", "data-inert-link": "" }, link.raw)];
  ctx.counters.link += 1;
  return [h("a", { href, class: "md-link", "data-k": `md-link-${ctx.counters.link}` }, link.label)];
}

function ownRoute(runId, kind, refId, line, ctx) {
  if (runId !== ctx.runId) return null;
  if (!kind) return `#/runs/${runId}`;
  if (kind === "report" && refId === ctx.reportRef && !line) return `#/runs/${runId}/report/${refId}`;
  if (kind === "evidence" && ctx.evidenceRefs.has(refId)) return `#/runs/${runId}/evidence/${refId}${line ? `?line=${Number(line)}` : ""}`;
  return null;
}

/** `[ref_id:Ln]` opens that line of this attempt's evidence. Another ref stays text. */
function citation(raw, refId, line, ctx) {
  if (!ctx.evidenceRefs.has(refId)) return h("span", { class: "md-inert mono", "data-citation-inert": "" }, raw);
  ctx.counters.cite += 1;
  return h(
    "a",
    { href: `#/runs/${ctx.runId}/evidence/${refId}?line=${line}`, class: "md-cite mono", "data-k": `cite-${ctx.counters.cite}`, "data-citation": `${refId}:${line}` },
    raw,
  );
}

/** Plain text, with each external URL inert and followed by its copy action. */
function external(text, ctx) {
  const out = [];
  let last = 0;
  for (const match of text.matchAll(EXTERNAL)) {
    // Closing punctuation belongs to the sentence, not the address.
    const url = match[0].replace(/[).,;:!?\]]+$/, "");
    if (!/^https?:\/\/./.test(url)) continue;
    if (match.index > last) out.push(text.slice(last, match.index));
    ctx.counters.url += 1;
    out.push(h("span", { class: "md-url mono", "data-external-url": "" }, url), ctx.copy(url, `md-copy-${ctx.counters.url}`));
    last = match.index + url.length;
  }
  if (last < text.length) out.push(text.slice(last));
  return out;
}
