#!/usr/bin/env node
// Deterministic check of the Weave pages (docs/design/weave-view.md section 8): runs
// crates/bracken/assets/view/{common,weave}.js in Node's vm module with a minimal mock DOM and a mock
// fetch that answers from fixed /api/weave answers, with no browser, server or dependency.
//
// Run: node crates/bracken/tests/weave_view_check.js
"use strict";

const assert = require("assert");
const fs = require("fs");
const path = require("path");
const vm = require("vm");

const VIEW_DIR = path.resolve(__dirname, "../assets/view");
const SOURCES = ["common.js", "weave.js"].map((f) => [f, fs.readFileSync(path.join(VIEW_DIR, f), "utf8")]);

// A distinct 64-hex id whose short form (its first 12 digits) is distinct too.
const id = (n) => n.toString(16).padStart(4, "0").repeat(16);
const HOSTILE = "</script><img src=x onerror=alert(1)> & \u001b[2K\u202etxt.exe \"quoted\"";

// ---- A minimal DOM ----

class Node {}
class Text extends Node {
  constructor(t) { super(); this.data = String(t); }
  get textContent() { return this.data; }
}
class El extends Node {
  constructor(tag) { super(); this.tagName = tag.toUpperCase(); this.children = []; this.attrs = {}; this.on = {}; this.className = ""; this.disabled = false; }
  append(...cs) { for (const c of cs) this.children.push(c instanceof Node ? c : new Text(c)); }
  appendChild(c) { this.append(c); return c; }
  replaceChildren(...cs) { this.children = []; this.append(...cs); }
  replaceWith(...cs) { this.replacedWith = cs; }
  remove() { this.removed = true; }
  setAttribute(k, v) { this.attrs[k] = String(v); }
  getAttribute(k) { return this.attrs[k] ?? null; }
  removeAttribute(k) { delete this.attrs[k]; }
  addEventListener(ev, fn) { (this.on[ev] ||= []).push(fn); }
  get textContent() { return this.children.map((c) => c.textContent).join(""); }
  set textContent(t) { this.children = []; if (t !== "") this.append(new Text(t)); }
  set innerHTML(_) { throw new Error("innerHTML is never set"); }
  get classList() {
    const el = this;
    return { add(c) { el.className = `${el.className} ${c}`.trim(); }, remove(c) { el.className = el.className.split(" ").filter((x) => x !== c).join(" "); }, toggle() {}, contains(c) { return el.className.split(" ").includes(c); } };
  }
  get style() { return {}; }
  *walk() { yield this; for (const c of this.children) if (c instanceof El) yield* c.walk(); }
}

// ---- One page load, against `answer(path)` ----

/**
 * Loads the scripts with location.hash `hash`; `answer(path)` gives [status, body, headers] for each fetch.
 * Resolves when the page has rendered, with the page element and what was fetched.
 */
async function load(hash, answer) {
  const ids = { "data-note": new El("span"), page: new El("main") };
  const listeners = {};
  const fetched = [];
  const errors = [];
  const location = {
    _hash: hash,
    get hash() { return this._hash; },
    set hash(v) { this._hash = v.startsWith("#") ? v : `#${v}`; (listeners.hashchange || []).forEach((f) => f()); },
  };
  const ctx = vm.createContext({
    window: { matchMedia: () => ({ matches: true, addEventListener() {} }), addEventListener: (ev, fn) => (listeners[ev] ||= []).push(fn), scrollTo() {}, location },
    document: {
      documentElement: new El("html"),
      createElement: (t) => new El(t),
      createElementNS: (_, t) => new El(t),
      createTextNode: (t) => new Text(t),
      getElementById: (i) => ids[i] ?? null,
      addEventListener() {},
      dispatchEvent() {},
      querySelector: () => null,
      querySelectorAll: () => [],
    },
    location,
    Node,
    console: { ...console, error: (...a) => errors.push(a.join(" ")) },
    fetch: async (p) => {
      fetched.push(p);
      const [status, body, headers = {}] = answer(p);
      return { ok: status === 200, status, headers: { get: (k) => headers[k] ?? null }, json: async () => JSON.parse(JSON.stringify(body)) };
    },
    URLSearchParams, encodeURIComponent, setTimeout, clearTimeout, queueMicrotask, Date, Array, String, Number, Object, Math, RegExp, JSON, Promise, Error,
  });
  ctx.globalThis = ctx;
  for (const [file, src] of SOURCES) new vm.Script(src, { filename: file }).runInContext(ctx);
  const page = ids.page;
  const start = Date.now();
  while (!page.children.length) {
    if (Date.now() - start > 20000) throw new Error(`never rendered ${hash}`);
    await new Promise((r) => setTimeout(r, 5));
  }
  assert.deepStrictEqual(errors, [], `${hash}: script errors`);
  return { page, note: ids["data-note"], fetched, location };
}

/** Every element: never a link, script or image; every attribute set through h(). */
function safe(page, name) {
  for (const el of page.walk()) {
    assert.strictEqual(el.attrs.href, undefined, `${name}: an href`);
    assert.ok(!["A", "SCRIPT", "IMG", "IFRAME"].includes(el.tagName), `${name}: a <${el.tagName}>`);
  }
}
const marks = (page) => [...page.walk()].filter((e) => e.className.includes("invisible")).map((e) => e.textContent);
const buttons = (page) => [...page.walk()].filter((e) => e.tagName === "BUTTON");

// ---- Fixtures, shaped as the API answers ----

