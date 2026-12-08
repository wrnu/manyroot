//! Typed conventions on protocol v1 claims (task `8c9ad9bd4518`; research synthesis 2.2 C1 and 3.1, owner
//! decision `ea6f5419a31e`). Three tag forms, each mapping one-to-one onto a field protocol v2 is to hold:
//!
//! | Tag | v2 field | Rule here |
//! |---|---|---|
//! | `type:<name>` | `type` | at most one; `name` is lowercase words joined by `.` |
//! | `<key>:<value>` | one entry of `data` | each key at most once; `type` and `ref` are not keys |
//! | `ref:<role>=<id>` | one `[role, id]` of `refs` | the full id; the CLI also makes it a parent |
//!
//! Any other tag is a plain tag (`finding`, `note`), as before. A type may have a *shape*: keys it needs,
//! the kind of each key's value, and relations it must be written with. `bracken claim` checks the syntax of
//! every tag and the shape of a typed claim before writing anything, and refuses a claim that breaks them.
//! That is a client check only: validity never looks at tags (decision `ea6f5419a31e`, point 1), so a
//! contribution written some other way, by an older client or another Ground, is as valid as ever, and a
//! read only reports what doesn't conform ([`read`], [`problems`]), never refuses it.
//!
//! Claims written before these conventions keep working: a plain `finding` tag means what it meant, and a
//! typed claim also carries its type's plain tag ([`Shape::legacy`]), so every reader of plain tags finds it.

use std::collections::{BTreeMap, HashSet};

use manyroot::{ContributionId, RelationKind};
use serde_json::{Value, json};

/// A tag's longest name or key, and its longest value.
const MAX_NAME: usize = 64;
const MAX_VALUE: usize = 256;
/// How much of an untrusted tag a message quotes, and how many problems a reading lists.
const QUOTED: usize = 80;
const MAX_PROBLEMS: usize = 20;
/// The most scopes a `scope:` value joins, and the most entries a `touches:` footprint joins.
const MAX_SCOPES: usize = 8;
const MAX_ENTRIES: usize = 16;
/// Scopes that combine with no other: `all` is every brief, `archive` none (brief-and-intents.md 2.2-2.3).
const RESERVED_SCOPES: &[&str] = &["all", "archive"];

/// An untrusted tag, quoted for a message: escaped, and cut to [`QUOTED`] characters.
fn shown(tag: &str) -> String {
    match tag.char_indices().nth(QUOTED) {
        Some((at, _)) => format!("{:?}…", &tag[..at]),
        None => format!("{tag:?}"),
    }
}

/// One tag, by its form.
#[derive(Debug, PartialEq, Eq)]
pub enum Tag<'a> {
    Plain(&'a str),
    Type(&'a str),
    Attr(&'a str, &'a str),
    Ref(&'a str, &'a str),
}

/// Parses one tag, or says why it isn't one.
pub fn parse(tag: &str) -> Result<Tag<'_>, String> {
    if tag.is_empty() {
        return Err("a tag can't be empty".into());
    }
    // Checked first, so a well-formed tag costs no quoting.
    if let Some(ok) = well_formed(tag) {
        return Ok(ok);
    }
    let q = shown(tag);
    if tag.contains(',') {
        return Err(format!("{q} holds a comma: give each tag its own --tag"));
    }
    if tag.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(format!("{q} holds a space or a control character"));
    }
    let Some((key, value)) = tag.split_once(':') else {
        return plain(tag).then_some(Tag::Plain(tag)).ok_or_else(|| {
            format!(
                "{q} isn't a tag: a plain tag is lowercase letters, digits, '-', '_' and '.', starting with a \
                 letter or digit, at most {MAX_NAME} characters"
            )
        });
    };
    match key {
        "type" => type_name(value)
            .then_some(Tag::Type(value))
            .ok_or_else(|| format!("{q}: a type is lowercase words of letters, digits, '-' and '_', joined by '.'")),
        "ref" => {
            let (role, id) = value.split_once('=').ok_or_else(|| format!("{q}: a reference is ref:<role>=<id>"))?;
            if !name(role) {
                return Err(format!("{q}: a role is a lowercase name"));
            }
            if !(id.len() == 64 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))) {
                return Err(format!("{q}: a reference holds the full 64-digit id (--ref resolves a prefix)"));
            }
            Ok(Tag::Ref(role, id))
        }
        _ if !name(key) => Err(format!(
            "{q}: a key is a lowercase letter, then lowercase letters, digits, '-', '_' and '.', at most \
             {MAX_NAME} characters"
        )),
        _ if value.is_empty() || value.len() > MAX_VALUE => Err(format!("{q}: a value is 1 to {MAX_VALUE} bytes")),
        _ => Ok(Tag::Attr(key, value)),
    }
}

/// The tag's reading if it is well formed, the common case, without building any message.
fn well_formed(tag: &str) -> Option<Tag<'_>> {
    if tag.contains(',') || tag.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let Some((key, value)) = tag.split_once(':') else {
        return plain(tag).then_some(Tag::Plain(tag));
    };
    match key {
        "type" => type_name(value).then_some(Tag::Type(value)),
        "ref" => {
            let (role, id) = value.split_once('=')?;
            let hex = id.len() == 64 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
            (name(role) && hex).then_some(Tag::Ref(role, id))
        }
        _ => (name(key) && !value.is_empty() && value.len() <= MAX_VALUE).then_some(Tag::Attr(key, value)),
    }
}

