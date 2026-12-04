//! `bracken brief`: one bounded, deterministic start-of-task read, with validated digests standing in for the
//! many items they summarise (docs/design/brief-and-intents.md, section 2).
//!
//! A digest is an ordinary claim typed `digest`, with `scope`, `of` and `count` keys and `depends_on` relations
//! to its sources. It is used only when it is validated: assessed under the brief's policy, with
//! `follow_changes` forced on, as `accepted` or `needs_recheck`, with enough counted passes (never its author's)
//! that *cover* its sources (every current source relation and every retraction of one is a causal ancestor of
//! the pass), and with `count` equal to its sources of type `of`. Anything less leaves its sources raw: an
//! unvalidated digest never lends its text or its scoping to the brief. Without `--validator`, no digest is
//! used at all.
//!
//! Every Ground string printed as text goes through [`terminal::printable`]. Nothing reads the clock but intent
//! liveness in the task section, so the same heads give the same bytes.

use std::collections::{BTreeSet, HashMap, HashSet};

use anyhow::{Result, ensure};
use clap::{Args, ValueEnum};
use manyroot::validation::{Assessor, open_supersessors};
use manyroot::{AgentId, Body, Contribution, ContributionId, Graph, Policy, RelationKind, Status, Store};
use serde_json::{Value, json};

use crate::{CurrentView, Names, listing, terminal, typed};

/// Types whose items count only from `--authority` authors, and print as ids without it (section 2.3).
const AUTHORITY_TYPES: &[&str] = &["decision", "preference"];
/// The longest a summary's first sentence runs, in bytes, before it's cut.
const SUMMARY_BYTES: usize = 240;
/// The most lines each part of "for you" prints before saying how many more there are.
const FOR_YOU_LINES: usize = 20;

/// How much of an item a brief prints. Each level's line starts with the one before's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, ValueEnum)]
pub enum Level {
    /// `<id> <date> <author>`.
    Ids,
    /// Plus the first sentence, cut at 240 bytes.
    Summary,
    /// Plus the whole statement.
    Full,
}

impl Level {
    fn name(self) -> &'static str {
        match self {
            Level::Ids => "ids",
            Level::Summary => "summary",
            Level::Full => "full",
        }
    }
}

#[derive(Args)]
pub struct BriefArgs {
    /// The task to brief for: its statement, what implements it, its live intents and the open findings
    /// against its implementations. Its `scope:` values join --scope.
    #[arg(long, value_name = "ID")]
    task: Option<String>,
    /// A scope the brief serves, such as merge-gate. Repeatable. Without one (and no task scope), the brief
    /// covers every scope.
    #[arg(long = "scope", value_name = "SCOPE")]
    scopes: Vec<String>,
    /// The item types to brief, in order. Repeatable.
    #[arg(long = "of", value_name = "TYPE", default_values = ["decision", "gotcha", "preference", "reference"])]
    of: Vec<String>,
    /// The bytes of output the brief aims at. The header, task, STALE and UNVALIDATED lines, "for you" and the
    /// footer always print; items fall to their ids lines, then are omitted and counted, to fit.
    #[arg(long, value_name = "BYTES", default_value_t = 16_000)]
    budget: usize,
    /// How much of each item not covered by a served digest to print.
    #[arg(long, value_enum, default_value_t = Level::Summary)]
    level: Level,
    /// An author whose decision and preference items count (local name or public key). Repeatable. Without
    /// it, those types print as ids only.
    #[arg(long = "authority", value_name = "AGENT")]
    authority: Vec<String>,
    /// Also list the items only an `archive` scope covers.
    #[arg(long)]
    archived: bool,
    /// Use no digests: every item raw.
    #[arg(long)]
    no_digests: bool,
    /// An agent whose passes validate digests (local name or public key). Repeatable. Without one, the brief
    /// uses no digests.
    #[arg(long = "validator", value_name = "AGENT")]
    validators: Vec<String>,
    /// Distinct validators whose passes must cover a digest's sources.
    #[arg(long, default_value_t = 1)]
    min_passes: usize,
    /// The identity whose evidence triages findings, for the task's open findings and "for you".
    #[arg(long, value_name = "NAME", default_value = "manager")]
    triager: String,
    /// Print machine-readable JSON, with the same content.
    #[arg(long)]
    json: bool,
}

/// Why digests are off, if they are.
fn digests_off(a: &BriefArgs) -> Option<&'static str> {
    if a.no_digests {
        Some("--no-digests")
    } else if a.validators.is_empty() {
        Some("no --validator given")
    } else {
        None
    }
}

