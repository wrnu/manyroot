//! `bracken metrics` (task 511eec021049, decision 31bb0759ba3c): the week's process metrics and every
//! experiment's state, and with `--reviews` review calibration, read from the Ground and, inside a git
//! checkout, its main line. It is `scripts/metrics` (tasks 9b65c13e9d66 and 93818c8f5ca0) in Rust: the same
//! numbers under the same JSON keys, worked out by the same rules, which docs/cli.md (Metrics) states.
//!
//! Every rule reads the records once, through indexes built once, and every pattern is matched by hand in
//! linear time, with no backtracking regex, so long Ground text costs linear time (findings 748a1bed6afa,
//! e59772be2e46, 96f7365f6008). Where `scripts/metrics`'s jq patterns use the `i` flag, letters match as
//! Oniguruma folds them for jq: ASCII case, and the folds that reach these patterns' letters (`ſ`, the Kelvin
//! sign, `ß`, the Latin ligatures, the micro sign).
//!
//! Outside a git checkout, or in one without the main line, the git-derived counts are 0 (and the ratios
//! over them null), so the command works on a Ground that holds no code.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::Write as _;
use std::process::{Command as Process, ExitCode, Stdio};

use anyhow::{Context, Result, ensure};
use clap::Args;
use manyroot::*;
use serde_json::{Map, Value, json};

use crate::snapshot::Refreshing;
use crate::{CurrentView, Names, Writes, any_signer, claim_tags, print_json, terminal, typed, write_stdout};

#[derive(Args)]
pub struct MetricsArgs {
    /// The Monday (UTC) the week starts. By default the last complete week before --today.
    #[arg(long, value_name = "YYYY-MM-DD")]
    week: Option<String>,
    /// The day the week and the experiments are counted from, UTC. By default today.
    #[arg(long, value_name = "YYYY-MM-DD")]
    today: Option<String>,
    /// The main line, in the git checkout holding the current directory. By default origin/main, or main
    /// where there's no origin/main; with neither (or outside git) the git-derived counts are 0.
    #[arg(long = "ref", value_name = "REF")]
    git_ref: Option<String>,
    /// Print the numbers as an object, keyed as an experiment's `metric:` names them.
    #[arg(long, conflicts_with = "post")]
    json: bool,
    /// Also record the statement as a claim typed metric, its week and every number a key, signed as
    /// --as. The identity is checked first: if it can't sign, nothing is read, printed or written.
    #[arg(long)]
    post: bool,
    /// Review calibration instead of the week's line: finding precision by reviewer, model, severity and
    /// class, and the overlap of the two reviews on dual-reviewed pr heads. With --json, adds `reviews`.
    #[arg(long, conflicts_with = "post")]
    reviews: bool,
    /// With --reviews: over the Ground's whole history instead of the week (the week's keys stay the week's).
    #[arg(long, requires = "reviews", conflicts_with_all = ["week", "post"])]
    all: bool,
}

/// Every metric an experiment may name, as `scripts/metrics` lists them.
const KEYS: [&str; 16] = [
    "prs_merged",
    "reverts",
    "follow_up_fixes",
    "findings_real",
    "findings_rejected",
    "findings_untriaged",
    "findings_real_per_pr",
    "findings_rejected_per_pr",
    "review_rounds_per_pr",
    "gate_misfires",
    "owner_asks_gated",
    "owner_asks_other",
    "experiments_active",
    "builder_pass_minutes",
    "escapes_14d",
    "perf_claims_without_ab",
];

/// The numbers `--post` records as keys, in the order `scripts/metrics`'s object holds them.
const POSTED: [&str; 16] = [
    "prs_merged",
    "reverts",
    "follow_up_fixes",
    "findings_real",
    "findings_rejected",
    "findings_untriaged",
    "review_rounds_per_pr",
    "gate_misfires",
    "owner_asks_gated",
    "owner_asks_other",
    "experiments_active",
    "builder_pass_minutes",
    "escapes_14d",
    "perf_claims_without_ab",
    "findings_real_per_pr",
    "findings_rejected_per_pr",
];

pub fn run(s: &mut Refreshing, agent: Option<&str>, args: MetricsArgs) -> Result<ExitCode> {
    let today = args.today.as_deref().map(|d| date_arg(d, "--today")).transpose()?;
    let week = args.week.as_deref().map(|d| date_arg(d, "--week")).transpose()?;
    // --post signs as the identity given, checked before anything is read, so a refusal prints and writes
    // nothing (finding 63d236b05b66).
    let signer = if args.post {
        Some(any_signer(s, agent).map_err(|e| anyhow::anyhow!("{e:#}, so nothing was read or written"))?)
    } else {
        None
    };
    let t = today.unwrap_or_else(now_day);
    let w = match week {
        Some(w) => {
            ensure!((w + 3).rem_euclid(7) == 0, "--week {} isn't a Monday", date_s(w));
            w
        }
        None => t - (t + 3).rem_euclid(7) - 7,
    };
    let mut git = GitLine::read(args.git_ref.as_deref())?;
    let (out, reviews) = {
        let names = Names::load(s)?;
        let ground = Ground::new(s.graph(), &names);
        git.read_heads(&ground.pr_shas());
        (ground.weekly(&git, t, w), args.reviews.then(|| ground.reviews(w, args.all)))
    };
    let line = git.name.clone().unwrap_or_else(|| "no git main line".to_owned());
    if args.json {
        let mut object = out.json();
        if let Some(r) = &reviews {
            object.insert("reviews".into(), r.json(&out.week));
        }
        print_json(&Value::Object(object));
    } else if let Some(r) = &reviews {
        println!("{}", r.text(&out.week, &line));
    } else if let Some(signer) = signer {
        let text = out.text(&line);
        let object = out.json();
        let attrs = std::iter::once(format!("week={}", out.week))
            .chain(POSTED.iter().filter_map(|k| object.get(*k).filter(|v| v.is_number()).map(|v| format!("{k}={v}"))))
            .collect();
        let (tags, parents) = claim_tags(s, Vec::new(), Some("metric".to_owned()), attrs, Vec::new())?;
        typed::check_write(&text, &tags, &[]).map_err(|e| anyhow::anyhow!("not recorded: {e}"))?;
        println!("{text}");
        let mut w = Writes::new(false);
        w.add_with_parents(s, &*signer, Body::Claim { statement: text, tags }, &parents)
            .context("the metrics claim wasn't recorded; nothing else was written")?;
        w.finish();
    } else {
        println!("{}", out.text(&line));
    }
    Ok(ExitCode::SUCCESS)
}

// ---------------------------------------------------------------------------------------------------------
// Days

/// Days since 1970-01-01 of a civil date (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

fn date_s(day: i64) -> String {
    let (y, m, d) = civil_from_days(day);
    format!("{y:04}-{m:02}-{d:02}")
}

/// `YYYY-MM-DD` exactly, ten ASCII characters.
fn date_shaped(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10 && b.iter().enumerate().all(|(i, c)| if i == 4 || i == 7 { *c == b'-' } else { c.is_ascii_digit() })
}

/// The day a `YYYY-MM-DD` names, if it is a real day (not 2026-13-45 or 2026-02-30).
fn real_date(s: &str) -> Option<i64> {
    if !date_shaped(s) {
        return None;
    }
    let n = |r: std::ops::Range<usize>| s[r].parse::<i64>().ok();
    let (y, m, d) = (n(0..4)?, n(5..7)?, n(8..10)?);
    let day = days_from_civil(y, m, d);
    ((1..=12).contains(&m) && civil_from_days(day) == (y, m, d)).then_some(day)
}

fn date_arg(s: &str, flag: &str) -> Result<i64> {
    real_date(s).with_context(|| format!("{flag} '{}' isn't a date (YYYY-MM-DD)", terminal::printable(s)))
}