/// A key, a role, or one word of a type: `[a-z][a-z0-9_.-]*`, at most [`MAX_NAME`] bytes.
fn name(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= MAX_NAME
        && b[0].is_ascii_lowercase()
        && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"_.-".contains(c))
}

/// A plain tag: as a name, but it may start with a digit.
fn plain(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= MAX_NAME
        && b[0].is_ascii_alphanumeric()
        && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"_.-".contains(c))
}

/// A type: words of `[a-z][a-z0-9_-]*` joined by `.`, so `finding` or `bracken.finding`.
fn type_name(s: &str) -> bool {
    s.len() <= MAX_NAME && s.split('.').all(|w| name(w) && !w.contains('.'))
}

/// A claim's tags, read by form.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Typed {
    pub ty: Option<String>,
    pub data: BTreeMap<String, String>,
    pub refs: Vec<(String, String)>,
    pub plain: Vec<String>,
}

impl Typed {
    /// Whether any tag is typed, so the claim is more than plain tags.
    pub fn any(&self) -> bool {
        self.ty.is_some() || !self.data.is_empty() || !self.refs.is_empty()
    }
}

/// Problems, at most [`MAX_PROBLEMS`] of them listed, then how many more there were.
#[derive(Debug, Default)]
pub struct Problems {
    listed: Vec<String>,
    more: usize,
}

impl Problems {
    fn push(&mut self, p: String) {
        if self.listed.len() < MAX_PROBLEMS { self.listed.push(p) } else { self.more += 1 }
    }

    fn extend(&mut self, ps: impl IntoIterator<Item = String>) {
        for p in ps {
            self.push(p);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.listed.is_empty()
    }

    /// The listed problems, and a last line counting the rest.
    pub fn into_vec(mut self) -> Vec<String> {
        if self.more > 0 {
            self.listed.push(format!("and {} more", self.more));
        }
        self.listed
    }
}

/// Reads tags by form, never refusing: what breaks a rule is left out and listed. Linear in the number of
/// tags, as it runs on every claim a `--json` read prints, and tags come from anyone.
pub fn read(tags: &[String]) -> (Typed, Problems) {
    let mut t = Typed::default();
    let mut problems = Problems::default();
    let (mut plain, mut refs) = (HashSet::new(), HashSet::new());
    for tag in tags {
        match parse(tag) {
            Err(e) => problems.push(e),
            Ok(Tag::Plain(p)) if !plain.insert(p) => problems.push(format!("{p:?} is given twice")),
            Ok(Tag::Plain(p)) => t.plain.push(p.to_owned()),
            Ok(Tag::Type(ty)) => match &t.ty {
                Some(first) if first == ty => problems.push(format!("type:{ty} is given twice")),
                Some(first) => problems.push(format!("two types, {first} and {ty}: a claim has one")),
                None => t.ty = Some(ty.to_owned()),
            },
            Ok(Tag::Attr(k, v)) => match t.data.get(k) {
                Some(first) => problems.push(format!("the key {k} is given twice ({first}, {v}): a key has one value")),
                None => {
                    t.data.insert(k.to_owned(), v.to_owned());
                }
            },
            Ok(Tag::Ref(role, id)) if !refs.insert((role, id)) => {
                problems.push(format!("ref:{role}={id} is given twice"))
            }
            Ok(Tag::Ref(role, id)) => t.refs.push((role.to_owned(), id.to_owned())),
        }
    }
    (t, problems)
}

/// A value's kind.
#[derive(Clone, Copy)]
enum Kind {
    /// A positive whole number, no leading zero.
    Count,
    /// A decimal number: `-12`, `3.5`.
    Number,
    /// A calendar date, `YYYY-MM-DD`.
    Date,
    /// A git commit: 40 lowercase hex digits.
    Sha,
    /// A contribution id: 64 lowercase hex digits.
    Id,
    /// Letters, digits and `._/-`: a branch, a name, a metric key.
    Word,
    /// Anything a tag's value may hold.
    Text,
    OneOf(&'static [&'static str]),
    /// Scopes: 1 to [`MAX_SCOPES`] [`Kind::Word`]s joined by `+`, none repeated, where the reserved `all` and
    /// `archive` stand alone (brief-and-intents.md 2.2). A tag holds one value per key, hence the `+`.
    Words,
    /// A `touches:` footprint (brief-and-intents.md 3.3): 1 to [`MAX_ENTRIES`] entries joined by `+`, at most
    /// [`MAX_VALUE`] bytes in all. An entry is `/`-separated segments, none empty, `.`, `..` or holding `*`,
    /// with no leading `/`; or `*` alone, the whole footprint, meaning everything.
    Footprint,
}

impl Kind {
    fn holds(self, v: &str) -> bool {
        let hex = |n: usize| v.len() == n && v.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        match self {
            Kind::Count => {
                !v.starts_with('0') && !v.is_empty() && v.len() <= 9 && v.bytes().all(|b| b.is_ascii_digit())
            }
            Kind::Number => {
                let v = v.strip_prefix('-').unwrap_or(v);
                let (whole, frac) = v.split_once('.').unwrap_or((v, "0"));
                let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
                digits(whole) && digits(frac)
            }
            Kind::Date => date(v),
            Kind::Sha => hex(40),
            Kind::Id => hex(64),
            Kind::Word => !v.is_empty() && v.bytes().all(|b| b.is_ascii_alphanumeric() || b"._/-".contains(&b)),
            Kind::Text => true,
            Kind::OneOf(values) => values.contains(&v),
            Kind::Words => words_fault(v).is_none(),
            Kind::Footprint => footprint_fault(v).is_none(),
        }
    }