const LINE = id(1);
const D1 = id(2);
const D2 = id(3);
const V1 = id(4);
const list = (items, total = items.length) => ({ items, total, more: total > items.length });
const policy = (version, name) => ({
  version, author: id(9), author_name: "alice", name,
  integrators: [{ agent: id(9), name: "alice" }], integrators_total: 1,
  validators: [], validators_total: 0, goal_setters: [], goal_setters_total: 0,
  checks: [{ check: "test", argv: ["cargo", "test"], argv_total: 2, method: "cargo test", executor: null }], checks_total: 1,
  guardrails: { max_known: 3, max_age: 5, protected: [], protected_total: 0 }, owner_decision: id(10),
});
const head = (d, checks) => ({ decision: d, checks });
const counted = (check, extra = {}) => ({ check, method: check, green: true, passes: [{ result: id(20), author: id(9), author_name: "val", attempt: null, passed: true }], passes_total: 1, fails: [], fails_total: 0, replaced: [], replaced_total: 0, ...extra });
const decisionRow = (d, note, extra = {}) => ({
  decision: d, author: id(9), author_name: "alice", line: LINE, manifest: `blake3:${id(30)}`,
  parents: [], parents_total: 0, proposals: [], proposals_total: 0, resolutions: [], resolutions_total: 0,
  goals: [], goals_total: 0, answers: [], answers_total: 0, breakage: [], breakage_total: 0, note, source: null, ...extra,
});
const home = (extra = {}) => ({
  weave: true, marker: id(40), root: id(9), root_name: "alice", marker_author: id(9), default_line: LINE,
  default: { line: LINE, name: "main", heads: [{ decision: D2, manifest: `blake3:${id(30)}` }], forked: false, green: { state: "one", heads: [] }, open_objections: 0 },
  lines: list([{ line: LINE, name: "main", author: id(9), author_name: "alice", default: true, reach: "name", decisions: 2 }]),
  problems: list([]), unreadable: list([]), ignored_versions: list([]),
  ...extra,
});
const lineAnswer = (extra = {}) => ({
  line: LINE, name: "main", author: id(9), author_name: "alice", default: true, decisions: 2, diverged: false,
  heads: [{ decision: D2, manifest: `blake3:${id(30)}` }], forked: false,
  green: { state: "one", heads: [head(D2, [counted("test")])] }, open_objections: 0,
  current: list([policy(V1, "main")]), versions: list([policy(V1, "main")]), goals: list([]),
  policy: { checks: list(policy(V1).checks), integrators: list(policy(V1).integrators), validators: list([]), goal_setters: list([]), protected: list([]) },
  ...extra,
});
const decisionAnswer = (extra = {}) => ({
  ...decisionRow(D2, HOSTILE), parents: [D1], verdict: "qualifies", line_name: "main", policy: V1,
  counted: list([counted("test")]), reviews: list([]), ...extra,
});
const answers = (table) => (p) => {
  for (const [prefix, reply] of table) if (p.startsWith(prefix)) return typeof reply === "function" ? reply(p) : [200, reply];
  return [404, { error: `no fixture for ${p}` }];
};

// ---- Checks ----

const checks = [];
const check = (name, fn) => checks.push([name, fn]);

check("home shows what weave check lists: problems, unreadable records and ignored versions (finding 48a5414cb94e)", async () => {
  const unreadable = { id: id(50), kind: "decision", line: LINE, why: "its payload doesn't decode" };
  const { page, note } = await load("", answers([["/api/weave", home({ unreadable: list([unreadable]), ignored_versions: list([id(51)]) })]]));
  const text = page.textContent;
  assert.ok(text.includes("What weave check would list"), text);
  assert.ok(text.includes("Records that can't be read") && text.includes("its payload doesn't decode"), text);
  assert.ok(text.includes("Ignored policy versions") && text.includes(id(51).slice(0, 12)), text);
  assert.strictEqual(note.textContent, "");
  safe(page, "home");
});

check("home with only ignored versions still lists them", async () => {
  const { page } = await load("", answers([["/api/weave", home({ ignored_versions: list([id(52)]) })]]));
  assert.ok(page.textContent.includes(id(52).slice(0, 12)));
});

check("a line's decision list marks a bidi control in a note (finding 2a8558fd62c8)", async () => {
  const { page } = await load(`#line/${LINE}`, answers([
    [`/api/weave/line/${LINE}`, lineAnswer()],
    [`/api/weave/log/${LINE}`, { list: "decisions", ...list([decisionRow(D2, HOSTILE), decisionRow(D1, "first")]) }],
  ]));
  const m = marks(page);
  assert.ok(m.includes("U+202E"), `marks: ${m}`);
  assert.ok(m.includes("\\u{1b}"), `marks: ${m}`);
  assert.ok(page.textContent.includes("</script><img src=x onerror=alert(1)>"), "the note is text");
  assert.ok(!page.textContent.includes("\u202e"), "no raw bidi control reaches the page");
  safe(page, "line");
});

check("a merge's count is its parents' total, not the 5 a row carries (independent note 3)", async () => {
  const parents = [id(60), id(61), id(62), id(63), id(64)];
  const { page } = await load(`#line/${LINE}`, answers([
    [`/api/weave/line/${LINE}`, lineAnswer()],
    [`/api/weave/log/${LINE}`, { list: "decisions", ...list([decisionRow(D2, "a merge", { parents, parents_total: 7 })]) }],
  ]));
  assert.ok(page.textContent.includes("merges 7"), page.textContent);
});

check("a forked line shows each head's checks; a diverged one each current version (independent notes 1 and 2)", async () => {
  const other = id(70);
  const { page } = await load(`#line/${LINE}`, answers([
    [`/api/weave/line/${LINE}`, lineAnswer({
      forked: true, diverged: true, heads: [{ decision: D2 }, { decision: other }],
      green: { state: "undefined", heads: [head(D2, null), head(other, null)] },
      current: list([policy(V1, "main"), policy(id(71), "main, the other")]), policy: { checks: null, integrators: null, validators: null, goal_setters: null, protected: null },
      open_objections: null,
    })],
    [`/api/weave/log/${LINE}`, { list: "decisions", ...list([]) }],
  ]));
  const text = page.textContent;
  assert.ok(text.includes(`Checks on head ${D2.slice(0, 12)}`) && text.includes(`Checks on head ${other.slice(0, 12)}`), text);
  assert.ok(text.includes(V1.slice(0, 12)) && text.includes(id(71).slice(0, 12)), text);
  assert.ok(text.includes("No current policy, so nothing is counted."), text);
});

check("a line's one current policy pages its checks with More, by check name", async () => {
  const many = Array.from({ length: 50 }, (_, i) => ({ check: `c${i}`, argv: ["run"], argv_total: 1, method: `c${i}`, executor: null }));
  const { page, fetched } = await load(`#line/${LINE}`, answers([
    [`/api/weave/line/${LINE}?list=checks`, { list: "checks", ...list([{ check: "c50", argv: ["run"], argv_total: 1, method: "c50", executor: null }]) }],
    [`/api/weave/line/${LINE}`, lineAnswer({ policy: { checks: list(many, 51), integrators: list([]), validators: list([]), goal_setters: list([]), protected: list([]) } })],
    [`/api/weave/log/${LINE}`, { list: "decisions", ...list([]) }],
  ]));
  const more = buttons(page).find((b) => b.textContent === "More (51 in all)");
  assert.ok(more, "a More button for the checks");
  await more.on.click[0]();
  assert.ok(fetched.some((p) => p.includes("list=checks") && p.includes("after=c49")), fetched.join("\n"));
  assert.ok(page.textContent.includes("c50"));
});