fn now_day() -> i64 {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    i64::try_from(secs / 86_400).unwrap_or(i64::MAX)
}

/// A JSON number as jq prints it: a whole number without a fraction.
fn num(x: f64) -> Value {
    if x.is_finite() && x.fract() == 0.0 && x.abs() < 9.0e15 {
        #[allow(clippy::cast_possible_truncation)]
        let whole = x as i64;
        json!(whole)
    } else {
        json!(x)
    }
}

/// `scripts/metrics`'s ratio: `n / d` to one place, or null over nothing.
fn ratio(n: usize, d: usize) -> Value {
    if d == 0 { Value::Null } else { num((n as f64 / d as f64 * 10.0).round() / 10.0) }
}

fn show(v: &Value) -> String {
    if v.is_null() { "n/a".to_owned() } else { v.to_string() }
}

// ---------------------------------------------------------------------------------------------------------
// The git main line

struct Commit {
    day: i64,
    subject: String,
    files: Vec<String>,
}

/// The main line's first-parent commits with the paths each changed, and the commit time of every pr
/// claim's head this checkout holds. Empty outside git.
struct GitLine {
    name: Option<String>,
    commits: Vec<Commit>,
    head_time: HashMap<String, i64>,
}

fn git(args: &[&str], stdin: Option<&[u8]>) -> Result<Vec<u8>> {
    let mut child = Process::new("git")
        .args(args)
        .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("running git")?;
    if let Some(input) = stdin {
        let mut pipe = child.stdin.take().expect("stdin was piped");
        let input = input.to_vec();
        // Written on a thread, so a large input can't deadlock against git's output.
        let writer = std::thread::spawn(move || pipe.write_all(&input));
        let out = child.wait_with_output().context("running git")?;
        writer.join().map_err(|_| anyhow::anyhow!("writing to git panicked"))?.context("writing to git")?;
        ensure!(out.status.success(), "git {}: {}", args[0], String::from_utf8_lossy(&out.stderr).trim());
        return Ok(out.stdout);
    }
    let out = child.wait_with_output().context("running git")?;
    ensure!(out.status.success(), "git {}: {}", args[0], String::from_utf8_lossy(&out.stderr).trim());
    Ok(out.stdout)
}

fn is_commit(rev: &str) -> bool {
    git(&["rev-parse", "-q", "--verify", &format!("{rev}^{{commit}}")], None).is_ok()
}

impl GitLine {
    fn none() -> GitLine {
        GitLine { name: None, commits: Vec::new(), head_time: HashMap::new() }
    }

    fn read(given: Option<&str>) -> Result<GitLine> {
        let in_git = git(&["rev-parse", "--show-toplevel"], None).is_ok();
        let name = match given {
            Some(r) => {
                ensure!(!r.starts_with('-') && !r.is_empty(), "--ref '{}' isn't a ref", terminal::printable(r));
                ensure!(in_git, "--ref {}: not in a git checkout", terminal::printable(r));
                ensure!(is_commit(r), "no commit '{}'", terminal::printable(r));
                r.to_owned()
            }
            None if !in_git => return Ok(GitLine::none()),
            None => match ["origin/main", "main"].into_iter().find(|r| is_commit(r)) {
                Some(r) => r.to_owned(),
                None => return Ok(GitLine::none()),
            },
        };
        let log = git(&["log", "--first-parent", "-m", "--name-only", "--format=@@C%x09%ct%x09%s", &name, "--"], None)?;
        let mut commits: Vec<Commit> = Vec::new();
        for l in String::from_utf8_lossy(&log).split('\n') {
            if let Some(rest) = l.strip_prefix("@@C\t") {
                let (time, subject) = rest.split_once('\t').unwrap_or((rest, ""));
                let Ok(time) = time.parse::<i64>() else { continue };
                commits.push(Commit { day: time.div_euclid(86_400), subject: subject.to_owned(), files: Vec::new() });
            } else if !l.is_empty()
                && let Some(last) = commits.last_mut()
            {
                last.files.push(l.to_owned());
            }
        }
        Ok(GitLine { name: Some(name), commits, head_time: HashMap::new() })
    }

    /// Reads the commit time of each of `shas` this checkout holds as a commit.
    fn read_heads(&mut self, shas: &BTreeSet<String>) {
        if self.name.is_none() || shas.is_empty() {
            return;
        }
        let input: String = shas.iter().map(|s| format!("{s}\n")).collect();
        let Ok(kinds) = git(&["cat-file", "--batch-check=%(objectname) %(objecttype)"], Some(input.as_bytes())) else {
            return;
        };
        let commits: String = String::from_utf8_lossy(&kinds)
            .lines()
            .filter_map(|l| l.strip_suffix(" commit"))
            .map(|sha| format!("{sha}\n"))
            .collect();
        if commits.is_empty() {
            return;
        }
        let Ok(log) = git(&["log", "--no-walk=unsorted", "--stdin", "--format=%H%x09%ct"], Some(commits.as_bytes()))
        else {
            return;
        };
        for l in String::from_utf8_lossy(&log).lines() {
            if let Some((sha, time)) = l.split_once('\t')
                && let Ok(time) = time.parse::<i64>()
            {
                self.head_time.insert(sha.to_owned(), time);
            }
        }
    }
}

/// The PR number in a merge's subject, `... (#<n>)` at its end.
fn merged_number(subject: &str) -> Option<&str> {
    let s = subject.strip_suffix(')')?;
    let digits = s.bytes().rev().take_while(u8::is_ascii_digit).count();
    let n = &s[s.len() - digits..];
    (digits > 0 && s[..s.len() - digits].ends_with("(#")).then_some(n)
}

// ---------------------------------------------------------------------------------------------------------
// Matching, by hand and in linear time

/// A word character as Oniguruma reads `\b` in UTF-8: a letter, mark, digit or connector punctuation.
fn is_word(c: char) -> bool {
    c.is_alphanumeric()
        || matches!(
            c,
            '_' | '\u{203f}'
                | '\u{2040}'
                | '\u{2054}'
                | '\u{fe33}'
                | '\u{fe34}'
                | '\u{fe4d}'..='\u{fe4f}'
                | '\u{ff3f}'
                | '\u{300}'..='\u{36f}'
                | '\u{483}'..='\u{489}'
                | '\u{591}'..='\u{5bd}'
                | '\u{1ab0}'..='\u{1aff}'
                | '\u{1dc0}'..='\u{1dff}'
                | '\u{20d0}'..='\u{20ff}'
                | '\u{fe20}'..='\u{fe2f}'
        )
}

/// What a character matches as, under jq's `i` flag, for the ASCII letters these patterns name.
fn fold(c: char, out: &mut String) {
    match c {
        'A'..='Z' => out.push(c.to_ascii_lowercase()),
        'ſ' => out.push('s'),
        '\u{212a}' => out.push('k'),
        'ß' | 'ẞ' => out.push_str("ss"),
        'ﬀ' => out.push_str("ff"),
        'ﬁ' => out.push_str("fi"),
        'ﬂ' => out.push_str("fl"),
        'ﬃ' => out.push_str("ffi"),
        'ﬄ' => out.push_str("ffl"),
        'ﬅ' | 'ﬆ' => out.push_str("st"),
        'µ' | 'Μ' => out.push('μ'),
        _ => out.push(c),
    }
}

/// A letter in `[A-Za-z]` under the `i` flag.
fn folded_letter(c: char) -> bool {
    c.is_ascii_alphabetic() || matches!(c, 'ſ' | '\u{212a}')
}

/// Text folded for case-insensitive matching, character by character, so a match starts and ends on the
/// original's characters, and word boundaries are the original's.
struct Folded {
    chars: Vec<char>,
    text: String,
    /// The folded text's offset of each character, and its length last.
    starts: Vec<usize>,
}

