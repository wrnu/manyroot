//! `bracken metrics` (task 511eec021049): the week's process metrics, the experiments' state and review
//! calibration, as scripts/metrics computes them. Each fixture runs both, and their `--json` must agree key for
//! key (scripts/metrics is the oracle until it shrinks to a wrapper around this command).

mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn bracken_command(dir: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_bracken"));
    c.args(args).current_dir(dir).env_remove("BRACKEN_DIR").env_remove("BRACKEN_AGENT");
    c
}

fn run(dir: &Path, args: &[&str]) -> Output {
    bracken_command(dir, args).output().unwrap()
}

fn text(out: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

/// A write's id (the first, for a claim written with relations).
fn bk(dir: &Path, args: &[&str]) -> String {
    let out = run(dir, args);
    assert!(out.status.success(), "bracken {args:?}: {}", text(&out));
    let ids = common::bare_ids(String::from_utf8(out.stdout).unwrap().trim().to_owned());
    ids.lines().next().unwrap_or_default().to_owned()
}

fn metrics(dir: &Path, args: &[&str]) -> Output {
    let mut all = vec!["metrics"];
    all.extend_from_slice(args);
    run(dir, &all)
}

fn metrics_json(dir: &Path, args: &[&str]) -> Value {
    let mut all = args.to_vec();
    all.push("--json");
    let out = metrics(dir, &all);
    assert!(out.status.success(), "metrics {args:?}: {}", text(&out));
    serde_json::from_slice(&out.stdout).unwrap()
}

fn git(dir: &Path, args: &[&str]) -> Output {
    let out = Command::new("git").args(args).current_dir(dir).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", text(&out));
    out
}

/// Days since the epoch of a civil date, and back.
fn date(days: i64) -> String {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    format!("{:04}-{m:02}-{d:02}", yoe + era * 400 + i64::from(m <= 2))
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
}

/// A date `days` from now, UTC.
fn date_from_now(days: i64) -> String {
    date(i64::try_from(now_secs() / 86_400).unwrap() + days)
}

/// A throwaway git repository on main holding scripts/bk and scripts/metrics, and a Ground in it with the
/// given identities. scripts/bk runs this build's bracken.
fn repo(who: &[&str]) -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("repo");
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    for script in ["bk", "metrics"] {
        let to = dir.join("scripts").join(script);
        assert!(Command::new("cp").arg(repo_root().join("scripts").join(script)).arg(&to).status().unwrap().success());
    }
    std::fs::write(dir.join(".gitignore"), ".bracken/\n").unwrap();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.name", "t"],
        &["config", "user.email", "t@example.invalid"],
        &["add", "-A"],
        &["commit", "-qm", "scripts"],
    ] {
        git(&dir, args);
    }
    bk(&dir, &["init", "--name", "metrics"]);
    for w in who {
        bk(&dir, &["id", "new", w]);
    }
    (tmp, dir)
}

/// A commit of `files` with `subject`, committed `secs_ago` seconds ago.
fn commit(dir: &Path, subject: &str, files: &[&str], secs_ago: u64) -> String {
    for f in files {
        let path = dir.join(f);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, format!("{subject}\n{}", now_secs())).unwrap();
    }
    git(dir, &["add", "-A"]);
    let at = format!("@{} +0000", now_secs() - secs_ago);
    let out = Command::new("git")
        .args(["commit", "-qm", subject])
        .current_dir(dir)
        .env("GIT_COMMITTER_DATE", &at)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));
    String::from_utf8(git(dir, &["rev-parse", "HEAD"]).stdout).unwrap().trim().to_owned()
}

/// scripts/metrics's `--json` on the same repository and Ground.
fn script_json(dir: &Path, args: &[&str]) -> Value {
    let out = Command::new(dir.join("scripts/metrics"))
        .args(args)
        .arg("--json")
        .current_dir(dir)
        .env("BRACKEN_BIN", env!("CARGO_BIN_EXE_bracken"))
        .env_remove("BRACKEN_DIR")
        .env_remove("BRACKEN_AGENT")
        .output()
        .unwrap();
    assert!(out.status.success(), "scripts/metrics {args:?}: {}", text(&out));
    serde_json::from_slice(&out.stdout).unwrap()
}

/// Both agree on `args`, key for key.
fn parity(dir: &Path, args: &[&str]) -> Value {
    let ours = metrics_json(dir, args);
    let theirs = script_json(dir, args);
    assert_eq!(ours, theirs, "bracken metrics {args:?} differs from scripts/metrics");
    ours
}

fn log(dir: &Path) -> String {
    let out = run(dir, &["log", "--json"]);
    assert!(out.status.success());
    String::from_utf8(out.stdout).unwrap()
}

