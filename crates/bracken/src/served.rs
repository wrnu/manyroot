//! Reads answered from the index without opening the store (PR 3b of task `7d140f132b1a`, decision
//! `684eeb79d3fb`; docs/design/index-store.md section 5, Served reads): `heads`, `show` (unless
//! `--follow-changes`) and `log` (unless `--open` or `--since <cursor>`).
//!
//! Each works out the same page the full path does ([`LogPage`], [`ShowPage`], [`print_heads`]) from the
//! index and the printed rows' objects alone, and prints it through the same functions, so the bytes are
//! the full path's. Whatever the index can't answer, or answers only by guessing, isn't served: the full
//! path answers, and words every error. That includes an index that isn't fresh, any user error (an unknown
//! name, an ambiguous prefix), and a `log` that would print so many rows that reading their objects one by
//! one is slower than the full open.
//!
//! **The oracle** ([`checked`]): with `BRACKEN_FULL_CHECK`, both run and the full path's bytes are printed.
//! If the index answered, its bytes must be the same, text and `--json` alike, or the command fails. The
//! full recompute stays the authority. Should `objects/` change while they run, the two may rightly
//! differ, so they aren't compared.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::Path;

use anyhow::{Result, bail};
use manyroot::{AgentId, Assessment, Body, BodyKind, Contribution, ContributionId, Policy, RelationKind, Status};

use crate::index::read::{LogQuery, Reader};
use crate::{
    Command, Facts, Intent, LogPage, Names, ShowPage, caller, capture, intent_until, listing, now_ms, print_heads,
    print_json, snapshot,
};

/// `log` rows past which the full path answers: each printed row reads its object (about 0.1 ms), which
/// the full open reads from its snapshot, so printing much of a Ground is faster through it.
const MAX_ROWS: usize = 1000;

/// [`MAX_ROWS`], or in debug builds `BRACKEN_TEST_MAX_ROWS`, so a test needn't write a thousand objects.
fn max_rows() -> usize {
    #[cfg(debug_assertions)]
    if let Some(n) = std::env::var("BRACKEN_TEST_MAX_ROWS").ok().and_then(|v| v.parse().ok()) {
        return n;
    }
    MAX_ROWS
}

/// Whether the index may answer `command` (decision `684eeb79d3fb`'s set).
pub fn servable(command: &Command) -> bool {
    match command {
        Command::Heads { .. } => true,
        Command::Show { policy, .. } => !policy.follow_changes,
        Command::Log { open, since, .. } => !open && since.as_deref().is_none_or(|s| listing::Since::date(s).is_some()),
        _ => false,
    }
}

/// `command`'s output from the index, or `None` if the full path should answer. An error means the same,
/// unless it is the index's damage ([`damaged`]), which the caller sets aside.
pub fn answer(dir: &Path, agent: Option<&str>, command: &Command, check: bool) -> Result<Option<Vec<u8>>> {
    let Some(reader) = Reader::open(dir, check)? else { return Ok(None) };
    let ix = Ix { r: &reader, failed: RefCell::new(None) };
    let mut served = true;
    let out = capture(|| {
        served = run(dir, &ix, agent, command)?;
        Ok(())
    })?;
    if let Some(e) = ix.failed.into_inner() {
        return Err(e);
    }
    reader.finish();
    Ok(served.then_some(out))
}

/// Whether `e` says the index is damaged, and how: `Some(true)` for a file SQLite calls corrupt.
pub fn damaged(e: &anyhow::Error) -> Option<bool> {
    if e.chain().any(|c| c.downcast_ref::<crate::index::Damaged>().is_some()) {
        return Some(false);
    }
    crate::index::is_damage(e).then_some(true)
}

/// The full check's read (section 7, Oracle): the index's answer, if it gives one, then the full path's,
/// which is printed; a difference between the two fails the command, as does an index that fails where
/// the full path doesn't.
pub fn checked(dir: &Path, agent: Option<&str>, command: Command) -> Result<()> {
    let stats = crate::index::Before::stats(dir);
    // One clock for both, so an intent's age reads the same in each.
    let _now = crate::PinnedNow::new();
    let served = answer(dir, agent, &command, true);
    let full = capture(|| {
        let s = snapshot::Refreshing::open(dir, snapshot::Refresh::Yes)?;
        crate::run_read(&s, agent, command)
    })?;
    let changed = crate::index::Before::stats(dir) != stats;
    report(match &served {
        _ if changed => "not compared: objects/ changed",
        Ok(Some(_)) => "compared",
        _ => "not compared",
    });
    match served {
        _ if changed => {}
        Ok(None) => {}
        Ok(Some(out)) if out == full => {}
        Ok(Some(out)) => bail!(
            "BRACKEN_FULL_CHECK: the index's answer differs from the full open's: {}",
            first_difference(&out, &full)
        ),
        Err(e) => return Err(e.context("BRACKEN_FULL_CHECK: the index's read failed where the full open's didn't")),
    }
    crate::write_stdout(&full);
    Ok(())
}