check("a goal whose binding is unknown says so, not that it doesn't bind (round 2, note 2)", async () => {
  const goal = { goal: id(80), link: id(81), statement: "keep it fast", author: id(9), author_name: "alice", linker: id(9), linker_name: "alice", binds: null };
  const { page } = await load(`#line/${LINE}`, answers([
    [`/api/weave/line/${LINE}`, lineAnswer({ goals: list([goal]) })],
    [`/api/weave/log/${LINE}`, { list: "decisions", ...list([]) }],
  ]));
  assert.ok(page.textContent.includes("binding unknown"), page.textContent);
  assert.ok(!page.textContent.includes("doesn't bind"));
});

check("a diverged policy's current versions page past the first 50 (round 2, note 4)", async () => {
  const versions = Array.from({ length: 50 }, (_, i) => policy(id(100 + i), "main"));
  const { page, fetched } = await load(`#line/${LINE}`, answers([
    [`/api/weave/line/${LINE}?list=current`, { list: "current", ...list([policy(id(150), "main")]) }],
    [`/api/weave/line/${LINE}`, lineAnswer({ diverged: true, current: list(versions, 51), policy: { checks: null, integrators: null, validators: null, goal_setters: null, protected: null } })],
    [`/api/weave/log/${LINE}`, { list: "decisions", ...list([]) }],
  ]));
  const more = buttons(page).find((b) => b.textContent === "More (51 in all)");
  assert.ok(more, "a More button for the current versions");
  await more.on.click[0]();
  assert.ok(fetched.some((p) => p.includes("list=current") && p.includes(`after=${id(149)}`)), fetched.join("\n"));
});

check("a decision with no current policy says nothing is counted (finding 08c43e704dff)", async () => {
  const { page } = await load(`#decision/${D2}`, answers([[`/api/weave/decision/${D2}`, decisionAnswer({ counted: null })]]));
  assert.ok(page.textContent.includes("No current policy, so nothing is counted."), page.textContent);
  assert.ok(!page.textContent.includes("The policy names no checks."));
});

check("a decision's counted checks page past the first 50 (independent note 4), and a shortened row says so", async () => {
  const first = Array.from({ length: 50 }, (_, i) => counted(`c${i}`, i === 0 ? { cut: true } : {}));
  const { page, fetched } = await load(`#decision/${D2}`, answers([
    [`/api/weave/decision/${D2}?list=counted`, { list: "counted", ...list([counted("c50")]) }],
    [`/api/weave/decision/${D2}`, decisionAnswer({ counted: list(first, 51) })],
  ]));
  assert.ok(page.textContent.includes("(shortened)"));
  const more = buttons(page).find((b) => b.textContent === "More (51 in all)");
  assert.ok(more, "a More button for counted");
  await more.on.click[0]();
  assert.ok(fetched.some((p) => p.includes("list=counted") && p.includes("after=c49")), fetched.join("\n"));
});

check("the decision page shows hostile text as text, with invisibles marked", async () => {
  const { page } = await load(`#decision/${D2}`, answers([[`/api/weave/decision/${D2}`, decisionAnswer()]]));
  assert.ok(page.textContent.includes("</script><img src=x onerror=alert(1)>"));
  assert.ok(marks(page).includes("U+202E"));
  safe(page, "decision");
});

check("Default_Ignorable_Code_Point and U+2028/U+2029 line/paragraph separators are marked, not hidden (finding f9e80dd8ad15)", async () => {
  const smuggled = "Run the tests.\u206f\u{e0100}\u3164\u2028\u2029";
  const { page } = await load(`#decision/${D2}`, answers([[`/api/weave/decision/${D2}`, decisionAnswer({ note: smuggled })]]));
  const m = marks(page);
  assert.ok(m.includes("U+206F"), `marks: ${m}`);
  assert.ok(m.includes("U+E0100"), `marks: ${m}`);
  assert.ok(m.includes("U+3164"), `marks: ${m}`);
  assert.ok(m.includes("U+2028"), `marks: ${m}`);
  assert.ok(m.includes("U+2029"), `marks: ${m}`);
  assert.ok(!page.textContent.includes("\u206f") && !page.textContent.includes("\u{e0100}") && !page.textContent.includes("\u3164") && !page.textContent.includes("\u2028") && !page.textContent.includes("\u2029"));
  safe(page, "decision");
});

check("while the view reads its Weave records the page waits, then shows them", async () => {
  let n = 0;
  const { page, fetched } = await load("", (p) =>
    ++n <= 2 ? [503, { error: "reading the Weave records: try again in a moment" }, { "Retry-After": "1" }] : [200, home()]);
  assert.ok(page.textContent.includes("Every line"), page.textContent);
  assert.strictEqual(fetched.length, 3);
});

check("a Weave state that failed says why at once, and the status note is cleared (independent note 5)", async () => {
  const why = "the replica changed and couldn't be read again, so the Weave pages are unavailable until it can: x";
  const { page, note, fetched } = await load("", () => [503, { error: why }, { "Retry-After": "2" }]);
  assert.ok(page.textContent.includes(why), page.textContent);
  assert.strictEqual(fetched.length, 1, "not retried");
  assert.strictEqual(note.textContent, "");
});

check("a replica without Weave says so and clears the status note", async () => {
  const { page, note } = await load("", answers([["/api/weave", { weave: false, why: "this replica has no Weave root (weave-root)" }]]));
  assert.ok(page.textContent.includes("No Weave records here"));
  assert.strictEqual(note.textContent, "");
});

// ---- Trees and files (PR (c)) ----

const MANIFEST = `blake3:${id(200)}`;
const fileRow = (name, extra = {}) => ({ name, dir: false, path: name, mode: 0o100644, symlink: false, size: 12, hash: `blake3:${id(201)}`, held: true, ...extra });
const treeAnswer = (children, extra = {}) => ({ manifest: MANIFEST, dir: "", files: children.length, complete: true, children: list(children), missing: list([]), ...extra });
const fileAnswer = (path, extra) => ({ manifest: MANIFEST, path, mode: 0o100644, symlink: false, size: 12, hash: `blake3:${id(201)}`, ...extra });
const rows = (page) => [...page.walk()].filter((e) => e.tagName === "UL" && e.className.includes("source")).flatMap((ul) => ul.children);