/// The week's metrics (scripts/metrics's first test, through bracken): two merged PRs (one a fix) and a revert
/// on main; a real, a rejected and an untriaged finding; PR #1 reviewed at two heads, PR #2 at one, and a
/// Forge-era claim reusing #2's number on another branch that doesn't count; a misfire and a retracted
/// merge-gate pass; an approval and an owner ask; five experiments, lapsed, kept, capped and one lacking
/// fields; and two builder heads passed 30 and 10 minutes after their commits. It writes nothing, refuses a
/// --week that isn't a Monday, counts nothing in an empty week, and agrees with scripts/metrics.
#[test]
fn metrics_counts_the_week_and_the_experiments() {
    let (_tmp, dir) = repo(&["manager", "builder", "reviewer", "security", "owner"]);
    for (subject, file) in [("Add a thing (#1)", "a"), ("Revert \"Add a thing\"", "b"), ("Fix the thing (#2)", "c")] {
        commit(&dir, subject, &[file], 0);
    }
    let claim = |text: &str, tag: &str, who: &str| bk(&dir, &["claim", text, "--tag", tag, "--as", who]);
    let evidence = |on: &str, verdict: &str, method: &str, who: &str| {
        bk(&dir, &["evidence", on, verdict, "--method", method, "--as", who])
    };
    let forge = claim("PR #2 old-forge-branch @ 9999: before the move", "pr", "builder");
    let first = claim("PR #1 a @ 0000: a thing", "pr", "builder");
    let second = claim("PR #1 a @ 1111: a thing", "pr", "builder");
    let fix = claim("PR #2 c @ 2222: a fix", "pr", "builder");
    claim("PR #3 d @ 3333: not merged", "pr", "builder");
    evidence(&first, "fail", "independent review (m) @ 0000", "reviewer");
    evidence(&second, "pass", "independent review (m) @ 1111", "reviewer");
    evidence(&fix, "pass", "security review (m) @ 2222", "security");
    evidence(&fix, "pass", "merge gate @ 2222", "manager");
    evidence(&forge, "fail", "independent review (m) @ 9999", "reviewer");
    evidence(&forge, "pass", "security review (m) @ 9999", "security");
    for (verdict, n) in [(Some("pass"), 1), (Some("fail"), 2), (None, 3)] {
        let finding = claim(&format!("Finding {n}"), "finding", "reviewer");
        if let Some(v) = verdict {
            evidence(&finding, v, "triage", "manager");
        }
    }
    claim("The gate refused a good head", "misfire", "manager");
    let gate = evidence(&fix, "pass", "merge gate @ 2222", "manager");
    bk(&dir, &["retract", &gate, "--as", "manager"]);
    claim("Approval (owner): it", "approval", "owner");
    claim("Owner ask: which?", "owner-ask", "manager");
    let experiment = |name: &str, metric: &str, expires: &str| {
        let mut text = format!("Experiment (manager): {name}\nrule: {name}\nmetric: {metric}\nbaseline: 1\ntarget: 2");
        if !expires.is_empty() {
            text += &format!("\nexpires: {expires}");
        }
        claim(&text, "experiment", "manager")
    };
    let default = experiment("default", "prs_merged", "");
    let capped = experiment("capped", "gate_misfires", "2099-01-01");
    let lapsed = experiment("lapsed", "reverts", "2020-01-01");
    let kept = experiment("kept", "reverts", "2020-01-02");
    let decision = claim("Decision (manager): keep it, the metrics met the target", "decision", "manager");
    bk(&dir, &["relate", &decision, "supports", &kept, "--as", "manager"]);
    let odd = claim("Experiment (manager): odd\nrule: odd\nmetric: vibes\nbaseline: 1", "experiment", "manager");

    // Two heads committed 30 and 10 minutes ago, each with its builder's pass now: a median of 20 minutes.
    let head = |name: &str, minutes_ago: u64| {
        let sha = commit(&dir, name, &[name], minutes_ago * 60);
        claim(&format!("PR #4 e @ {sha}: {name}"), "pr", "builder")
    };
    let thirty = head("thirty", 30);
    let ten = head("ten", 10);
    evidence(&thirty, "pass", "cargo fmt --check @ x", "builder");
    let gone = evidence(&ten, "pass", "late @ x", "builder");
    bk(&dir, &["retract", &gone, "--as", "builder"]);
    for pr in [&thirty, &ten] {
        evidence(pr, "pass", "scripts/test-table --remote @ x", "builder");
    }
    evidence(&ten, "pass", "independent review (m) @ x", "reviewer");

    let before = log(&dir);
    let today = date_from_now(7);
    let got = parity(&dir, &["--today", &today]);
    let want = [
        ("prs_merged", json!(2)),
        ("reverts", json!(1)),
        ("follow_up_fixes", json!(1)),
        ("findings_real", json!(1)),
        ("findings_rejected", json!(1)),
        ("findings_untriaged", json!(1)),
        ("findings_real_per_pr", json!(0.5)),
        ("review_rounds_per_pr", json!(1.5)),
        ("gate_misfires", json!(2)),
        ("owner_asks_gated", json!(1)),
        ("owner_asks_other", json!(1)),
        ("experiments_active", json!(3)),
    ];
    for (key, value) in want {
        assert_eq!(got[key], value, "{key}: {got}");
    }
    let minutes = got["builder_pass_minutes"].as_f64().unwrap_or_else(|| panic!("{got}"));
    assert!((19.5..21.5).contains(&minutes), "builder_pass_minutes {minutes}: {got}");
    let state = |id: &str| {
        let all = got["experiments"].as_array().unwrap();
        all.iter().find(|e| e["id"] == id[..12]).unwrap_or_else(|| panic!("{id}: {got}")).clone()
    };
    assert_eq!(state(&default)["days_left"], 7, "{got}");
    assert_eq!(state(&capped)["days_left"], 21, "{got}");
    assert_eq!(state(&lapsed)["state"], "lapsed", "{got}");
    assert_eq!(state(&kept)["state"], "kept", "{got}");
    assert_eq!(state(&odd)["missing"], json!(["target", "a known metric"]), "{got}");

    let out = metrics(&dir, &["--today", &today]);
    let line = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success() && line.starts_with("Metrics, week of ") && line.lines().count() == 1, "{line}");
    for part in [
        "PRs merged 2",
        "review rounds per PR 1.5",
        "gate misfires 2",
        &format!("{} reverts lapsed 2020-01-01", &lapsed[..12]),
        "Method: bracken metrics (task 9b65c13e9d66), weeks from Monday UTC, main.",
    ] {
        assert!(line.contains(part), "lacks {part:?}: {line}");
    }
    assert_eq!(log(&dir), before, "metrics wrote to the Ground");

    // A week given that isn't a Monday, or a date that isn't a day, is refused; an empty week counts nothing.
    let out = metrics(&dir, &["--week", "2026-11-18"]);
    assert!(!out.status.success() && text(&out).contains("isn't a Monday"), "{}", text(&out));
    let out = metrics(&dir, &["--today", "2026-13-45"]);
    assert!(!out.status.success() && text(&out).contains("isn't a date"), "{}", text(&out));
    let empty = parity(&dir, &["--week", "2020-01-06"]);
    assert!(empty["prs_merged"] == 0 && empty["review_rounds_per_pr"].is_null(), "{empty}");
    assert_eq!(empty["week"], "2020-01-06");
    // --ref names the main line; one that isn't a commit, or looks like an option, is refused.
    assert_eq!(parity(&dir, &["--today", &today, "--ref", "HEAD~3"])["prs_merged"], 1);
    for bad in ["nope", "--output=x"] {
        let out = metrics(&dir, &["--ref", bad]);
        assert!(!out.status.success(), "--ref {bad}: {}", text(&out));
    }
}