pub fn run(s: &Store, agent: Option<&str>, args: BriefArgs) -> Result<()> {
    let names = Names::load(s)?;
    let g = s.graph();
    ensure!(args.min_passes >= 1, "--min-passes is at least 1: a digest is validated by someone's pass");
    let mut of: Vec<String> = Vec::new();
    for t in &args.of {
        ensure!(typed::parse(t).is_ok_and(|p| matches!(p, typed::Tag::Plain(_))), "--of {t:?}: a type is a plain tag");
        if !of.contains(t) {
            of.push(t.clone());
        }
    }
    for sc in &args.scopes {
        ensure!(typed::scopes(sc).is_some_and(|w| w.len() == 1), "--scope {sc:?}: a scope is letters, digits and ._/-");
    }
    let validators = args.validators.iter().map(|v| names.resolve(v)).collect::<Result<BTreeSet<_>>>()?;
    let authority = if args.authority.is_empty() {
        None
    } else {
        Some(args.authority.iter().map(|v| names.resolve(v)).collect::<Result<BTreeSet<_>>>()?)
    };
    let policy = Policy {
        min_passes: args.min_passes,
        validators: (!validators.is_empty()).then(|| validators.clone()),
        follow_changes: true,
    };
    let task = args.task.as_deref().map(|t| crate::resolve(s, t)).transpose()?;
    let triager = names.resolve(&args.triager).ok();
    let (me, note) = crate::caller(&names, agent);
    let b = Brief::new(g, &names, &policy, &args, of, authority, task, triager, me, note)?;
    let text = b.text();
    if args.json {
        crate::print_json(&b.json(text.len()));
    } else {
        crate::write_stdout(text.as_bytes());
    }
    Ok(())
}

/// A digest claim, read from its tags and relations.
struct Digest<'a> {
    c: &'a Contribution,
    scopes: Vec<String>,
    of: String,
    count: usize,
    /// The targets of its current source relations, in causal order.
    sources: Vec<ContributionId>,
    state: State,
    /// Authors of the counted passes that cover its sources, sorted.
    validated_by: Vec<AgentId>,
}

#[derive(Clone)]
enum State {
    /// Accepted and validated: its text stands for its sources.
    Served,
    /// Validated, but `needs_recheck`: these changes are in its closure.
    Stale(Vec<ContributionId>),
    /// Accepted or `needs_recheck`, but not validated, for this reason.
    Unvalidated(String),
    /// Pending, rejected or otherwise not standing.
    Ignored,
}

impl Digest<'_> {
    fn validated(&self) -> bool {
        matches!(self.state, State::Served | State::Stale(_))
    }

    fn scope(&self) -> String {
        self.scopes.join("+")
    }
}

/// What one optional line is about.
enum What<'a> {
    Item(&'a Contribution),
    /// A served digest, by its index in [`Brief::digests`].
    Digest(usize),
    /// A changed source a STALE digest names as retracted.
    Retracted(ContributionId),
}

/// An optional line: printed at its preferred level if the budget allows, else as its ids line, else omitted.
struct Unit<'a> {
    what: What<'a>,
    preferred: Level,
    indent: bool,
    /// The level it prints at, once the budget is shared out; `None` when omitted.
    form: Option<Level>,
}

/// One line of the body, in output order.
enum Piece {
    /// A line that always prints.
    Fixed(String),
    Unit(usize),
}

/// One type's part of the brief, for `--json`.
struct Section {
    ty: String,
    /// Each digest listed: its index, and the units it served or expanded.
    digests: Vec<(usize, Vec<usize>)>,
    items: Vec<usize>,
    archived: usize,
}

struct TaskPart<'a> {
    c: &'a Contribution,
    implemented_by: Vec<(&'a Contribution, Option<Status>)>,
    intents: Vec<crate::Intent<'a>>,
    findings: Vec<(ContributionId, ContributionId, crate::Triage)>,
}

struct ForYou<'a> {
    me: AgentId,
    contradictions: Vec<(&'a Contribution, ContributionId, ContributionId, Option<crate::Triage>)>,
    answers: Vec<(&'a Contribution, ContributionId, ContributionId)>,
}

struct Brief<'a> {
    g: &'a Graph,
    names: &'a Names,
    policy: &'a Policy,
    args: &'a BriefArgs,
    authority: Option<BTreeSet<AgentId>>,
    /// The scopes served, `all` included; `None` for every scope.
    scopes: Option<BTreeSet<String>>,
    digests: Vec<Digest<'a>>,
    units: Vec<Unit<'a>>,
    pieces: Vec<Piece>,
    sections: Vec<Section>,
    task: Option<TaskPart<'a>>,
    for_you: Option<ForYou<'a>>,
    note: Option<String>,
    omitted: HashMap<String, usize>,
}

/// Whether `c` is a claim carrying the plain tag `ty`.
fn is_of(c: &Contribution, ty: &str) -> bool {
    matches!(c.body(), Body::Claim { tags, .. } if tags.iter().any(|t| t == ty))
}

/// A claim's `scope:` value, as its scopes, if it is a well-formed one.
fn own_scopes(c: &Contribution) -> Option<Vec<String>> {
    let Body::Claim { tags, .. } = c.body() else { return None };
    let (t, _) = typed::read(tags);
    let v = t.data.get("scope")?;
    typed::scopes(v).map(|w| w.into_iter().map(str::to_owned).collect())
}

/// The current version of a replacement: `id` itself if it is current, else, while it isn't, its author's
/// earliest live supersessor in causal order. A replacement superseded again is no longer what binds.
fn live_replacement(
    g: &Graph,
    view: &CurrentView,
    position: &HashMap<ContributionId, usize>,
    mut id: ContributionId,
) -> ContributionId {
    let mut seen = HashSet::new();
    while view.hidden.contains(&id) && seen.insert(id) {
        let next = open_supersessors(g, &id).into_iter().filter(|s| !seen.contains(s)).min_by_key(|s| position[s]);
        match next {
            Some(n) => id = n,
            None => break,
        }
    }
    id
}