check("a decision's tree lists directories then files; a path goes out encoded and comes back as text", async () => {
  const odd = "odd dir/x‮y & ?#.txt";
  const { page, fetched, location } = await load(`#tree/${D2}/`, answers([
    [`/api/weave/tree/${D2}?dir=odd%20dir`, treeAnswer([fileRow("x‮y & ?#.txt", { path: odd })], { dir: "odd dir" })],
    [`/api/weave/file/${D2}?path=${encodeURIComponent(odd)}`, fileAnswer(odd, { shown: "text", text: "one\n", lines: 1 })],
    [`/api/weave/tree/${D2}`, treeAnswer([{ name: "odd dir", dir: true, files: 1 }, fileRow("README.md")])],
  ]));
  assert.ok(page.textContent.includes("odd dir/") && page.textContent.includes("README.md"), page.textContent);
  const dir = buttons(page).find((b) => b.textContent === "odd dir/");
  dir.on.click[0]();
  assert.strictEqual(location.hash, `#tree/${D2}/odd%20dir`);
  await new Promise((r) => setTimeout(r, 20));
  assert.ok(fetched.includes(`/api/weave/tree/${D2}?dir=odd%20dir`), fetched.join("\n"));
  assert.ok(marks(page).includes("U+202E"), `the file's name is marked: ${marks(page)}`);
  const f = buttons(page).find((b) => b.textContent.includes(".txt"));
  f.on.click[0]();
  assert.strictEqual(location.hash, `#file/${D2}/${encodeURIComponent(odd)}`);
  await new Promise((r) => setTimeout(r, 20));
  assert.ok(fetched.includes(`/api/weave/file/${D2}?path=${encodeURIComponent(odd)}`), fetched.join("\n"));
  safe(page, "tree");
});

check("a file's text is numbered rows of text: markup is text, and invisibles are marked", async () => {
  const text = "<script>alert(1)</script>\n‮reversed\n\tindented\n";
  const { page } = await load(`#file/${D2}/page.html`, answers([[`/api/weave/file/${D2}?path=page.html`, fileAnswer("page.html", { shown: "text", text, lines: 3 })]]));
  const r = rows(page);
  assert.strictEqual(r.length, 3, "3 lines, the final newline ends the last");
  assert.strictEqual(r[0].children[1].textContent, "<script>alert(1)</script>");
  assert.strictEqual(r[2].children[0].textContent, "3");
  assert.ok(marks(page).includes("U+202E"));
  safe(page, "file");
});

check("a megabyte of newlines renders 5,000 lines at a time, from the text already held (finding f3ec9bbabd28)", async () => {
  const text = "\n".repeat(1 << 20);
  const { page, fetched } = await load(`#file/${D2}/nl.txt`, answers([[`/api/weave/file/${D2}?path=nl.txt`, fileAnswer("nl.txt", { size: 1 << 20, shown: "text", text, lines: 1 << 20 })]]));
  assert.strictEqual(rows(page).length, 5000);
  const more = buttons(page).find((b) => b.textContent.startsWith("Show 5000 more lines"));
  assert.ok(more, "a button for the next 5,000");
  more.on.click[0]();
  assert.strictEqual(rows(page).length, 10000);
  assert.strictEqual(fetched.length, 1, "more lines need no new request");
  const elements = [...page.walk()].length;
  assert.ok(elements < 30100, `the page holds only what it shows: ${elements} elements`);
});

check("a 1 MiB line of control characters is a few elements, every one still marked (finding 3c69d509671e)", async () => {
  const text = "\u0001".repeat(1 << 20);
  const { page } = await load(`#file/${D2}/ctl`, answers([[`/api/weave/file/${D2}?path=ctl`, fileAnswer("ctl", { size: 1 << 20, shown: "text", text, lines: 1 })]]));
  const elements = [...page.walk()].length;
  assert.ok(elements < 400, `${elements} elements`);
  assert.strictEqual(marks(page).filter((m) => m === "\\u{1}").length, 256, "256 marks as elements");
  assert.ok(page.textContent.includes(`+${(1 << 20) - 256} more below marked as [U+XXXX]`));
  assert.ok(page.textContent.includes("[\\u{1}][\\u{1}]"), "the rest marked in the text");
  assert.ok(!page.textContent.includes("\u0001"), "no raw control reaches the page");
});

check("a 1 MiB symlink target of control characters is a few elements (finding 3c69d509671e)", async () => {
  const text = "\u0001".repeat(1 << 20);
  const { page } = await load(`#file/${D2}/link`, answers([[`/api/weave/file/${D2}?path=link`, fileAnswer("link", { symlink: true, mode: 0o120000, size: 1 << 20, shown: "symlink", text })]]));
  const elements = [...page.walk()].length;
  assert.ok(elements < 400, `${elements} elements`);
  assert.ok(!page.textContent.includes("\u0001"));
});

check("5,000 short lines of control characters are bounded per batch, not per line", async () => {
  const text = ("\u0001".repeat(200) + "\n").repeat(5000);
  const { page } = await load(`#file/${D2}/ctl`, answers([[`/api/weave/file/${D2}?path=ctl`, fileAnswer("ctl", { size: text.length, shown: "text", text, lines: 5000 })]]));
  const spans = [...page.walk()].filter((e) => e.className.includes("invisible")).length;
  assert.ok(spans <= 2000 + 5000, `${spans} mark spans for 1,000,000 controls`);
  assert.strictEqual(rows(page).length, 5000);
  assert.ok(!page.textContent.includes("\u0001"));
});

check("files that can't be shown are named with why, never shown", async () => {
  for (const [shownAs, extra, says] of [
    ["binary", {}, "isn't text"],
    ["binary", { symlink: true, mode: 0o120000 }, "Its target isn't text"],
    ["oversized", { size: 2 << 20 }, "1 MiB cap"],
    ["missing", {}, "doesn't hold this file"],
  ]) {
    const { page } = await load(`#file/${D2}/f`, answers([[`/api/weave/file/${D2}?path=f`, fileAnswer("f", { shown: shownAs, ...extra })]]));
    assert.ok(page.textContent.includes(says), `${shownAs}: ${page.textContent}`);
    assert.strictEqual(rows(page).length, 0);
  }
  const { page } = await load(`#file/${D2}/link`, answers([[`/api/weave/file/${D2}?path=link`, fileAnswer("link", { symlink: true, mode: 0o120000, shown: "symlink", text: "src/lib.rs" })]]));
  assert.ok(page.textContent.includes("Symlink to") && page.textContent.includes("src/lib.rs"));
});