/// The heuristic proxies (scripts/metrics's second test): a confirmed finding naming two paths that PR #5
/// changed three days before counts once; one on PR #5's own pr claim doesn't, nor an untriaged one; a revert
/// today of a path #5 changed counts. A report giving a time counts as a perf claim, one citing an A/B
/// doesn't. A typed experiment reads from its keys; an expires date that isn't a day is one it lacks.
#[test]
fn metrics_counts_escapes_and_perf_claims() {
    let (_tmp, dir) = repo(&["manager", "builder", "reviewer"]);
    commit(&dir, "Change a and b (#5)", &["src/a.rs", "src/b.rs"], 3 * 86_400);
    commit(&dir, "Revert \"Change a and b\"", &["src/a.rs"], 0);
    let claim = |text: &str, tag: &str, who: &str| bk(&dir, &["claim", text, "--tag", tag, "--as", who]);
    let own = claim("PR #5 ab @ 5555: change a and b", "pr", "builder");
    let later = claim("PR #6 c @ 6666: something else", "pr", "builder");
    let finding = |text: &str, on: &str, triage: Option<&str>| {
        let id = claim(text, "finding", "reviewer");
        bk(&dir, &["relate", &id, "contradicts", on, "--as", "reviewer"]);
        if let Some(v) = triage {
            bk(&dir, &["evidence", &id, v, "--method", "triage", "--as", "manager"]);
        }
    };
    finding("src/a.rs:3 and src/b.rs:1 break it", &later, Some("pass"));
    finding("src/a.rs:4 breaks it", &own, Some("pass"));
    finding("src/b.rs:2 breaks it", &later, None);
    claim("Report: the open took 12 s", "report", "builder");
    claim("Report: 12 s, from a back-to-back A/B against main's binary", "report", "builder");
    let expires = date_from_now(14);
    let typed = bk(
        &dir,
        &[
            "claim",
            "Experiment (manager): typed\nrule: cite an A/B",
            "--type",
            "experiment",
            "--attr",
            "metric=perf_claims_without_ab",
            "--attr",
            "baseline=14",
            "--attr",
            "target=0",
            "--attr",
            &format!("expires={expires}"),
            "--as",
            "manager",
        ],
    );
    let bad = claim(
        "Experiment (manager): bad date\nrule: x\nmetric: prs_merged\nbaseline: 1\ntarget: 2\nexpires: 2026-13-45",
        "experiment",
        "manager",
    );
    let today = date_from_now(7);
    let got = parity(&dir, &["--today", &today]);
    assert_eq!(got["escapes_14d"], 2, "{got}");
    assert_eq!(got["perf_claims_without_ab"], 1, "{got}");
    let find = |id: &str| got["experiments"].as_array().unwrap().iter().find(|e| e["id"] == id[..12]).unwrap().clone();
    assert_eq!(find(&bad)["missing"], json!(["a real expires date"]), "{got}");
    let t = find(&typed);
    assert!(t["metric"] == "perf_claims_without_ab" && t["missing"] == json!([]) && t["days_left"] == 7, "{got}");
}

