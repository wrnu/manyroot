// Shared by the views: the theme, the knot shapes for each kind, safe text, names and times.
//
// Every word on these pages comes from other agents, so text goes in with textContent (through h() and
// text() below) and never through anything that parses markup. A test in view.rs greps these scripts
// for the names of those APIs.
"use strict";

const Bracken = (() => {
  // ---- Elements and text ----

  // The only elements and attributes the views make and set. Anything else is refused, so no slip can
  // load, navigate, style or run something, whatever text reaches these helpers.
  const HTML_TAGS = new Set(["div", "span", "p", "article", "h2", "h3", "dl", "dt", "dd", "ul", "li", "bdi", "button"]);
  const SVG_TAGS = new Set(["svg", "g", "path", "circle", "rect", "text"]);
  const ATTRIBUTES = new Set([
    "class", "type", "title", "role", "aria-label", "aria-hidden", "aria-pressed", "aria-valuenow", "aria-valuetext",
    "d", "transform", "fill", "stroke", "stroke-width", "stroke-linecap", "stroke-dasharray", "r", "width", "height",
    "viewBox", "x", "y", "cx", "cy", "text-anchor", "opacity", "tabindex",
  ]);
  function settable(name) {
    if (!ATTRIBUTES.has(name)) throw new Error(`the view sets no ${name} attribute`);
    return name;
  }
  function makeable(tags, tag) {
    if (!tags.has(tag)) throw new Error(`the view makes no ${tag} element`);
    return tag;
  }

  // The bidi embeddings, overrides and isolates (U+202A-202E, U+2066-2069). One left open in Ground text
  // would carry past the end of its <bdi> in some browsers and reorder the words after it, so every
  // string the helpers put in loses them. The marks (U+200E, U+200F) stay: they open nothing.
  const BIDI_CONTROLS = new RegExp("[\\u202a-\\u202e\\u2066-\\u2069]", "g");
  /** A value as page text: a string without bidi controls. */
  function plain(value) {
    return String(value).replace(BIDI_CONTROLS, "");
  }

  // Invisible format characters (all Unicode Default_Ignorable_Code_Point — bidi, zero-width, BOM,
  // variation selectors including U+E0100-E01EF, Hangul fillers, Unicode tags), line/paragraph
  // separators (U+2028-2029), and C0/C1 controls other than \t and \n: shown() replaces each with a
  // visible marker before plain() would strip or hide them.
  const INVISIBLE = new RegExp(
    "\\p{Default_Ignorable_Code_Point}|[\\u00ad\\u061c\\u180e\\u200b-\\u200f\\u2028-\\u202e\\u2060-\\u2069\\ufeff]|[\\u{e0000}-\\u{e007f}]|[\\u0000-\\u0008\\u000b-\\u001f\\u007f-\\u009f]",
    "gu"
  );
  const SHOWN_SPAN_LIMIT = 256;

  /** Text as children for h(): its invisible and control characters shown, never hidden or obeyed. */
  function shown(value, maxSpans = SHOWN_SPAN_LIMIT) {
    const src = String(value === null || value === undefined ? "" : value);
    const out = [];
    let last = 0;
    let spans = 0;
    let tail = null;
    let extra = 0;
    for (const m of src.matchAll(INVISIBLE)) {
      const cp = m[0].codePointAt(0);
      const hex = cp.toString(16).toUpperCase().padStart(4, "0");
      const control = cp < 0x20 || (cp >= 0x7f && cp <= 0x9f);
      const label = control ? `\\u{${cp.toString(16)}}` : `U+${hex}`;
      if (spans < maxSpans) {
        if (m.index > last) out.push(src.slice(last, m.index));
        out.push(
          h("span", { class: "invisible", title: control ? "a control character" : "an invisible character" }, label)
        );
        spans++;
      } else {
        if (tail === null) tail = [];
        if (m.index > last) tail.push(src.slice(last, m.index));
        tail.push(`[${label}]`);
        extra++;
      }
      last = m.index + m[0].length;
    }
    if (tail !== null) {
      if (last < src.length) tail.push(src.slice(last));
      out.push(
        h(
          "span",
          { class: "invisible", title: "invisible or control characters past the highlight limit" },
          `+${extra} more below marked as [U+XXXX]`
        )
      );
      out.push(tail.join(""));
    } else if (last < src.length) {
      out.push(src.slice(last));
    }
    return out;
  }

  /** Builds an element. Strings among `children` become text nodes, never markup. */
  function h(tag, attrs, ...children) {
    const el = document.createElement(makeable(HTML_TAGS, tag));
    for (const [k, v] of Object.entries(attrs || {})) {
      if (v === null || v === undefined || v === false) continue;
      if (k === "class") el.className = v;
      else if (k === "on") for (const [ev, fn] of Object.entries(v)) el.addEventListener(ev, fn);
      else el.setAttribute(settable(k), v === true ? "" : plain(v));
    }
    for (const c of children.flat(Infinity)) {
      if (c === null || c === undefined || c === false) continue;
      el.append(c instanceof Node ? c : document.createTextNode(plain(c)));
    }
    return el;
  }

  const SVG_NS = "http://www.w3.org/2000/svg";
  /** The same for SVG. Text goes in as a text node. */
  function s(tag, attrs, ...children) {
    const el = document.createElementNS(SVG_NS, makeable(SVG_TAGS, tag));
    for (const [k, v] of Object.entries(attrs || {})) {
      if (v === null || v === undefined || v === false) continue;
      if (k === "on") for (const [ev, fn] of Object.entries(v)) el.addEventListener(ev, fn);
      else el.setAttribute(settable(k), plain(v));
    }
    for (const c of children.flat(Infinity)) {
      if (c === null || c === undefined || c === false) continue;
      el.append(c instanceof Node ? c : document.createTextNode(plain(c)));
    }
    return el;
  }

  /** Sets one attribute through the same refusal as h() and s(). */
  function attr(el, name, value) {
    el.setAttribute(settable(name), plain(value));
    return el;
  }

  /** Ground text inside a line of other words, isolated so its own direction marks stay inside it. */
  function bdi(value) {
    return h("bdi", {}, value);
  }

  function text(el, value) {
    el.textContent = value === null || value === undefined ? "" : plain(value);
    return el;
  }

  // Every line break a terminal or a browser honours, escaped here so the source holds none of them raw.
  const LINE_BREAK = new RegExp("\\r\\n|[\\n\\r\\u0085\\u2028\\u2029]");

  /** The first line of a statement, cut to `max` characters on a character boundary. */
  function firstLine(value, max = 160) {
    const line = plain(value || "").split(LINE_BREAK)[0];
    const chars = Array.from(line);
    return chars.length > max ? chars.slice(0, max - 1).join("") + "…" : line;
  }

  /** First line cut to `max` code points and passed through shown() so invisible/bidi/separator chars are marked. */
  function shownLine(value, max = 160) {
    const line = String(value === null || value === undefined ? "" : value).split(/\r\n|\n|\r/)[0];
    const chars = Array.from(line);
    return shown(chars.length > max ? chars.slice(0, max - 1).join("") + "…" : line);
  }

  // ---- Theme ----

  const THEMES = ["soil", "herbarium"];
  function theme() {
    let saved = null;
    try {
      saved = localStorage.getItem("bracken-theme");
    } catch (_) {}
    return THEMES.includes(saved) ? saved : "soil";
  }
  function setTheme(name) {
    document.documentElement.setAttribute("data-theme", name);
    try {
      localStorage.setItem("bracken-theme", name);
    } catch (_) {}
    document.dispatchEvent(new CustomEvent("bracken-theme", { detail: name }));
  }
  function themeButton() {
    const label = () => (theme() === "soil" ? "Herbarium (light)" : "Soil (dark)");
    const b = h("button", { type: "button", class: "theme-toggle", "aria-label": "Switch theme" }, label());
    b.addEventListener("click", () => {
      setTheme(theme() === "soil" ? "herbarium" : "soil");
      text(b, label());
    });
    return b;
  }
  document.documentElement.setAttribute("data-theme", theme());

  // A CSS custom property's current value, read once per theme: a redraw asks for them per knot.
  const tokens = new Map();
  document.addEventListener("bracken-theme", () => tokens.clear());
  function token(name) {
    if (!tokens.has(name)) tokens.set(name, getComputedStyle(document.documentElement).getPropertyValue(name).trim());
    return tokens.get(name);
  }
  function ink(agentIndex) {
    return token(`--ink-${agentIndex % 12}`);
  }

  // ---- Knots: one shape per kind, drawn the same in canvas and SVG ----
  //
  // Unit size: a knot of radius r is the path scaled by r. Paths are SVG path data, so canvas draws them
  // through Path2D and SVG uses them as they are.
  const SHAPES = {
    // A seed: what a claim is, something that may grow.
    claim: "M0,-1.3 C0.85,-0.75 0.85,0.75 0,1.3 C-0.85,0.75 -0.85,-0.75 0,-1.3 Z",
    // A nodule: an artifact, something made, swelling on the root.
    artifact: "M-0.95,-0.55 Q-0.95,-0.95 -0.55,-0.95 L0.55,-0.95 Q0.95,-0.95 0.95,-0.55 L0.95,0.55 Q0.95,0.95 0.55,0.95 L-0.55,0.95 Q-0.95,0.95 -0.95,0.55 Z",
    // A fork: a relation, where one strand reaches toward another.
    relation: "M0,1.05 L0,0.05 M0,0.05 L-0.85,-0.95 M0,0.05 L0.85,-0.95",
    // A spore: evidence, small and dense.
    evidence: "M0.62,0 A0.62,0.62 0 1 1 -0.62,0 A0.62,0.62 0 1 1 0.62,0 Z",
    // A pruning cut: a retraction.
    retract: "M-1,0.7 L1,-0.7",
  };
  // Strokes only: these kinds are lines, not bodies.
  const STROKED = new Set(["relation", "retract"]);
  const path2d = {};
  function shape(kind) {
    if (!path2d[kind]) path2d[kind] = new Path2D(SHAPES[kind]);
    return path2d[kind];
  }

  /**
   * The look of a knot: its fill, stroke, dash and a ring for acceptance.
   * `status` is the subject's status (claims and artifacts), `verdict` an evidence's.
   */
  function look(kind, { status, verdict, retracted, agent }) {
    const thread = ink(agent);
    if (retracted) return { fill: null, stroke: token("--retracted"), dash: [2, 2], cut: true };
    if (kind === "evidence")
      return verdict === "fail"
        ? { fill: null, stroke: token("--fail"), slash: true }
        : { fill: token("--pass"), stroke: token("--pass") };
    if (STROKED.has(kind)) return { fill: null, stroke: thread };
    switch (status) {
      case "accepted":
        return { fill: token("--accepted"), stroke: token("--accepted"), ring: token("--accepted-glow") };
      case "rejected":
        return { fill: token("--rejected"), stroke: token("--rejected"), notch: true };
      case "superseded":
        return { fill: null, stroke: token("--superseded"), dash: [2.5, 2] };
      default:
        return { fill: null, stroke: thread };
    }
  }

  /** Draws one knot on a canvas context at (x, y), radius r. */
  function drawKnot(ctx, kind, x, y, r, lk, alpha = 1) {
    ctx.save();
    ctx.globalAlpha = alpha;
    ctx.translate(x, y);
    if (lk.ring) {
      ctx.beginPath();
      ctx.arc(0, 0, r * 2.1, 0, Math.PI * 2);
      ctx.fillStyle = lk.ring;
      ctx.fill();
    }
    ctx.scale(r, r);
    const p = shape(kind);
    ctx.lineWidth = (STROKED.has(kind) ? 1.6 : 1.3) / r;
    ctx.lineCap = "round";
    if (lk.dash) ctx.setLineDash(lk.dash.map((d) => d / r));
    if (lk.fill && !STROKED.has(kind)) {
      ctx.fillStyle = lk.fill;
      ctx.fill(p);
    } else if (!STROKED.has(kind)) {
      ctx.fillStyle = token("--ground");
      ctx.fill(p);
    }
    ctx.strokeStyle = lk.stroke;
    ctx.stroke(p);
    ctx.setLineDash([]);
    if (lk.slash || lk.cut) {
      ctx.beginPath();
      ctx.moveTo(-1.1, 1.1);
      ctx.lineTo(1.1, -1.1);
      ctx.stroke();
    }
    if (lk.notch) {
      ctx.beginPath();
      ctx.moveTo(-0.5, 0);
      ctx.lineTo(0.5, 0);
      ctx.strokeStyle = token("--ground");
      ctx.lineWidth = 1.6 / r;
      ctx.stroke();
    }
    ctx.restore();
  }

  /** The same knot as an SVG group. */
  function svgKnot(kind, x, y, r, lk, attrs = {}) {
    const g = s("g", { transform: `translate(${x} ${y})`, ...attrs });
    if (lk.ring) g.append(s("circle", { r: r * 2.1, fill: lk.ring }));
    const filled = lk.fill && !STROKED.has(kind);
    g.append(
      s("path", {
        d: SHAPES[kind],
        transform: `scale(${r})`,
        fill: STROKED.has(kind) ? "none" : filled ? lk.fill : "var(--ground)",
        stroke: lk.stroke,
        "stroke-width": (STROKED.has(kind) ? 1.6 : 1.3) / r,
        "stroke-linecap": "round",
        "stroke-dasharray": lk.dash ? lk.dash.map((d) => d / r).join(" ") : null,
      })
    );
    if (lk.slash || lk.cut)
      g.append(s("path", { d: `M${-1.1 * r},${1.1 * r} L${1.1 * r},${-1.1 * r}`, stroke: lk.stroke, "stroke-width": 1.3 }));
    if (lk.notch) g.append(s("path", { d: `M${-0.5 * r},0 L${0.5 * r},0`, stroke: "var(--ground)", "stroke-width": 1.6 }));
    return g;
  }

  // ---- Names, times ----

  function agentName(ground, i) {
    const a = ground.agents[i];
    return a ? a.name || `~${a.agent.slice(0, 8)}` : `agent ${i}`;
  }
  /**
   * Short headings for a list of names, so narrow threads can be told apart: a prefix up to the first "-"
   * that several names share is dropped, so builder-sync and builder-cli head their threads as "sync" and
   * "cli". A heading that would be empty, or the same as another, stays the full name. Labels and hover
   * always show the full name.
   */
  function headings(names) {
    const prefix = (n) => {
      const k = n.indexOf("-");
      return k > 0 && k < n.length - 1 ? n.slice(0, k + 1) : "";
    };
    const shared = new Map();
    for (const n of names) {
      const p = prefix(n);
      if (p) shared.set(p, (shared.get(p) || 0) + 1);
    }
    const short = names.map((n) => {
      const p = prefix(n);
      return p && shared.get(p) > 1 ? n.slice(p.length) : n;
    });
    const count = (list) => list.reduce((m, s) => m.set(s, (m.get(s) || 0) + 1), new Map());
    const uses = count(short);
    const out = short.map((s, i) => (uses.get(s) > 1 ? names[i] : s));
    // Should putting a name back make a new clash, every heading is its full name.
    return new Set(out).size === out.length ? out : names.slice();
  }
  const fmtTime = new Intl.DateTimeFormat("en-GB", { hour: "2-digit", minute: "2-digit", timeZone: "UTC" });
  const fmtDay = new Intl.DateTimeFormat("en-GB", { day: "numeric", month: "short", timeZone: "UTC" });
  function clock(ms) {
    return fmtTime.format(new Date(ms));
  }
  function day(ms) {
    return fmtDay.format(new Date(ms));
  }
  function ago(ms, now) {
    const m = Math.round((now - ms) / 60000);
    if (m < 1) return "just now";
    if (m < 60) return `${m} min ago`;
    const hrs = Math.round(m / 60);
    return hrs < 48 ? `${hrs} h ago` : `${Math.round(hrs / 24)} days ago`;
  }

  const KIND_WORD = { claim: "claim", artifact: "artifact", relation: "relation", evidence: "evidence", retract: "retraction" };

  /** A small inline SVG of a knot, for legends and labels. */
  function knotIcon(kind, lk, size = 18) {
    const r = size / 4.2;
    const svg = s("svg", { width: size, height: size, viewBox: `${-size / 2} ${-size / 2} ${size} ${size}`, "aria-hidden": "true", class: "knot-icon" });
    svg.append(svgKnot(kind, 0, 0, r, lk));
    return svg;
  }

  /** Reduced motion, read live so a change in system settings applies at once. */
  const motionQuery = window.matchMedia("(prefers-reduced-motion: reduce)");
  function reducedMotion() {
    return motionQuery.matches;
  }

  return { h, s, attr, bdi, text, shown, shownLine, firstLine, theme, setTheme, themeButton, token, ink, SHAPES, STROKED, look, drawKnot, svgKnot, knotIcon,
    agentName, headings, clock, day, ago, KIND_WORD, reducedMotion };
})();
