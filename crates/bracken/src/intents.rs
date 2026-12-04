//! Intents: who says they're working on a contribution, and which of them holds it
//! (docs/design/brief-and-intents.md, sections 3.2 to 3.5).
//!
//! An intent is a convention on ordinary contributions: a claim tagged `intent` with an `until:` expiry,
//! related to its target by a `refines` relation its own author wrote. Several can be live on one target.
//! The winner rule picks one of them from the graph alone, so every replica holding the same contributions
//! names the same winner, whatever order they arrived in.

use std::collections::{BTreeSet, HashSet};
use std::time::Duration;

use manyroot::{AgentId, Body, Contribution, ContributionId, Graph, RelationKind};

use crate::Hidden;

/// The tag that makes a claim an intent, and the prefixes of the tags holding its expiry and footprint.
pub const INTENT_TAG: &str = "intent";
pub const UNTIL_TAG: &str = "until:";
pub const TOUCHES_TAG: &str = "touches:";

/// `--max-for`'s default: an intent whose expiry is further off than this from the reader's clock doesn't
/// contend (section 3.5).
pub const DEFAULT_MAX_FOR: Duration = Duration::from_secs(4 * 3600);
/// The clock skew `intend` allows for between its writer and a reader: it refuses a `--for` beyond
/// `--max-for` minus this.
pub const SKEW_MARGIN: Duration = Duration::from_secs(5 * 60);

/// Which live intents contend for their target: `--contender` and `--max-for` (section 3.5).
#[derive(Debug, Clone)]
pub struct IntentRule {
    /// Only these authors' intents contend; `None` is any author's.
    pub contenders: Option<BTreeSet<AgentId>>,
    /// An intent whose `until:` is more than this many milliseconds after the reader's clock doesn't contend.
    pub max_for_ms: u64,
}

impl Default for IntentRule {
    fn default() -> Self {
        IntentRule { contenders: None, max_for_ms: DEFAULT_MAX_FOR.as_millis() as u64 }
    }
}

/// Why a live intent doesn't contend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ignored {
    /// Its author isn't one of `--contender`.
    NotAContender,
    /// Its `until:` is more than `--max-for` after the reader's clock.
    BeyondMaxFor,
}

impl Ignored {
    pub fn label(self) -> &'static str {
        match self {
            Ignored::NotAContender => "not a contender",
            Ignored::BeyondMaxFor => "until beyond max-for",
        }
    }
}

/// A live intent: a current claim tagged `intent`, with a tag `until:<RFC 3339 time>` still in the
/// future, related to its target by a current `refines` relation its own author wrote, and not
/// ended by delivery: no `implements` relation to the target by the same author that isn't causally
/// before the intent and that its author hasn't retracted. The time is advisory.
pub struct Intent<'a> {
    pub claim: &'a Contribution,
    pub until: String,
    pub until_ms: u64,
    /// Why it doesn't contend, if it doesn't.
    pub ignored: Option<Ignored>,
    /// The intent it ranks by: itself, or the intent it renews (section 3.2's root walk).
    pub root: ContributionId,
    /// Whether it holds the target under the winner rule. At most one intent on a target does.
    pub winner: bool,
}

/// The live intents on `target`, oldest first, each marked with its root and whether it contends, and the
/// winner marked ([`rank`]).
pub fn live_intents<'a>(
    g: &'a Graph,
    view: &impl Hidden,
    target: &ContributionId,
    now: u64,
    rule: &IntentRule,
) -> Vec<Intent<'a>> {
    let mut intents: Vec<Intent> = relations_to(g, target, RelationKind::Refines)
        .filter(|(r, _)| !view.is_hidden(&r.id()))
        .filter_map(|(r, from)| {
            // Current already: a relation that refers to a hidden (retracted, superseded) claim is hidden too.
            let claim = g.get(&from)?;
            if r.author() != claim.author() {
                return None;
            }
            let (until, until_ms) = intent_until(claim)?;
            // Only the delivery relation's own retraction undoes it, not what happens to the
            // contribution it relates, which someone else may have written.
            let delivered = relations_to(g, target, RelationKind::Implements).any(|(d, _)| {
                d.author() == claim.author() && !g.is_retracted(&d.id()) && !g.is_ancestor(&d.id(), &claim.id())
            });
            (until_ms > now && !delivered).then(|| Intent::new(claim, until.to_owned(), until_ms))
        })
        .collect();
    intents.sort_by_key(|i| (i.claim.content().timestamp_ms, i.claim.id()));
    intents.dedup_by_key(|i| i.claim.id());
    rank(&mut intents, target, now, rule, g).expect("reading the graph in memory can't fail");
    intents
}