/// --post (scripts/metrics's --post, signed as --as): refused with --json, --reviews or --all; without an
/// identity that can sign, it fails before reading or printing anything and writes nothing; with one, it
/// prints the line and records it as a claim typed metric whose keys are the week and every number.
#[test]
fn metrics_post_records_a_typed_claim_as_the_identity_given() {
    let (_tmp, dir) = repo(&["manager", "runner"]);
    commit(&dir, "Add a (#1)", &["a"], 0);
    let today = date_from_now(7);
    let before = log(&dir);
    for args in
        [&["--post", "--json"][..], &["--post", "--reviews"], &["--post", "--all"], &["--all"], &["--all", "--json"]]
    {
        let out = metrics(&dir, args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {}", text(&out));
    }
    let out = metrics(&dir, &["--reviews", "--all", "--week", "2020-01-06"]);
    assert_eq!(out.status.code(), Some(2), "--all with --week: {}", text(&out));
    for who in [None, Some("nobody")] {
        let mut args = vec!["metrics", "--today", &today, "--post"];
        if let Some(w) = who {
            args.extend(["--as", w]);
        }
        let out = run(&dir, &args);
        assert!(!out.status.success() && out.stdout.is_empty(), "{who:?}: {}", text(&out));
        assert!(text(&out).contains("nothing was read or written"), "{}", text(&out));
    }
    assert_eq!(log(&dir), before, "a refused --post wrote to the Ground");

    let out = run(&dir, &["metrics", "--today", &today, "--post", "--as", "runner"]);
    assert!(out.status.success(), "{}", text(&out));
    let printed = String::from_utf8(out.stdout).unwrap();
    let mut lines = printed.lines();
    let statement = lines.next().unwrap();
    assert!(statement.starts_with("Metrics, week of "), "{printed}");
    assert!(lines.next().is_some_and(|l| l.starts_with("claim ")) && lines.next().is_none(), "{printed}");
    let log: Value = serde_json::from_str(&log(&dir)).unwrap();
    let posted: Vec<&Value> = log.as_array().unwrap().iter().filter(|c| c["typed"]["type"] == "metric").collect();
    assert_eq!(posted.len(), 1, "{log}");
    let c = posted[0];
    assert_eq!(c["author_name"], "runner", "{c}");
    assert_eq!(c["typed"]["problems"], json!([]), "{c}");
    assert_eq!(c["body"]["statement"], statement, "{c}");
    let data = &c["typed"]["data"];
    let want = metrics_json(&dir, &["--today", &today]);
    assert_eq!(data["week"], want["week"], "{c}");
    assert_eq!(data["prs_merged"], "1", "{c}");
    assert_eq!(data["experiments_active"], "0", "{c}");
    assert!(data.get("review_rounds_per_pr").is_some() && data.get("builder_pass_minutes").is_none(), "{c}");
    assert!(c["body"]["tags"].as_array().unwrap().contains(&json!("metrics")), "{c}");
}

/// Review calibration (scripts/metrics's --reviews test): precision by reviewer, model, severity and class,
/// and the overlap on dual-reviewed heads. #1 is typed with class protocol, #2 says 'Class: merge-gate
/// tooling', #3 'Class: not protocol'; #1 to #5 are reviewed by both roles, #6 by security only (its reviewer's
/// evidence retracted). --json only adds 'reviews', and --all widens only it.
#[test]
fn metrics_reviews_breaks_down_precision_and_overlap() {
    let (_tmp, dir) = repo(&["manager", "builder", "reviewer", "security"]);
    let sha = "1".repeat(40);
    let p1 = bk(
        &dir,
        &[
            "claim",
            &format!("PR #1 a @ {sha}: typed"),
            "--type",
            "pr",
            "--attr",
            "pr=1",
            "--attr",
            "branch=a",
            "--attr",
            &format!("sha={sha}"),
            "--attr",
            "class=protocol",
            "--as",
            "builder",
        ],
    );
    let pr = |text: &str| bk(&dir, &["claim", text, "--tag", "pr", "--as", "builder"]);
    let p2 = pr("PR #2 b @ 2222: gate. Class: merge-gate tooling (risky).");
    let p3 = pr("PR #3 c @ 3333: scripts. Class: not protocol.");
    let p4 = pr("PR #4 d @ 4444: clean");
    let p5 = pr("PR #5 e @ 5555: failed");
    let p6 = pr("PR #6 f @ 6666: one review");
    let evidence = |on: &str, verdict: &str, method: &str, who: &str| {
        bk(&dir, &["evidence", on, verdict, "--method", method, "--as", who])
    };
    for p in [&p1, &p2, &p3, &p4, &p5] {
        evidence(p, "pass", "security review (Claude-Opus-5-5) @ x", "security");
    }
    evidence(&p2, "fail", "independent review (old-model) @ x", "reviewer");
    for p in [&p1, &p2, &p3, &p4, &p5] {
        evidence(p, "pass", "independent review (gemini-4-neon) @ x", "reviewer");
    }
    evidence(&p4, "fail", "cargo test --workspace @ x", "reviewer");
    evidence(&p5, "fail", "security review (claude-opus-5-5) @ y", "security");
    evidence(&p6, "pass", "security review (claude-opus-5-5) @ x", "security");
    let gone = evidence(&p6, "pass", "independent review (gemini-4-neon) @ x", "reviewer");
    bk(&dir, &["retract", &gone, "--as", "reviewer"]);
    let finding = |text: &str, on: Option<&str>, who: &str, triage: Option<&str>| {
        let id = bk(&dir, &["claim", text, "--tag", "finding", "--as", who]);
        if let Some(on) = on {
            bk(&dir, &["relate", &id, "contradicts", on, "--as", who]);
        }
        if let Some(v) = triage {
            bk(&dir, &["evidence", &id, v, "--method", "triage", "--as", "manager"]);
        }
    };
    let typed = bk(
        &dir,
        &[
            "claim",
            "a.rs:1 low-level parsing breaks",
            "--type",
            "finding",
            "--attr",
            "severity=high",
            "--attr",
            "label=confirmed",
            "--contradicts",
            &p1,
            "--as",
            "reviewer",
        ],
    );
    bk(&dir, &["evidence", &typed, "pass", "--method", "triage", "--as", "manager"]);
    finding("Finding (security, PR #1): b.rs:2, Severity: Medium. It breaks", Some(&p1), "security", Some("pass"));
    finding("c.rs:3 low: a rejected one", Some(&p2), "reviewer", Some("fail"));
    finding("c.rs:4 minor: a confirmed one", Some(&p2), "reviewer", Some("pass"));
    finding("d.rs:5 CRITICAL: security alone", Some(&p3), "security", Some("pass"));
    finding("e.rs:6 medium: rejected", Some(&p5), "security", Some("fail"));
    finding("f.rs:7 high: one review", Some(&p6), "security", Some("pass"));
    finding("A note with no level", None, "manager", None);

    let before = log(&dir);
    let today = date_from_now(7);
    let got = parity(&dir, &["--reviews", "--today", &today]);
    let r = &got["reviews"];
    let tally = |real: u64, rejected: u64, untriaged: u64, precision: Value| json!({"real": real, "rejected": rejected, "untriaged": untriaged, "precision": precision});
    assert_eq!(r["findings"], tally(5, 2, 1, json!(0.714)), "{r}");
    assert_eq!(r["by_reviewer"]["reviewer"], tally(2, 1, 0, json!(0.667)), "{r}");
    assert_eq!(r["by_reviewer"]["security"], tally(3, 1, 0, json!(0.75)), "{r}");
    assert_eq!(r["by_reviewer"]["other"], tally(0, 0, 1, Value::Null), "{r}");
    assert_eq!(r["by_model"]["gemini-4-neon"], tally(2, 1, 0, json!(0.667)), "{r}");
    assert_eq!(r["by_model"]["claude-opus-5-5"], tally(3, 1, 0, json!(0.75)), "{r}");
    assert!(r["by_model"].get("old-model").is_none(), "{r}");
    assert_eq!(r["by_severity"]["critical"], tally(1, 0, 0, json!(1)), "{r}");
    assert_eq!(r["by_severity"]["high"], tally(2, 0, 0, json!(1)), "{r}");
    assert_eq!(r["by_severity"]["low"], tally(1, 1, 0, json!(0.5)), "{r}");
    assert_eq!(r["by_class"]["protocol"], tally(2, 0, 0, json!(1)), "{r}");
    assert_eq!(r["by_class"]["merge-gate"], tally(1, 1, 0, json!(0.5)), "{r}");
    assert_eq!(r["by_class"]["unknown"], tally(2, 1, 1, json!(0.667)), "{r}");
    let dual = json!({
        "dual_reviewed_heads": 5, "both_found": 1, "reviewer_only": 1, "security_only": 1, "neither_found": 1,
        "no_confirmed_with_fail": 1, "reviewer_confirmed": 2, "security_confirmed": 2,
    });
    assert_eq!(r["dual_review"], dual, "{r}");
    assert_eq!(r["window"], got["week"], "{r}");

    // Without --reviews there's no 'reviews' key, and every other key is the same.
    let mut with = got.clone();
    with.as_object_mut().unwrap().remove("reviews");
    assert_eq!(with, metrics_json(&dir, &["--today", &today]));
    let all = parity(&dir, &["--reviews", "--all", "--today", "2020-01-08"]);
    assert_eq!(all["reviews"]["window"], "all", "{all}");
    assert_eq!(all["reviews"]["dual_review"], dual, "{all}");
    assert_eq!(all["findings_real"], 0, "--all widened the week's keys: {all}");
    let empty = parity(&dir, &["--reviews", "--week", "2020-01-06"]);
    assert_eq!(empty["reviews"]["findings"], tally(0, 0, 0, Value::Null), "{empty}");

    let out = metrics(&dir, &["--reviews", "--all"]);
    let report = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success() && report.starts_with("Reviews, all time: findings 5 real / 2 rejected"), "{report}");
    assert_eq!(report.lines().count(), 7, "{report}");
    for part in [
        "  by reviewer: reviewer 2 real / 1 rejected / 0 untriaged, precision 0.667; security 3 real",
        "  by severity: critical 1 real / 0 rejected / 0 untriaged, precision 1; high ",
        "gemini-4-neon 2 real / 1 rejected / 0 untriaged, precision 0.667",
        "dual-reviewed heads 5: both found 1",
        "  Method: bracken metrics --reviews (task 93818c8f5ca0), main.",
    ] {
        assert!(report.contains(part), "lacks {part:?}: {report}");
    }
    assert_eq!(log(&dir), before, "metrics --reviews wrote to the Ground");
}