impl Folded {
    fn new(s: &str) -> Folded {
        let chars: Vec<char> = s.chars().collect();
        let mut text = String::with_capacity(s.len());
        let mut starts = Vec::with_capacity(chars.len() + 1);
        for &c in &chars {
            starts.push(text.len());
            fold(c, &mut text);
        }
        starts.push(text.len());
        Folded { chars, text, starts }
    }

    fn len(&self) -> usize {
        self.chars.len()
    }

    fn at(&self, i: usize) -> Option<char> {
        self.chars.get(i).copied()
    }

    /// A word may start at `i`: no word character before it.
    fn word_start(&self, i: usize) -> bool {
        i == 0 || !is_word(self.chars[i - 1])
    }

    /// A word may end at `j`: no word character at it.
    fn word_end(&self, j: usize) -> bool {
        self.at(j).is_none_or(|c| !is_word(c))
    }

    /// The character after `lit` (lowercase ASCII) if it matches from character `i` to a character's end.
    fn lit(&self, i: usize, lit: &str) -> Option<usize> {
        let from = *self.starts.get(i)?;
        if i >= self.len() || !self.text[from..].starts_with(lit) {
            return None;
        }
        let end = from + lit.len();
        self.starts[i..].binary_search(&end).ok().map(|k| i + k)
    }

    /// `\b<lit>\b` at `i`.
    fn word(&self, i: usize, lit: &str) -> Option<usize> {
        if !self.word_start(i) {
            return None;
        }
        self.lit(i, lit).filter(|&j| self.word_end(j))
    }
}

/// `^Revert`, in any case.
fn is_revert(subject: &str) -> bool {
    Folded::new(subject).lit(0, "revert").is_some()
}

/// `\b(fix|fixes|fixed|follow-?up)\b`, in any case.
fn says_fix(subject: &str) -> bool {
    let f = Folded::new(subject);
    (0..f.len()).any(|i| ["fix", "fixes", "fixed", "followup", "follow-up"].iter().any(|l| f.word(i, l).is_some()))
}

/// `\b[0-9]+(\.[0-9]+)? ?(ms|µs|s)\b|\bp(50|95)\b`, in any case: a statement giving a timing.
fn gives_timing(statement: &str) -> bool {
    let f = Folded::new(statement);
    let digit = |i: usize| f.at(i).is_some_and(|c| c.is_ascii_digit());
    for i in 0..f.len() {
        if !f.word_start(i) {
            continue;
        }
        if f.word(i, "p50").is_some() || f.word(i, "p95").is_some() {
            return true;
        }
        if !digit(i) {
            continue;
        }
        let mut j = i;
        while digit(j) {
            j += 1;
        }
        if f.at(j) == Some('.') {
            if !digit(j + 1) {
                continue;
            }
            j += 1;
            while digit(j) {
                j += 1;
            }
        }
        if f.at(j) == Some(' ') {
            j += 1;
        }
        if ["ms", "μs", "s"].iter().any(|u| f.lit(j, u).is_some_and(|k| f.word_end(k))) {
            return true;
        }
    }
    false
}

/// `A/B|back[- ]to[- ]back`, in any case.
fn cites_ab(statement: &str) -> bool {
    let f = Folded::new(statement);
    let sep = |i: usize| matches!(f.at(i), Some('-' | ' '));
    (0..f.len()).any(|i| {
        f.lit(i, "a/b").is_some()
            || f.lit(i, "back")
                .is_some_and(|j| sep(j) && f.lit(j + 1, "to").is_some_and(|k| sep(k) && f.lit(k + 1, "back").is_some()))
    })
}

/// A review method's model: the `(...)` after the word review within its first 80 characters, a short
/// printable word list (`\breview\b[^()@]{0,80}\( *([A-Za-z0-9._-][A-Za-z0-9._ -]{0,63}?) *\)`, in any case).
fn model_in(head: &str) -> Option<String> {
    let f = Folded::new(head);
    let first = |c: char| c.is_ascii_digit() || folded_letter(c) || matches!(c, '.' | '_' | '-');
    let rest = |c: char| first(c) || c == ' ';
    for i in 0..f.len() {
        let Some(j) = f.word(i, "review") else { continue };
        let mut k = j;
        while k - j < 80 && f.at(k).is_some_and(|c| !matches!(c, '(' | ')' | '@')) {
            k += 1;
        }
        if f.at(k) != Some('(') {
            continue;
        }
        k += 1;
        while f.at(k) == Some(' ') {
            k += 1;
        }
        if !f.at(k).is_some_and(first) {
            continue;
        }
        let start = k;
        let mut q = start + 1;
        while f.at(q).is_some_and(rest) {
            q += 1;
        }
        if f.at(q) != Some(')') {
            continue;
        }
        let mut end = q;
        while end > start + 1 && f.chars[end - 1] == ' ' {
            end -= 1;
        }
        if end - start <= 64 {
            return Some(f.chars[start..end].iter().collect::<String>().to_ascii_lowercase());
        }
    }
    None
}

/// The known change classes, in `scripts/metrics`'s order: the first that matches wins.
const CLASSES: [&str; 10] = [
    "merge-gate tooling",
    "docs",
    "process",
    "cli",
    "library",
    "merge-gate",
    "crypto",
    "protocol",
    "storage",
    "research",
];

fn class_name(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    if lower == "merge-gate tooling" { "merge-gate".to_owned() } else { lower }
}

/// The first `\bclass:? (<a known class>)(?![a-z-])`, in any case.
fn class_in(statement: &str) -> Option<String> {
    let f = Folded::new(statement);
    let blocked = |e: usize| f.at(e).is_some_and(|c| c == '-' || folded_letter(c));
    for i in 0..f.len() {
        if !f.word_start(i) {
            continue;
        }
        let Some(j) = f.lit(i, "class") else { continue };
        let space = if f.at(j) == Some(':') { j + 1 } else { j };
        if f.at(space) != Some(' ') {
            continue;
        }
        let k = space + 1;
        for c in CLASSES {
            if let Some(e) = f.lit(k, c)
                && !blocked(e)
            {
                return Some(class_name(&f.chars[k..e].iter().collect::<String>()));
            }
        }
    }
    None
}

const SEVERITIES: [&str; 7] = ["critical", "high", "medium", "low", "minor", "trivial", "nit"];

fn severity_word(w: &str) -> Option<&'static str> {
    match w.to_ascii_lowercase().as_str() {
        "minor" | "trivial" | "nit" | "low" => Some("low"),
        "critical" => Some("critical"),
        "high" => Some("high"),
        "medium" => Some("medium"),
        _ => None,
    }
}

/// The severity word at the start of `s`, ending a word.
fn severity_at(s: &str) -> Option<&'static str> {
    SEVERITIES.iter().find_map(|w| {
        let after = s.strip_prefix(w)?;
        after.chars().next().is_none_or(|c| !is_word(c)).then(|| severity_word(w)).flatten()
    })
}

/// A statement's severity: its first `severity[^a-z0-9]{0,3}<word>\b`, else the first `\b<word>\b` in its
/// first 240 characters, read lowercased (ASCII).
fn severity_in(statement: &str) -> Option<&'static str> {
    let s = statement.to_ascii_lowercase();
    for (at, _) in s.match_indices("severity") {
        let rest = &s[at + "severity".len()..];
        let skip: usize = rest
            .chars()
            .take(4)
            .take_while(|c| !c.is_ascii_lowercase() && !c.is_ascii_digit())
            .map(char::len_utf8)
            .sum();
        if rest[..skip].chars().count() > 3 {
            continue;
        }
        if let Some(w) = severity_at(&rest[skip..]) {
            return Some(w);
        }
    }
    let head: String = s.chars().take(240).collect();
    let mut prev: Option<char> = None;
    for (at, c) in head.char_indices() {
        if prev.is_none_or(|p| !is_word(p))
            && let Some(w) = severity_at(&head[at..])
        {
            return Some(w);
        }
        prev = Some(c);
    }
    None
}