/// Every causal ancestor of `id`.
fn ancestors(g: &Graph, id: &ContributionId) -> HashSet<ContributionId> {
    let mut seen = HashSet::new();
    let mut stack: Vec<ContributionId> = g.get(id).map(|c| c.parents().to_vec()).unwrap_or_default();
    while let Some(x) = stack.pop() {
        if seen.insert(x) {
            stack.extend_from_slice(g.get(&x).expect("parents are in the graph").parents());
        }
    }
    seen
}

impl<'a> Brief<'a> {
    #[allow(clippy::too_many_arguments)]
    fn new(
        g: &'a Graph,
        names: &'a Names,
        policy: &'a Policy,
        args: &'a BriefArgs,
        of: Vec<String>,
        authority: Option<BTreeSet<AgentId>>,
        task: Option<ContributionId>,
        triager: Option<AgentId>,
        me: Option<AgentId>,
        note: Option<String>,
    ) -> Result<Brief<'a>> {
        let order = g.topo_order();
        let position: HashMap<ContributionId, usize> = order.iter().enumerate().map(|(n, id)| (*id, n)).collect();
        let view = CurrentView::new(g, &order);
        let assessor = policy.assessor(g);

        // Scopes: --scope, the task's, and `all`; or every scope.
        let task_c = task.map(|t| g.get(&t).expect("resolved ids exist"));
        let mut asked: BTreeSet<String> = args.scopes.iter().cloned().collect();
        if let Some(t) = task_c {
            asked.extend(own_scopes(t).unwrap_or_default());
        }
        let scopes = (!asked.is_empty()).then(|| {
            let mut s = asked;
            s.insert("all".into());
            if args.archived {
                s.insert("archive".into());
            }
            s
        });

        let mut b = Brief {
            g,
            names,
            policy,
            args,
            authority,
            scopes,
            digests: Vec::new(),
            units: Vec::new(),
            pieces: Vec::new(),
            sections: Vec::new(),
            task: None,
            for_you: None,
            note,
            omitted: HashMap::new(),
        };
        if digests_off(args).is_none() {
            b.digests = read_digests(g, &view, &assessor, policy, &position);
        }
        b.task = task_c.map(|c| task_part(g, &view, &assessor, &position, triager, c));
        b.for_you = me.map(|me| for_you(g, &view, &order, triager, me));