impl<'a> Intent<'a> {
    /// A live intent, not yet ranked: its own root, contending, not the winner.
    pub fn new(claim: &'a Contribution, until: String, until_ms: u64) -> Intent<'a> {
        Intent { claim, until, until_ms, ignored: None, root: claim.id(), winner: false }
    }
}

/// What the winner rule reads besides the intents themselves: the graph in memory, or the index, for a
/// `show` it serves, whose reads can fail.
pub trait IntentFacts {
    fn contribution(&self, id: &ContributionId) -> anyhow::Result<Option<Contribution>>;
    /// Everything that refers to `id`.
    fn referrers(&self, id: &ContributionId) -> anyhow::Result<Vec<Contribution>>;
    fn is_retracted(&self, id: &ContributionId) -> anyhow::Result<bool>;
    /// Whether `a` is a strict causal ancestor of `b`.
    fn is_ancestor(&self, a: &ContributionId, b: &ContributionId) -> anyhow::Result<bool>;
}

impl IntentFacts for Graph {
    fn contribution(&self, id: &ContributionId) -> anyhow::Result<Option<Contribution>> {
        Ok(self.get(id).cloned())
    }

    fn referrers(&self, id: &ContributionId) -> anyhow::Result<Vec<Contribution>> {
        Ok(Graph::referrers(self, id).cloned().collect())
    }

    fn is_retracted(&self, id: &ContributionId) -> anyhow::Result<bool> {
        Ok(Graph::is_retracted(self, id))
    }