/// An untyped pr claim's `PR #<n> <branch> @ ` and what follows it.
fn pr_head(statement: &str) -> Option<(&str, &str, &str)> {
    let s = statement.strip_prefix("PR #")?;
    let digits = s.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let after = s[digits..].strip_prefix(' ')?;
    let branch = after.find(' ').unwrap_or(after.len());
    if branch == 0 {
        return None;
    }
    let rest = after[branch..].strip_prefix(" @ ")?;
    Some((&s[..digits], &after[..branch], rest))
}

/// A `key:` line's value, trimmed of spaces and tabs (`(?m)^key:[ \t]*(.*?)[ \t]*$`, the first).
fn field<'s>(statement: &'s str, key: &str) -> Option<&'s str> {
    statement
        .split('\n')
        .find_map(|l| l.strip_prefix(key)?.strip_prefix(':'))
        .map(|v| v.trim_matches(|c| c == ' ' || c == '\t'))
}

/// The paths a statement names as `path:line`: `[A-Za-z0-9_.-]+(/[A-Za-z0-9_.-]+)+` or
/// `[A-Za-z0-9_-]+\.[A-Za-z0-9]+`, then `:` and a digit, each match taken as jq's scan takes it.
fn named_paths(s: &str, out: &mut BTreeSet<String>) {
    let b = s.as_bytes();
    let n = b.len();
    let in_p = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-');
    let in_q = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-');
    // From each byte: where its run of path characters (and '/') ends, its run of name characters, its run
    // of letters and digits, its next '/' and its next '//'.
    let (mut s_end, mut q_end, mut r_end) = (vec![n; n + 1], vec![n; n + 1], vec![n; n + 1]);
    let (mut slash, mut double) = (vec![n; n + 1], vec![n; n + 1]);
    for i in (0..n).rev() {
        let c = b[i];
        s_end[i] = if in_p(c) || c == b'/' { s_end[i + 1] } else { i };
        q_end[i] = if in_q(c) { q_end[i + 1] } else { i };
        r_end[i] = if c.is_ascii_alphanumeric() { r_end[i + 1] } else { i };
        slash[i] = if c == b'/' { i } else { slash[i + 1] };
        double[i] = if c == b'/' && b.get(i + 1) == Some(&b'/') { i } else { double[i + 1] };
    }
    let line_after = |at: usize| -> Option<usize> {
        if b.get(at) != Some(&b':') || !b.get(at + 1).is_some_and(u8::is_ascii_digit) {
            return None;
        }
        Some(at + 1 + b[at + 1..].iter().take_while(|c| c.is_ascii_digit()).count())
    };
    let mut i = 0;
    while i < n {
        let mut found = None;
        if in_p(b[i]) {
            let e = s_end[i];
            if slash[i] < e && b[e - 1] != b'/' && double[i] + 1 >= e {
                found = line_after(e).map(|end| (e, end));
            }
        }
        if found.is_none() && in_q(b[i]) {
            let k = q_end[i];
            if b.get(k) == Some(&b'.') && r_end[k + 1] > k + 1 {
                let m = r_end[k + 1];
                found = line_after(m).map(|end| (m, end));
            }
        }
        match found {
            Some((cap, end)) => {
                out.insert(s[i..cap].to_owned());
                i = end;
            }
            None => i += 1,
        }
    }
}

// ---------------------------------------------------------------------------------------------------------
// The records

struct Typed {
    ty: Option<String>,
    data: BTreeMap<String, String>,
    conforms: bool,
}

/// A record as `bracken log --json` shows it, with what the rules read.
struct Rec<'a> {
    id: ContributionId,
    author: Option<&'a str>,
    ts: u64,
    retracted: bool,
    body: &'a Body,
    typed: Option<Typed>,
}

/// A pr claim's number and branch.
struct PrNb {
    n: Option<String>,
    branch: Option<String>,
}

impl Rec<'_> {
    fn day(&self) -> i64 {
        i64::try_from(self.ts / 86_400_000).unwrap_or(i64::MAX)
    }

    fn is_claim(&self) -> bool {
        matches!(self.body, Body::Claim { .. })
    }

    fn has_tag(&self, tag: &str) -> bool {
        matches!(self.body, Body::Claim { tags, .. } if tags.iter().any(|t| t == tag))
    }

    fn statement(&self) -> &str {
        match self.body {
            Body::Claim { statement, .. } => statement,
            _ => "",
        }
    }

    fn typed_is(&self, ty: &str) -> bool {
        self.typed.as_ref().is_some_and(|t| t.conforms && t.ty.as_deref() == Some(ty))
    }

    fn untyped(&self) -> bool {
        self.typed.as_ref().is_none_or(|t| t.ty.is_none())
    }

    fn data(&self, key: &str) -> Option<&str> {
        self.typed.as_ref()?.data.get(key).map(String::as_str)
    }

    fn pr_nb(&self) -> Option<PrNb> {
        if self.typed_is("pr") {
            Some(PrNb { n: self.data("pr").map(str::to_owned), branch: self.data("branch").map(str::to_owned) })
        } else if self.untyped() {
            let (n, branch, _) = pr_head(self.statement())?;
            Some(PrNb { n: Some(n.to_owned()), branch: Some(branch.to_owned()) })
        } else {
            None
        }
    }

    fn pr_sha(&self) -> Option<&str> {
        if self.typed_is("pr") {
            self.data("sha")
        } else if self.untyped() {
            let (_, _, rest) = pr_head(self.statement())?;
            let sha = rest.get(..40)?;
            (sha.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)) && rest[40..].starts_with(':'))
                .then_some(sha)
        } else {
            None
        }
    }

    /// An experiment's field: a conforming typed experiment's key (its `rule:` line always), else the line.
    fn xfield(&self, key: &str) -> Option<&str> {
        if self.typed_is("experiment") && key != "rule" { self.data(key) } else { field(self.statement(), key) }
    }

    fn evidence(&self) -> Option<(ContributionId, Verdict, &str)> {
        match self.body {
            Body::Evidence { target, verdict, method, .. } => Some((*target, *verdict, method)),
            _ => None,
        }
    }

    /// A method's first 200 characters, all a review is read from.
    fn method_head(&self) -> String {
        self.evidence().map(|(_, _, m)| m.chars().take(200).collect()).unwrap_or_default()
    }
}

/// The item with the latest timestamp, the last of equals, as jq's `max_by` picks.
fn latest_by<T>(items: impl IntoIterator<Item = T>, ts: impl Fn(&T) -> u64) -> Option<T> {
    items.into_iter().fold(None, |best, x| if best.as_ref().is_none_or(|b| ts(&x) >= ts(b)) { Some(x) } else { best })
}

struct Ground<'a> {
    recs: Vec<Rec<'a>>,
    index: HashMap<ContributionId, usize>,
    /// Current claims (`log --current`) tagged experiment, and the manager's tagged decision.
    experiments: Vec<usize>,
    decisions: HashSet<ContributionId>,
}