    /// Why `v` isn't of this kind, as `key` holds it, or `None` if it is.
    fn fault(self, key: &str, v: &str) -> Option<String> {
        match self {
            Kind::Words => words_fault(v),
            Kind::Footprint => footprint_fault(v),
            _ if self.holds(v) => None,
            _ => Some(format!("{key} is {}", self.describe())),
        }
    }

    fn describe(self) -> String {
        match self {
            Kind::Count => "a positive whole number".into(),
            Kind::Number => "a number, such as 15 or 2.5".into(),
            Kind::Date => "a date, YYYY-MM-DD".into(),
            Kind::Sha => "a full commit sha, 40 lowercase hex digits".into(),
            Kind::Id => "a full contribution id, 64 lowercase hex digits".into(),
            Kind::Word => "letters, digits and ._/-".into(),
            Kind::Text => "text".into(),
            Kind::OneOf(values) => format!("one of {}", values.join(", ")),
            Kind::Words => format!(
                "1 to {MAX_SCOPES} scopes of letters, digits and ._/- joined by '+', none repeated; {} stand alone",
                RESERVED_SCOPES.join(" and ")
            ),
            Kind::Footprint => {
                format!("1 to {MAX_ENTRIES} '/'-separated paths joined by '+', at most {MAX_VALUE} bytes, or '*' alone")
            }
        }
    }
}

/// Why a scope list isn't one ([`Kind::Words`]), or `None`.
fn words_fault(v: &str) -> Option<String> {
    let words: Vec<&str> = v.split('+').collect();
    if words.len() > MAX_SCOPES {
        return Some(format!("{} scopes: at most {MAX_SCOPES}, joined by '+'", words.len()));
    }
    let mut seen = HashSet::new();
    for w in &words {
        if !Kind::Word.holds(w) {
            return Some(format!("{} isn't a scope: a scope is letters, digits and ._/-, joined by '+'", shown(w)));
        }
        if !seen.insert(*w) {
            return Some(format!("the scope {w} is given twice"));
        }
    }
    match words.iter().find(|w| RESERVED_SCOPES.contains(w)) {
        Some(r) if words.len() > 1 => Some(format!("{r} is reserved and combines with no other scope")),
        _ => None,
    }
}

/// Why `v` can't be a `touches:` footprint written as a tag, or `None`: the tag parser's rules (no comma,
/// whitespace or control character, at most [`MAX_VALUE`] bytes) and then [`Kind::Footprint`]'s. The entries
/// are only ever compared, never joined onto a path.
pub fn touches_fault(v: &str) -> Option<String> {
    if let Err(e) = parse(&format!("touches:{v}")) {
        return Some(e);
    }
    footprint_fault(v).map(|e| format!("{}: {e}", shown(v)))
}

/// The scopes a `scope:` value names, or `None` if it isn't a scope list ([`Kind::Words`]).
pub fn scopes(v: &str) -> Option<Vec<&str>> {
    words_fault(v).is_none().then(|| v.split('+').collect())
}

/// Why a footprint isn't one ([`Kind::Footprint`]), or `None`.
fn footprint_fault(v: &str) -> Option<String> {
    if v.is_empty() || v.len() > MAX_VALUE {
        return Some(format!("a footprint is 1 to {MAX_VALUE} bytes"));
    }
    let entries: Vec<&str> = v.split('+').collect();
    if entries.len() > MAX_ENTRIES {
        return Some(format!("{} entries: a footprint has at most {MAX_ENTRIES}, joined by '+'", entries.len()));
    }
    if entries.len() > 1 && entries.contains(&"*") {
        return Some("'*' means everything, so it stands alone".into());
    }
    for e in entries.iter().filter(|e| **e != "*") {
        if e.starts_with('/') {
            return Some(format!("{} starts with '/': an entry is a relative path", shown(e)));
        }
        if let Some(seg) = e.split('/').find(|s| s.is_empty() || *s == "." || *s == ".." || s.contains('*')) {
            let why = if seg.contains('*') { "holds '*', which only stands alone" } else { "is empty, '.' or '..'" };
            return Some(format!("{}: the segment {} {why}", shown(e), shown(seg)));
        }
    }
    None
}

/// Whether `v` is a calendar date, `YYYY-MM-DD`, a day that exists.
pub fn is_date(v: &str) -> bool {
    date(v)
}

/// `YYYY-MM-DD`, a day that exists.
fn date(v: &str) -> bool {
    let b = v.as_bytes();
    if !v.is_ascii() || b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    let num = |r: std::ops::Range<usize>| {
        let s = &v[r];
        s.bytes().all(|c| c.is_ascii_digit()).then(|| s.parse::<u32>().ok()).flatten()
    };
    let (Some(y), Some(m), Some(d)) = (num(0..4), num(5..7), num(8..10)) else { return false };
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let days = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    (1..=days).contains(&d)
}

/// One key a shape knows.
struct Key {
    name: &'static str,
    kind: Kind,
    required: bool,
}

const fn need(name: &'static str, kind: Kind) -> Key {
    Key { name, kind, required: true }
}

const fn may(name: &'static str, kind: Kind) -> Key {
    Key { name, kind, required: false }
}

