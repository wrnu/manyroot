//! scripts/metrics (task 9b65c13e9d66): the week's process metrics and the experiments' state, read-only.

use crate::support::*;

/// A date `days` from now, UTC, as YYYY-MM-DD.
fn date_from_now(days: i64) -> String {
    let out = Command::new("jq").args(["-nr", &format!("now + {days} * 86400 | todate[0:10]")]).output().unwrap();
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

/// A throwaway Ground and main line with one of everything metrics counts, all from this week: two merged
/// PRs (one a fix) and a revert on main; a real, a rejected and an untriaged finding; PR #1 reviewed at two
/// heads, PR #2 at one and a Forge-era claim reusing #2's number on another branch at one more, which doesn't
/// count; a misfire claim and a retracted merge-gate pass; an approval and an owner ask;
/// five experiments; and two heads whose builder's last passes came 30 and 10 minutes after their commits,
/// a median of 20. With --today a week ahead, the week counted is this one. It counts each, lists the
/// experiments with their days left (one with no expires line ends 14 days after it was written, one asking
/// for more than 28 days gets 28), lapsed, or kept by the manager's decision, names what one lacks, and
/// writes nothing to the Ground.
#[test]
fn metrics_counts_the_week_and_the_experiments_and_writes_nothing() {
    let metrics = repo_root().join("scripts/metrics");
    let (_tmp, dir) = repo(&[("scripts/metrics", &metrics)], ".bracken/\n", |_| {});
    for (subject, file) in [("Add a thing (#1)", "a"), ("Revert \"Add a thing\"", "b"), ("Fix the thing (#2)", "c")] {
        put(&dir, file, subject);
        commit_all(&dir, subject);
    }
    bk(&dir, &["init", "--name", "metrics"]);
    for who in ["manager", "builder", "reviewer", "security", "owner"] {
        bk(&dir, &["id", "new", who]);
    }
    let claim = |text: &str, tag: &str, who: &str| bk(&dir, &["claim", text, "--tag", tag, "--as", who]);
    let evidence = |on: &str, verdict: &str, method: &str, who: &str| {
        bk(&dir, &["evidence", on, verdict, "--method", method, "--as", who])
    };
    // A Forge-era claim reusing PR #2's number, on another branch, reviewed twice: it isn't PR #2's head. PR #2's
    // own head is told apart by its branch, read from its claim with the merge-gate pass.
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
    // The builder's earlier pass and a reviewer's don't move it.
    let head = |name: &str, minutes_ago: u64| {
        put(&dir, name, name);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        let date = format!("@{} +0000", now - minutes_ago * 60);
        assert!(run(&dir, "git", &["add", "-A"]).status.success());
        let out = command(&dir, "git", &["commit", "-qm", name]).env("GIT_COMMITTER_DATE", &date).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let sha = String::from_utf8(run(&dir, "git", &["rev-parse", "HEAD"]).stdout).unwrap().trim().to_owned();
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

    let before = bk(&dir, &["log", "--json"]);
    let today = date_from_now(7);
    let out = run(&dir, "scripts/metrics", &["--today", &today, "--json"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let got: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let want = [
        ("prs_merged", serde_json::json!(2)),
        ("reverts", serde_json::json!(1)),
        ("follow_up_fixes", serde_json::json!(1)),
        ("findings_real", serde_json::json!(1)),
        ("findings_rejected", serde_json::json!(1)),
        ("findings_untriaged", serde_json::json!(1)),
        ("findings_real_per_pr", serde_json::json!(0.5)),
        ("review_rounds_per_pr", serde_json::json!(1.5)),
        ("gate_misfires", serde_json::json!(2)),
        ("owner_asks_gated", serde_json::json!(1)),
        ("owner_asks_other", serde_json::json!(1)),
        ("experiments_active", serde_json::json!(3)),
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
    assert_eq!(state(&odd)["missing"], serde_json::json!(["target", "a known metric"]), "{got}");

    let out = run(&dir, "scripts/metrics", &["--today", &today]);
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success() && text.starts_with("Metrics, week of ") && text.lines().count() == 1, "{text}");
    for part in [
        "PRs merged 2",
        "review rounds per PR 1.5",
        "gate misfires 2",
        &format!("{} reverts lapsed 2020-01-01", &lapsed[..12]),
    ] {
        assert!(text.contains(part), "lacks {part:?}: {text}");
    }
    assert_eq!(bk(&dir, &["log", "--json"]), before, "metrics wrote to the Ground");

    // A week given that isn't a Monday is refused; a week with nothing in it counts nothing.
    let out = run(&dir, "scripts/metrics", &["--week", "2026-11-18"]);
    assert_eq!(out.status.code(), Some(5), "{}", String::from_utf8_lossy(&out.stderr));
    let out = run(&dir, "scripts/metrics", &["--week", "2020-01-06", "--json"]);
    let empty: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(empty["prs_merged"] == 0 && empty["review_rounds_per_pr"].is_null(), "{empty}");
}

/// The two heuristic proxies and --post (task 8c9ad9bd4518 step 3, decision ff456e4e2fcc). escapes_14d: a
/// confirmed finding naming two paths that PR #5 changed three days before counts once; one whose own pr claim
/// is PR #5's doesn't, nor one never triaged; a revert today of a path #5 changed counts. perf_claims_without_ab:
/// a report giving a time counts, one citing an A/B doesn't. The first typed experiment (process idea
/// 5cae9af16145, as docs/development.md writes it) reads with its metric and lacks nothing. --post records the
/// text as a claim typed metric as runner, and without a runner identity fails and writes nothing.
#[test]
fn metrics_counts_escapes_and_perf_claims_and_posts_as_runner() {
    let metrics = repo_root().join("scripts/metrics");
    let (_tmp, dir) = repo(&[("scripts/metrics", &metrics)], ".bracken/\n", |_| {});
    let commit = |subject: &str, files: &[&str], days_ago: u64| {
        for f in files {
            put(&dir, f, subject);
        }
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        let date = format!("@{} +0000", now - days_ago * 86400);
        assert!(run(&dir, "git", &["add", "-A"]).status.success());
        let out = command(&dir, "git", &["commit", "-qm", subject]).env("GIT_COMMITTER_DATE", &date).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    };
    std::fs::create_dir_all(dir.join("src")).unwrap();
    commit("Change a and b (#5)", &["src/a.rs", "src/b.rs"], 3);
    commit("Revert \"Change a and b\"", &["src/a.rs"], 0);
    bk(&dir, &["init", "--name", "metrics"]);
    for who in ["manager", "builder", "reviewer"] {
        bk(&dir, &["id", "new", who]);
    }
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
    let idea = claim("Process idea: performance claims cite an A/B", "process", "builder");
    let expires = date_from_now(14);
    let first = bk(
        &dir,
        &[
            "claim",
            "Experiment (manager, today), adopting process idea 5cae9af16145.\nrule: any performance claim in a pr or report claim cites a back-to-back A/B of main's binary and the head on the same Grounds",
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
            "--refines",
            &idea,
            "--as",
            "manager",
        ],
    );

    // An expires date that isn't a real day is one the experiment lacks, and stops nothing (finding
    // 10febee32fff).
    let bad = claim(
        "Experiment (manager): bad date\nrule: x\nmetric: prs_merged\nbaseline: 1\ntarget: 2\nexpires: 2026-13-45",
        "experiment",
        "manager",
    );

    let today = date_from_now(7);
    let out = run(&dir, "scripts/metrics", &["--today", &today, "--json"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let got: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let all = got["experiments"].as_array().unwrap();
    let malformed = all.iter().find(|e| e["id"] == bad[..12]).unwrap_or_else(|| panic!("{got}"));
    assert_eq!(malformed["missing"], serde_json::json!(["a real expires date"]), "{got}");
    assert_eq!(got["escapes_14d"], 2, "{got}");
    assert_eq!(got["perf_claims_without_ab"], 1, "{got}");
    let all = got["experiments"].as_array().unwrap();
    let state = all.iter().find(|e| e["id"] == first[..12]).unwrap_or_else(|| panic!("{got}"));
    assert_eq!(state["metric"], "perf_claims_without_ab", "{got}");
    assert_eq!(state["missing"], serde_json::json!([]), "{got}");
    assert_eq!(state["days_left"], 7, "{got}");

    let before = bk(&dir, &["log", "--json"]);
    let out = run(&dir, "scripts/metrics", &["--today", &today, "--post", "--json"]);
    assert!(!out.status.success(), "--post with --json");
    // With no runner identity, --post fails before it reads or prints anything (finding 63d236b05b66).
    let out = run(&dir, "scripts/metrics", &["--today", &today, "--post"]);
    assert!(!out.status.success() && out.stdout.is_empty(), "posted without a runner: {}", text(&out));
    assert!(text(&out).contains("nothing was read or written"), "{}", text(&out));
    assert_eq!(bk(&dir, &["log", "--json"]), before, "a failed --post wrote to the Ground");
    // With a team server, the caller's token is never used: the manager's own token there, and none of
    // runner's, fails before any read; with runner's, every read must pull as runner, so an unreachable
    // server fails it too, printing nothing.
    let team = _tmp.path().join("team");
    std::fs::create_dir_all(team.join("tokens")).unwrap();
    std::fs::write(team.join("url"), "http://127.0.0.1:9").unwrap();
    std::fs::write(team.join("tokens/manager"), "not-a-token").unwrap();
    std::fs::write(dir.join(".bracken-team"), team.to_str().unwrap()).unwrap();
    let as_manager = |dir: &Path| {
        command(dir, "scripts/metrics", &["--today", &today, "--post"])
            .env("BRACKEN_AGENT", "manager")
            .output()
            .unwrap()
    };
    let out = as_manager(&dir);
    assert!(!out.status.success() && out.stdout.is_empty(), "{}", text(&out));
    assert!(text(&out).contains("runner has no team token, so nothing was read or written"), "{}", text(&out));
    std::fs::write(team.join("tokens/runner"), "not-a-token").unwrap();
    let out = as_manager(&dir);
    assert!(!out.status.success() && out.stdout.is_empty(), "{}", text(&out));
    assert!(text(&out).contains("couldn't read the Ground"), "{}", text(&out));
    std::fs::remove_file(dir.join(".bracken-team")).unwrap();
    assert_eq!(bk(&dir, &["log", "--json"]), before, "a failed --post wrote to the Ground");
    bk(&dir, &["id", "new", "runner"]);
    let out = run(&dir, "scripts/metrics", &["--today", &today, "--post"]);
    assert!(out.status.success(), "{}", text(&out));
    let log: serde_json::Value = serde_json::from_str(&bk(&dir, &["log", "--json"])).unwrap();
    let posted: Vec<_> = log.as_array().unwrap().iter().filter(|c| c["typed"]["type"] == "metric").collect();
    assert_eq!(posted.len(), 1, "{log}");
    let c = posted[0];
    assert_eq!(c["author_name"], "runner", "{c}");
    assert_eq!(c["typed"]["problems"], serde_json::json!([]), "{c}");
    assert_eq!(c["typed"]["data"]["escapes_14d"], "2", "{c}");
    assert!(c["typed"]["data"]["week"].as_str().is_some_and(|w| w.len() == 10), "{c}");
    assert!(c["body"]["statement"].as_str().unwrap().starts_with("Metrics, week of "), "{c}");
}

/// --reviews (task 93818c8f5ca0, decision 5bacd1da24d0): finding precision by reviewer, model, severity and
/// change class, and the two reviews' overlap on dual-reviewed pr heads, read-only. Six pr claims: #1 typed with
/// class protocol, #2 naming 'Class: merge-gate tooling', #3 'Class: not protocol' (no known class), and #4 to
/// #6 untyped. #1 to #5 have review evidence from both reviewer and security; #6 from security only, as its
/// reviewer's evidence was retracted. #1 has a confirmed finding from each role (both found), #2 a confirmed
/// and a rejected one from reviewer (reviewer only), #3 a confirmed one from security (security only), #4
/// none and two passes (neither), #5 none confirmed and a security fail; #6's confirmed finding counts in the
/// precision but not the overlap. Models come from the finding author's latest review evidence on its pr
/// claim; one from the manager, contradicting nothing, is other, unknown and untriaged.
#[test]
fn metrics_reviews_breaks_down_precision_and_overlap() {
    let metrics = repo_root().join("scripts/metrics");
    let (_tmp, dir) = repo(&[("scripts/metrics", &metrics)], ".bracken/\n", |_| {});
    bk(&dir, &["init", "--name", "metrics"]);
    for who in ["manager", "builder", "reviewer", "security"] {
        bk(&dir, &["id", "new", who]);
    }
    let first = |out: String| out.lines().next().unwrap().to_owned();
    let sha = "1".repeat(40);
    let p1 = first(bk(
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
    ));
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
    // A reviewer's test run isn't a review; #5's security fail is its latest verdict.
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
    // Typed severity wins over the prose ('low' here).
    let typed = first(bk(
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
    ));
    bk(&dir, &["evidence", &typed, "pass", "--method", "triage", "--as", "manager"]);
    finding("Finding (security, PR #1): b.rs:2, Severity: Medium. It breaks", Some(&p1), "security", Some("pass"));
    finding("c.rs:3 low: a rejected one", Some(&p2), "reviewer", Some("fail"));
    finding("c.rs:4 minor: a confirmed one", Some(&p2), "reviewer", Some("pass"));
    finding("d.rs:5 CRITICAL: security alone", Some(&p3), "security", Some("pass"));
    finding("e.rs:6 medium: rejected", Some(&p5), "security", Some("fail"));
    finding("f.rs:7 high: one review", Some(&p6), "security", Some("pass"));
    finding("A note with no level", None, "manager", None);

    let before = bk(&dir, &["log", "--json"]);
    let today = date_from_now(7);
    let out = run(&dir, "scripts/metrics", &["--reviews", "--today", &today, "--json"]);
    assert!(out.status.success(), "{}", text(&out));
    let got: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let r = &got["reviews"];
    // A whole precision is printed as 1, not 1.0, so it is given as an integer.
    fn tally(real: u64, rejected: u64, untriaged: u64, precision: impl Into<serde_json::Value>) -> serde_json::Value {
        serde_json::json!({"real": real, "rejected": rejected, "untriaged": untriaged, "precision": precision.into()})
    }
    assert_eq!(r["findings"], tally(5, 2, 1, 0.714), "{r}");
    // The reviews' totals are findings_real's, and the week's keys stay.
    assert_eq!(got["findings_real"], 5, "{got}");
    assert_eq!(got["findings_rejected"], 2, "{got}");
    assert_eq!(r["by_reviewer"]["reviewer"], tally(2, 1, 0, 0.667), "{r}");
    assert_eq!(r["by_reviewer"]["security"], tally(3, 1, 0, 0.75), "{r}");
    assert_eq!(r["by_reviewer"]["other"], tally(0, 0, 1, None::<f64>), "{r}");
    assert_eq!(r["by_model"]["gemini-4-neon"], tally(2, 1, 0, 0.667), "{r}");
    assert_eq!(r["by_model"]["claude-opus-5-5"], tally(3, 1, 0, 0.75), "{r}");
    assert_eq!(r["by_model"]["unknown"], tally(0, 0, 1, None::<f64>), "{r}");
    assert!(r["by_model"].get("old-model").is_none(), "{r}");
    assert_eq!(r["by_severity"]["critical"], tally(1, 0, 0, 1), "{r}");
    assert_eq!(r["by_severity"]["high"], tally(2, 0, 0, 1), "{r}");
    assert_eq!(r["by_severity"]["medium"], tally(1, 1, 0, 0.5), "{r}");
    assert_eq!(r["by_severity"]["low"], tally(1, 1, 0, 0.5), "{r}");
    assert_eq!(r["by_severity"]["unknown"], tally(0, 0, 1, None::<f64>), "{r}");
    assert_eq!(r["by_class"]["protocol"], tally(2, 0, 0, 1), "{r}");
    assert_eq!(r["by_class"]["merge-gate"], tally(1, 1, 0, 0.5), "{r}");
    assert_eq!(r["by_class"]["unknown"], tally(2, 1, 1, 0.667), "{r}");
    let dual = serde_json::json!({
        "dual_reviewed_heads": 5, "both_found": 1, "reviewer_only": 1, "security_only": 1, "neither_found": 1,
        "no_confirmed_with_fail": 1, "reviewer_confirmed": 2, "security_confirmed": 2,
    });
    assert_eq!(r["dual_review"], dual, "{r}");
    assert_eq!(r["window"], got["week"], "{r}");

    // --all reads the whole history; a week with nothing in it counts nothing.
    let out = run(&dir, "scripts/metrics", &["--reviews", "--all", "--week", "2020-01-06", "--json"]);
    assert_eq!(out.status.code(), Some(2), "--all with --week: {}", text(&out));
    let out = run(&dir, "scripts/metrics", &["--reviews", "--week", "2020-01-06", "--json"]);
    let empty: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(empty["reviews"]["findings"], tally(0, 0, 0, None::<f64>), "{empty}");
    assert_eq!(empty["reviews"]["dual_review"]["dual_reviewed_heads"], 0, "{empty}");
    let out = run(&dir, "scripts/metrics", &["--reviews", "--all", "--today", "2020-01-08", "--json"]);
    assert!(out.status.success(), "{}", text(&out));
    let all: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(all["reviews"]["window"], "all", "{all}");
    assert_eq!(all["reviews"]["findings"], tally(5, 2, 1, 0.714), "{all}");
    assert_eq!(all["reviews"]["dual_review"], dual, "{all}");
    assert_eq!(all["findings_real"], 0, "--all widened the week's keys: {all}");

    let out = run(&dir, "scripts/metrics", &["--reviews", "--all"]);
    let report = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success() && report.starts_with("Reviews, all time: findings 5 real / 2 rejected"), "{report}");
    for part in
        ["by model: ", "gemini-4-neon 2 real / 1 rejected / 0 untriaged, precision 0.667", "dual-reviewed heads 5"]
    {
        assert!(report.contains(part), "lacks {part:?}: {report}");
    }
    assert_eq!(bk(&dir, &["log", "--json"]), before, "metrics --reviews wrote to the Ground");
}

/// Without --reviews, metrics is as it was: no 'reviews' key and one line; --reviews --json only adds the key,
/// with every other key's value unchanged; --all needs --reviews, and --post takes neither.
#[test]
fn metrics_without_reviews_is_unchanged() {
    let metrics = repo_root().join("scripts/metrics");
    let (_tmp, dir) = repo(&[("scripts/metrics", &metrics)], ".bracken/\n", |_| {});
    put(&dir, "a", "a");
    commit_all(&dir, "Add a (#1)");
    bk(&dir, &["init", "--name", "metrics"]);
    for who in ["manager", "reviewer"] {
        bk(&dir, &["id", "new", who]);
    }
    let finding = bk(&dir, &["claim", "a:1 low: x", "--tag", "finding", "--as", "reviewer"]);
    bk(&dir, &["evidence", &finding, "pass", "--method", "triage", "--as", "manager"]);
    let today = date_from_now(7);
    let out = run(&dir, "scripts/metrics", &["--today", &today, "--json"]);
    assert!(out.status.success(), "{}", text(&out));
    let plain: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(plain.get("reviews").is_none(), "{plain}");
    let out = run(&dir, "scripts/metrics", &["--today", &today, "--json", "--reviews"]);
    let mut with: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(with["reviews"].is_object(), "{with}");
    with.as_object_mut().unwrap().remove("reviews");
    assert_eq!(with, plain);
    let out = run(&dir, "scripts/metrics", &["--today", &today]);
    let line = String::from_utf8(out.stdout).unwrap();
    assert!(line.starts_with("Metrics, week of ") && line.lines().count() == 1 && !line.contains("Reviews"), "{line}");
    for args in [&["--all"][..], &["--all", "--json"], &["--reviews", "--post"], &["--all", "--post"]] {
        let out = run(&dir, "scripts/metrics", args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {}", text(&out));
    }
}

/// --reviews counts only live records (findings c027f5464fb5, e8f81d20ce49, ef15b63f6e70), reads a review by
/// the word review in any case (1d3961ee3a74), and prints no control character from a method (797eb7e73e59).
/// pA is reviewed by both roles: reviewer has three confirmed findings on it (one moved there from pD by
/// retracting its first contradicts relation), and a fourth retracted; security has two confirmed (one triaged
/// fail then pass, one pass then a retracted fail) and one whose only triage was retracted. pB is dual-reviewed
/// but retracted, so its finding has no model or class. pC's reviewer only ran a test '(reviewer)', so it isn't
/// dual-reviewed. pE's security method hides an escape sequence in its model, which reads as unknown.
#[test]
fn metrics_reviews_counts_only_live_records() {
    let metrics = repo_root().join("scripts/metrics");
    let (_tmp, dir) = repo(&[("scripts/metrics", &metrics)], ".bracken/\n", |_| {});
    bk(&dir, &["init", "--name", "metrics"]);
    for who in ["manager", "builder", "reviewer", "security"] {
        bk(&dir, &["id", "new", who]);
    }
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

    let out = run(&dir, "scripts/metrics", &["--reviews", "--all", "--json"]);
    assert!(out.status.success(), "{}", text(&out));
    let got: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let r = &got["reviews"];
    let tally = |real: u64, rejected: u64, untriaged: u64| {
        let precision = if real + rejected == 0 { serde_json::Value::Null } else { serde_json::json!(1) };
        serde_json::json!({"real": real, "rejected": rejected, "untriaged": untriaged, "precision": precision})
    };
    assert_eq!(r["findings"], tally(7, 0, 1), "{r}");
    assert_eq!(r["by_model"]["gemini-4-neon"], tally(3, 0, 0), "{r}");
    assert_eq!(r["by_model"]["claude-opus-5-5"], tally(2, 0, 1), "{r}");
    assert_eq!(r["by_model"]["unknown"], tally(2, 0, 0), "{r}");
    assert_eq!(r["by_model"].as_object().unwrap().len(), 3, "{r}");
    assert_eq!(r["by_class"]["storage"], tally(6, 0, 1), "{r}");
    assert_eq!(r["by_class"]["unknown"], tally(1, 0, 0), "{r}");
    let dual = serde_json::json!({
        "dual_reviewed_heads": 2, "both_found": 1, "reviewer_only": 0, "security_only": 0, "neither_found": 1,
        "no_confirmed_with_fail": 0, "reviewer_confirmed": 3, "security_confirmed": 2,
    });
    assert_eq!(r["dual_review"], dual, "{r}");

    let out = run(&dir, "scripts/metrics", &["--reviews", "--all"]);
    assert!(out.status.success(), "{}", text(&out));
    let report = String::from_utf8(out.stdout).unwrap();
    assert!(!report.chars().any(|c| c.is_control() && c != '\n') && !report.contains("forged"), "{report:?}");
    assert_eq!(report.lines().count(), 7, "{report}");
}

/// --reviews stays linear on long Ground text (findings 748a1bed6afa, e59772be2e46, 96f7365f6008): a pr
/// statement of 'class: foo ' repeated about 480 KB and a review method of 'review ' repeated about 490 KB,
/// each on a dual-reviewed head with a confirmed finding. Round 2's global class match took about 20 s on half
/// that statement and grows with its square, so a bound well above a linear run's time catches it.
#[test]
fn metrics_reviews_is_linear_on_long_text() {
    let metrics = repo_root().join("scripts/metrics");
    let (_tmp, dir) = repo(&[("scripts/metrics", &metrics)], ".bracken/\n", |_| {});
    bk(&dir, &["init", "--name", "metrics"]);
    for who in ["manager", "builder", "reviewer", "security"] {
        bk(&dir, &["id", "new", who]);
    }
    let long_class = format!("PR #1 a @ 1111: {}Class: storage", "class: foo ".repeat(44_000));
    let long_review = "review ".repeat(70_000);
    let classed = bk(&dir, &["claim", &long_class, "--tag", "pr", "--as", "builder"]);
    let reviewed = bk(&dir, &["claim", "PR #2 b @ 2222: Class: protocol", "--tag", "pr", "--as", "builder"]);
    for p in [&classed, &reviewed] {
        bk(&dir, &["evidence", p, "pass", "--method", "security review (claude-opus-5-5) @ x", "--as", "security"]);
    }
    bk(&dir, &["evidence", &classed, "pass", "--method", "independent review (gemini-4-neon) @ x", "--as", "reviewer"]);
    bk(&dir, &["evidence", &reviewed, "pass", "--method", &format!("{long_review} @ x"), "--as", "reviewer"]);
    for p in [&classed, &reviewed] {
        let f = bk(&dir, &["claim", "a.rs:1 low: x", "--tag", "finding", "--as", "reviewer"]);
        bk(&dir, &["relate", &f, "contradicts", p, "--as", "reviewer"]);
        bk(&dir, &["evidence", &f, "pass", "--method", "triage", "--as", "manager"]);
    }
    let start = std::time::Instant::now();
    let out = run(&dir, "scripts/metrics", &["--reviews", "--all", "--json"]);
    let took = start.elapsed();
    assert!(out.status.success(), "{}", text(&out));
    let got: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let r = &got["reviews"];
    assert_eq!(r["by_class"]["storage"]["real"], 1, "{r}");
    assert_eq!(r["by_class"]["protocol"]["real"], 1, "{r}");
    assert_eq!(r["by_model"]["gemini-4-neon"]["real"], 1, "{r}");
    assert_eq!(r["by_model"]["unknown"]["real"], 1, "{r}");
    assert_eq!(r["dual_review"]["dual_reviewed_heads"], 2, "{r}");
    assert!(took < std::time::Duration::from_secs(30), "metrics --reviews took {took:?} on long text");
}