        let mut shown: HashSet<ContributionId> = HashSet::new();
        for ty in &of {
            b.section(ty, &view, &order, &position, &mut shown);
        }
        b.share_budget(&of);
        Ok(b)
    }

    /// Whether a digest's scopes meet the brief's.
    fn digest_meets(&self, d: &Digest) -> bool {
        match &self.scopes {
            Some(s) => d.scopes.iter().any(|x| s.contains(x)),
            None => self.args.archived || d.scopes != ["archive"],
        }
    }

    /// The most an item of type `ty` by `c`'s author may print at: `None` when `--authority` leaves it out.
    fn cap(&self, ty: &str, c: &Contribution) -> Option<Level> {
        if !AUTHORITY_TYPES.contains(&ty) {
            return Some(Level::Full);
        }
        match &self.authority {
            None => Some(Level::Ids),
            Some(a) if a.contains(&c.author()) => Some(Level::Full),
            Some(_) => None,
        }
    }

    fn push_unit(&mut self, what: What<'a>, preferred: Level, indent: bool) -> usize {
        self.units.push(Unit { what, preferred, indent, form: None });
        let n = self.units.len() - 1;
        self.pieces.push(Piece::Unit(n));
        n
    }

    /// One type's digests and uncovered items (section 2.4 step 4).
    fn section(
        &mut self,
        ty: &str,
        view: &CurrentView,
        order: &[ContributionId],
        position: &HashMap<ContributionId, usize>,
        shown: &mut HashSet<ContributionId>,
    ) {
        let g = self.g;
        self.pieces.push(Piece::Fixed(format!("== {} ==", terminal::printable(ty))));
        let mut section = Section { ty: ty.to_owned(), digests: Vec::new(), items: Vec::new(), archived: 0 };

        // Effective scopes from validated digests of this type, and what served digests cover.
        let mut classified: HashMap<ContributionId, BTreeSet<String>> = HashMap::new();
        for d in self.digests.iter().filter(|d| d.of == ty && d.validated()) {
            for s in &d.sources {
                classified.entry(*s).or_default().extend(d.scopes.iter().cloned());
            }
        }
        let mut listed: Vec<usize> = (0..self.digests.len())
            .filter(|&i| {
                let d = &self.digests[i];
                let unvalidated_archive = matches!(d.state, State::Unvalidated(_)) && d.scopes == ["archive"];
                d.of == ty && !matches!(d.state, State::Ignored) && (self.digest_meets(d) || unvalidated_archive)
            })
            .collect();
        listed.sort_by(|&a, &b| {
            let (a, b) = (&self.digests[a], &self.digests[b]);
            (a.scope(), a.c.id()).cmp(&(b.scope(), b.c.id()))
        });
        let mut covered: HashSet<ContributionId> = HashSet::new();
        for i in listed {
            let mut units = Vec::new();
            let (id, scope) = (self.digests[i].c.id().short(), self.digests[i].scope());
            match self.digests[i].state.clone() {
                State::Served => {
                    covered.extend(self.digests[i].sources.iter().copied());
                    units.push(self.push_unit(What::Digest(i), Level::Full, false));
                }
                State::Stale(changes) => {
                    self.pieces.push(Piece::Fixed(format!(
                        "STALE digest {id} ({}): {} sources changed",
                        terminal::printable(&scope),
                        changes.len()
                    )));
                    let mut changed: HashSet<ContributionId> = HashSet::new();
                    for ch in &changes {
                        match g.get(ch).map(|c| c.body()) {
                            Some(Body::Relation { from, to, .. }) => {
                                changed.insert(*to);
                                let live = live_replacement(g, view, position, *from);
                                let r = g.get(&live).expect("replacements are in the graph");
                                if shown.insert(live) {
                                    let level = self.cap(ty, r).map_or(Level::Ids, |c| c.min(Level::Full));
                                    units.push(self.push_unit(What::Item(r), level, true));
                                }
                            }
                            Some(Body::Retract { target, .. }) => {
                                changed.insert(*target);
                                units.push(self.push_unit(What::Retracted(*target), Level::Ids, true));
                            }
                            _ => {}
                        }
                    }
                    let unchanged: Vec<ContributionId> =
                        self.digests[i].sources.iter().filter(|s| !changed.contains(s)).copied().collect();
                    for s in unchanged {
                        let c = g.get(&s).expect("sources are in the graph");
                        if shown.insert(s) {
                            let level = self.cap(ty, c).map_or(Level::Ids, |c| c.min(Level::Summary));
                            units.push(self.push_unit(What::Item(c), level, true));
                        }
                    }
                }
                State::Unvalidated(why) => {
                    let line = format!("UNVALIDATED digest {id} ({scope}): {why}");
                    self.pieces.push(Piece::Fixed(terminal::printable(&line)));
                }
                State::Ignored => unreachable!("not listed"),
            }
            section.digests.push((i, units));
        }

        // Uncovered items, in causal order.
        for id in order {
            let c = g.get(id).expect("ordered ids exist");
            if view.hidden.contains(id) || !is_of(c, ty) {
                continue;
            }
            let Some(cap) = self.cap(ty, c) else { continue };
            let effective: BTreeSet<String> = match own_scopes(c) {
                Some(s) => s.into_iter().collect(),
                None => classified.get(id).cloned().unwrap_or_else(|| BTreeSet::from(["all".to_owned()])),
            };
            let archived = effective.len() == 1 && effective.contains("archive");
            if archived && !self.args.archived {
                section.archived += 1;
                continue;
            }
            let meets = match &self.scopes {
                Some(s) => effective.iter().any(|x| s.contains(x)),
                None => true,
            };
            if !meets || covered.contains(id) || !shown.insert(*id) {
                continue;
            }
            let level = self.args.level.min(cap);
            section.items.push(self.push_unit(What::Item(c), level, false));
        }
        self.sections.push(section);
    }

    /// Shares the budget out (section 2.4, Budget): every fixed line first, then an ids line for each unit in
    /// order while they fit (the rest omitted), then each unit at its preferred level, in order, if that fits.
    fn share_budget(&mut self, of: &[String]) {
        let line_bytes = |s: &str| s.len() + 1;
        let mut fixed: usize =
            self.header().iter().chain(&self.task_lines()).chain(&self.for_you_lines()).map(|l| line_bytes(l)).sum();
        fixed += self
            .pieces
            .iter()
            .filter_map(|p| if let Piece::Fixed(l) = p { Some(line_bytes(l)) } else { None })
            .sum::<usize>();
        // The footer at its longest: every type omitting every unit it has.
        let mut per_type: HashMap<&str, usize> = HashMap::new();
        for (s, sec) in self.sections.iter().enumerate() {
            let n = sec.items.len() + sec.digests.iter().map(|(_, u)| u.len()).sum::<usize>();
            per_type.insert(of[s].as_str(), n);
        }
        let worst: HashMap<String, usize> = per_type.iter().map(|(k, v)| ((*k).to_owned(), *v)).collect();
        fixed += self.footer_lines(&worst).iter().map(|l| line_bytes(l)).sum::<usize>();
        let mut left = self.args.budget.saturating_sub(fixed);
        let texts: Vec<(usize, usize)> = (0..self.units.len())
            .map(|u| {
                (line_bytes(&self.unit_line(u, Level::Ids)), line_bytes(&self.unit_line(u, self.units[u].preferred)))
            })
            .collect();
        let mut stopped = false;
        for (u, (ids, _)) in texts.iter().enumerate() {
            if !stopped && *ids <= left {
                left -= ids;
                self.units[u].form = Some(Level::Ids);
            } else {
                stopped = true;
            }
        }
        for (u, (ids, pref)) in texts.iter().enumerate() {
            if self.units[u].form.is_some() && pref > ids && pref - ids <= left {
                left -= pref - ids;
                self.units[u].form = Some(self.units[u].preferred);
            }
        }
        for (s, sec) in self.sections.iter().enumerate() {
            let units = sec.items.iter().chain(sec.digests.iter().flat_map(|(_, u)| u));
            let n = units.filter(|u| self.units[**u].form.is_none()).count();
            self.omitted.insert(of[s].clone(), n);
        }
    }

    fn author(&self, c: &Contribution) -> String {
        self.names.display(&c.author())
    }

    /// An item's date: its `date:` attribute if it has a well-formed one, else its timestamp's day in UTC.
    fn date(c: &Contribution) -> String {
        if let Body::Claim { tags, .. } = c.body() {
            let (t, _) = typed::read(tags);
            if let Some(d) = t.data.get("date").filter(|d| typed::is_date(d)) {
                return d.clone();
            }
        }
        utc_day(c.content().timestamp_ms)
    }

    fn statement(&self, c: &Contribution) -> String {
        match c.body() {
            Body::Claim { statement, .. } => statement.clone(),
            _ => crate::summary(self.g, c),
        }
    }

    /// An item's text at `level`: nothing, the first sentence, or all of it.
    fn item_text(&self, c: &Contribution, level: Level) -> Option<String> {
        match level {
            Level::Ids => None,
            Level::Summary => Some(first_sentence(&self.statement(c))),
            Level::Full => Some(self.statement(c)),
        }
    }

    fn item_line(&self, c: &Contribution, level: Level) -> String {
        let ids = format!("{} {} {}", c.id().short(), Self::date(c), self.author(c));
        match self.item_text(c, level) {
            Some(t) => format!("{ids} {t}"),
            None => ids,
        }
    }

    fn validators(&self, d: &Digest) -> String {
        let v: Vec<String> = d.validated_by.iter().map(|a| self.names.display(a)).collect();
        v.join(",")
    }

    /// A unit's line at `level`, escaped.
    fn unit_line(&self, u: usize, level: Level) -> String {
        let unit = &self.units[u];
        let indent = if unit.indent { "  " } else { "" };
        let line = match &unit.what {
            What::Item(c) => self.item_line(c, level),
            What::Digest(i) => {
                let d = &self.digests[*i];
                let head = format!(
                    "digest {} ({}) {} {}, {} {} items, validated by {}",
                    d.c.id().short(),
                    d.scope(),
                    Self::date(d.c),
                    self.author(d.c),
                    d.count,
                    d.of,
                    self.validators(d)
                );
                if level == Level::Ids { head } else { format!("{head}: {}", self.statement(d.c)) }
            }
            What::Retracted(id) => format!("retracted {}", id.short()),
        };
        format!("{indent}{}", terminal::printable(&line))
    }

    fn header(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(n) = &self.note {
            out.push(n.clone());
        }
        let validators: Vec<String> =
            self.policy.validators.iter().flatten().map(|v| format!("--validator {}", self.names.display(v))).collect();
        out.push(terminal::printable(&format!(
            "brief: policy {}--min-passes {}, following changes",
            validators.iter().map(|v| format!("{v} ")).collect::<String>(),
            self.policy.min_passes
        )));
        if let Some(why) = digests_off(self.args) {
            out.push(format!("digests off: {why}"));
        }
        out.push(match &self.scopes {
            Some(s) => format!("scopes: {}", terminal::printable(&s.iter().cloned().collect::<Vec<_>>().join(", "))),
            None => "scopes: every scope (no --scope or task scope narrows this brief)".to_owned(),
        });
        out.push(match &self.authority {
            Some(a) => {
                let names: Vec<String> = a.iter().map(|x| self.names.display(x)).collect();
                terminal::printable(&format!("authority: {}", names.join(", ")))
            }
            None => {
                let types = AUTHORITY_TYPES.join(" and ");
                format!("authority: none given, {types} shown as ids")
            }
        });
        out.push(format!("budget: {} bytes, level {}", self.args.budget, self.args.level.name()));
        out
    }

    fn task_lines(&self) -> Vec<String> {
        let Some(t) = &self.task else { return Vec::new() };
        let mut out =
            vec![terminal::printable(&format!("task {} {} {}", t.c.id().short(), Self::date(t.c), self.author(t.c)))];
        out.push(format!("  {}", terminal::printable(&self.statement(t.c))));
        for (c, status) in &t.implemented_by {
            let status = status.map_or("-".to_owned(), status_name);
            let line = format!(
                "  implemented by {} {} {} {status} {}",
                c.id().short(),
                c.body().kind(),
                self.author(c),
                listing::compact_text(c.body(), crate::summary(self.g, c))
            );
            out.push(listing::cap_line(terminal::printable(&line)));
        }
        for i in &t.intents {
            let marks = crate::intent_marks(i, &i.root.short());
            let line = format!("  intent {} {} until {}{marks}", i.claim.id().short(), self.author(i.claim), i.until);
            out.push(terminal::printable(&line));
        }
        for (f, against, triage) in &t.findings {
            out.push(format!("  open finding {} against {} ({})", f.short(), against.short(), triage.name()));
        }
        out
    }

    fn for_you_lines(&self) -> Vec<String> {
        let Some(y) = &self.for_you else { return Vec::new() };
        let me = self.names.display(&y.me);
        let mut out = vec![terminal::printable(&format!("for you ({me}):"))];
        for (r, from, to, triage) in y.contradictions.iter().take(FOR_YOU_LINES) {
            let triage = triage.map_or(String::new(), |t| format!(" ({})", t.name()));
            let line = format!(
                "  contradiction {}: {} by {} contradicts your {}{triage}",
                r.id().short(),
                from.short(),
                self.author(r),
                to.short()
            );
            out.push(terminal::printable(&line));
        }
        if y.contradictions.len() > FOR_YOU_LINES {
            out.push(format!(
                "  and {} more contradictions (bracken status --as <you>)",
                y.contradictions.len() - FOR_YOU_LINES
            ));
        }
        for (r, from, q) in y.answers.iter().take(FOR_YOU_LINES) {
            let author = self.g.get(from).map_or_else(|| self.author(r), |c| self.author(c));
            let line = format!("  answer {} by {} refines your question {}", from.short(), author, q.short());
            out.push(terminal::printable(&line));
        }
        if y.answers.len() > FOR_YOU_LINES {
            out.push(format!(
                "  and {} more answers (bracken log --since <cursor> --as <you>)",
                y.answers.len() - FOR_YOU_LINES
            ));
        }
        out
    }

    fn footer_lines(&self, omitted: &HashMap<String, usize>) -> Vec<String> {
        let mut out = Vec::new();
        for sec in &self.sections {
            let ty = terminal::printable(&sec.ty);
            if let Some(&n) = omitted.get(&sec.ty).filter(|n| **n > 0) {
                out.push(format!("omitted: {n} {ty} items (rerun with --of {ty} --level ids, or a larger --budget)"));
            }
            if sec.archived > 0 {
                out.push(format!("archived: {} {ty} items (rerun with --archived)", sec.archived));
            }
        }
        out.push(format!("cursor: {}", listing::cursor(self.g)));
        out
    }

    /// The brief as text, in output order.
    fn text(&self) -> String {
        let mut lines: Vec<String> = self.header();
        let task = self.task_lines();
        if !task.is_empty() {
            lines.push(String::new());
            lines.extend(task);
        }
        for p in &self.pieces {
            match p {
                Piece::Fixed(l) => {
                    if l.starts_with("== ") {
                        lines.push(String::new());
                    }
                    lines.push(l.clone());
                }
                Piece::Unit(u) => {
                    if let Some(level) = self.units[*u].form {
                        lines.push(self.unit_line(*u, level));
                    }
                }
            }
        }
        let you = self.for_you_lines();
        if !you.is_empty() {
            lines.push(String::new());
            lines.extend(you);
        }
        lines.push(String::new());
        lines.extend(self.footer_lines(&self.omitted));
        let mut out = lines.join("\n");
        out.push('\n');
        out
    }

    fn item_json(&self, c: &Contribution, level: Option<Level>) -> Value {
        let mut v = json!({
            "id": c.id(),
            "level": level.map_or("omitted", Level::name),
            "date": Self::date(c),
            "author": c.author(),
            "author_name": self.names.0.get(&c.author()),
        });
        if let Some(t) = level.and_then(|l| self.item_text(c, l)) {
            v["text"] = json!(t);
        }
        v
    }

    fn unit_json(&self, u: usize) -> Value {
        let unit = &self.units[u];
        match &unit.what {
            What::Item(c) => self.item_json(c, unit.form),
            What::Retracted(id) => json!({"retracted": id, "level": unit.form.map_or("omitted", Level::name)}),
            What::Digest(_) => json!(null),
        }
    }

    fn json(&self, used: usize) -> Value {
        let sections: Vec<Value> = self
            .sections
            .iter()
            .map(|sec| {
                let digests: Vec<Value> = sec
                    .digests
                    .iter()
                    .map(|(i, units)| {
                        let d = &self.digests[*i];
                        let mut v = json!({
                            "id": d.c.id(),
                            "scope": d.scope(),
                            "author": d.c.author(),
                            "author_name": self.names.0.get(&d.c.author()),
                            "count": d.count,
                            "sources": d.sources,
                            "validated_by": d.validated_by,
                        });
                        match &d.state {
                            State::Served => {
                                let form = units.first().and_then(|u| self.units[*u].form);
                                v["status"] = json!("accepted");
                                v["level"] = json!(form.map_or("omitted", Level::name));
                                if form == Some(Level::Full) {
                                    v["text"] = json!(self.statement(d.c));
                                }
                            }
                            State::Stale(changes) => {
                                v["status"] = json!("needs_recheck");
                                v["changes"] = json!(changes);
                                v["expanded"] = units.iter().map(|u| self.unit_json(*u)).collect();
                            }
                            State::Unvalidated(why) => {
                                v["status"] = json!("unvalidated");
                                v["reason"] = json!(why);
                            }
                            State::Ignored => {}
                        }
                        v
                    })
                    .collect();
                let items: Vec<Value> = sec.items.iter().map(|u| self.unit_json(*u)).collect();
                json!({
                    "type": sec.ty,
                    "digests": digests,
                    "items": items,
                    "omitted": self.omitted.get(&sec.ty).copied().unwrap_or(0),
                    "archived": sec.archived,
                })
            })
            .collect();
        let validators: Vec<&AgentId> = self.policy.validators.iter().flatten().collect();
        let mut v = json!({
            "cursor": listing::cursor(self.g),
            "policy": {"validators": validators, "min_passes": self.policy.min_passes, "follow_changes": true},
            "digests_off": digests_off(self.args),
            "scopes": self.scopes,
            "authority": self.authority,
            "budget": self.args.budget,
            "used": used,
            "level": self.args.level.name(),
            "sections": sections,
        });
        if let Some(t) = &self.task {
            let implemented_by: Vec<Value> = t
                .implemented_by
                .iter()
                .map(|(c, s)| {
                    json!({"id": c.id(), "kind": c.body().kind(), "author": c.author(),
                        "author_name": self.names.0.get(&c.author()), "status": s})
                })
                .collect();
            let live: Vec<Value> = t
                .intents
                .iter()
                .map(|i| {
                    json!({"id": i.claim.id(), "author": i.claim.author(), "until": i.until, "root": i.root,
                    "winner": i.winner})
                })
                .collect();
            let findings: Vec<Value> = t
                .findings
                .iter()
                .map(|(f, against, triage)| json!({"id": f, "against": against, "triage": triage.name()}))
                .collect();
            v["task"] = json!({
                "id": t.c.id(),
                "author": t.c.author(),
                "author_name": self.names.0.get(&t.c.author()),
                "date": Self::date(t.c),
                "statement": self.statement(t.c),
                "implemented_by": implemented_by,
                "intents": {"live": live},
                "open_findings": findings,
            });
        }
        if let Some(y) = &self.for_you {
            let contradictions: Vec<Value> = y
                .contradictions
                .iter()
                .map(|(r, from, to, t)| {
                    json!({"relation": r.id(), "from": from, "to": to, "author": r.author(), "triage": t.map(|t| t.name())})
                })
                .collect();
            let answers: Vec<Value> =
                y.answers.iter().map(|(r, from, q)| json!({"relation": r.id(), "from": from, "question": q})).collect();
            v["for_you"] = json!({"caller": y.me, "contradictions": contradictions, "answers": answers});
        }
        v
    }
}