/// --reviews counts only live records (scripts/metrics's live-records test): retracted findings, pr claims,
/// contradicts relations and triage are left out, a review is the word review in any case, and a method
/// hiding an escape sequence in its model reads as unknown. Text output carries no control character, from a
/// method or from an experiment's metric line.
#[test]
fn metrics_reads_only_live_records_and_prints_no_control_characters() {
    let (_tmp, dir) = repo(&["manager", "builder", "reviewer", "security"]);
    let pr = |text: &str| bk(&dir, &["claim", text, "--tag", "pr", "--as", "builder"]);
    let evidence = |on: &str, verdict: &str, method: &str, who: &str| {
        bk(&dir, &["evidence", on, verdict, "--method", method, "--as", who])
    };
    let [pa, pb, pc, pd, pe] = ["a", "b", "c", "d", "e"].map(|b| pr(&format!("PR #1 {b} @ 1111: CLASS: Storage")));
    for p in [&pa, &pb, &pd] {
        evidence(p, "pass", "Independent Review (Gemini-4-Neon) @ x", "reviewer");
    }
    for p in [&pa, &pb, &pc, &pd] {
        evidence(p, "pass", "security review (claude-opus-5-5) @ x", "security");
    }
    evidence(&pc, "pass", "cargo test --workspace (reviewer) @ x", "reviewer");
    evidence(&pe, "pass", "security review (gem\u{1b}]0;PWN\u{7}\nby model: forged) @ x", "security");
    bk(&dir, &["retract", &pb, "--as", "builder"]);
    let triage = |on: &str, verdict: &str| evidence(on, verdict, "triage", "manager");
    let finding = |text: &str, on: &str, who: &str| {
        let id = bk(&dir, &["claim", text, "--tag", "finding", "--as", who]);
        bk(&dir, &["relate", &id, "contradicts", on, "--as", who]);
        id
    };
    for n in 1..=2 {
        let f = finding(&format!("a.rs:{n} low: confirmed"), &pa, "reviewer");
        triage(&f, "pass");
    }
    let gone = finding("a.rs:3 low: retracted", &pa, "reviewer");
    triage(&gone, "pass");
    bk(&dir, &["retract", &gone, "--as", "reviewer"]);
    let moved = bk(&dir, &["claim", "a.rs:4 low: moved", "--tag", "finding", "--as", "reviewer"]);
    let wrong = bk(&dir, &["relate", &moved, "contradicts", &pd, "--as", "reviewer"]);
    bk(&dir, &["retract", &wrong, "--as", "reviewer"]);
    bk(&dir, &["relate", &moved, "contradicts", &pa, "--as", "reviewer"]);
    triage(&moved, "pass");
    let undone = finding("b.rs:1 low: triage retracted", &pa, "security");
    let t = triage(&undone, "pass");
    bk(&dir, &["retract", &t, "--as", "manager"]);
    let changed = finding("b.rs:2 low: fail then pass", &pa, "security");
    triage(&changed, "fail");
    triage(&changed, "pass");
    let kept = finding("b.rs:3 low: pass then a retracted fail", &pa, "security");
    triage(&kept, "pass");
    let t = triage(&kept, "fail");
    bk(&dir, &["retract", &t, "--as", "manager"]);
    let orphan = finding("c.rs:1 low: on a retracted pr", &pb, "reviewer");
    triage(&orphan, "pass");
    let hidden = finding("e.rs:1 low: hidden model", &pe, "security");
    triage(&hidden, "pass");
    let esc = "\u{1b}[2K\r\u{202e}forged";
    bk(
        &dir,
        &[
            "claim",
            &format!("Experiment (manager): x\nrule: x\nmetric: m{esc}\nbaseline: 1\ntarget: 2"),
            "--tag",
            "experiment",
            "--as",
            "manager",
        ],
    );

    let got = parity(&dir, &["--reviews", "--all"]);
    let r = &got["reviews"];
    let tally = |real: u64, untriaged: u64| {
        let precision = if real == 0 { Value::Null } else { json!(1) };
        json!({"real": real, "rejected": 0, "untriaged": untriaged, "precision": precision})
    };
    assert_eq!(r["findings"], tally(7, 1), "{r}");
    assert_eq!(r["by_model"]["gemini-4-neon"], tally(3, 0), "{r}");
    assert_eq!(r["by_model"]["claude-opus-5-5"], tally(2, 1), "{r}");
    assert_eq!(r["by_model"]["unknown"], tally(2, 0), "{r}");
    assert_eq!(r["by_model"].as_object().unwrap().len(), 3, "{r}");
    assert_eq!(r["by_class"]["storage"], tally(6, 1), "{r}");
    assert_eq!(r["by_class"]["unknown"], tally(1, 0), "{r}");
    let dual = json!({
        "dual_reviewed_heads": 2, "both_found": 1, "reviewer_only": 0, "security_only": 0, "neither_found": 1,
        "no_confirmed_with_fail": 0, "reviewer_confirmed": 3, "security_confirmed": 2,
    });
    assert_eq!(r["dual_review"], dual, "{r}");
    // JSON keeps the text as it is; the text escapes it.
    assert!(got["experiments"][0]["metric"].as_str().unwrap().ends_with(esc), "{got}");

    for args in [&["--reviews", "--all"][..], &[]] {
        let out = metrics(&dir, args);
        assert!(out.status.success(), "{}", text(&out));
        let report = String::from_utf8(out.stdout).unwrap();
        let unsafe_char = |c: char| (c.is_control() && c != '\n') || ('\u{202a}'..='\u{202e}').contains(&c);
        assert!(!report.chars().any(unsafe_char), "{report:?}");
        assert!(!report.contains("by model: forged"), "{report:?}");
    }
    let line = String::from_utf8(metrics(&dir, &[]).stdout).unwrap();
    assert!(line.contains("m\\u{1b}[2K\\u{d}\\u{202e}forged"), "{line}");
}