check("a tree route with a bad record or a path that doesn't decode is the home page, unfetched", async () => {
  for (const hash of [`#tree/../../etc/x`, `#file/${D2}/%E0%A4%A`, `#tree/blake3:zz/`]) {
    const { fetched } = await load(hash, answers([["/api/weave", home()]]));
    assert.deepStrictEqual(fetched, ["/api/weave"], `${hash}: ${fetched}`);
  }
});

// ---- History and diffs (PR (d)) ----

const ODD = "odd/<b>‮x.txt";
const ENC = encodeURIComponent(ODD);
const value = (n, mode = "100644") => ({ hash: `blake3:${id(n)}`, mode });
const histRow = (d, kind, parent, extra = {}) => ({ decision: d, author: id(9), author_name: "alice", parent, parent_on_line: true, kind, before: value(40), after: value(41), ...extra });
const diffRows = (page) => [...page.walk()].filter((e) => e.tagName === "UL" && e.className.includes("diff")).flatMap((ul) => ul.children);

check("a file's history lists each change, links each to its diff, and says which has no parent", async () => {
  const D3 = id(5);
  const answer = list([
    histRow(D3, "modified", D2, { parent_on_line: false }),
    histRow(D2, "mode changed", D1, { before: value(40), after: value(40, "100755") }),
    histRow(D1, "added", null, { before: null }),
  ]);
  const { page, fetched, location } = await load(`#history/${LINE}/${ENC}`, answers([[`/api/weave/history/${LINE}?path=${ENC}`, answer]]));
  assert.deepStrictEqual(fetched, [`/api/weave/history/${LINE}?path=${ENC}&limit=50`]);
  safe(page, "history");
  assert.ok(marks(page).includes("U+202E"), "the path's bidi control is marked");
  assert.ok(page.textContent.includes("odd/<b>"), "markup in a path is text");
  assert.ok(page.textContent.includes("3 changes"));
  assert.ok(page.textContent.includes(`100644 ${id(40).slice(0, 12)}`), "a value's mode and hash");
  assert.ok(page.textContent.includes("absent → 100644"), "the root compares with an absent file");
  assert.ok(page.textContent.includes("the line's first version"));
  assert.ok(page.textContent.includes("against a parent on another line"));
  const toDiff = buttons(page).find((b) => b.textContent === "the diff");
  toDiff.on.click[0]();
  assert.strictEqual(location.hash, `#diff/${D1}/${D2}/${ENC}`, "the path goes out as one encoded part");
});

check("a diff lists its files, each a button to that file's diff, and says which aren't held", async () => {
  const files = list([
    { path: ODD, kind: "modified", before: value(40), after: value(41), not_held: false },
    { path: "gone", kind: "deleted", before: value(42), after: null, not_held: true },
  ], 3);
  const { page, fetched, location } = await load(`#diff/${D1}/${D2}`, answers([[`/api/weave/diff?`, { a: MANIFEST, b: MANIFEST, files }]]));
  assert.deepStrictEqual(fetched, [`/api/weave/diff?a=${D1}&b=${D2}`], "the first 50 come in the answer, unpaged (finding fb21c13db9b1)");
  safe(page, "diff list");
  assert.ok(marks(page).includes("U+202E"));
  assert.ok(page.textContent.includes("3 files") && page.textContent.includes("not held here"));
  const more = buttons(page).find((b) => b.textContent.startsWith("More"));
  assert.ok(more, "the rest by paging");
  more.on.click[0]();
  await new Promise((r) => setTimeout(r, 20));
  assert.strictEqual(fetched[1], `/api/weave/diff?a=${D1}&b=${D2}&list=files&after=gone&limit=50`, "a next page names its list");
  buttons(page).find((b) => b.textContent === "gone").on.click[0]();
  assert.strictEqual(location.hash, `#diff/${D1}/${D2}/gone`);
});

check("a file's diff is rows of text: markup is text, invisibles marked, each line classed by what it is", async () => {
  const unified = `--- a/${ODD}\n+++ b/${ODD}\n@@ -1,2 +1,2 @@\n <script>alert(1)</script>\n--- removed, though it starts like a head\n+‮added\n`;
  const { page } = await load(`#diff/${D1}/${D2}/${ENC}`, answers([[`/api/weave/diff?`, { a: MANIFEST, b: MANIFEST, path: ODD, kind: "modified", before: value(40), after: value(41), shown: "text", lines: 6, unified }]]));
  safe(page, "diff file");
  const r = diffRows(page);
  assert.deepStrictEqual(r.map((li) => li.className), ["head", "head", "hunk", "", "del", "add"]);
  assert.strictEqual(r[3].textContent, " <script>alert(1)</script>");
  assert.ok(marks(page).includes("U+202E"));
  assert.ok(!page.textContent.includes("‮"), "no raw bidi control reaches the page");
});

check("an empty file added has no hunk: its two lines are head, not a removal and an addition (independent note 2)", async () => {
  const unified = "--- a/empty\n+++ b/empty\n";
  const { page } = await load(`#diff/${D1}/${D2}/empty`, answers([[`/api/weave/diff?`, { a: MANIFEST, b: MANIFEST, path: "empty", kind: "added", before: null, after: value(41), shown: "text", lines: 2, unified }]]));
  assert.deepStrictEqual(diffRows(page).map((li) => li.className), ["head", "head"]);
});

check("a merge's what changed diffs against its parent on its own line, not the first by id (security N1)", async () => {
  const onLine = id(6);
  const { page, location } = await load(`#decision/${D2}`, answers([[`/api/weave/decision/${D2}`, decisionAnswer({ parents: [D1, onLine], compared_with: onLine })]]));
  buttons(page).find((b) => b.textContent === "what changed").on.click[0]();
  assert.strictEqual(location.hash, `#diff/${onLine}/${D2}`);
});

