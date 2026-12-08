//! `bracken gate`: the Ground side of the merge gate (decision `31bb0759ba3c`, task `970e0ed04331`), the
//! checks scripts/merge has made in bash and jq, in one portable command over one read of the replica.
//!
//! **Always a full check.** The gate opens the replica with [`Store::open`]: every object read, decoded
//! and checked against every validity rule, signatures included. It never reads or writes the verified
//! snapshot or the index (docs/cli.md, The verified snapshot; Reads from the index), whatever
//! `BRACKEN_FULL_CHECK` says, so a cache someone tampered with can't change its answer: an object
//! overwritten after it was cached makes the gate refuse the replica, and a doctored index is never read.
//!
//! **Who counts.** As in scripts/merge (finding `20a7646f3579`), a claim the gate reads is current if
//! `log --current` shows it (not retracted, not superseded by its own author, not referring to anything
//! hidden) and no one in the trusted set (`--triage-by`, default manager, and `--owner`, default owner)
//! has superseded it. Anyone can relate a claim of theirs `supersedes` any claim, so anyone else's
//! supersede is ignored, and named on a `note  ignored` line. Triage, deferrals, owner reviews, batch claims
//! and the decisions that keep an experiment count only when `--triage-by` wrote them; approvals only when
//! `--owner` did.
//!
//! The checks, each an `ok` or `FAIL` row (the exit is 0 only if every row is ok):
//! 1. `claim`: the claim is current. With `--pr <n>`, it is also a pr claim (tagged pr) for PR #n: typed
//!    exactly `pr` with conforming typed fields, or untyped with a statement `PR #<n> <branch> @ <sha>:`.
//! 2. `gate`, with `--min-passes`: accepted under the policy.
//! 3. `findings`: `bracken findings`' own check: nothing untriaged, every confirmed finding deferred.
//! 4. `owner-review` and `owner`, on request: see [`GateArgs`].
//! 5. `experiments`, with `--check-experiments-in <file>`: every experiment the file cites is current and
//!    unexpired, or kept by a current decision.
//! 6. `batch`, with `--batch <claim>`: the batch claim is current and well formed, and every member passes
//!    checks 1 to 4.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, ensure};
use clap::Args;
use manyroot::{AgentId, Body, Contribution, ContributionId, Graph, Policy, RelationKind, Status, Store};
use serde_json::{Value, json};

use crate::{CurrentView, Names, Triage, decide, findings_against, print_json, terminal, typed};

/// An experiment with no `expires:` ends this long after it was written; none ends later than [`MAX_DAYS`].
const DEFAULT_DAYS: u64 = 14;
const MAX_DAYS: u64 = 28;
const DAY: u64 = 86_400;

#[derive(Args)]
pub struct GateArgs {
    /// The claim to decide on (a unique prefix will do). Not with --batch, which names its members.
    #[arg(required_unless_present = "batch", conflicts_with = "batch")]
    claim: Option<String>,
    /// The claim is a pr claim for this PR: tagged pr, and typed exactly pr with conforming fields, or
    /// untyped with a statement starting `PR #<N> <branch> @ <full sha>:`. Its PR, branch, sha and Weave
    /// proposal are in the JSON.
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u64).range(1..))]
    pr: Option<u64>,
    /// Check acceptance: only count evidence from these agents (local name or public key). Repeatable.
    #[arg(long = "validator", value_name = "AGENT", requires = "min_passes")]
    validators: Vec<String>,
    /// Check acceptance: the claim must be accepted with at least this many independent passes.
    #[arg(long, value_name = "N")]
    min_passes: Option<usize>,
    /// Acceptance follows changes, as for `show --follow-changes`.
    #[arg(long, requires = "min_passes")]
    follow_changes: bool,
    /// The identity whose evidence triages findings, whose tasks defer them, and whose owner reviews,
    /// batch claims and decisions count. It and --owner are the only others whose supersedes count.
    #[arg(long, value_name = "NAME", default_value = "manager")]
    triage_by: String,
    /// The identity whose approvals count, and whose supersedes count with --triage-by's.
    #[arg(long, value_name = "NAME", default_value = "owner")]
    owner: String,
    /// Require a current claim tagged owner-review, written by --triage-by, whose first line names the
    /// claim's full id and the head's sha (needs --pr or --batch, for the sha).
    #[arg(long)]
    require_owner_review: bool,
    /// Require the owner's own approval: a current claim tagged approval, written by --owner and not
    /// tagged delegated, that --owner related supports the claim itself.
    #[arg(long)]
    require_owner_approval: bool,
    /// With --require-owner-approval: the approval's statement must also name the claim, `of <full id>:`,
    /// as `scripts/owner-approve <claim>` writes it (what Weave's format freeze asks).
    #[arg(long, requires = "require_owner_approval")]
    approval_names_claim: bool,
    /// Check the experiments this file cites (an AGENTS.md): each word of 8 to 64 hex digits that prefixes
    /// an experiment's id, and each one on a `Running:` line, must be one current experiment, unexpired or
    /// kept by a current decision of --triage-by's that supports it.
    #[arg(long, value_name = "FILE")]
    check_experiments_in: Option<PathBuf>,
    /// The day experiments are judged on, YYYY-MM-DD. Defaults to today, UTC.
    #[arg(long, value_name = "DATE")]
    today: Option<String>,
    /// Decide on a batch: a current claim of --triage-by's tagged batch, `Batch of <n> on main <sha> tree
    /// <key>, tested in this order: 1 PR #<n> <claim> @ <sha>; 2 ...`. Each member is checked as a claim
    /// with its --pr, and its sha must be the one the batch lists.
    #[arg(long, value_name = "ID", conflicts_with = "pr")]
    batch: Option<String>,
    /// Print machine-readable JSON.
    #[arg(long)]
    json: bool,
}