/// What a type's claims hold. Keys a shape doesn't name are allowed, in any kind.
pub struct Shape {
    pub name: &'static str,
    /// The plain tag a claim of this type also carries, so readers of plain tags find it.
    pub legacy: Option<&'static str>,
    keys: &'static [Key],
    /// Roles of references it needs.
    refs: &'static [&'static str],
    /// Relations it must be written with, in the same call.
    relations: &'static [RelationKind],
    /// What else it needs, from the statement and the tags together.
    extra: fn(&Typed, &str) -> Vec<String>,
}

fn nothing(_: &Typed, _: &str) -> Vec<String> {
    Vec::new()
}

/// A pr claim's statement is `PR #<pr> <branch> @ <sha>: <title>`, which scripts/merge parses, and names
/// the Weave proposal it gives, so the text and the tags can't disagree.
fn pr_statement(t: &Typed, statement: &str) -> Vec<String> {
    let (Some(pr), Some(branch), Some(sha)) = (t.data.get("pr"), t.data.get("branch"), t.data.get("sha")) else {
        return Vec::new();
    };
    let mut problems = Vec::new();
    let start = format!("PR #{pr} {branch} @ {sha}: ");
    if !statement.starts_with(&start) {
        problems.push(format!("a pr claim's statement starts {start:?}, as its tags say"));
    }
    // scripts/weave-gate reads the first 'Weave proposal <64 hex>' in the statement.
    match (t.data.get("weave"), weave_proposal(statement)) {
        (Some(w), _) if !statement.trim_end().ends_with(&format!("Weave proposal {w}")) => {
            problems.push(format!("the statement ends \"Weave proposal {w}\", as its weave key says"))
        }
        (Some(w), Some(named)) if named != w => {
            problems.push(format!("the statement names Weave proposal {named} first, but its weave key is {w}"))
        }
        (None, Some(named)) => {
            problems.push(format!("the statement names Weave proposal {named}: give it as --attr weave={named}"))
        }
        _ => {}
    }
    problems
}

/// The proposal scripts/weave-gate reads: the first `Weave proposal ` followed by 64 lowercase hex digits.
pub fn weave_proposal(statement: &str) -> Option<&str> {
    const MARK: &str = "Weave proposal ";
    statement.match_indices(MARK).find_map(|(at, _)| {
        let id = statement.get(at + MARK.len()..at + MARK.len() + 64)?;
        id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)).then_some(id)
    })
}

/// An experiment states its rule in a `rule:` line. Any `metric:`, `baseline:`, `target:` or `expires:`
/// line agrees with the key of that name, since scripts/merge and scripts/metrics read the lines.
fn experiment_statement(t: &Typed, statement: &str) -> Vec<String> {
    let mut problems = Vec::new();
    let line = |key: &str| statement.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix(':').map(str::trim));
    if line("rule").is_none_or(str::is_empty) {
        problems.push("an experiment states its rule in a line 'rule: <the rule>'".into());
    }
    for key in ["metric", "baseline", "target", "expires"] {
        if let (Some(l), Some(v)) = (line(key), t.data.get(key)) {
            // expires is matched whole, as scripts/merge reads it; the others by their first word.
            let given = if key == "expires" { l } else { l.split_whitespace().next().unwrap_or("") };
            if given != v {
                problems.push(format!("the statement's '{key}:' line says {given:?}, its {key} key {v:?}"));
            }
        }
    }
    problems
}

/// A triage deferring a finding names the task it's deferred to.
fn triage_refs(t: &Typed, _: &str) -> Vec<String> {
    if t.data.get("disposition").is_some_and(|d| d == "deferred") && !t.refs.iter().any(|(r, _)| r == "task") {
        return vec!["a deferred triage names its task: --ref task=<id>".into()];
    }
    Vec::new()
}

const SEVERITY: Kind = Kind::OneOf(&["low", "medium", "high", "critical"]);

/// The keys of a type that only says where it applies: `--attr scope=weave+merge-gate`.
const SCOPED: &[Key] = &[may("scope", Kind::Words)];

/// Every type with a shape. A type not listed here is refused at write, to catch a misspelt one; add it
/// here (with no keys, if it needs none) to use it.
pub const SHAPES: &[Shape] = &[
    Shape {
        name: "pr",
        legacy: Some("pr"),
        keys: &[
            need("pr", Kind::Count),
            need("branch", Kind::Word),
            need("sha", Kind::Sha),
            may("weave", Kind::Id),
            may("class", Kind::Word),
        ],
        refs: &[],
        relations: &[],
        extra: pr_statement,
    },
    Shape {
        name: "finding",
        legacy: Some("finding"),
        keys: &[
            need("severity", SEVERITY),
            need("label", Kind::OneOf(&["confirmed", "possible"])),
            may("at", Kind::Text),
        ],
        refs: &[],
        relations: &[RelationKind::Contradicts],
        extra: nothing,
    },
    Shape {
        name: "triage",
        legacy: None,
        keys: &[need("disposition", Kind::OneOf(&["confirmed", "rejected", "deferred"]))],
        refs: &["finding"],
        relations: &[],
        extra: triage_refs,
    },
    Shape {
        name: "task",
        legacy: Some("task"),
        keys: &[
            may("agent", Kind::Word),
            may("class", Kind::Word),
            may("branch", Kind::Word),
            may("scope", Kind::Words),
            may("touches", Kind::Footprint),
        ],
        refs: &[],
        relations: &[],
        extra: nothing,
    },
    Shape {
        name: "decision",
        legacy: Some("decision"),
        keys: &[
            need("source", Kind::OneOf(&["owner", "manager"])),
            need("date", Kind::Date),
            may("scope", Kind::Words),
        ],
        refs: &[],
        relations: &[],
        extra: nothing,
    },
    Shape {
        name: "experiment",
        legacy: Some("experiment"),
        keys: &[
            need("metric", Kind::Word),
            need("baseline", Kind::Number),
            need("target", Kind::Number),
            need("expires", Kind::Date),
        ],
        refs: &[],
        relations: &[],
        extra: experiment_statement,
    },
    Shape {
        name: "metric",
        legacy: Some("metrics"),
        keys: &[need("week", Kind::Date)],
        refs: &[],
        relations: &[],
        extra: nothing,
    },
    // A summary of many items, served by bracken brief only once validated (brief-and-intents.md 2.2). Its
    // sources are its depends_on relations; that count equals its sources of type `of` is the brief's check.
    Shape {
        name: "digest",
        legacy: Some("digest"),
        keys: &[need("scope", Kind::Words), need("of", Kind::Word), need("count", Kind::Count)],
        refs: &[],
        relations: &[RelationKind::DependsOn],
        extra: nothing,
    },
    plain_type("note"),
    plain_type("question"),
    plain_type("answer"),
    plain_type("report"),
    scoped_type("gotcha"),
    scoped_type("preference"),
    scoped_type("reference"),
    plain_type("process"),
    plain_type("misfire"),
    plain_type("plan"),
];