impl<'a> Ground<'a> {
    fn new(g: &'a Graph, names: &'a Names) -> Ground<'a> {
        let order = g.topo_order();
        let view = CurrentView::new(g, &order);
        let mut recs = Vec::with_capacity(order.len());
        let (mut experiments, mut decisions) = (Vec::new(), HashSet::new());
        for id in &order {
            let c = g.get(id).expect("ordered ids exist");
            let typed = match c.body() {
                Body::Claim { statement, tags } => typed::json(statement, tags, c.parents()).map(|v| Typed {
                    ty: v["type"].as_str().map(str::to_owned),
                    data: v["data"]
                        .as_object()
                        .map(|o| o.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned()))).collect())
                        .unwrap_or_default(),
                    conforms: v["problems"].as_array().is_some_and(Vec::is_empty),
                }),
                _ => None,
            };
            let rec = Rec {
                id: *id,
                author: names.0.get(&c.author()).map(String::as_str),
                ts: c.content().timestamp_ms,
                retracted: g.is_retracted(id),
                body: c.body(),
                typed,
            };
            if !view.hidden.contains(id) && !rec.retracted && rec.is_claim() {
                if rec.has_tag("experiment") {
                    experiments.push(recs.len());
                }
                if rec.has_tag("decision") && rec.author == Some("manager") {
                    decisions.insert(*id);
                }
            }
            recs.push(rec);
        }
        let index = recs.iter().enumerate().map(|(i, r)| (r.id, i)).collect();
        Ground { recs, index, experiments, decisions }
    }

    fn get(&self, id: &ContributionId) -> Option<&Rec<'a>> {
        self.index.get(id).map(|&i| &self.recs[i])
    }

    fn claims(&self) -> impl Iterator<Item = &Rec<'a>> {
        self.recs.iter().filter(|r| r.is_claim())
    }

    /// Evidence on each target, in causal order, live only or all.
    fn evidence_by_target(&self, live: bool) -> HashMap<ContributionId, Vec<&Rec<'a>>> {
        let mut by: HashMap<ContributionId, Vec<&Rec>> = HashMap::new();
        for r in &self.recs {
            if let Some((target, ..)) = r.evidence()
                && (!live || !r.retracted)
            {
                by.entry(target).or_default().push(r);
            }
        }
        by
    }

    /// The manager's latest verdict on each target, from live evidence only or all.
    fn triage(&self, live: bool) -> HashMap<ContributionId, &'static str> {
        let mut best: HashMap<ContributionId, &Rec> = HashMap::new();
        for r in &self.recs {
            if let Some((target, ..)) = r.evidence()
                && r.author == Some("manager")
                && (!live || !r.retracted)
                && best.get(&target).is_none_or(|b| r.ts >= b.ts)
            {
                best.insert(target, r);
            }
        }
        best.into_iter().map(|(t, r)| (t, r.evidence().expect("evidence").1.as_str())).collect()
    }

    /// Each contradicts relation's targets, by its source, in causal order, live only or all.
    fn contradicts(&self, live: bool) -> HashMap<ContributionId, Vec<ContributionId>> {
        let mut by: HashMap<ContributionId, Vec<ContributionId>> = HashMap::new();
        for r in &self.recs {
            if let Body::Relation { from, kind: RelationKind::Contradicts, to, .. } = r.body
                && (!live || !r.retracted)
            {
                by.entry(*from).or_default().push(*to);
            }
        }
        by
    }

    /// Every pr claim's head that could name a commit: only a full lowercase sha can match git's `%H`.
    fn pr_shas(&self) -> BTreeSet<String> {
        let hex = |s: &str| s.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c));
        self.claims()
            .filter(|r| r.has_tag("pr"))
            .filter_map(Rec::pr_sha)
            .filter(|s| (s.len() == 40 || s.len() == 64) && hex(s))
            .map(str::to_owned)
            .collect()
    }

    fn weekly(&self, git: &GitLine, t: i64, w: i64) -> Weekly {
        let head_time = &git.head_time;

        let e = w + 7;
        let inweek = |d: i64| d >= w && d < e;
        let commits: Vec<&Commit> = git.commits.iter().filter(|c| inweek(c.day)).collect();
        let merged: Vec<(&Commit, &str)> =
            commits.iter().filter_map(|c| merged_number(&c.subject).map(|n| (*c, n))).collect();
        let n = merged.len();
        let evidence = self.evidence_by_target(false);
        let retracted: HashSet<ContributionId> = self
            .recs
            .iter()
            .filter_map(|r| if let Body::Retract { target, .. } = r.body { Some(*target) } else { None })
            .collect();
        let triage = self.triage(false);
        let findings: Vec<&str> = self
            .claims()
            .filter(|r| r.has_tag("finding") && inweek(r.day()))
            .map(|r| triage.get(&r.id).copied().unwrap_or("untriaged"))
            .collect();
        let count = |v: &str| findings.iter().filter(|f| **f == v).count();

        // A merged PR's heads: the pr claims with its number and the branch of the latest such claim with a
        // live merge-gate pass (else the latest), as numbers restarted at the move to GitHub.
        let mut by_number: HashMap<&str, Vec<(&Rec, Option<String>)>> = HashMap::new();
        let pr_claims: Vec<(&Rec, PrNb)> =
            self.claims().filter(|r| r.has_tag("pr")).filter_map(|r| r.pr_nb().map(|m| (r, m))).collect();
        for (r, m) in &pr_claims {
            if let Some(num) = &m.n {
                by_number.entry(num.as_str()).or_default().push((r, m.branch.clone()));
            }
        }
        let evidence_on = |id: &ContributionId| evidence.get(id).map(Vec::as_slice).unwrap_or_default();
        let mut rounds = 0;
        for (_, num) in &merged {
            let mine = by_number.get(num).map(Vec::as_slice).unwrap_or_default();
            let gated = mine.iter().filter(|(r, _)| {
                evidence_on(&r.id).iter().any(|ev| {
                    ev.author == Some("manager")
                        && ev.evidence().is_some_and(|(_, _, m)| m.starts_with("merge gate @"))
                        && !retracted.contains(&ev.id)
                })
            });
            let ts = |x: &&(&Rec, Option<String>)| x.0.ts;
            let Some((_, branch)) = latest_by(gated, ts).or_else(|| latest_by(mine.iter(), ts)) else {
                continue;
            };
            rounds += mine
                .iter()
                .filter(|(r, b)| {
                    b == branch
                        && evidence_on(&r.id).iter().any(|ev| matches!(ev.author, Some("reviewer" | "security")))
                })
                .count();
        }

        let supported: HashSet<ContributionId> = self
            .recs
            .iter()
            .filter(|r| r.author == Some("manager") && !retracted.contains(&r.id))
            .filter_map(|r| match r.body {
                Body::Relation { from, kind: RelationKind::Supports, to, .. } if self.decisions.contains(from) => {
                    Some(*to)
                }
                _ => None,
            })
            .collect();

        let mut minutes: Vec<f64> = self
            .claims()
            .filter(|r| r.has_tag("pr") && inweek(r.day()))
            .filter_map(|pr| {
                let time = *head_time.get(pr.pr_sha()?)?;
                if !pr.author.unwrap_or("").starts_with("builder") {
                    return None;
                }
                let last = evidence_on(&pr.id)
                    .iter()
                    .filter(|ev| {
                        ev.evidence().is_some_and(|(_, v, _)| v == Verdict::Pass)
                            && ev.author == pr.author
                            && !retracted.contains(&ev.id)
                    })
                    .map(|ev| ev.ts)
                    .max()?;
                Some((last as f64 / 1000.0 - time as f64) / 60.0)
            })
            .collect();
        minutes.sort_by(f64::total_cmp);
        let builder_pass_minutes = match minutes.len() {
            0 => Value::Null,
            l => {
                let m = if l % 2 == 1 { minutes[(l - 1) / 2] } else { (minutes[l / 2 - 1] + minutes[l / 2]) / 2.0 };
                num((m * 10.0).round() / 10.0)
            }
        };

        // escapes_14d: confirmed findings of the week naming a path a merge 1 to 14 days before them changed
        // (not their own PR's), and the week's reverts changing such a path.
        let merges: Vec<(&Commit, &str, HashSet<&str>)> = git
            .commits
            .iter()
            .filter_map(|c| merged_number(&c.subject).map(|n| (c, n, c.files.iter().map(String::as_str).collect())))
            .collect();
        let escaped = |d: i64, paths: &mut dyn Iterator<Item = &str>, own: &[String]| {
            let paths: Vec<&str> = paths.collect();
            merges.iter().any(|(c, n, files)| {
                c.day >= d - 14 && c.day < d && !own.iter().any(|o| o == n) && paths.iter().any(|p| files.contains(p))
            })
        };
        let contradicts = self.contradicts(false);
        let escaped_findings = self
            .claims()
            .filter(|r| r.has_tag("finding") && inweek(r.day()) && triage.get(&r.id) == Some(&"pass"))
            .filter(|r| {
                let mut paths = BTreeSet::new();
                if r.typed.is_some() {
                    let at = r.data("at").unwrap_or("");
                    let b = at.as_bytes();
                    let cut = (0..b.len()).find(|&i| b[i] == b':' && b.get(i + 1).is_some_and(u8::is_ascii_digit));
                    let at = &at[..cut.unwrap_or(at.len())];
                    if !at.is_empty() {
                        paths.insert(at.to_owned());
                    }
                }
                named_paths(r.statement(), &mut paths);
                let own: Vec<String> = contradicts
                    .get(&r.id)
                    .into_iter()
                    .flatten()
                    .filter_map(|to| self.get(to).filter(|c| c.is_claim()))
                    .filter_map(|c| c.pr_nb()?.n)
                    .collect();
                escaped(r.day(), &mut paths.iter().map(String::as_str), &own)
            })
            .count();
        let escaped_reverts = commits
            .iter()
            .filter(|c| is_revert(&c.subject) && escaped(c.day, &mut c.files.iter().map(String::as_str), &[]))
            .count();

        let perf = self
            .claims()
            .filter(|r| (r.has_tag("pr") || r.has_tag("report")) && inweek(r.day()))
            .filter(|r| gives_timing(r.statement()) && !cites_ab(r.statement()))
            .count();

        let experiments: Vec<Experiment> = self
            .experiments
            .iter()
            .map(|&i| {
                let r = &self.recs[i];
                let start = r.day();
                let given = r.xfield("expires");
                let real = given.and_then(real_date);
                let bad_date = given.is_some_and(|g| date_shaped(g) && real.is_none());
                let ends = real.unwrap_or(start + 14).min(start + 28);
                let state = if ends >= t {
                    "active"
                } else if supported.contains(&r.id) {
                    "kept"
                } else {
                    "lapsed"
                };
                let metric = r.xfield("metric").map(str::to_owned);
                let mut missing: Vec<&str> = ["rule", "metric", "baseline", "target"]
                    .into_iter()
                    .filter(|k| r.xfield(k).unwrap_or("").is_empty())
                    .collect();
                if metric.as_deref().is_some_and(|m| !m.is_empty() && !KEYS.contains(&m)) {
                    missing.push("a known metric");
                }
                if bad_date {
                    missing.push("a real expires date");
                }
                Experiment { id: r.id.to_hex()[..12].to_owned(), metric, ends, days_left: ends - t, state, missing }
            })
            .collect();

        let in_week_tagged = |tag: &str| self.claims().filter(|r| r.has_tag(tag) && inweek(r.day())).count();
        let gone_this_week: HashSet<ContributionId> = self
            .recs
            .iter()
            .filter(|r| inweek(r.day()))
            .filter_map(|r| if let Body::Retract { target, .. } = r.body { Some(*target) } else { None })
            .collect();
        let retracted_gates = self
            .recs
            .iter()
            .filter(|r| {
                r.evidence().is_some_and(|(_, _, m)| m.starts_with("merge gate @")) && gone_this_week.contains(&r.id)
            })
            .count();

        let real = count("pass");
        let rejected = count("fail");
        Weekly {
            week: date_s(w),
            prs_merged: n,
            reverts: commits.iter().filter(|c| is_revert(&c.subject)).count(),
            follow_up_fixes: merged.iter().filter(|(c, _)| says_fix(&c.subject)).count(),
            findings_real: real,
            findings_rejected: rejected,
            findings_untriaged: count("untriaged"),
            review_rounds_per_pr: ratio(rounds, n),
            gate_misfires: in_week_tagged("misfire") + retracted_gates,
            owner_asks_gated: in_week_tagged("approval"),
            owner_asks_other: in_week_tagged("owner-ask"),
            experiments_active: experiments.iter().filter(|x| x.state == "active").count(),
            builder_pass_minutes,
            escapes_14d: escaped_findings + escaped_reverts,
            perf_claims_without_ab: perf,
            findings_real_per_pr: ratio(real, n),
            findings_rejected_per_pr: ratio(rejected, n),
            experiments,
        }
    }

    fn reviews(&self, w: i64, all: bool) -> Reviews {
        let inwin = |r: &Rec| all || (r.day() >= w && r.day() < w + 7);
        let live_claim = |id: &ContributionId| self.get(id).filter(|r| r.is_claim() && !r.retracted);
        let live_ev = self.evidence_by_target(true);
        let ev_on = |id: &ContributionId| live_ev.get(id).map(Vec::as_slice).unwrap_or_default();
        let triage = self.triage(true);
        let contra_from = self.contradicts(true);
        let mut contradicted_by: HashMap<ContributionId, BTreeSet<ContributionId>> = HashMap::new();
        for (from, tos) in &contra_from {
            for to in tos {
                contradicted_by.entry(*to).or_default().insert(*from);
            }
        }
        let model_of = |author: Option<&str>, pr: &ContributionId| {
            let found = ev_on(pr).iter().filter(|ev| ev.author == author);
            latest_by(found.filter_map(|ev| Some((ev.ts, model_in(&ev.method_head())?))), |x| x.0).map(|x| x.1)
        };
        let live_claims = || self.claims().filter(|r| !r.retracted);
        let findings: Vec<Row> = live_claims()
            .filter(|r| r.has_tag("finding") && inwin(r))
            .map(|f| {
                let pr = contra_from.get(&f.id).into_iter().flatten().filter_map(live_claim).find(|c| c.has_tag("pr"));
                Row {
                    verdict: triage.get(&f.id).copied().unwrap_or("untriaged"),
                    reviewer: match f.author {
                        Some(a @ ("reviewer" | "security")) => a.to_owned(),
                        _ => "other".to_owned(),
                    },
                    model: pr.and_then(|p| model_of(f.author, &p.id)).unwrap_or_else(|| "unknown".to_owned()),
                    severity: f
                        .typed_is("finding")
                        .then(|| f.data("severity").and_then(severity_word))
                        .flatten()
                        .or_else(|| severity_in(f.statement()))
                        .unwrap_or("unknown")
                        .to_owned(),
                    class: pr.map_or_else(|| "unknown".to_owned(), class_of),
                }
            })
            .collect();
        let mut dual = Dual::default();
        for pr in live_claims().filter(|r| r.has_tag("pr") && inwin(r)) {
            let reviews: Vec<&Rec> = ev_on(&pr.id).iter().copied().filter(|ev| is_review(&ev.method_head())).collect();
            let by = |who: &str| latest_by(reviews.iter().copied().filter(|ev| ev.author == Some(who)), |ev| ev.ts);
            let (Some(r), Some(s)) = (by("reviewer"), by("security")) else { continue };
            let confirmed: Vec<&Rec> = contradicted_by
                .get(&pr.id)
                .into_iter()
                .flatten()
                .filter_map(live_claim)
                .filter(|c| c.has_tag("finding") && triage.get(&c.id) == Some(&"pass"))
                .collect();
            let rc = confirmed.iter().filter(|c| c.author == Some("reviewer")).count();
            let sc = confirmed.iter().filter(|c| c.author == Some("security")).count();
            let pass = |ev: &Rec| ev.evidence().is_some_and(|(_, v, _)| v == Verdict::Pass);
            dual.dual_reviewed_heads += 1;
            match (rc > 0, sc > 0) {
                (true, true) => dual.both_found += 1,
                (true, false) => dual.reviewer_only += 1,
                (false, true) => dual.security_only += 1,
                (false, false) if pass(r) && pass(s) => dual.neither_found += 1,
                (false, false) => dual.no_confirmed_with_fail += 1,
            }
            dual.reviewer_confirmed += rc;
            dual.security_confirmed += sc;
        }
        Reviews { all, findings, dual }
    }
}