/// Every pattern is matched in linear time (findings 748a1bed6afa, e59772be2e46, 96f7365f6008): pr claims and
/// findings of about 120 KB each repeating what a backtracking match rescans (class, review, severity, paths,
/// timings), and review methods as long, all read well within a bound a quadratic match would pass.
#[test]
fn metrics_is_linear_on_long_text() {
    let (_tmp, dir) = repo(&["manager", "builder", "reviewer", "security"]);
    let long_class = "class: foo ".repeat(11_000);
    let long_finding = format!(
        "{}{}{}low",
        "severity::: ".repeat(4_000),
        "a/b//c/d.e.f/".repeat(3_000),
        "1.2.3.4 5 Fixes ".repeat(2_000)
    );
    for n in 0..6 {
        let p = bk(
            &dir,
            &["claim", &format!("PR #{n} a @ 1111: {long_class}Class: storage"), "--tag", "pr", "--as", "builder"],
        );
        let f = bk(&dir, &["claim", &long_finding, "--tag", "finding", "--as", "reviewer"]);
        bk(&dir, &["relate", &f, "contradicts", &p, "--as", "reviewer"]);
        bk(&dir, &["evidence", &f, "pass", "--method", "triage", "--as", "manager"]);
        let long_review = format!("{} @ x", "review (".repeat(14_000));
        bk(&dir, &["evidence", &p, "pass", "--method", &long_review, "--as", "reviewer"]);
        bk(&dir, &["evidence", &p, "pass", "--method", "security review (claude-opus-5-5) @ x", "--as", "security"]);
        bk(&dir, &["claim", &format!("Report: {}", "12 3 ".repeat(20_000)), "--tag", "report", "--as", "builder"]);
    }
    let today = date_from_now(7);
    let start = Instant::now();
    let got = metrics_json(&dir, &["--reviews", "--all", "--today", &today]);
    let took = start.elapsed();
    let r = &got["reviews"];
    assert_eq!(r["by_class"]["storage"]["real"], 6, "{r}");
    assert_eq!(r["by_severity"]["low"]["real"], 0, "{r}");
    assert_eq!(r["by_model"]["unknown"]["real"], 6, "{r}");
    assert_eq!(r["dual_review"]["dual_reviewed_heads"], 6, "{r}");
    assert!(took < Duration::from_secs(10), "metrics took {took:?} on long text");
}