fn status_name(s: Status) -> String {
    serde_json::to_value(s).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_else(|| "?".into())
}

/// The day of a timestamp in milliseconds, in UTC: `YYYY-MM-DD`.
fn utc_day(ms: u64) -> String {
    // RFC 3339 years have four digits: the last whole day is 9999-12-31.
    const LAST_MS: u64 = 253_402_300_799_000;
    let t = std::time::UNIX_EPOCH + std::time::Duration::from_millis(ms.min(LAST_MS));
    humantime::format_rfc3339_seconds(t).to_string()[..10].to_owned()
}

/// A statement's first sentence: up to the first line break, or the first `.`, `!` or `?` followed by
/// whitespace or the end; cut at [`SUMMARY_BYTES`], with `…` if it was.
fn first_sentence(s: &str) -> String {
    let mut end = s.len();
    for (i, ch) in s.char_indices() {
        if ch == '\n' {
            end = i;
            break;
        }
        if matches!(ch, '.' | '!' | '?') && s[i + 1..].chars().next().is_none_or(char::is_whitespace) {
            end = i + 1;
            break;
        }
    }
    let t = s[..end].trim_end();
    if t.len() <= SUMMARY_BYTES {
        return t.to_owned();
    }
    let mut cut = SUMMARY_BYTES;
    while !t.is_char_boundary(cut) {
        cut -= 1;
    }
    format!("{}…", &t[..cut])
}