check("a long diff renders 5,000 lines at a time, from the text already held", async () => {
  const unified = "@@ -1 +1 @@\n" + "+x\n".repeat(12000);
  const { page, fetched } = await load(`#diff/${D1}/${D2}/f`, answers([[`/api/weave/diff?`, { a: MANIFEST, b: MANIFEST, path: "f", kind: "modified", before: value(40), after: value(41), shown: "text", lines: 12001, unified }]]));
  assert.strictEqual(diffRows(page).length, 5000);
  buttons(page).find((b) => b.textContent.startsWith("Show 5000 more lines")).on.click[0]();
  assert.strictEqual(diffRows(page).length, 10000);
  assert.strictEqual(fetched.length, 1, "more lines need no new request");
});

check("a diff with no text says why, never shows a side", async () => {
  for (const [why, says] of [
    ["same", "same in both trees"],
    ["mode_only", "Only its mode changed"],
    ["binary", "isn't text"],
    ["oversized", "1 MiB cap"],
    ["missing", "doesn't hold a side"],
    ["too_large_to_diff", "too long to diff"],
  ]) {
    const { page } = await load(`#diff/${D1}/${D2}/f`, answers([[`/api/weave/diff?`, { a: MANIFEST, b: MANIFEST, path: "f", kind: null, before: value(40), after: value(40), shown: why }]]));
    assert.ok(page.textContent.includes(says), `${why}: ${page.textContent}`);
    assert.strictEqual(diffRows(page).length, 0);
  }
});

check("a file links to its history on the decision's line and to its diff against the decision before", async () => {
  const { page, location } = await load(`#file/${D2}/${ENC}`, answers([[`/api/weave/file/${D2}?`, fileAnswer(ODD, { shown: "text", text: "x\n", lines: 1, decision: { decision: D2, line: LINE, parent: D1 } })]]));
  buttons(page).find((b) => b.textContent === "every change to it on this line").on.click[0]();
  assert.strictEqual(location.hash, `#history/${LINE}/${ENC}`);
  buttons(page).find((b) => b.textContent === "its diff against the decision before").on.click[0]();
  assert.strictEqual(location.hash, `#diff/${D1}/${D2}/${ENC}`);
});

check("a history or diff route with a bad id, no path, or a path that doesn't decode is the home page, unfetched", async () => {
  for (const hash of [`#history/${LINE}`, `#history/${LINE}/%E0%A4%A`, `#history/not-a-line/f`, `#diff/${D1}`, `#diff/${D1}/zz/f`, `#diff/${D1}/${D2}/%E0%A4%A`]) {
    const { fetched } = await load(hash, answers([["/api/weave", home()]]));
    assert.deepStrictEqual(fetched, ["/api/weave"], `${hash}: ${fetched}`);
  }
});

// ---- Proposals and the conflict preview (PR (e)) ----

const P1 = id(7);
const P2 = id(8);
const R1 = id(9);
const propRow = (p, status, extra = {}) => ({ proposal: p, status, why: null, decision: null, author: id(9), author_name: "alice", line: LINE, base: D1, manifest: MANIFEST, change: `blake3:${id(60)}`, summary: "fix it", ...extra });
const conflict = (path, lines, extra = {}) => ({ path, base: value(40), into: value(41), from: value(42), lines, ranges: [], ranges_total: 0, resolutions: [], resolutions_total: 0, settled_by: null, ...extra });
const proposalAnswer = (extra = {}) => ({
  ...propRow(P1, "open", { summary: HOSTILE }), integrated_by: null, change_held: true,
  change: list([{ path: ODD, before: value(40), after: value(41) }]), reviews: list([]), objections: list([]),
  preview: { head: D2, items: [], total: 0, more: false, settled: 3 }, preview_why: null, ...extra,
});

check("a line's proposals list each with its status, filter by status, and mark hostile text", async () => {
  const rows = list([propRow(P1, "open", { summary: HOSTILE }), propRow(P2, "invalid", { why: "its change isn't ‮the change" })]);
  const { page, fetched, location } = await load(`#proposals/${LINE}`, answers([[`/api/weave/proposals/${LINE}`, rows]]));
  assert.deepStrictEqual(fetched, [`/api/weave/proposals/${LINE}?limit=50`]);
  safe(page, "proposals");
  assert.ok(page.textContent.includes("2 proposals") && page.textContent.includes("</script><img"), "markup is text");
  assert.ok(marks(page).includes("U+202E"));
  buttons(page).find((b) => b.textContent === "open").on.click[0]();
  assert.strictEqual(location.hash, `#proposals/${LINE}/open`);
  const filtered = await load(`#proposals/${LINE}/open`, answers([[`/api/weave/proposals/${LINE}`, list([propRow(P1, "open")])]]));
  assert.deepStrictEqual(filtered.fetched, [`/api/weave/proposals/${LINE}?status=open&limit=50`]);
  assert.ok(filtered.page.textContent.includes("1 proposal, open"));
});

check("a proposal's preview names each conflict and why, pages conflicts by path and resolutions by conflict", async () => {
  const offered = [{ resolution: R1, author: id(9), author_name: "integrator", integrator: true, result: value(41) }];
  const items = [
    conflict(ODD, "conflicts", { ranges: [[1, 1], [4, 6]], ranges_total: 3, resolutions: offered, resolutions_total: 11, settled_by: R1 }),
    conflict("b", "clean", { resolutions: offered, resolutions_total: 1, settled_by: R1, settled_by_held: false }), conflict("c", "not_text"), conflict("d", "over_view_cap"), conflict("e", "mode"),
  ];
  const answer = proposalAnswer({ preview: { head: D2, items, total: 30, more: true, settled: 3 } });
  const { page, fetched, location } = await load(`#proposal/${P1}`, answers([[`/api/weave/proposal/${P1}?list=resolutions`, list([], 11)], [`/api/weave/proposal/${P1}?list=conflicts`, list([])], [`/api/weave/proposal/${P1}`, answer]]));
  safe(page, "proposal");
  const text = page.textContent;
  for (const says of ["conflict at base lines 1, 4–6 and 1 more", "merge cleanly", "no line merge", "1 MiB cap", "its modes don't", "30 conflicts", "Integrate would try", "merged paths collide", "an integrator of the line"]) {
    assert.ok(text.includes(says), `${says}: ${text.slice(0, 2000)}`);
  }
  assert.ok(text.includes("Its result isn't held here, so integrate would refuse"), "a resolution integrate would refuse (security note 2)");
  assert.ok(marks(page).includes("U+202E"), "a path's bidi control is marked");
  assert.ok(text.includes("</script><img"), "the summary is text");
  const mores = buttons(page).filter((b) => b.textContent.startsWith("More"));
  assert.strictEqual(mores.length, 2, "more resolutions, and more conflicts");
  mores[0].on.click[0]();
  mores[1].on.click[0]();
  await new Promise((r) => setTimeout(r, 20));
  assert.ok(fetched.includes(`/api/weave/proposal/${P1}?list=resolutions&after=${R1}&limit=50&path=${ENC}`), fetched.join("\n"));
  assert.ok(fetched.includes(`/api/weave/proposal/${P1}?list=conflicts&after=e`), "a conflicts page asks for no limit: 20 at most");
  buttons(page).find((b) => b.textContent.startsWith("odd/<b>")).on.click[0]();
  assert.strictEqual(location.hash, `#diff/${D1}/${P1}/${ENC}`, "each path diffs the base against the proposal");
});