/// One check's outcome.
struct Row {
    name: &'static str,
    ok: bool,
    detail: String,
    /// The batch member it is about, from 1.
    member: Option<usize>,
}

/// A pr claim's fields, read from its typed tags or its statement.
#[derive(Clone)]
struct Pr {
    pr: String,
    branch: String,
    sha: String,
    weave: Option<String>,
}

impl Pr {
    fn json(&self) -> Value {
        json!({"pr": self.pr, "branch": self.branch, "sha": self.sha, "weave_proposal": self.weave})
    }
}

/// One member of a batch, as its claim lists it.
#[derive(Debug)]
struct Member {
    pr: u64,
    claim: ContributionId,
    sha: String,
}

/// Findings against a claim, with their triage, as `bracken findings` gives them.
type Found = Vec<(ContributionId, Triage)>;

/// A batch claim, read.
struct Batch {
    id: ContributionId,
    main: String,
    tree: String,
    members: Vec<Member>,
}

/// One experiment's state on the day judged: active or expired, with the day it ends, or malformed.
enum ExpState {
    Active(String),
    Expired(String),
    Malformed(String),
}

/// Everything the checks read, worked out once.
struct Ctx<'a> {
    g: &'a Graph,
    names: Names,
    view: CurrentView,
    order: Vec<ContributionId>,
    /// `bracken findings`' triager.
    triager: AgentId,
    /// The keys `--triage-by` and `--owner` name, and those two names, for messages.
    triage_by: BTreeSet<AgentId>,
    owner: BTreeSet<AgentId>,
    triage_name: String,
    owner_name: String,
}

/// Every key a name stands for: each agent entry of that name, or the key it spells.
fn agents_named(names: &Names, who: &str) -> BTreeSet<AgentId> {
    let mut set: BTreeSet<AgentId> = names.0.iter().filter(|(_, n)| n.as_str() == who).map(|(a, _)| *a).collect();
    set.extend(who.parse::<AgentId>().ok());
    set
}

fn tagged(c: &Contribution, tag: &str) -> bool {
    matches!(c.body(), Body::Claim { tags, .. } if tags.iter().any(|t| t == tag))
}

fn statement(c: &Contribution) -> &str {
    match c.body() {
        Body::Claim { statement, .. } => statement,
        _ => "",
    }
}

fn hex(s: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// `s` with a run of ASCII digits taken off its front: the digits and the rest.
fn digits(s: &str) -> (&str, &str) {
    let n = s.bytes().take_while(u8::is_ascii_digit).count();
    s.split_at(n)
}

impl Ctx<'_> {
    fn trusted(&self, a: &AgentId) -> bool {
        self.triage_by.contains(a) || self.owner.contains(a)
    }

    /// Current as the gate reads it: a claim `log --current` shows, that neither --triage-by nor --owner
    /// superseded.
    fn live(&self, id: &ContributionId) -> bool {
        self.g.get(id).is_some_and(|c| matches!(c.body(), Body::Claim { .. }))
            && !self.view.hidden.contains(id)
            && self.view.by_others(id).iter().all(|(_, a)| !self.trusted(a))
    }

    fn name(&self, a: &AgentId) -> String {
        self.names.display(a)
    }

    /// The note naming supersedes of `id` that don't count, if it has any.
    fn ignored(&self, id: &ContributionId, what: &str) -> Option<String> {
        let who: Vec<String> = self
            .view
            .by_others(id)
            .iter()
            .filter(|(_, a)| !self.trusted(a))
            .map(|(s, a)| format!("{} by {}", s.short(), self.name(a)))
            .collect();
        (!who.is_empty()).then(|| {
            format!(
                "{what} {} is superseded by {}: ignored, since only its author, {} or {} can supersede it here \
                 (finding 20a7646f3579)",
                id.short(),
                who.join(", "),
                self.triage_name,
                self.owner_name
            )
        })
    }
}