    fn is_ancestor(&self, a: &ContributionId, b: &ContributionId) -> anyhow::Result<bool> {
        Ok(Graph::is_ancestor(self, a, b))
    }
}

/// Marks the live intents on `target` (section 3.2): why each doesn't contend, if it doesn't (`--contender`,
/// `--max-for`), its [`root`], and the winner: of the contenders, those whose root has no other contender's
/// root as a causal ancestor, and of those, the one whose root has the smallest id (of two renewals of one
/// root, the smaller id).
pub fn rank<F: IntentFacts + ?Sized>(
    intents: &mut [Intent],
    target: &ContributionId,
    now: u64,
    rule: &IntentRule,
    f: &F,
) -> anyhow::Result<()> {
    for i in intents.iter_mut() {
        i.ignored = if rule.contenders.as_ref().is_some_and(|c| !c.contains(&i.claim.author())) {
            Some(Ignored::NotAContender)
        } else if i.until_ms > now.saturating_add(rule.max_for_ms) {
            Some(Ignored::BeyondMaxFor)
        } else {
            None
        };
        i.root = root(f, target, i.claim, rule.max_for_ms)?;
        i.winner = false;
    }
    let contending: Vec<usize> = (0..intents.len()).filter(|&i| intents[i].ignored.is_none()).collect();
    let mut earliest = Vec::new();
    for &i in &contending {
        let mine = intents[i].root;
        let mut later = false;
        for &j in &contending {
            if intents[j].root != mine && f.is_ancestor(&intents[j].root, &mine)? {
                later = true;
                break;
            }
        }
        if !later {
            earliest.push(i);
        }
    }
    if let Some(&w) = earliest.iter().min_by_key(|&&i| (intents[i].root, intents[i].claim.id())) {
        intents[w].winner = true;
    }
    Ok(())
}

/// The relations of `kind` to `target`, each with the contribution it is from.
fn relations_to<'a, 'b>(
    g: &'a Graph,
    target: &'b ContributionId,
    kind: RelationKind,
) -> impl Iterator<Item = (&'a Contribution, ContributionId)> + use<'a, 'b> {
    g.referrers(target).filter_map(move |r| match r.body() {
        Body::Relation { from, kind: k, to, .. } if *k == kind && to == target => Some((r, *from)),
        _ => None,
    })
}

/// The intent `intent` ranks by on `target` (section 3.2). The walk steps back along a `supersedes`
/// relation from the intent it is at, while that intent's author wrote exactly one such relation from it
/// that stands, to an earlier intent that:
/// - is by the same author, and a causal ancestor of the later one;
/// - is an intent, and `refines` the same target by a relation of its author that stands;
/// - isn't retracted;
/// - was still live when the later one was written: its `until:` is no earlier than the later one's
///   `until:` minus `max_for_ms`, using only the two signed expiries, never the reader's clock.
///
/// Otherwise the intent it is at is the root. So an intent superseding anything else, such as an old intent
/// on another task, or one that had been retracted or had expired, ranks as itself and can't inherit an
/// old rank (findings `fcf4b9482290` and `a6c9ba0b164a`).
pub fn root<F: IntentFacts + ?Sized>(
    f: &F,
    target: &ContributionId,
    intent: &Contribution,
    max_for_ms: u64,
) -> anyhow::Result<ContributionId> {
    let author = intent.author();
    let mut at = intent.clone();
    let mut seen = HashSet::from([at.id()]);
    while let Some((_, at_until)) = intent_until(&at) {
        let mut earlier: Vec<ContributionId> = Vec::new();
        for r in f.referrers(&at.id())? {
            if let Body::Relation { from, kind: RelationKind::Supersedes, to, .. } = r.body()
                && *from == at.id()
                && r.author() == author
                && !f.is_retracted(&r.id())?
            {
                earlier.push(*to);
            }
        }
        earlier.sort();
        earlier.dedup();
        let [e] = earlier[..] else { break };
        let Some(e) = f.contribution(&e)? else { break };
        let live_then = intent_until(&e).is_some_and(|(_, until)| until >= at_until.saturating_sub(max_for_ms));
        if e.author() != author
            || seen.contains(&e.id())
            || !live_then
            || f.is_retracted(&e.id())?
            || !f.is_ancestor(&e.id(), &at.id())?
            || !refines_by(f, &e, target)?
        {
            break;
        }
        seen.insert(e.id());
        at = e;
    }
    Ok(at.id())
}

/// Whether `intent` refines `target` by a relation of its author's that stands.
fn refines_by<F: IntentFacts + ?Sized>(f: &F, intent: &Contribution, target: &ContributionId) -> anyhow::Result<bool> {
    for r in f.referrers(&intent.id())? {
        if let Body::Relation { from, kind: RelationKind::Refines, to, .. } = r.body()
            && *from == intent.id()
            && to == target
            && r.author() == intent.author()
            && !f.is_retracted(&r.id())?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// An intent claim's expiry, as written and in milliseconds since the Unix epoch: `None` unless `c`
/// is a claim tagged `intent` with a parseable `until:` tag.
pub fn intent_until(c: &Contribution) -> Option<(&str, u64)> {
    let Body::Claim { tags, .. } = c.body() else { return None };
    if !tags.iter().any(|t| t == INTENT_TAG) {
        return None;
    }
    let until = tags.iter().find_map(|t| t.strip_prefix(UNTIL_TAG))?;
    let at = humantime::parse_rfc3339(until).ok()?;
    Some((until, at.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis() as u64))
}

/// An intent's `touches:` footprint, if it gives one.
pub fn intent_touches(c: &Contribution) -> Option<&str> {
    let Body::Claim { tags, .. } = c.body() else { return None };
    tags.iter().find_map(|t| t.strip_prefix(TOUCHES_TAG))
}

/// Why `--for duration` is refused under `--max-for max_for`, or `None`: beyond `max_for` minus
/// [`SKEW_MARGIN`], an honest intent could be ignored by a reader whose clock is a little behind.
pub fn for_fault(duration: Duration, max_for: Duration) -> Option<String> {
    let limit = max_for.checked_sub(SKEW_MARGIN).unwrap_or_default();
    (duration > limit).then(|| {
        format!(
            "--for {} is beyond --max-for {} minus a {} skew margin: at most {}",
            humantime::format_duration(duration),
            humantime::format_duration(max_for),
            humantime::format_duration(SKEW_MARGIN),
            humantime::format_duration(limit),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn for_is_limited_to_max_for_minus_the_skew_margin() {
        let h = |h: u64| Duration::from_secs(h * 3600);
        let m = |m: u64| Duration::from_secs(m * 60);
        assert_eq!(for_fault(h(1), DEFAULT_MAX_FOR), None);
        assert_eq!(for_fault(h(3) + m(55), DEFAULT_MAX_FOR), None);
        let e = for_fault(h(3) + m(56), DEFAULT_MAX_FOR).expect("refused");
        assert!(e.contains("at most 3h 55m"), "{e}");
        assert!(for_fault(Duration::from_secs(1), m(5)).is_some(), "nothing fits under the margin alone");
        assert_eq!(for_fault(h(7) + m(55), h(8)), None);
    }
}