/// A type with no keys of its own, which carries its plain tag.
const fn plain_type(name: &'static str) -> Shape {
    Shape { name, legacy: Some(name), keys: &[], refs: &[], relations: &[], extra: nothing }
}

/// A type whose only key is an optional `scope`, which carries its plain tag.
const fn scoped_type(name: &'static str) -> Shape {
    Shape { name, legacy: Some(name), keys: SCOPED, refs: &[], relations: &[], extra: nothing }
}

pub fn shape(ty: &str) -> Option<&'static Shape> {
    SHAPES.iter().find(|s| s.name == ty)
}

/// What a claim's statement and tags break, read as a reader reads them: relations aren't looked at, since
/// they're separate contributions. Empty if it conforms.
fn typed_problems(t: &Typed, mut problems: Problems, statement: &str) -> Problems {
    if let Some(ty) = &t.ty {
        match shape(ty) {
            None => problems.push(format!("no shape for type {ty}")),
            Some(s) => problems.extend(shape_problems(s, t, statement)),
        }
    }
    problems
}

fn shape_problems(s: &Shape, t: &Typed, statement: &str) -> Vec<String> {
    let mut problems = Vec::new();
    // Readers of plain tags (log --tag, scripts/merge, scripts/metrics) find a typed claim by its plain tag.
    if let Some(legacy) = s.legacy
        && !t.plain.iter().any(|p| p == legacy)
    {
        problems.push(format!("a {} also carries the plain tag {legacy} (--type adds it)", s.name));
    }
    for k in s.keys {
        match t.data.get(k.name) {
            None if k.required => problems.push(format!(
                "a {} needs the key {} ({}): --attr {}=…",
                s.name,
                k.name,
                k.kind.describe(),
                k.name
            )),
            Some(v) => {
                if let Some(why) = k.kind.fault(k.name, v) {
                    problems.push(format!("{}:{v}: {why}", k.name))
                }
            }
            _ => {}
        }
    }
    for role in s.refs {
        if !t.refs.iter().any(|(r, _)| r == role) {
            problems.push(format!("a {} needs a {role} reference: --ref {role}=<id>", s.name));
        }
    }
    problems.extend((s.extra)(t, statement));
    problems
}

/// The write-time check: every tag's syntax, one-to-one, and a typed claim's shape, including the relations
/// written with it in the same call. `relations` are the kinds this call writes from the claim.
pub fn check_write(statement: &str, tags: &[String], relations: &[RelationKind]) -> Result<Typed, String> {
    let (t, mut problems) = read(tags);
    if let Some(ty) = &t.ty {
        match shape(ty) {
            None => {
                let known: Vec<&str> = SHAPES.iter().map(|s| s.name).collect();
                problems.push(format!("there is no type {ty}; the types are {}", known.join(", ")));
            }
            Some(s) => {
                problems.extend(shape_problems(s, &t, statement));
                for r in s.relations {
                    if !relations.contains(r) {
                        let flag = r.as_str().replace('_', "-");
                        problems.push(format!("a {} is written with its {r} relation: --{flag} <id>", s.name));
                    }
                }
            }
        }
    }
    // A deferral is a task tagged deferred that depends on the finding it defers (scripts/merge, findings).
    if t.plain.iter().any(|p| p == "deferred")
        && t.ty.as_deref() == Some("task")
        && !relations.contains(&RelationKind::DependsOn)
    {
        problems.push("a deferred task is written with the finding it defers: --depends-on <finding>".into());
    }
    if problems.is_empty() { Ok(t) } else { Err(problems.into_vec().join("; ")) }
}

/// The names a signing scope judges a tag by: the tag itself, and for `type:<name>` the type's name and its
/// plain tag, so a scope that forbids `decision` forbids `type:decision` too.
pub fn scope_names(tag: &str) -> Vec<&str> {
    let mut names = vec![tag];
    if let Ok(Tag::Type(ty)) = parse(tag) {
        names.push(ty);
        if let Some(legacy) = shape(ty).and_then(|s| s.legacy) {
            names.push(legacy);
        }
    }
    names
}