/// `\breview\b` in any case, in a method's first 200 characters.
fn is_review(head: &str) -> bool {
    let f = Folded::new(head);
    (0..f.len()).any(|i| f.word(i, "review").is_some())
}

/// A pr claim's class: its typed class key if a short printable word list, else a `Class: <known class>`.
fn class_of(pr: &Rec) -> String {
    let typed = if pr.typed_is("pr") { pr.data("class") } else { None };
    let printable = |c: &str| {
        (1..=64).contains(&c.chars().count())
            && c.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b' ' | b'-'))
    };
    match typed.filter(|c| printable(c)) {
        Some(c) => class_name(c),
        None => class_in(pr.statement()).unwrap_or_else(|| "unknown".to_owned()),
    }
}

// ---------------------------------------------------------------------------------------------------------
// Output

struct Experiment {
    id: String,
    metric: Option<String>,
    ends: i64,
    days_left: i64,
    state: &'static str,
    missing: Vec<&'static str>,
}

struct Weekly {
    week: String,
    prs_merged: usize,
    reverts: usize,
    follow_up_fixes: usize,
    findings_real: usize,
    findings_rejected: usize,
    findings_untriaged: usize,
    review_rounds_per_pr: Value,
    gate_misfires: usize,
    owner_asks_gated: usize,
    owner_asks_other: usize,
    experiments_active: usize,
    builder_pass_minutes: Value,
    escapes_14d: usize,
    perf_claims_without_ab: usize,
    findings_real_per_pr: Value,
    findings_rejected_per_pr: Value,
    experiments: Vec<Experiment>,
}