check("a proposal with no preview says why; one whose line has no single policy lists no objections", async () => {
  const answer = proposalAnswer({ status: "open", preview: null, preview_why: "the line has 2 heads, so integrate would refuse", objections: null });
  const { page } = await load(`#proposal/${P1}`, answers([[`/api/weave/proposal/${P1}`, answer]]));
  assert.ok(page.textContent.includes("No preview: the line has 2 heads"));
  assert.ok(page.textContent.includes("no single current policy"));
  const integrated = proposalAnswer({ status: "integrated", decision: D2, integrated_by: { decision: D2, note: "took ‮it" }, preview: null, preview_why: "it isn't open" });
  const done = await load(`#proposal/${P1}`, answers([[`/api/weave/proposal/${P1}`, integrated]]));
  assert.ok(done.page.textContent.includes("The integrator's note") && marks(done.page).includes("U+202E"));
});

check("a decision links to the proposals it integrated, and a line to its proposals", async () => {
  const { page, location } = await load(`#decision/${D2}`, answers([[`/api/weave/decision/${D2}`, decisionAnswer({ proposals: [P1] })]]));
  buttons(page).find((b) => b.textContent === P1.slice(0, 12)).on.click[0]();
  assert.strictEqual(location.hash, `#proposal/${P1}`);
  const l = await load(`#line/${LINE}`, answers([[`/api/weave/line/${LINE}`, lineAnswer()], [`/api/weave/log/${LINE}`, list([])]]));
  buttons(l.page).find((b) => b.textContent === "every proposal to this line").on.click[0]();
  assert.strictEqual(l.location.hash, `#proposals/${LINE}`);
});

check("a proposals route with a bad line or status, or a proposal route with a bad id, is the home page, unfetched", async () => {
  for (const hash of [`#proposals/${LINE}/closed`, `#proposals/xyz`, `#proposal/${P1.slice(1)}`, `#proposal/../${P1}`]) {
    const { fetched } = await load(hash, answers([["/api/weave", home()]]));
    assert.deepStrictEqual(fetched, ["/api/weave"], `${hash}: ${fetched}`);
  }
});

// ---- Objections, check results and box logs (PR (f)) ----

const O1 = id(70);
const O2 = id(71);
const RES = id(72);
const LOG = id(73);
const objRow = (o, extra = {}) => ({ objection: o, author: id(9), author_name: "bob", from: null, target: { decision: D1 }, note: HOSTILE, retracted: false, open: true,
  basis: { kind: "evidence", result: RES, check: "test", replaced: false }, allowed: ["fixed", "overridden"], answers: [], answers_total: 0, ...extra });
const objectionsAnswer = (items, extra = {}) => ({ list: "objections", line: LINE, state: "all", ...list(items), target_answers: [], line_answers: 0, ...extra });
const resultRow = (r, extra = {}) => ({ result: r, author: id(9), author_name: "val", manifest: MANIFEST, method: "test true", check: "test", passed: false, attempt: 1,
  retracted: false, validator: true, replaced: false, details: HOSTILE, log: null, ...extra });
const manifestAnswer = (extra = {}) => ({
  manifest: MANIFEST, line: LINE, line_name: "main", results: list([resultRow(RES, { log: LOG })], 2001), counted: list([counted("test")]),
  reviews: list([]), objections: list([]), decisions: list([D1]), proposals: list([]), ...extra,
});

check("a line's objections show each basis, its answers by name, by target and line-wide, and filter by state", async () => {
  const items = [
    objRow(O1, { answers: [{ decision: D2, disposition: "fixed" }], answers_total: 6 }),
    objRow(O2, { open: false, basis: null, allowed: null, retracted: true, target: { proposal: P1, line: LINE, change: `blake3:${id(60)}` } }),
  ];
  const answer = objectionsAnswer(items, { total: 7, more: true, target_answers: [{ target: { decision: D1 }, answers: [{ decision: D2, disposition: "fixed" }], answers_total: 1 }], line_answers: 2 });
  // A later page names a target the first didn't: its answers join the list (independent note 2, round 1).
  const later = objectionsAnswer([objRow(id(77), { target: { manifest_artifact: id(5), manifest: MANIFEST }, basis: { kind: "goal", goal: id(78) } })], { total: 7, target_answers: [{ target: { manifest_artifact: id(5), manifest: MANIFEST }, answers: [{ decision: D2, disposition: "overridden" }], answers_total: 1 }] });
  const { page, fetched, location } = await load(`#objections/${LINE}`, answers([[`/api/weave/objections/${LINE}`, (p) => [200, p.includes("after=") ? later : answer]]]));
  assert.deepStrictEqual(fetched, [`/api/weave/objections/${LINE}?limit=50`]);
  safe(page, "objections");
  const text = page.textContent;
  for (const says of ["7 objections", "open, evidence", "retracted", "answered by fixed, overridden", "and 5 more", "2 decisions answer the line's whole window", "decision " + D1.slice(0, 12)]) {
    assert.ok(text.includes(says), `${says}: ${text.slice(0, 1500)}`);
  }
  assert.ok(text.includes("</script><img") && marks(page).includes("U+202E"), "a hostile note is text, its invisibles marked");
  buttons(page).find((b) => b.textContent.startsWith("More")).on.click[0]();
  await new Promise((r) => setTimeout(r, 20));
  assert.ok(fetched.includes(`/api/weave/objections/${LINE}?after=${O2}&limit=50`), fetched.join("\n"));
  const after = page.textContent;
  assert.ok(after.includes(`manifest ${MANIFEST.slice(7, 19)} answered by `) && after.includes("overridden"), "a later page's target answers are listed");
  assert.ok(after.includes(`for goal ${id(78).slice(0, 12)}`) && after.includes("of test"), "each basis's own detail");
  buttons(page).find((b) => b.textContent === "the failing result").on.click[0]();
  assert.strictEqual(location.hash, `#result/${RES}`);
  location.hash = `objections/${LINE}`;
  const open = await load(`#objections/${LINE}/open`, answers([[`/api/weave/objections/${LINE}`, objectionsAnswer([objRow(O1)], { state: "open" })]]));
  assert.deepStrictEqual(open.fetched, [`/api/weave/objections/${LINE}?state=open&limit=50`]);
  assert.ok(open.page.textContent.includes("1 objection, open"));
});