/// Every current digest claim, assessed and checked (section 2.2), in causal order.
fn read_digests<'a>(
    g: &'a Graph,
    view: &CurrentView,
    assessor: &Assessor,
    policy: &Policy,
    position: &HashMap<ContributionId, usize>,
) -> Vec<Digest<'a>> {
    let mut out = Vec::new();
    let mut ancestry: HashMap<ContributionId, HashSet<ContributionId>> = HashMap::new();
    let mut ids: Vec<ContributionId> = g
        .iter()
        .filter(|c| !view.hidden.contains(&c.id()))
        .filter(|c| matches!(c.body(), Body::Claim { tags, .. } if tags.iter().any(|t| t == "type:digest")))
        .map(|c| c.id())
        .collect();
    ids.sort_by_key(|id| position[id]);
    for id in ids {
        let c = g.get(&id).expect("listed ids exist");
        let Body::Claim { tags, .. } = c.body() else { continue };
        let (t, problems) = typed::read(tags);
        if t.ty.as_deref() != Some("digest") || !problems.is_empty() {
            continue;
        }
        let (Some(scope), Some(of), Some(count)) = (t.data.get("scope"), t.data.get("of"), t.data.get("count")) else {
            continue;
        };
        let (Some(scopes), Ok(count)) = (typed::scopes(scope), count.parse::<usize>()) else { continue };
        if count == 0 {
            continue;
        }
        // Its source relations, current or not, and every retraction in their chains.
        let mut current = Vec::new();
        let mut bound: Vec<ContributionId> = Vec::new();
        for r in g.referrers(&id) {
            if r.author() != c.author() {
                continue;
            }
            if let Body::Relation { from, kind: RelationKind::DependsOn, to, .. } = r.body()
                && *from == id
            {
                bound.push(r.id());
                if !g.is_retracted(&r.id()) {
                    current.push(*to);
                }
            }
        }
        let mut stack = bound.clone();
        while let Some(x) = stack.pop() {
            for r in g.referrers(&x) {
                if matches!(r.body(), Body::Retract { target, .. } if *target == x) {
                    bound.push(r.id());
                    stack.push(r.id());
                }
            }
        }
        current.sort_by_key(|s| position[s]);
        current.dedup();
        let of_typed = current.iter().filter(|s| g.get(s).is_some_and(|c| is_of(c, of))).count();

        let a = assessor.assess(&id).expect("a claim is a subject");
        let mut validated_by: Vec<AgentId> = Vec::new();
        let state = match a.status {
            Status::Accepted | Status::NeedsRecheck => {
                for p in &a.passes {
                    let seen = ancestry.entry(*p).or_insert_with(|| ancestors(g, p));
                    if bound.iter().all(|x| seen.contains(x)) {
                        validated_by.push(g.get(p).expect("passes exist").author());
                    }
                }
                validated_by.sort();
                validated_by.dedup();
                if validated_by.len() < policy.min_passes {
                    State::Unvalidated("sources changed after its passes".into())
                } else if count != of_typed {
                    State::Unvalidated(format!("count is {count}, but {of_typed} of its sources are {of} items"))
                } else if a.status == Status::Accepted {
                    State::Served
                } else {
                    State::Stale(a.changes.clone())
                }
            }
            _ => State::Ignored,
        };
        if !matches!(state, State::Served | State::Stale(_)) {
            validated_by.clear();
        }
        let scopes = scopes.into_iter().map(str::to_owned).collect();
        out.push(Digest { c, scopes, of: of.clone(), count, sources: current, state, validated_by });
    }
    out
}