impl Weekly {
    fn json(&self) -> Map<String, Value> {
        let experiments: Vec<Value> = self
            .experiments
            .iter()
            .map(|x| {
                json!({
                    "id": x.id,
                    "metric": x.metric,
                    "ends": date_s(x.ends),
                    "days_left": x.days_left,
                    "state": x.state,
                    "missing": x.missing,
                })
            })
            .collect();
        let v = json!({
            "week": self.week,
            "prs_merged": self.prs_merged,
            "reverts": self.reverts,
            "follow_up_fixes": self.follow_up_fixes,
            "findings_real": self.findings_real,
            "findings_rejected": self.findings_rejected,
            "findings_untriaged": self.findings_untriaged,
            "review_rounds_per_pr": self.review_rounds_per_pr,
            "gate_misfires": self.gate_misfires,
            "owner_asks_gated": self.owner_asks_gated,
            "owner_asks_other": self.owner_asks_other,
            "experiments_active": self.experiments_active,
            "builder_pass_minutes": self.builder_pass_minutes,
            "escapes_14d": self.escapes_14d,
            "perf_claims_without_ab": self.perf_claims_without_ab,
            "experiments": experiments,
            "findings_real_per_pr": self.findings_real_per_pr,
            "findings_rejected_per_pr": self.findings_rejected_per_pr,
        });
        match v {
            Value::Object(m) => m,
            _ => unreachable!("built as an object"),
        }
    }

    /// The week's line, every Ground string made printable.
    fn text(&self, line: &str) -> String {
        let experiments = if self.experiments.is_empty() {
            "none".to_owned()
        } else {
            let each: Vec<String> = self
                .experiments
                .iter()
                .map(|x| {
                    let state = match x.state {
                        "active" => format!("{} days left", x.days_left),
                        "kept" => "kept by a decision".to_owned(),
                        _ => format!("lapsed {}", date_s(x.ends)),
                    };
                    let lacks =
                        if x.missing.is_empty() { String::new() } else { format!(" (lacks {})", x.missing.join(", ")) };
                    format!("{} {} {state}{lacks}", x.id, x.metric.as_deref().unwrap_or("no metric"))
                })
                .collect();
            each.join("; ")
        };
        terminal::printable(&format!(
            "Metrics, week of {}: | PRs merged {} | reverts {} / follow-up fixes {} | findings {} real / {} rejected / \
             {} untriaged (per PR: {} real, {} rejected) | review rounds per PR {} | gate misfires {} | owner asks {} \
             gated / {} other | builder pass minutes (median) {} | escapes in 14 days {} (proxy) | perf claims \
             without an A/B {} (proxy) | experiments: {experiments} | Method: bracken metrics (task 9b65c13e9d66), \
             weeks from Monday UTC, {line}.",
            self.week,
            self.prs_merged,
            self.reverts,
            self.follow_up_fixes,
            self.findings_real,
            self.findings_rejected,
            self.findings_untriaged,
            show(&self.findings_real_per_pr),
            show(&self.findings_rejected_per_pr),
            show(&self.review_rounds_per_pr),
            self.gate_misfires,
            self.owner_asks_gated,
            self.owner_asks_other,
            show(&self.builder_pass_minutes),
            self.escapes_14d,
            self.perf_claims_without_ab,
        ))
    }
}

/// One finding, as the calibration reads it.
struct Row {
    verdict: &'static str,
    reviewer: String,
    model: String,
    severity: String,
    class: String,
}

#[derive(Default)]
struct Dual {
    dual_reviewed_heads: usize,
    both_found: usize,
    reviewer_only: usize,
    security_only: usize,
    neither_found: usize,
    no_confirmed_with_fail: usize,
    reviewer_confirmed: usize,
    security_confirmed: usize,
}

struct Reviews {
    all: bool,
    findings: Vec<Row>,
    dual: Dual,
}

struct Tally {
    real: usize,
    rejected: usize,
    untriaged: usize,
}

impl Tally {
    fn of<'r>(rows: impl Iterator<Item = &'r Row>) -> Tally {
        let mut t = Tally { real: 0, rejected: 0, untriaged: 0 };
        for r in rows {
            match r.verdict {
                "pass" => t.real += 1,
                "fail" => t.rejected += 1,
                _ => t.untriaged += 1,
            }
        }
        t
    }

    fn precision(&self) -> Value {
        let judged = self.real + self.rejected;
        if judged == 0 { Value::Null } else { num((self.real as f64 / judged as f64 * 1000.0).round() / 1000.0) }
    }

    fn json(&self) -> Value {
        json!({"real": self.real, "rejected": self.rejected, "untriaged": self.untriaged, "precision": self.precision()})
    }

    fn text(&self) -> String {
        format!(
            "{} real / {} rejected / {} untriaged, precision {}",
            self.real,
            self.rejected,
            self.untriaged,
            show(&self.precision())
        )
    }
}

impl Reviews {
    /// The findings tallied by one reading: `first`'s values always, in order, then the others found, sorted.
    fn by(&self, key: fn(&Row) -> &str, first: &[&str]) -> Vec<(String, Tally)> {
        let others: BTreeSet<&str> = self.findings.iter().map(key).filter(|v| !first.contains(v)).collect();
        first
            .iter()
            .copied()
            .chain(others)
            .map(|v| (v.to_owned(), Tally::of(self.findings.iter().filter(|r| key(r) == v))))
            .collect()
    }