/// A test hook, in debug builds only: with `BRACKEN_TEST_SERVED` set, says on stderr how a read was
/// answered, so the tests can tell a served read from the full path's.
pub fn report(how: &str) {
    #[cfg(debug_assertions)]
    if std::env::var_os("BRACKEN_TEST_SERVED").is_some() {
        eprintln!("bracken: read {how}");
    }
    let _ = how;
}

/// Where two outputs first differ, as the line from each.
fn first_difference(served: &[u8], full: &[u8]) -> String {
    let (a, b) = (String::from_utf8_lossy(served), String::from_utf8_lossy(full));
    let (mut a_lines, mut b_lines) = (a.lines(), b.lines());
    for n in 1.. {
        match (a_lines.next(), b_lines.next()) {
            (Some(x), Some(y)) if x == y => continue,
            (None, None) => break,
            (x, y) => return format!("line {n}: index {:?}, full {:?}", x.unwrap_or("(end)"), y.unwrap_or("(end)")),
        }
    }
    "the same lines, other bytes".into()
}

/// The index as [`Facts`] while a page prints: the first lookup that fails is kept and the page thrown
/// away ([`answer`]).
struct Ix<'r> {
    r: &'r Reader,
    failed: RefCell<Option<anyhow::Error>>,
}

impl Ix<'_> {
    fn keep<T: Default>(&self, got: Result<T>) -> T {
        got.unwrap_or_else(|e| {
            self.failed.borrow_mut().get_or_insert(e);
            T::default()
        })
    }
}

impl Facts for Ix<'_> {
    fn is_retracted(&self, id: &ContributionId) -> bool {
        self.keep(self.r.is_retracted(id))
    }

    fn kind_of(&self, id: &ContributionId) -> Option<BodyKind> {
        self.keep(self.r.find(id).map(|o| o.map(|o| o.kind)))
    }
}

/// Prints `command`'s page; `false`, having printed nothing, if the full path should answer.
fn run(dir: &Path, ix: &Ix, agent: Option<&str>, command: &Command) -> Result<bool> {
    let r = ix.r;
    let Ok(names) = Names::at(dir) else { return Ok(false) };
    match command {
        Command::Heads { compact, out } => {
            let heads: Vec<Contribution> = r.heads()?.iter().map(|id| r.contribution(id)).collect::<Result<_>>()?;
            let heads: Vec<&Contribution> = heads.iter().collect();
            let prefixes = (*compact && !out.json).then(|| prefixes(r, &heads)).transpose()?;
            print_heads(ix, &names, &heads, prefixes.as_ref(), out.json);
        }
        Command::Show { id, policy, intents, out } => {
            let Ok(policy) = policy.build(&names) else { return Ok(false) };
            let Ok(rule) = intents.build(&names) else { return Ok(false) };
            let Some(id) = r.resolve_prefix(id)? else { return Ok(false) };
            let c = r.contribution(&id)?;
            let now = now_ms();
            let referrers: Vec<Contribution> =
                r.referrers(&id)?.iter().map(|o| r.contribution(&o.id)).collect::<Result<_>>()?;
            let live = live_intents(r, &id, now)?;
            let mut intents: Vec<Intent> =
                live.iter().map(|(claim, until, until_ms)| Intent::new(claim, until.clone(), *until_ms)).collect();
            // The same rule as the full path's, on the same facts, read from the index.
            crate::intents::rank(&mut intents, &id, now, &rule, r)?;
            let page = ShowPage {
                c: &c,
                assessment: assess(r, &policy, &id)?,
                referrers: referrers.iter().collect(),
                intents,
                now,
                rule,
            };
            if out.json {
                print_json(&page.json(ix, &names));
            } else {
                page.print(ix, &names);
            }
        }
        Command::Log { kind, tag, author, current, since, limit, compact, full, open, triager: _, out } => {
            // The full path refuses this, and says why.
            if *full && since.is_none() && tag.is_none() && !open {
                return Ok(false);
            }
            let compact = *compact || ((since.is_some() || tag.is_some()) && !full);
            let author = match author.as_deref().map(|a| names.resolve(a)) {
                Some(Ok(a)) => Some(a),
                Some(Err(_)) => return Ok(false),
                None => None,
            };
            let since_ms = match since.as_deref().map(listing::Since::date) {
                Some(Some(Ok(ms))) => Some(ms),
                Some(_) => return Ok(false),
                None => None,
            };
            let query = LogQuery { kind: *kind, author, tag: tag.clone(), current: *current, since_ms, limit: *limit };
            let Some((rows, total)) = r.log(&query, max_rows())? else { return Ok(false) };
            let omitted = limit.map_or(0, |n| total.saturating_sub(n));
            let rows: Vec<Contribution> = rows.iter().map(|o| r.contribution(&o.id)).collect::<Result<_>>()?;
            let rows: Vec<&Contribution> = rows.iter().collect();
            let (me, note) = if since.is_some() { caller(&names, agent) } else { (None, None) };
            let mut for_you = Vec::new();
            if let Some(me) = me {
                for c in &rows {
                    if concerns(r, me, c)? {
                        for_you.push(c.id());
                    }
                }
            }
            let marks = if *current {
                let mut marks = HashMap::new();
                for c in &rows {
                    marks.insert(c.id(), by_others(r, c)?);
                }
                Some(marks)
            } else {
                None
            };
            let prefixes = (compact && !out.json).then(|| prefixes(r, &rows)).transpose()?;
            let cursor = (since.is_some() || limit.is_some()).then(|| cursor(r)).transpose()?;
            let page = LogPage { rows, omitted, marks, prefixes, me, for_you, note, cursor };
            page.print(ix, &names, out.json, compact, since.is_some(), limit.is_some());
        }
        _ => return Ok(false),
    }
    Ok(true)
}