/// The task section's state (section 2.4 step 3).
fn task_part<'a>(
    g: &'a Graph,
    view: &CurrentView,
    assessor: &Assessor,
    position: &HashMap<ContributionId, usize>,
    triager: Option<AgentId>,
    c: &'a Contribution,
) -> TaskPart<'a> {
    let id = c.id();
    let mut by: Vec<ContributionId> = g
        .referrers(&id)
        .filter(|r| !view.hidden.contains(&r.id()))
        .filter_map(|r| match r.body() {
            Body::Relation { from, kind: RelationKind::Implements, to, .. } if *to == id => Some(*from),
            _ => None,
        })
        .filter(|f| !view.hidden.contains(f))
        .collect();
    by.sort_by_key(|f| position[f]);
    by.dedup();
    let implemented_by: Vec<(&Contribution, Option<Status>)> =
        by.iter().map(|f| (g.get(f).expect("related ids exist"), assessor.assess(f).map(|a| a.status))).collect();
    let mut findings = Vec::new();
    if let Some(t) = triager {
        for f in &by {
            for (finding, triage) in crate::findings_against(g, view, t, f) {
                if triage.blocks() {
                    findings.push((finding, *f, triage));
                }
            }
        }
    }
    // The default rule: any author contends, up to 4h out. `--contender` and `--max-for` here come with
    // `bracken queue` (brief-and-intents.md PR 5).
    let intents = crate::live_intents(g, view, &id, crate::now_ms(), &crate::IntentRule::default());
    TaskPart { c, implemented_by, intents, findings }
}