/// How to read a pr claim (scripts/merge's pr_typed): typed exactly pr with conforming fields, or untyped by
/// its statement. A namespaced type such as bracken.pr isn't pr.
fn read_pr(c: &Contribution) -> Result<Pr, String> {
    let Body::Claim { statement, tags } = c.body() else {
        return Err("it isn't a claim".into());
    };
    let typed = typed::json(statement, tags, c.parents());
    let ty = typed.as_ref().and_then(|t| t["type"].as_str());
    let Some(ty) = ty else {
        return untyped_pr(statement).ok_or_else(|| "its statement isn't 'PR #<n> <branch> @ <sha>: ...'".into());
    };
    let t = typed.as_ref().expect("a type means a typed reading");
    if ty != "pr" {
        return Err(format!("it is typed {ty}, not pr"));
    }
    let problems: Vec<&str> =
        t["problems"].as_array().map(|p| p.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    if !problems.is_empty() {
        return Err(format!("its typed fields don't conform: {}", problems.join("; ")));
    }
    let field = |k: &str| t["data"][k].as_str().unwrap_or_default().to_owned();
    let (pr, branch, sha) = (field("pr"), field("branch"), field("sha"));
    if pr.is_empty() || !pr.bytes().all(|b| b.is_ascii_digit()) || !hex(&sha, 40, 40) || branch.is_empty() {
        return Err("its typed pr fields aren't a PR number, branch and sha".into());
    }
    let weave =
        t["data"]["weave"].as_str().map(str::to_owned).or_else(|| typed::weave_proposal(statement).map(str::to_owned));
    Ok(Pr { pr, branch, sha, weave })
}

/// `PR #<digits> <branch> @ <40 hex>:` at the statement's start, the branch holding no space.
fn untyped_pr(statement: &str) -> Option<Pr> {
    let (pr, rest) = digits(statement.strip_prefix("PR #")?);
    let rest = rest.strip_prefix(' ')?;
    let (branch, rest) = rest.split_once(' ')?;
    let rest = rest.strip_prefix("@ ")?;
    let sha = rest.get(..40)?;
    (!pr.is_empty() && !branch.is_empty() && hex(sha, 40, 40) && rest[40..].starts_with(':')).then(|| Pr {
        pr: pr.to_owned(),
        branch: branch.to_owned(),
        sha: sha.to_owned(),
        weave: typed::weave_proposal(statement).map(str::to_owned),
    })
}

/// `Batch of <n> on main <40 hex> tree <40-64 hex>, tested in this order: <members>`, each member
/// `<k> PR #<n> <64 hex> @ <40 hex>`, joined by `; `, numbered from 1, as many as it says.
fn parse_batch(statement: &str) -> Result<(String, String, Vec<Member>), String> {
    let shape = || "its statement isn't 'Batch of <n> on main <sha> tree <key>, tested in this order: ...'".to_owned();
    let (n, rest) = digits(statement.strip_prefix("Batch of ").ok_or_else(shape)?);
    let rest = rest.strip_prefix(" on main ").ok_or_else(shape)?;
    let main = rest.get(..40).filter(|m| hex(m, 40, 40)).ok_or_else(shape)?;
    let rest = rest[40..].strip_prefix(" tree ").ok_or_else(shape)?;
    let (tree, mut items) = rest.split_once(", tested in this order: ").ok_or_else(shape)?;
    let count: usize = n.parse().ok().filter(|_| !n.starts_with('0')).ok_or_else(shape)?;
    if !hex(tree, 40, 64) {
        return Err(shape());
    }
    let mut members = Vec::new();
    while !items.is_empty() {
        let item;
        (item, items) = items.split_once("; ").unwrap_or((items, ""));
        let k = members.len() + 1;
        let bad = || format!("its member {k} isn't '{k} PR #<n> <claim> @ <sha>'");
        let rest = item.strip_prefix(&format!("{k} PR #")).ok_or_else(bad)?;
        let (pr, rest) = digits(rest);
        let rest = rest.strip_prefix(' ').ok_or_else(bad)?;
        let (claim, sha) = rest.split_once(" @ ").ok_or_else(bad)?;
        let pr: u64 = pr.parse().ok().filter(|p| *p > 0 && !pr.starts_with('0')).ok_or_else(bad)?;
        if !hex(claim, 64, 64) || !hex(sha, 40, 40) {
            return Err(bad());
        }
        members.push(Member { pr, claim: claim.parse().map_err(|_| bad())?, sha: sha.to_owned() });
    }
    if members.len() != count {
        return Err(format!("it says {count} members and lists {}", members.len()));
    }
    Ok((main.to_owned(), tree.to_owned(), members))
}

/// Whether `word` appears in `text` as a whole hex word: not part of a longer run of hex digits.
fn names_word(text: &str, word: &str) -> bool {
    let hexd = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit() || ('a'..='f').contains(&c));
    text.match_indices(word)
        .any(|(at, _)| !hexd(text[..at].chars().next_back()) && !hexd(text[at + word.len()..].chars().next()))
}

/// The words of 8 to 64 hex digits, lowercased, that `grep -oiwE '[0-9a-f]{8,64}'` finds: whole runs of word
/// characters (letters, digits, `_`) that are all hex.
fn hex_words(text: &str) -> BTreeSet<String> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|w| (8..=64).contains(&w.len()) && w.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_ascii_lowercase)
        .collect()
}

/// The `YYYY-MM-DD` (UTC) of a time in seconds since the epoch, by calendar arithmetic, or `None` past
/// 9999-12-31: a timestamp is its author's claim, so any value must be read without panicking (finding
/// `1f8a1ccb6f14`), and a five-digit year wouldn't compare as a date string.
fn day_of(secs: u64) -> Option<String> {
    // Days from 1970-01-01 to 10000-01-01.
    const DAYS_TO_10000: u64 = 2_932_897;
    let days = secs / DAY;
    if days >= DAYS_TO_10000 {
        return None;
    }
    // Howard Hinnant's civil_from_days, on non-negative days.
    let z = days as i64 + 719_468;
    let (era, doe) = (z.div_euclid(146_097), z.rem_euclid(146_097));
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    Some(format!("{y:04}-{m:02}-{d:02}"))
}