/// Each row's shortest unique prefix, as `listing::unique_prefixes` gives it over every id.
fn prefixes(r: &Reader, rows: &[&Contribution]) -> Result<HashMap<ContributionId, String>> {
    rows.iter().map(|c| Ok((c.id(), r.unique_prefix(&c.id(), listing::COMPACT_ID_DIGITS)?))).collect()
}

/// `listing::cursor`: the heads, as sorted full ids joined by commas.
fn cursor(r: &Reader) -> Result<String> {
    Ok(r.heads()?.iter().map(ContributionId::to_hex).collect::<Vec<_>>().join(","))
}

fn author_of(r: &Reader, id: &ContributionId) -> Result<Option<AgentId>> {
    Ok(r.find(id)?.map(|o| o.author))
}

/// `crate::concerns`, from the index.
fn concerns(r: &Reader, me: AgentId, c: &Contribution) -> Result<bool> {
    let mine = |id: &ContributionId| -> Result<bool> { Ok(author_of(r, id)? == Some(me)) };
    if c.author() == me {
        return Ok(false);
    }
    match c.body() {
        Body::Evidence { target, .. } => mine(target),
        Body::Relation { kind: RelationKind::Contradicts, to, .. } => mine(to),
        Body::Relation { from, kind: RelationKind::Implements, .. } => Ok(!mine(from)?),
        Body::Claim { .. } | Body::Artifact { .. } => r.has_relation_from(&c.id(), RelationKind::Implements),
        _ => Ok(false),
    }
}

/// `CurrentView::by_others` for a row `log --current` shows: the supersedes relations other authors wrote
/// to it, not retracted, from a subject that isn't retracted, in referrer order, each as its `from` and
/// the relation's author.
fn by_others(r: &Reader, c: &Contribution) -> Result<Vec<(ContributionId, AgentId)>> {
    let mut out = Vec::new();
    for (rel, from) in r.relations_to(&c.id(), RelationKind::Supersedes)? {
        if rel.author == c.author() || r.is_retracted(&rel.id)? {
            continue;
        }
        let f = r.get(&from)?;
        if matches!(f.kind, BodyKind::Claim | BodyKind::Artifact) && !r.is_retracted(&from)? {
            out.push((from, rel.author));
        }
    }
    Ok(out)
}