/// "For you" (section 2.4 step 5): contradictions of `me`'s current claims, and answers to `me`'s questions.
fn for_you<'a>(
    g: &'a Graph,
    view: &CurrentView,
    order: &[ContributionId],
    triager: Option<AgentId>,
    me: AgentId,
) -> ForYou<'a> {
    let mine = |id: &ContributionId| {
        !view.hidden.contains(id)
            && g.get(id).is_some_and(|t| t.author() == me && matches!(t.body(), Body::Claim { .. }))
    };
    let mut contradictions = Vec::new();
    let mut answers = Vec::new();
    for id in order {
        if view.hidden.contains(id) {
            continue;
        }
        let r = g.get(id).expect("ordered ids exist");
        match r.body() {
            Body::Relation { from, kind: RelationKind::Contradicts, to, .. } if r.author() != me && mine(to) => {
                let triage = triager.map(|t| crate::triage(g, view, t, from));
                contradictions.push((r, *from, *to, triage));
            }
            Body::Relation { from, kind: RelationKind::Refines, to, .. }
                if mine(to)
                    && g.get(from).is_some_and(|f| f.author() != me)
                    && g.get(to).is_some_and(|q| is_of(q, "question")) =>
            {
                answers.push((r, *from, *to));
            }
            _ => {}
        }
    }
    ForYou { me, contradictions, answers }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_first_sentence_ends_at_its_stop_or_line_and_is_cut_at_240_bytes() {
        assert_eq!(first_sentence("One. Two."), "One.");
        assert_eq!(first_sentence("v1.2 is out. Then"), "v1.2 is out.");
        assert_eq!(first_sentence("first line\nsecond"), "first line");
        assert_eq!(first_sentence("no stop"), "no stop");
        let long = "é".repeat(200);
        let cut = first_sentence(&long);
        assert!(cut.ends_with('…') && cut.len() <= SUMMARY_BYTES + '…'.len_utf8(), "{cut}");
    }

    #[test]
    fn a_day_is_utc_and_never_past_year_9999() {
        assert_eq!(utc_day(0), "1970-01-01");
        assert_eq!(utc_day(1_764_806_400_000), "2025-12-04");
        assert_eq!(utc_day(u64::MAX), "9999-12-31");
    }
}