/// Seconds since the epoch at the start (UTC) of a real day `YYYY-MM-DD`, or `None` before 1970.
fn start_of(day: &str) -> Option<u64> {
    if !typed::is_date(day) {
        return None;
    }
    let num = |r: std::ops::Range<usize>| day.get(r).and_then(|v| v.parse::<i64>().ok());
    let (y, m, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    // Howard Hinnant's days_from_civil.
    let y = y - i64::from(m <= 2);
    let (era, yoe) = (y.div_euclid(400), y.rem_euclid(400));
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(days).ok().map(|n| n * DAY)
}

/// The day an experiment says it ends: its typed expires key if it is typed exactly experiment and conforms,
/// else its statement's first `expires: YYYY-MM-DD` line.
fn given_expiry(c: &Contribution) -> Option<String> {
    let Body::Claim { statement, tags } = c.body() else { return None };
    if let Some(t) = typed::json(statement, tags, c.parents())
        && t["type"] == "experiment"
        && t["problems"].as_array().is_some_and(Vec::is_empty)
    {
        return t["data"]["expires"].as_str().map(str::to_owned);
    }
    statement.split('\n').find_map(|l| {
        let v = l.strip_prefix("expires:")?.trim_matches(|c| c == ' ' || c == '\t');
        let b = v.as_bytes();
        let shaped = b.len() == 10
            && b.iter().enumerate().all(|(i, c)| if i == 4 || i == 7 { *c == b'-' } else { c.is_ascii_digit() });
        shaped.then(|| v.to_owned())
    })
}

fn exp_state(c: &Contribution, today: &str) -> ExpState {
    let start = c.content().timestamp_ms / 1000;
    let t = match given_expiry(c) {
        None => start + DEFAULT_DAYS * DAY,
        Some(given) => match start_of(&given) {
            Some(t) => t,
            None => return ExpState::Malformed(format!("its expires date {given} isn't a real date")),
        },
    };
    let Some(ends) = day_of(t.min(start + MAX_DAYS * DAY)) else {
        return ExpState::Malformed("it ends after the year 9999, by its timestamp".into());
    };
    if ends.as_str() < today { ExpState::Expired(ends) } else { ExpState::Active(ends) }
}

/// The experiments check's findings, for the row and the JSON.
struct Experiments {
    states: Vec<(ContributionId, ExpState)>,
    lapsed: BTreeSet<ContributionId>,
}

impl Experiments {
    fn read(ctx: &Ctx, today: &str) -> Experiments {
        let g = ctx.g;
        let states: Vec<(ContributionId, ExpState)> = ctx
            .order
            .iter()
            .filter(|id| ctx.live(id) && tagged(g.get(id).expect("ordered ids exist"), "experiment"))
            .map(|id| (*id, exp_state(g.get(id).expect("ordered ids exist"), today)))
            .collect();
        let decisions: HashSet<ContributionId> = ctx
            .order
            .iter()
            .filter(|id| {
                let c = g.get(id).expect("ordered ids exist");
                tagged(c, "decision") && ctx.triage_by.contains(&c.author()) && ctx.live(id)
            })
            .copied()
            .collect();
        let lapsed = states
            .iter()
            .filter(|(_, s)| matches!(s, ExpState::Expired(_)))
            .filter(|(id, _)| {
                !g.referrers(id).any(|r| {
                    ctx.triage_by.contains(&r.author())
                        && !g.is_retracted(&r.id())
                        && matches!(r.body(), Body::Relation { from, kind: RelationKind::Supports, to, .. }
                            if to == id && decisions.contains(from))
                })
            })
            .map(|(id, _)| *id)
            .collect();
        Experiments { states, lapsed }
    }

    fn state(&self, id: &ContributionId) -> Option<&ExpState> {
        self.states.iter().find(|(i, _)| i == id).map(|(_, s)| s)
    }

    fn ends(&self, id: &ContributionId) -> &str {
        match self.state(id) {
            Some(ExpState::Expired(d) | ExpState::Active(d)) => d,
            _ => "",
        }
    }

    fn notes(&self) -> Vec<String> {
        let mut notes = Vec::new();
        if !self.lapsed.is_empty() {
            let l: Vec<String> =
                self.lapsed.iter().map(|id| format!("{} (ended {})", id.short(), self.ends(id))).collect();
            notes.push(format!(
                "expired, so their rules have lapsed unless a manager decision citing the metrics supports them: {}",
                l.join(" ")
            ));
        }
        let malformed: Vec<String> = self
            .states
            .iter()
            .filter_map(|(id, s)| match s {
                ExpState::Malformed(why) => Some(format!("{} ({why})", id.short())),
                _ => None,
            })
            .collect();
        if !malformed.is_empty() {
            notes.push(format!("malformed, so when they end can't be read: {}", malformed.join(" ")));
        }
        notes
    }
}

/// What the gate found, printed as rows or JSON.
#[derive(Default)]
struct Report {
    rows: Vec<Row>,
    notes: Vec<(&'static str, String)>,
}

impl Report {
    fn check(&mut self, name: &'static str, ok: bool, detail: String, member: Option<usize>) {
        self.rows.push(Row { name, ok, detail, member });
    }

    fn note(&mut self, name: &'static str, detail: Option<String>) {
        if let Some(d) = detail {
            self.notes.push((name, d));
        }
    }
}

/// Checks 1 to 4 for one claim. `pr` asks for a pr claim for that PR; `sha` (a batch member's) is the sha it
/// must name. Returns its pr fields, if it has them, and its findings.
fn check_claim(
    ctx: &Ctx,
    args: &GateArgs,
    report: &mut Report,
    id: &ContributionId,
    pr: Option<u64>,
    sha: Option<&str>,
    member: Option<usize>,
) -> Result<(Option<Pr>, Found)> {
    let g = ctx.g;
    let c = g.get(id).expect("resolved ids exist");
    // 1. The claim.
    let mut problems = Vec::new();
    let fields = match pr {
        None => None,
        Some(n) => match read_pr(c) {
            Ok(p) => {
                if p.pr != n.to_string() {
                    problems.push(format!("it is for PR #{}, not #{n}", p.pr));
                }
                if let Some(sha) = sha.filter(|s| *s != p.sha) {
                    problems.push(format!("it names {}, and the batch lists {sha}", p.sha));
                }
                if !tagged(c, "pr") {
                    problems.push("it isn't tagged pr".into());
                }
                Some(p)
            }
            Err(why) => {
                problems.push(format!("it isn't a pr claim: {why}"));
                None
            }
        },
    };
    if !ctx.live(id) {
        problems.push(format!(
            "it isn't current (not a claim, retracted, or superseded by its author, {} or {})",
            ctx.triage_name, ctx.owner_name
        ));
    }
    let detail = match (&fields, problems.is_empty()) {
        (Some(p), true) => format!("{} is the current pr claim for #{}: {} @ {}", id.short(), p.pr, p.branch, p.sha),
        (None, true) => format!("{} is current", id.short()),
        (_, false) => format!("{}: {}", id.short(), problems.join("; ")),
    };
    report.check("claim", problems.is_empty(), detail, member);
    report.note("ignored", ctx.ignored(id, if pr.is_some() { "pr claim" } else { "claim" }));

    // 2. The gate's policy.
    if let Some(min_passes) = args.min_passes {
        let validators = if args.validators.is_empty() {
            None
        } else {
            Some(args.validators.iter().map(|v| ctx.names.resolve(v)).collect::<Result<BTreeSet<_>>>()?)
        };
        let policy = Policy { min_passes, validators, follow_changes: args.follow_changes };
        let mut text: Vec<String> = args.validators.iter().map(|v| format!("--validator {v}")).collect();
        text.push(format!("--min-passes {min_passes}"));
        if args.follow_changes {
            text.push("--follow-changes".into());
        }
        let text = text.join(" ");
        match policy.assess(g, id) {
            Some(a) if a.status == Status::Accepted => {
                let passes: Vec<String> = a.passes.iter().map(ContributionId::short).collect();
                report.check("gate", true, format!("accepted under {text} (passes: {})", passes.join(" ")), member);
            }
            Some(a) => {
                let status = serde_json::to_value(a.status).expect("a status serializes");
                let status = status.as_str().unwrap_or("?").to_owned();
                report.check("gate", false, format!("{status} under {text}, not accepted"), member);
            }
            None => report.check("gate", false, format!("not assessed under {text}"), member),
        }
    }

    // 3. Findings: `bracken findings`' own check.
    let found = findings_against(g, &ctx.view, ctx.triager, id);
    let of = |t: fn(&Triage) -> bool| -> Vec<String> {
        found.iter().filter(|(_, x)| t(x)).map(|(f, _)| f.short()).collect()
    };
    let untriaged = of(|t| *t == Triage::Untriaged);
    let undeferred = of(|t| *t == Triage::Confirmed);
    let deferred: Vec<String> = found
        .iter()
        .filter_map(|(f, t)| {
            if let Triage::Deferred(task) = t { Some(format!("{}->{}", f.short(), task.short())) } else { None }
        })
        .collect();
    let none = |v: &[String]| if v.is_empty() { "none".to_owned() } else { v.join(" ") };
    if untriaged.is_empty() && undeferred.is_empty() {
        let detail = format!(
            "{} against the claim, all triaged by {}; confirmed and deferred: {}",
            found.len(),
            ctx.triage_name,
            none(&deferred)
        );
        report.check("findings", true, detail, member);
    } else {
        let t = &ctx.triage_name;
        let detail = format!(
            "untriaged (no {t} evidence): {}; confirmed but not deferred (no current task tagged deferred that {t} \
             wrote and related depends_on it): {}",
            none(&untriaged),
            none(&undeferred)
        );
        report.check("findings", false, detail, member);
    }

    // 4a. The owner review.
    if args.require_owner_review {
        match &fields {
            None => report.check("owner-review", false, "the claim names no sha (it isn't a pr claim)".into(), member),
            Some(p) => {
                let full = id.to_hex();
                let review = ctx.order.iter().find(|r| {
                    let rc = g.get(r).expect("ordered ids exist");
                    let first = statement(rc).split('\n').next().unwrap_or_default();
                    tagged(rc, "owner-review")
                        && ctx.triage_by.contains(&rc.author())
                        && ctx.live(r)
                        && names_word(first, &full)
                        && names_word(first, &p.sha)
                });
                match review {
                    Some(r) => {
                        report.check(
                            "owner-review",
                            true,
                            format!("owner-review {} names the claim and {}", r.short(), p.sha),
                            member,
                        );
                        report.note("ignored", ctx.ignored(r, "owner-review"));
                    }
                    None => report.check(
                        "owner-review",
                        false,
                        format!(
                            "no current owner-review claim by {} whose first line names pr claim {full} and {}",
                            ctx.triage_name, p.sha
                        ),
                        member,
                    ),
                }
            }
        }
    }

    // 4b. The owner's own approval.
    if args.require_owner_approval {
        let of = format!("of {}:", id.to_hex());
        let approval = g.referrers(id).find_map(|r| {
            let Body::Relation { from, kind: RelationKind::Supports, to, .. } = r.body() else { return None };
            let a = g.get(from)?;
            (to == id
                && !g.is_retracted(&r.id())
                && ctx.owner.contains(&r.author())
                && ctx.owner.contains(&a.author())
                && tagged(a, "approval")
                && !tagged(a, "delegated")
                && ctx.live(from)
                && (!args.approval_names_claim || statement(a).contains(&of)))
            .then_some(*from)
        });
        match approval {
            Some(a) => {
                report.check("owner", true, format!("owner-signed approval {} supports the claim", a.short()), member);
                report.note("ignored", ctx.ignored(&a, "the owner's approval"));
            }
            None => {
                let naming = if args.approval_names_claim { format!(", naming it ({of})") } else { String::new() };
                report.check(
                    "owner",
                    false,
                    format!(
                        "no current approval {} wrote (not tagged delegated) supports claim {} itself{naming}; one of a \
                         task or an earlier head doesn't count",
                        ctx.owner_name,
                        id.short()
                    ),
                    member,
                );
            }
        }
    }
    Ok((fields, found))
}

/// The experiments check: what `file` cites.
fn check_experiments(ctx: &Ctx, exps: &Experiments, file: &Path, report: &mut Report) -> Value {
    let g = ctx.g;
    let shown = terminal::printable(&file.display().to_string());
    let text = match std::fs::read(file) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(e) => {
            report.check(
                "experiments",
                false,
                format!("couldn't read {shown} ({e}), so what it cites can't be judged"),
                None,
            );
            return json!({"file": file, "cited": [], "problems": [format!("couldn't read it: {e}")]});
        }
    };
    let words = hex_words(&text);
    let running: BTreeSet<String> = text
        .lines()
        .filter(|l| {
            let l = l.trim_start_matches(|c: char| c == '-' || c == '*' || c.is_whitespace());
            l.get(..8).is_some_and(|p| p.eq_ignore_ascii_case("running:"))
        })
        .flat_map(hex_words)
        .collect();
    // Every claim ever tagged experiment, retracted and superseded ones too.
    let all: Vec<String> = g.iter().filter(|c| tagged(c, "experiment")).map(|c| c.id().to_hex()).collect();
    let (mut cited, mut problems) = (Vec::new(), Vec::new());
    for w in words.iter().filter(|w| running.contains(*w) || all.iter().any(|id| id.starts_with(w.as_str()))) {
        let id = match g.resolve_prefix(w) {
            Ok(id) => id,
            Err(e) => {
                problems.push(format!("{w} doesn't name one contribution, missing or an ambiguous prefix ({e})"));
                continue;
            }
        };
        let c = g.get(&id).expect("resolved ids exist");
        let why = if !tagged(c, "experiment") {
            Some("isn't an experiment".to_owned())
        } else if g.is_retracted(&id) {
            Some("is retracted".to_owned())
        } else {
            match exps.state(&id) {
                None => {
                    let by: BTreeSet<String> = g
                        .referrers(&id)
                        .filter(|r| !g.is_retracted(&r.id()))
                        .filter_map(|r| match r.body() {
                            Body::Relation { from, kind: RelationKind::Supersedes, to, .. } if *to == id => {
                                Some(from.short())
                            }
                            _ => None,
                        })
                        .collect();
                    Some(if by.is_empty() {
                        "is superseded, or not current".to_owned()
                    } else {
                        format!("is superseded by {}", by.into_iter().collect::<Vec<_>>().join(", "))
                    })
                }
                Some(ExpState::Malformed(m)) => Some(format!("is malformed ({m})")),
                Some(ExpState::Expired(d)) if exps.lapsed.contains(&id) => Some(format!("lapsed (ended {d})")),
                Some(_) => None,
            }
        };
        match why {
            Some(why) => problems.push(format!("{w} {why}")),
            None => cited.push(id),
        }
    }
    if problems.is_empty() {
        let list: Vec<String> = cited.iter().map(ContributionId::short).collect();
        let detail = if list.is_empty() {
            format!("{shown} cites no experiments")
        } else {
            format!("{shown} cites only current experiments: {}", list.join(" "))
        };
        report.check("experiments", true, detail, None);
    } else {
        report.check(
            "experiments",
            false,
            format!(
                "{shown} cites experiments that aren't current and unexpired: {}: take each out of it or cite its current \
                 successor; a lapsed one stays only with a manager decision citing the metrics that supports it",
                problems.join("; ")
            ),
            None,
        );
    }
    json!({"file": file, "cited": cited, "problems": problems})
}

/// Reads `--batch`'s claim, or says why it doesn't count.
fn read_batch(ctx: &Ctx, prefix: &str, report: &mut Report) -> Result<Batch, String> {
    let g = ctx.g;
    let id = g.resolve_prefix(prefix).map_err(|e| format!("no batch claim {prefix}: {e}"))?;
    let c = g.get(&id).expect("resolved ids exist");
    if !(matches!(c.body(), Body::Claim { .. })
        && !g.is_retracted(&id)
        && ctx.triage_by.contains(&c.author())
        && tagged(c, "batch"))
    {
        return Err(format!("{} isn't a current {} claim tagged batch", id.short(), ctx.triage_name));
    }
    if !ctx.live(&id) {
        return Err(format!("batch {} is superseded", id.short()));
    }
    report.note("ignored", ctx.ignored(&id, "batch claim"));
    let (main, tree, members) = parse_batch(statement(c)).map_err(|e| format!("batch {}: {e}", id.short()))?;
    Ok(Batch { id, main, tree, members })
}

fn findings_json(found: &[(ContributionId, Triage)]) -> Value {
    found
        .iter()
        .map(|(f, t)| {
            let task = if let Triage::Deferred(task) = t { Some(*task) } else { None };
            json!({"id": f, "triage": t.name(), "task": task, "blocks": t.blocks()})
        })
        .collect()
}

/// `bracken gate`: opens the replica in `dir` with a full check, runs the checks asked for, and prints them.
pub fn run(dir: &Path, args: GateArgs) -> Result<ExitCode> {
    ensure!(
        !args.require_owner_review || args.pr.is_some() || args.batch.is_some(),
        "--require-owner-review needs --pr or --batch: the review names the head's sha"
    );
    let today = match &args.today {
        Some(d) => {
            ensure!(typed::is_date(d), "--today {d:?} isn't a day, YYYY-MM-DD");
            d.clone()
        }
        None => day_of(SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0))
            .context("this machine's clock is past the year 9999")?,
    };
    // The full check: every object read and verified, never the snapshot or the index.
    let s = Store::open(dir).with_context(|| format!("the full check of {} failed", dir.display()))?;
    let names = Names::load(&s)?;
    let g = s.graph();
    let triager =
        names.resolve(&args.triage_by).with_context(|| format!("who triages? no identity {}", args.triage_by))?;
    let order = g.topo_order();
    let ctx = Ctx {
        g,
        view: CurrentView::new(g, &order),
        order,
        triager,
        triage_by: agents_named(&names, &args.triage_by),
        owner: agents_named(&names, &args.owner),
        triage_name: args.triage_by.clone(),
        owner_name: args.owner.clone(),
        names,
    };
    let mut report = Report::default();
    let exps = args.check_experiments_in.as_ref().map(|_| Experiments::read(&ctx, &today));
    if let Some(e) = &exps {
        for n in e.notes() {
            report.note("experiments", Some(n));
        }
    }

    let mut out = json!({"full_check": true, "contributions": g.len(), "today": today});
    match &args.batch {
        Some(prefix) => match read_batch(&ctx, prefix, &mut report) {
            Err(why) => {
                report.check("batch", false, why, None);
                out["batch"] = Value::Null;
            }
            Ok(b) => {
                report.check(
                    "batch",
                    true,
                    format!("batch {} of {} members on main {} tree {}", b.id.short(), b.members.len(), b.main, b.tree),
                    None,
                );
                let mut members = Vec::new();
                for (k, m) in b.members.iter().enumerate() {
                    let place = k + 1;
                    let mut row = json!({"place": place, "pr": m.pr, "claim": m.claim, "sha": m.sha});
                    if g.get(&m.claim).is_none() {
                        report.check(
                            "claim",
                            false,
                            format!("no contribution {} in the Ground", m.claim.short()),
                            Some(place),
                        );
                    } else {
                        let (fields, found) =
                            check_claim(&ctx, &args, &mut report, &m.claim, Some(m.pr), Some(&m.sha), Some(place))?;
                        row["branch"] = json!(fields.as_ref().map(|p| p.branch.clone()));
                        row["weave_proposal"] = json!(fields.and_then(|p| p.weave));
                        row["findings"] = findings_json(&found);
                    }
                    row["ok"] = json!(report.rows.iter().filter(|r| r.member == Some(place)).all(|r| r.ok));
                    members.push(row);
                }
                out["batch"] = json!({"id": b.id, "main": b.main, "tree": b.tree, "members": members});
            }
        },
        None => {
            let prefix = args.claim.as_deref().expect("clap requires a claim without --batch");
            let id = g.resolve_prefix(prefix).with_context(|| format!("no claim {prefix}"))?;
            let (fields, found) = check_claim(&ctx, &args, &mut report, &id, args.pr, None, None)?;
            out["claim"] = json!(id);
            out["pr"] = json!(fields.map(|p| p.json()));
            out["findings"] = findings_json(&found);
        }
    }
    if let (Some(file), Some(e)) = (&args.check_experiments_in, &exps) {
        out["experiments"] = check_experiments(&ctx, e, file, &mut report);
    }

    let ok = report.rows.iter().all(|r| r.ok);
    let code = decide(ok);
    if args.json {
        out["ok"] = json!(ok);
        out["checks"] = report
            .rows
            .iter()
            .map(|r| json!({"name": r.name, "ok": r.ok, "detail": r.detail, "member": r.member}))
            .collect();
        out["notes"] = report.notes.iter().map(|(n, d)| json!({"name": n, "detail": d})).collect();
        print_json(&out);
    } else {
        println!("full check: {} contributions read and verified from objects/ (no snapshot, no index)", g.len());
        for (name, detail) in &report.notes {
            println!("{}", terminal::printable(&format!("{:<4}  {name:<12} {detail}", "note")));
        }
        let mut member = None;
        for r in &report.rows {
            if r.member != member {
                member = r.member;
                if let (Some(k), Some(b)) = (member, out["batch"]["members"].get(member.unwrap_or(1) - 1)) {
                    let claim = b["claim"].as_str().unwrap_or_default();
                    println!("== member {k}: PR #{} ({})", b["pr"], &claim[..claim.len().min(12)]);
                }
            }
            let mark = if r.ok { "ok" } else { "FAIL" };
            println!("{}", terminal::printable(&format!("{mark:<4}  {:<12} {}", r.name, r.detail)));
        }
        println!("{}", if ok { "gate: every check passed" } else { "gate: a check failed" });
    }
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_words_are_whole_word_runs() {
        let w =
            hex_words("cite 08fc19239548, `ba1a98e0a8df` x_deadbeef0 deadbeef_ DEADBEEF12 abc1234 zdeadbeef é1234abcd");
        let w: Vec<&str> = w.iter().map(String::as_str).collect();
        assert_eq!(w, ["08fc19239548", "ba1a98e0a8df", "deadbeef12"]);
    }

    #[test]
    fn names_word_wants_a_whole_hex_word() {
        assert!(names_word("review of abc123 at x", "abc123"));
        assert!(!names_word("review of abc1234", "abc123"));
        assert!(!names_word("review of 0abc123", "abc123"));
        assert!(names_word("abc123:", "abc123"));
    }

    #[test]
    fn batch_statements_parse_and_malformed_ones_say_why() {
        let (c, m, t) = ("c".repeat(64), "a".repeat(40), "b".repeat(64));
        let s = format!("Batch of 2 on main {m} tree {t}, tested in this order: 1 PR #3 {c} @ {m}; 2 PR #4 {c} @ {m}");
        let (main, tree, members) = parse_batch(&s).expect("parses");
        assert_eq!((main.as_str(), tree.as_str(), members.len()), (m.as_str(), t.as_str(), 2));
        assert_eq!((members[0].pr, members[1].pr), (3, 4));
        let short = s.replace("Batch of 2", "Batch of 3");
        assert!(parse_batch(&short).unwrap_err().contains("says 3 members and lists 2"));
        let misnumbered = s.replace("; 2 PR", "; 3 PR");
        assert!(parse_batch(&misnumbered).unwrap_err().contains("member 2"));
        assert!(parse_batch("Batch of 0 on main").is_err());
    }

    #[test]
    fn untyped_pr_statements() {
        let sha = "a".repeat(40);
        let p = untyped_pr(&format!("PR #12 my-branch @ {sha}: title")).expect("reads");
        assert_eq!((p.pr.as_str(), p.branch.as_str(), p.sha.as_str()), ("12", "my-branch", sha.as_str()));
        assert!(untyped_pr(&format!("PR #12 my-branch @ {sha} title")).is_none());
        assert!(untyped_pr(&format!("PR #x my-branch @ {sha}: title")).is_none());
        assert!(untyped_pr(&format!("PR #12 @ {sha}: title")).is_none());
    }

    #[test]
    fn days_round_trip() {
        for day in ["1970-01-01", "2000-02-29", "2024-12-31", "2026-12-07", "2100-03-01", "9999-12-31"] {
            assert_eq!(day_of(start_of(day).expect("a day")).as_deref(), Some(day));
        }
        assert_eq!(start_of("2026-12-07"), Some(1_796_601_600));
        assert_eq!(day_of(1_796_601_600 + DAY - 1).as_deref(), Some("2026-12-07"));
        assert!(start_of("2026-02-30").is_none());
        assert!(start_of("1969-12-31").is_none());
        // Past 9999-12-31, and at the extreme a timestamp can hold, there is no day and no panic.
        assert_eq!(day_of(253_402_300_800), None);
        assert_eq!(day_of(u64::MAX / 1000), None);
        assert_eq!(day_of(u64::MAX), None);
    }
}