/// `crate::live_intents`' live set, from the index, before the winner rule ([`crate::intents::rank`]): each
/// claim, its `until:` as written, and in milliseconds.
fn live_intents(r: &Reader, target: &ContributionId, now: u64) -> Result<Vec<(Contribution, String, u64)>> {
    let delivered_by: Vec<_> = r.relations_to(target, RelationKind::Implements)?;
    let mut intents: Vec<(Contribution, String, u64)> = Vec::new();
    for (rel, from) in r.relations_to(target, RelationKind::Refines)? {
        if r.is_hidden(&rel.id)? {
            continue;
        }
        let claim = r.get(&from)?;
        // Only a claim of the relation's author tagged `intent` can be one; the tag table says which
        // before its object is read.
        if rel.author != claim.author || claim.kind != BodyKind::Claim || !r.has_tag(&from, crate::INTENT_TAG)? {
            continue;
        }
        let c = r.contribution(&from)?;
        let Some((until, until_ms)) = intent_until(&c) else { continue };
        if until_ms <= now {
            continue;
        }
        let mut delivered = false;
        for (d, _) in &delivered_by {
            if d.author == claim.author && !r.is_retracted(&d.id)? && !r.is_ancestor(&d.id, &from)? {
                delivered = true;
                break;
            }
        }
        if !delivered {
            let until = until.to_owned();
            intents.push((c, until, until_ms));
        }
    }
    intents.sort_by_key(|(c, _, _)| (c.content().timestamp_ms, c.id()));
    intents.dedup_by_key(|(c, _, _)| c.id());
    Ok(intents)
}

/// `Policy::assess` without `follow_changes`, from the index (manyroot's validation.rs, `compute_base`
/// and `Assessor::assess`): counted, unretracted evidence about a subject decides its status, and an
/// accepted one is superseded by the accepted subjects its own author's unretracted supersedes relations
/// name.
fn assess(r: &Reader, policy: &Policy, id: &ContributionId) -> Result<Option<Assessment>> {
    let Some(own) = base(r, policy, id)? else { return Ok(None) };
    let stands = |s: Status| matches!(s, Status::Accepted | Status::NeedsRecheck);
    let mut superseded_by = Vec::new();
    if stands(own.status) {
        let author = r.get(id)?.author;
        for (rel, from) in r.relations_to(id, RelationKind::Supersedes)? {
            if rel.author == author
                && !r.is_retracted(&rel.id)?
                && base(r, policy, &from)?.is_some_and(|b| stands(b.status))
            {
                superseded_by.push(from);
            }
        }
        superseded_by.sort();
        superseded_by.dedup();
    }
    let status = if superseded_by.is_empty() { own.status } else { Status::Superseded };
    Ok(Some(Assessment { id: *id, status, passes: own.passes, fails: own.fails, superseded_by, changes: vec![] }))
}

/// A subject's status before supersession, with its counted passes and fails in referrer order.
fn base(r: &Reader, policy: &Policy, id: &ContributionId) -> Result<Option<Assessment>> {
    let Some(subject) = r.find(id)?.filter(|o| matches!(o.kind, BodyKind::Claim | BodyKind::Artifact)) else {
        return Ok(None);
    };
    let counts =
        |author: AgentId| author != subject.author && policy.validators.as_ref().is_none_or(|v| v.contains(&author));
    let (mut passes, mut fails) = (Vec::new(), Vec::new());
    let mut pass_authors = HashSet::new();
    for (e, pass) in r.evidence(id)? {
        if !counts(e.author) || r.is_retracted(&e.id)? {
            continue;
        }
        if pass {
            pass_authors.insert(e.author);
            passes.push(e.id);
        } else {
            fails.push(e.id);
        }
    }
    let status = if r.is_retracted(id)? {
        Status::Retracted
    } else if !fails.is_empty() {
        Status::Rejected
    } else if pass_authors.len() >= policy.min_passes {
        Status::Accepted
    } else {
        Status::Pending
    };
    Ok(Some(Assessment { id: *id, status, passes, fails, superseded_by: vec![], changes: vec![] }))
}

/// The winner rule's reads, from the index ([`crate::intents::rank`]).
impl crate::intents::IntentFacts for Reader {
    fn contribution(&self, id: &ContributionId) -> Result<Option<Contribution>> {
        self.find(id)?.map(|_| Reader::contribution(self, id)).transpose()
    }

    fn referrers(&self, id: &ContributionId) -> Result<Vec<Contribution>> {
        Reader::referrers(self, id)?.iter().map(|o| Reader::contribution(self, &o.id)).collect()
    }

    fn is_retracted(&self, id: &ContributionId) -> Result<bool> {
        Reader::is_retracted(self, id)
    }

    fn is_ancestor(&self, a: &ContributionId, b: &ContributionId) -> Result<bool> {
        Reader::is_ancestor(self, a, b)
    }
}