check("a manifest lists its results with their marks, counted checks, objections and decisions, and pages its results", async () => {
  const replaced = resultRow(id(74), { replaced: true, passed: false });
  const other = resultRow(id(75), { validator: false, passed: true, author_name: "‮eve" });
  const gone = resultRow(id(76), { retracted: true });
  const answer = manifestAnswer({ results: list([resultRow(RES, { log: LOG }), replaced, other, gone], 2001), objections: null, counted: null });
  const { page, fetched, location } = await load(`#manifest/${MANIFEST}`, answers([[`/api/weave/manifest/${MANIFEST}`, answer]]));
  assert.deepStrictEqual(fetched, [`/api/weave/manifest/${MANIFEST}`]);
  safe(page, "manifest");
  const text = page.textContent;
  for (const says of ["2001 check results", "a validator's", "replaced by a later attempt", "not a validator's", "retracted", "no single current policy", "No current policy"]) {
    assert.ok(text.includes(says), `${says}: ${text.slice(0, 1500)}`);
  }
  assert.ok(marks(page).includes("U+202E"), "an author's bidi control is marked");
  buttons(page).find((b) => b.textContent.startsWith("More (2001")).on.click[0]();
  await new Promise((r) => setTimeout(r, 20));
  assert.ok(fetched.includes(`/api/weave/manifest/${MANIFEST}?list=results&after=${id(76)}&limit=50`), fetched.join("\n"));
  buttons(page).find((b) => b.textContent === "its log").on.click[0]();
  assert.strictEqual(location.hash, `#log/${LOG}`);
});

check("a check result's details are text, and a box log is numbered text with invisibles marked, never run", async () => {
  const r = await load(`#result/${RES}`, answers([[`/api/weave/result/${RES}`, { ...resultRow(RES, { log: LOG }), details_cut: true, line: LINE }]]));
  safe(r.page, "result");
  assert.ok(r.page.textContent.includes("</script><img") && marks(r.page).includes("U+202E") && r.page.textContent.includes("shortened to 64 KiB"));
  const text = `ok\n${HOSTILE}\n\u0000tail\n`;
  const l = await load(`#log/${LOG}`, answers([[`/api/weave/log-artifact/${LOG}`, { log: LOG, size: 70000, shown: "text", text, lines: 3, cut: true }]]));
  safe(l.page, "log");
  assert.strictEqual(rows(l.page).length, 3);
  assert.ok(l.page.textContent.includes("</script><img") && l.page.textContent.includes("last 64 KiB"));
  assert.ok(marks(l.page).includes("U+202E") && marks(l.page).includes("\\u{1b}") && marks(l.page).includes("\\u{0}"), marks(l.page).join(","));
  const b = await load(`#log/${LOG}`, answers([[`/api/weave/log-artifact/${LOG}`, { log: LOG, size: 13, shown: "binary" }]]));
  assert.ok(b.page.textContent.includes("isn't text") && rows(b.page).length === 0);
});

check("a line links to its objections; a decision, proposal and tree to their manifest's checks", async () => {
  const l = await load(`#line/${LINE}`, answers([[`/api/weave/line/${LINE}`, lineAnswer()], [`/api/weave/log/${LINE}`, list([])]]));
  buttons(l.page).find((b) => b.textContent === "every objection to its work").on.click[0]();
  assert.strictEqual(l.location.hash, `#objections/${LINE}`);
  const d = await load(`#decision/${D2}`, answers([[`/api/weave/decision/${D2}`, decisionAnswer({ manifest: MANIFEST })]]));
  buttons(d.page).find((b) => b.textContent === "its checks").on.click[0]();
  assert.strictEqual(d.location.hash, `#manifest/${MANIFEST}`);
  const p = await load(`#proposal/${P1}`, answers([[`/api/weave/proposal/${P1}`, proposalAnswer()]]));
  buttons(p.page).find((b) => b.textContent === "its checks").on.click[0]();
  assert.strictEqual(p.location.hash, `#manifest/${MANIFEST}`);
  const t = await load(`#tree/${D2}`, answers([[`/api/weave/tree/${D2}`, treeAnswer([])]]));
  buttons(t.page).find((b) => b.textContent === "its checks").on.click[0]();
  assert.strictEqual(t.location.hash, `#manifest/${MANIFEST}`);
});

check("an objections, manifest, result or log route with a bad id or state is the home page, unfetched", async () => {
  for (const hash of [`#objections/${LINE}/closed`, `#objections/xyz`, `#manifest/${id(200)}`, `#manifest/sha256:${id(200)}`, `#manifest/blake3:${id(200)}x`, `#result/${RES.slice(1)}`, `#log/../${LOG}`]) {
    const { fetched } = await load(hash, answers([["/api/weave", home()]]));
    assert.deepStrictEqual(fetched, ["/api/weave"], `${hash}: ${fetched}`);
  }
});

(async () => {
  let failed = 0;
  for (const [name, fn] of checks) {
    try {
      await fn();
      console.log(`ok   ${name}`);
    } catch (e) {
      failed++;
      console.log(`FAIL ${name}\n     ${String(e && e.stack || e).split("\n").slice(0, 3).join("\n     ")}`);
    }
  }
  console.log(failed ? `${failed} of ${checks.length} failed` : `all ${checks.length} passed`);
  process.exit(failed ? 1 : 0);
})();