/// On a Ground outside any git checkout, metrics still works: git's counts are 0, the ratios over them
/// null, and everything read from the Ground counts as before. --ref there is refused.
#[test]
fn metrics_works_on_a_ground_outside_git() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("notes");
    std::fs::create_dir_all(&dir).unwrap();
    // A ceiling, so a checkout around the temporary directory isn't found.
    let ceiling = tmp.path().to_str().unwrap().to_owned();
    let cmd = |args: &[&str]| {
        let out = bracken_command(&dir, args).env("GIT_CEILING_DIRECTORIES", &ceiling).output().unwrap();
        assert!(out.status.success(), "{args:?}: {}", text(&out));
        common::bare_ids(String::from_utf8(out.stdout).unwrap().trim().to_owned())
    };
    cmd(&["init", "--name", "notes"]);
    cmd(&["id", "new", "manager"]);
    cmd(&["id", "new", "reviewer"]);
    let f = cmd(&["claim", "src/a.rs:1 high: x", "--tag", "finding", "--as", "reviewer"]);
    cmd(&["evidence", &f, "pass", "--method", "triage", "--as", "manager"]);
    let today = date_from_now(7);
    let got: Value = serde_json::from_str(&cmd(&["metrics", "--today", &today, "--json", "--reviews"])).unwrap();
    assert_eq!(got["prs_merged"], 0, "{got}");
    assert_eq!(got["reverts"], 0, "{got}");
    assert!(got["review_rounds_per_pr"].is_null() && got["findings_real_per_pr"].is_null(), "{got}");
    assert!(got["builder_pass_minutes"].is_null(), "{got}");
    assert_eq!(got["findings_real"], 1, "{got}");
    assert_eq!(got["reviews"]["by_severity"]["high"]["real"], 1, "{got}");
    let line = cmd(&["metrics", "--today", &today]);
    assert!(line.contains("PRs merged 0") && line.ends_with("no git main line."), "{line}");
    let out =
        bracken_command(&dir, &["metrics", "--ref", "main"]).env("GIT_CEILING_DIRECTORIES", &ceiling).output().unwrap();
    assert!(!out.status.success() && text(&out).contains("not in a git checkout"), "{}", text(&out));
}