    fn breakdowns(&self) -> [(&'static str, Vec<(String, Tally)>); 4] {
        [
            ("by_reviewer", self.by(|r| &r.reviewer, &["reviewer", "security", "other"])),
            ("by_model", self.by(|r| &r.model, &[])),
            ("by_severity", self.by(|r| &r.severity, &["critical", "high", "medium", "low", "unknown"])),
            ("by_class", self.by(|r| &r.class, &[])),
        ]
    }

    fn json(&self, week: &str) -> Value {
        let mut v = Map::new();
        v.insert("window".into(), json!(if self.all { "all" } else { week }));
        v.insert("findings".into(), Tally::of(self.findings.iter()).json());
        for (name, rows) in self.breakdowns() {
            v.insert(name.into(), Value::Object(rows.iter().map(|(k, t)| (k.clone(), t.json())).collect()));
        }
        let d = &self.dual;
        v.insert(
            "dual_review".into(),
            json!({
                "dual_reviewed_heads": d.dual_reviewed_heads,
                "both_found": d.both_found,
                "reviewer_only": d.reviewer_only,
                "security_only": d.security_only,
                "neither_found": d.neither_found,
                "no_confirmed_with_fail": d.no_confirmed_with_fail,
                "reviewer_confirmed": d.reviewer_confirmed,
                "security_confirmed": d.security_confirmed,
            }),
        );
        Value::Object(v)
    }

    /// Seven lines, every Ground string made printable.
    fn text(&self, week: &str, line: &str) -> String {
        let window = if self.all { "all time".to_owned() } else { format!("week of {week}") };
        let mut out = format!("Reviews, {window}: findings {}", Tally::of(self.findings.iter()).text());
        for (name, rows) in self.breakdowns() {
            let rows: Vec<String> =
                rows.iter().map(|(k, t)| format!("{} {}", terminal::printable(k), t.text())).collect();
            out += &format!("\n  {}: {}", name.replace('_', " "), rows.join("; "));
        }
        let d = &self.dual;
        out += &format!(
            "\n  dual-reviewed heads {}: both found {}, reviewer only {}, security only {}, neither {}, none confirmed \
             but a fail {}; confirmed findings: reviewer {}, security {}",
            d.dual_reviewed_heads,
            d.both_found,
            d.reviewer_only,
            d.security_only,
            d.neither_found,
            d.no_confirmed_with_fail,
            d.reviewer_confirmed,
            d.security_confirmed
        );
        out += &format!("\n  Method: bracken metrics --reviews (task 93818c8f5ca0), {}.", terminal::printable(line));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_round_trip_and_refuse_unreal_days() {
        assert_eq!(real_date("1970-01-01"), Some(0));
        assert_eq!(real_date("2026-11-16").map(|d| (d + 3).rem_euclid(7)), Some(0), "a Monday");
        assert_eq!(date_s(real_date("2024-02-29").unwrap()), "2024-02-29");
        for bad in ["2026-13-45", "2026-02-30", "2025-02-29", "2026-1-01", "2026-01-01\n", "x"] {
            assert_eq!(real_date(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn merges_reverts_and_fixes_read_as_the_script_reads_them() {
        assert_eq!(merged_number("Add a thing (#12)"), Some("12"));
        assert_eq!(merged_number("Add (#1) then (#2)"), Some("2"));
        assert_eq!(merged_number("Add (#)"), None);
        assert_eq!(merged_number("Add #3)"), None);
        assert!(is_revert("Revert \"x\"") && is_revert("REVERT x") && is_revert("reverting") && !is_revert("A revert"));
        for yes in ["Fix it", "follow-up on", "Followup", "fixes: x", "the ﬁx", "x (FIXED)"] {
            assert!(says_fix(yes), "{yes:?}");
        }
        for no in ["prefix", "fixing", "éfix", "fix_x", "follow up"] {
            assert!(!says_fix(no), "{no:?}");
        }
    }

    #[test]
    fn timings_and_ab_citations() {
        for yes in ["took 12 s", "1.5ms", "3 µs", "3 μs", "p95 is", "(P50)", "9ſ", "at 40S."] {
            assert!(gives_timing(yes), "{yes:?}");
        }
        for no in ["12 seconds", "x5ms", "1.ms", "p500", "v2s", "5 ﬆ"] {
            assert!(!gives_timing(no), "{no:?}");
        }
        assert!(cites_ab("an A/B run") && cites_ab("Back-to-back") && cites_ab("back to-BACK"));
        assert!(!cites_ab("back  to back") && !cites_ab("AB"));
    }

    #[test]
    fn models_classes_and_severities() {
        assert_eq!(model_in("independent review (Gemini-4-Neon) @ x").as_deref(), Some("gemini-4-neon"));
        assert_eq!(model_in("security review ( claude opus  ) @ x").as_deref(), Some("claude opus"));
        assert_eq!(model_in("reviewed (x)"), None);
        assert_eq!(model_in("review @ (x)"), None);
        assert_eq!(model_in(&format!("review {}(x)", "a".repeat(81))), None);
        assert_eq!(model_in(&format!("review {}(x)", "a".repeat(79))).as_deref(), Some("x"));
        assert_eq!(model_in(&format!("review ({})", "a".repeat(65))), None);
        assert_eq!(model_in("review (gem\u{1b}]0) review (ok)").as_deref(), Some("ok"));
        assert_eq!(class_in("Class: Merge-Gate Tooling (risky)").as_deref(), Some("merge-gate"));
        assert_eq!(class_in("class merge-gate toolingx").as_deref(), Some("merge-gate"));
        assert_eq!(class_in("Class: not protocol."), None);
        assert_eq!(class_in("subclass: docs"), None);
        assert_eq!(class_in("CLASS: Storage").as_deref(), Some("storage"));
        assert_eq!(class_in("class: docs-x class: cli").as_deref(), Some("cli"));
        assert_eq!(class_in("claß: docs").as_deref(), Some("docs"));
        assert_eq!(severity_in("Finding: b.rs:2, Severity: Medium. It"), Some("medium"));
        assert_eq!(severity_in("severity    high, but low"), Some("high"));
        assert_eq!(severity_in("low first, severity: critical"), Some("critical"));
        assert_eq!(severity_in("c.rs:4 minor: x"), Some("low"));
        assert_eq!(severity_in("lowly high"), Some("high"));
        assert_eq!(severity_in("nothing"), None);
        assert_eq!(severity_in(&format!("{} high", "x".repeat(240))), None);
    }

    #[test]
    fn paths_fields_and_pr_heads() {
        let mut p = BTreeSet::new();
        named_paths("src/a.rs:3 and src/b.rs:1, a//b/c.rs:2, x.y/:1, Cargo.toml:4, /abs/p.rs:9, d.rs:x", &mut p);
        let want: BTreeSet<String> =
            ["src/a.rs", "src/b.rs", "b/c.rs", "Cargo.toml", "abs/p.rs"].iter().map(|s| (*s).to_owned()).collect();
        assert_eq!(p, want);
        assert_eq!(field("x\nmetric:\t prs_merged \t\nmetric: y", "metric"), Some("prs_merged"));
        assert_eq!(field("xmetric: a", "metric"), None);
        assert_eq!(pr_head("PR #12 my-branch @ abc: t"), Some(("12", "my-branch", "abc: t")));
        assert_eq!(pr_head("PR #12  b @ x"), None);
        assert_eq!(pr_head("x PR #1 b @ x"), None);
    }

    #[test]
    fn long_text_is_linear() {
        let long = "class: foo review ( 1.5 s severity::: x/".repeat(40_000);
        let start = std::time::Instant::now();
        assert_eq!(class_in(&long), None);
        let _ = (gives_timing(&long), cites_ab(&long), severity_in(&long), says_fix(&long));
        let mut p = BTreeSet::new();
        named_paths(&"a/".repeat(200_000), &mut p);
        named_paths(&"a.".repeat(200_000), &mut p);
        assert!(start.elapsed() < std::time::Duration::from_secs(10), "{:?}", start.elapsed());
    }
}