/// The typed reading of a claim for `--json`, or `None` when its tags are all plain and well formed:
/// `{"type", "data", "refs": [{"role", "id"}], "problems"}`, where problems also names a reference that isn't
/// a parent. At most [`MAX_PROBLEMS`] are listed, then a count of the rest; linear in the tags and parents.
pub fn json(statement: &str, tags: &[String], parents: &[ContributionId]) -> Option<Value> {
    let (t, problems) = read(tags);
    if !t.any() && problems.is_empty() {
        return None;
    }
    let mut problems = typed_problems(&t, problems, statement);
    // Parents are strictly ascending (protocol rule 4), so each reference is a binary search.
    for (role, id) in &t.refs {
        let parent = id.parse::<ContributionId>().is_ok_and(|id| parents.binary_search(&id).is_ok());
        if !parent {
            problems.push(format!("ref:{role}={id} isn't a parent"));
        }
    }
    let problems = problems.into_vec();
    let refs: Vec<Value> = t.refs.iter().map(|(role, id)| json!({"role": role, "id": id})).collect();
    Some(json!({"type": t.ty, "data": t.data, "refs": refs, "problems": problems}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(t: &[&str]) -> Vec<String> {
        t.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn each_form_parses_and_malformed_tags_are_named() {
        assert_eq!(parse("finding"), Ok(Tag::Plain("finding")));
        assert_eq!(parse("type:bracken.pr"), Ok(Tag::Type("bracken.pr")));
        assert_eq!(parse("until:2026-01-01T00:00:00Z"), Ok(Tag::Attr("until", "2026-01-01T00:00:00Z")));
        let id = "a".repeat(64);
        assert_eq!(parse(&format!("ref:task={id}")), Ok(Tag::Ref("task", &id)));
        for bad in [
            "",
            "task,deferred",
            "two words",
            "Finding",
            "-x",
            "type:",
            "type:Pr",
            "type:a..b",
            "ref:task",
            "ref:task=abc",
            "Key:v",
            "k:",
            "t\u{1b}[31m",
        ] {
            assert!(parse(bad).is_err(), "{bad:?} parsed");
        }
        assert!(parse("task,deferred").unwrap_err().contains("comma"));
    }

    #[test]
    fn one_type_one_value_per_key() {
        let p = read(&tags(&["type:pr", "type:finding"])).1.into_vec();
        assert_eq!(p.len(), 1, "{p:?}");
        let p = read(&tags(&["severity:low", "severity:high"])).1.into_vec();
        assert_eq!(p.len(), 1, "{p:?}");
        let id = "b".repeat(64);
        let (t, p) = read(&tags(&[&format!("ref:x={id}"), &format!("ref:y={id}")]));
        let p = p.into_vec();
        assert!(p.is_empty() && t.refs.len() == 2, "{p:?}");
    }

    #[test]
    fn value_kinds() {
        assert!(Kind::Date.holds("2024-02-29") && !Kind::Date.holds("2026-02-29") && !Kind::Date.holds("2026-13-01"));
        assert!(Kind::Count.holds("12") && !Kind::Count.holds("012") && !Kind::Count.holds("0"));
        assert!(
            Kind::Number.holds("-2.5")
                && Kind::Number.holds("15")
                && !Kind::Number.holds("1.")
                && !Kind::Number.holds("x")
        );
        assert!(Kind::Sha.holds(&"0".repeat(40)) && !Kind::Sha.holds(&"0".repeat(39)));
    }

    #[test]
    fn shapes_check_keys_kinds_relations_and_statements() {
        let sha = "c".repeat(40);
        let pr = tags(&["type:pr", "pr", "pr:7", "branch:typed-x", &format!("sha:{sha}")]);
        assert!(check_write(&format!("PR #7 typed-x @ {sha}: Title"), &pr, &[]).is_ok());
        let e = check_write(&format!("PR #8 typed-x @ {sha}: Title"), &pr, &[]).unwrap_err();
        assert!(e.contains("PR #7 typed-x"), "{e}");
        let e = check_write("x", &tags(&["type:finding", "severity:huge"]), &[]).unwrap_err();
        assert!(e.contains("severity") && e.contains("label") && e.contains("--contradicts"), "{e}");
        let f = tags(&["type:finding", "finding", "severity:low", "label:possible"]);
        assert!(check_write("x", &f, &[RelationKind::Contradicts]).is_ok());
        assert!(check_write("x", &tags(&["type:fidning"]), &[]).unwrap_err().contains("no type fidning"));
        let exp =
            tags(&["type:experiment", "experiment", "metric:m", "baseline:67", "target:15", "expires:2026-12-03"]);
        assert!(check_write("rule: r\nexpires: 2026-12-03", &exp, &[]).is_ok());
        assert!(check_write("rule: r\nexpires: 2026-12-04", &exp, &[]).unwrap_err().contains("expires"));
        assert!(check_write("no rule", &exp, &[]).unwrap_err().contains("rule"));
        let t = tags(&["type:triage", "disposition:deferred", &format!("ref:finding={}", "d".repeat(64))]);
        assert!(check_write("x", &t, &[]).unwrap_err().contains("--ref task"));
        assert!(check_write("x", &tags(&["type:task", "task", "deferred"]), &[]).is_err());
        assert!(check_write("x", &tags(&["type:task", "task", "deferred"]), &[RelationKind::DependsOn]).is_ok());
        // Untyped claims are checked for syntax only.
        assert!(check_write("x", &tags(&["finding", "task"]), &[]).is_ok());
        // A typed claim carries its plain tag, however its type was given (finding 9ffe5c0c74ff).
        let e = check_write(
            &format!("PR #7 typed-x @ {sha}: Title"),
            &pr[2..].iter().chain(&pr[..1]).cloned().collect::<Vec<_>>(),
            &[],
        );
        assert!(e.unwrap_err().contains("plain tag pr"));
        let m = tags(&["type:metric", "week:2026-11-16"]);
        assert!(check_write("x", &m, &[]).unwrap_err().contains("plain tag metrics"));
    }

    /// The pr shape and scripts/weave-gate read the same proposal (finding 9e72539b7d8e).
    #[test]
    fn a_pr_claim_names_its_weave_proposal_as_weave_gate_reads_it() {
        let (sha, w, other) = ("c".repeat(40), "a".repeat(64), "b".repeat(64));
        let mut pr = tags(&["type:pr", "pr", "pr:7", "branch:x", &format!("sha:{sha}")]);
        let start = format!("PR #7 x @ {sha}: T.");
        // Named in the text, but no weave key.
        let e = check_write(&format!("{start} Weave proposal {w}"), &pr, &[]).unwrap_err();
        assert!(e.contains(&format!("--attr weave={w}")), "{e}");
        pr.push(format!("weave:{w}"));
        assert!(check_write(&format!("{start} Weave proposal {w}"), &pr, &[]).is_ok());
        assert!(check_write(&format!("{start} Weave proposal {w}\n"), &pr, &[]).is_ok());
        // Not at the end.
        assert!(check_write(&format!("{start} Weave proposal {w} and more"), &pr, &[]).is_err());
        // weave-gate reads the first one, which isn't the key's.
        let e = check_write(&format!("{start} Weave proposal {other}. Weave proposal {w}"), &pr, &[]).unwrap_err();
        assert!(e.contains("names Weave proposal bbbb"), "{e}");
        // Missing from the text.
        assert!(check_write(&start, &pr, &[]).is_err());
        let text = format!("Weave proposal xyz, Weave proposal {w}");
        assert_eq!(weave_proposal(&text), Some(w.as_str()));
    }

    #[test]
    fn hostile_tags_are_quoted_short_and_problems_are_capped() {
        let long = format!("X{}", "y".repeat(10_000));
        let e = parse(&long).unwrap_err();
        assert!(e.len() < 400, "{} bytes", e.len());
        let many: Vec<String> = (0..1000).map(|n| format!("Bad{n}")).collect();
        let p = read(&many).1.into_vec();
        assert_eq!(p.len(), MAX_PROBLEMS + 1);
        assert_eq!(p.last().map(String::as_str), Some("and 980 more"));
    }

    /// brief-and-intents.md 2.2: a digest needs its scope, of and count keys and its depends_on relations.
    #[test]
    fn a_digest_needs_scope_of_count_and_its_sources() {
        let full = tags(&["type:digest", "digest", "scope:merge-gate", "of:decision", "count:23"]);
        let deps = [RelationKind::DependsOn, RelationKind::DependsOn];
        assert!(check_write("Summary", &full, &deps).is_ok());
        let e = check_write("Summary", &full, &[]).unwrap_err();
        assert!(e.contains("a digest is written with its depends_on relation: --depends-on <id>"), "{e}");
        assert!(check_write("Summary", &full, &[RelationKind::Supports]).is_err());
        for (missing, key) in [(4, "count"), (3, "of"), (2, "scope")] {
            let mut t = full.clone();
            t.remove(missing);
            let e = check_write("Summary", &t, &deps).unwrap_err();
            assert!(e.contains(&format!("a digest needs the key {key}")), "{e}");
        }
        for bad in ["count:0", "count:many", "count:-1"] {
            let mut t = full.clone();
            t[4] = bad.into();
            assert!(check_write("Summary", &t, &deps).unwrap_err().contains("count is a positive"), "{bad}");
        }
        let multi = tags(&["type:digest", "digest", "scope:weave+merge-gate", "of:gotcha", "count:2"]);
        assert!(check_write("Summary", &multi, &deps).is_ok());
        let archive = tags(&["type:digest", "digest", "scope:archive", "of:decision", "count:41"]);
        assert!(check_write("Summary", &archive, &deps).is_ok());
        // Without its plain tag, as every typed claim.
        assert!(
            check_write("Summary", &full[..1].iter().chain(&full[2..]).cloned().collect::<Vec<_>>(), &deps).is_err()
        );
    }

    #[test]
    fn scopes_are_words_joined_by_plus_none_repeated_and_reserved_ones_alone() {
        for good in ["weave", "weave+merge-gate", "all", "archive", "a+b+c+d+e+f+g+h", "v1.2/x_y"] {
            assert!(Kind::Words.holds(good), "{good}");
        }
        let cases = [
            ("weave+weave", "the scope weave is given twice"),
            ("weave+merge-gate+weave", "given twice"),
            ("all+weave", "all is reserved and combines with no other scope"),
            ("weave+archive", "archive is reserved"),
            ("all+archive", "reserved"),
            ("all+all", "given twice"),
            ("a+b+c+d+e+f+g+h+i", "9 scopes: at most 8"),
            ("weave+", "\"\" isn't a scope"),
            ("+weave", "isn't a scope"),
            ("we@ve", "isn't a scope"),
        ];
        for (bad, why) in cases {
            assert!(!Kind::Words.holds(bad), "{bad}");
            let e = Kind::Words.fault("scope", bad).expect("a fault");
            assert!(e.contains(why), "{bad}: wanted {why:?} in {e}");
        }
    }

    /// Several scopes on every scoped type pass, and a bad one is refused on each (decision 85c683e6bd88).
    #[test]
    fn decisions_gotchas_preferences_references_and_tasks_take_scopes() {
        let cases: &[&[&str]] = &[
            &["type:decision", "decision", "source:manager", "date:2026-12-03"],
            &["type:gotcha", "gotcha"],
            &["type:preference", "preference"],
            &["type:reference", "reference"],
            &["type:task", "task"],
        ];
        for base in cases {
            let with = |scope: &str| base.iter().map(|t| (*t).to_owned()).chain([format!("scope:{scope}")]).collect();
            let ok: Vec<String> = with("weave+merge-gate+process");
            assert!(check_write("x", &ok, &[]).is_ok(), "{base:?}");
            assert!(check_write("x", &tags(base), &[]).is_ok(), "{base:?} without a scope");
            for bad in ["weave+weave", "all+weave", "archive+eval"] {
                let e = check_write("x", &with(bad), &[]).unwrap_err();
                assert!(e.starts_with(&format!("scope:{bad}: ")), "{base:?} {bad}: {e}");
            }
        }
    }

    #[test]
    fn footprints_are_relative_segment_paths_or_star_within_their_limits() {
        let sixteen = (0..16).map(|n| format!("d{n}")).collect::<Vec<_>>().join("+");
        for good in [
            "*",
            "crates/bracken/src/brief.rs+docs/cli.md",
            "crates/bracken/src+docs",
            "docs",
            "ledger/assets/cash",
            ".github/workflows",
            "a..b/c.d",
            sixteen.as_str(),
        ] {
            assert!(Kind::Footprint.holds(good), "{good}");
        }
        let seventeen = (0..17).map(|n| format!("d{n}")).collect::<Vec<_>>().join("+");
        let long = format!("{}/x", "a".repeat(MAX_VALUE));
        let cases = [
            ("/etc/passwd", "starts with '/'"),
            ("docs+/abs", "starts with '/'"),
            ("crates//bracken", "the segment \"\" is empty"),
            ("crates/bracken/", "is empty"),
            ("./crates", "the segment \".\" is empty, '.' or '..'"),
            ("crates/../scripts", "\"..\""),
            ("..", "\"..\""),
            ("docs++cli.md", "is empty"),
            ("+docs", "is empty"),
            ("*+docs", "'*' means everything, so it stands alone"),
            ("docs+*", "stands alone"),
            ("crates/*", "holds '*'"),
            ("src/*.rs", "holds '*'"),
            (seventeen.as_str(), "17 entries: a footprint has at most 16"),
            (long.as_str(), "1 to 256 bytes"),
            ("", "1 to 256 bytes"),
        ];
        for (bad, why) in cases {
            assert!(!Kind::Footprint.holds(bad), "{bad}");
            let e = Kind::Footprint.fault("touches", bad).expect("a fault");
            assert!(e.contains(why), "{bad}: wanted {why:?} in {e}");
        }
        // The 256-byte limit is the tag value's: exactly 256 bytes passes, one more doesn't parse as a tag.
        let at_limit = format!("{}/{}", "a".repeat(127), "b".repeat(128));
        assert_eq!(at_limit.len(), MAX_VALUE);
        assert!(Kind::Footprint.holds(&at_limit));
        let task = |touches: &str| tags(&["type:task", "task", &format!("touches:{touches}")]);
        assert!(check_write("x", &task(&at_limit), &[]).is_ok());
        assert!(check_write("x", &task(&format!("{at_limit}c")), &[]).unwrap_err().contains("a value is 1 to 256"));
        assert!(check_write("x", &task("crates/bracken+docs"), &[]).is_ok());
        let e = check_write("x", &task("crates/../x"), &[]).unwrap_err();
        assert!(e.starts_with("touches:crates/../x: "), "{e}");
    }

    /// A read reports a bad scope, footprint or digest as it reports any shape problem, never refusing it.
    #[test]
    fn a_read_reports_bad_scopes_footprints_and_digests() {
        let problems = |t: &[&str]| -> Vec<String> {
            json("x", &tags(t), &[]).expect("typed")["problems"]
                .as_array()
                .expect("a list")
                .iter()
                .map(|p| p.as_str().expect("text").to_owned())
                .collect()
        };
        let p = problems(&["type:task", "task", "touches:/abs+docs", "scope:all+weave"]);
        assert!(p.iter().any(|p| p.starts_with("touches:/abs+docs: ")), "{p:?}");
        assert!(p.iter().any(|p| p.contains("all is reserved")), "{p:?}");
        let p = problems(&["type:digest", "digest", "scope:weave", "of:decision"]);
        assert_eq!(p, vec!["a digest needs the key count (a positive whole number): --attr count=…".to_owned()]);
        assert!(problems(&["type:gotcha", "gotcha", "scope:weave+view"]).is_empty());
    }

    #[test]
    fn a_scope_judges_a_type_by_its_name_and_plain_tag() {
        assert_eq!(scope_names("type:decision"), vec!["type:decision", "decision", "decision"]);
        assert_eq!(scope_names("type:metric"), vec!["type:metric", "metric", "metrics"]);
        assert_eq!(scope_names("note"), vec!["note"]);
    }
}
