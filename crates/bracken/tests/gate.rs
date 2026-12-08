//! `bracken gate` (task `970e0ed04331`): the Ground side of scripts/merge's checks, each a pass and a fail,
//! through the binary. Grounds are built with the store's API, so every author is a real identity; the gate
//! reads them back with a full check, which the last tests show a tampered snapshot or index can't change.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use manyroot::{Body, Contribution, ContributionId, Identity, RelationKind, Store, Verdict};
use serde_json::Value;

const MANAGER: usize = 0;
const BUILDER: usize = 1;
const REVIEWER: usize = 2;
const SECURITY: usize = 3;
const OWNER: usize = 4;
const OTHER: usize = 5;

struct Ground {
    dir: PathBuf,
    store: Store,
    ids: Vec<Identity>,
}

impl Ground {
    fn new(dir: &Path) -> Ground {
        let store = Store::init(dir, "gate").expect("a Ground");
        let ids = ["manager", "builder", "reviewer", "security", "owner", "other"]
            .iter()
            .map(|n| store.create_identity(n).expect("an id"))
            .collect();
        Ground { dir: dir.to_owned(), store, ids }
    }
    fn put(&mut self, who: usize, body: Body) -> ContributionId {
        self.store.contribute(&self.ids[who], body).expect("contributes")
    }
    fn claim(&mut self, who: usize, text: &str, tags: &[&str]) -> ContributionId {
        self.put(who, Body::Claim { statement: text.into(), tags: tags.iter().map(|t| (*t).to_owned()).collect() })
    }
    fn relate(&mut self, who: usize, from: ContributionId, kind: RelationKind, to: ContributionId) -> ContributionId {
        self.put(who, Body::Relation { from, kind, to, note: String::new() })
    }
    fn pass(&mut self, who: usize, target: ContributionId) -> ContributionId {
        self.evidence(who, target, true)
    }
    fn evidence(&mut self, who: usize, target: ContributionId, pass: bool) -> ContributionId {
        let verdict = if pass { Verdict::Pass } else { Verdict::Fail };
        self.put(who, Body::Evidence { target, verdict, method: "check".into(), details: String::new() })
    }
    fn retract(&mut self, who: usize, target: ContributionId) -> ContributionId {
        self.put(who, Body::Retract { target, reason: "withdrawn".into() })
    }
    /// `who` writes a claim that supersedes `old`.
    fn supersede(&mut self, who: usize, old: ContributionId) -> ContributionId {
        let new = self.claim(who, "a replacement", &["note"]);
        self.relate(who, new, RelationKind::Supersedes, old);
        new
    }
    /// A finding of the reviewer's against `target`.
    fn finding(&mut self, target: ContributionId) -> ContributionId {
        let f = self.claim(REVIEWER, "a finding", &["finding"]);
        self.relate(REVIEWER, f, RelationKind::Contradicts, target);
        f
    }
    /// A pr claim of the builder's, untyped, with the manager's and security's passes.
    fn pr(&mut self, n: u64, sha: &str) -> ContributionId {
        let id = self.claim(BUILDER, &format!("PR #{n} feat-{n} @ {sha}: a change\nWeave proposal {}", w()), &["pr"]);
        self.pass(MANAGER, id);
        self.pass(SECURITY, id);
        id
    }
}

fn sha(c: char) -> String {
    c.to_string().repeat(40)
}

fn w() -> String {
    "e".repeat(64)
}

const POLICY: &[&str] = &["--validator", "manager", "--validator", "security", "--min-passes", "2"];

fn run(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_bracken"))
        .arg("gate")
        .args(args)
        .env("BRACKEN_DIR", dir)
        .env_remove("BRACKEN_AGENT")
        .env_remove("BRACKEN_FULL_CHECK")
        .output()
        .expect("bracken runs")
}

/// The gate's JSON, and whether it exited 0, which must agree with its "ok".
fn gate(dir: &Path, args: &[&str]) -> (bool, Value) {
    let mut all = args.to_vec();
    all.push("--json");
    let out = run(dir, &all);
    let v: Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!("{e}: {} {}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
    });
    assert_eq!(v["ok"], out.status.success(), "{v}");
    assert_eq!(v["full_check"], true);
    (out.status.success(), v)
}

/// The row of check `name` (for the claim itself, or batch member `member`): whether it passed, its detail.
fn row(v: &Value, name: &str, member: Option<u64>) -> (bool, String) {
    let rows = v["checks"].as_array().expect("checks");
    let r = rows
        .iter()
        .find(|r| r["name"] == name && r["member"].as_u64() == member)
        .unwrap_or_else(|| panic!("no {name} row in {v}"));
    (r["ok"].as_bool().expect("ok"), r["detail"].as_str().expect("detail").to_owned())
}

fn notes(v: &Value) -> String {
    v["notes"]
        .as_array()
        .expect("notes")
        .iter()
        .map(|n| n["detail"].as_str().expect("detail"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn hex(id: &ContributionId) -> String {
    id.to_hex()
}

#[test]
fn a_current_accepted_pr_claim_passes_and_its_fields_are_in_the_json() {
    let tmp = tempfile::tempdir().expect("tmp");
    let mut g = Ground::new(tmp.path());
    let pr = g.pr(7, &sha('a'));
    let mut args = vec![hex(&pr), "--pr".into(), "7".into()];
    args.extend(POLICY.iter().map(|s| (*s).to_owned()));
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let (ok, v) = gate(&g.dir, &args);
    assert!(ok, "{v}");
    assert_eq!(v["claim"], hex(&pr));
    assert_eq!(v["pr"]["pr"], "7");
    assert_eq!(v["pr"]["branch"], "feat-7");
    assert_eq!(v["pr"]["sha"], sha('a'));
    assert_eq!(v["pr"]["weave_proposal"], w());
    assert_eq!(v["findings"], serde_json::json!([]));
    assert!(row(&v, "claim", None).1.contains("is the current pr claim for #7: feat-7 @"));
    assert!(
        row(&v, "gate", None).1.starts_with("accepted under --validator manager --validator security --min-passes 2")
    );
    assert!(row(&v, "findings", None).0);
    let names: Vec<&str> =
        v["checks"].as_array().expect("rows").iter().map(|r| r["name"].as_str().expect("a name")).collect();
    assert_eq!(names, ["claim", "gate", "findings"], "only what was asked for");

    // The text form: one row per check, and exit 0.
    let out = run(&g.dir, &args);
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).expect("utf-8");
    assert!(text.starts_with("full check: "), "{text}");
    assert!(text.contains("\nok    claim        "), "{text}");
    assert!(text.contains("\nok    gate         accepted"), "{text}");
    assert!(text.ends_with("gate: every check passed\n"), "{text}");

    // Without --pr, any current claim; without --min-passes, no policy row.
    let (ok, v) = gate(&g.dir, &[&hex(&pr)]);
    assert!(ok && v["pr"].is_null(), "{v}");
    assert_eq!(v["checks"].as_array().expect("rows").len(), 2);
}

#[test]
fn the_policy_row_fails_short_of_its_passes() {
    let tmp = tempfile::tempdir().expect("tmp");
    let mut g = Ground::new(tmp.path());
    let pr = g.claim(BUILDER, &format!("PR #3 b @ {}: x", sha('c')), &["pr"]);
    g.pass(MANAGER, pr);
    g.pass(BUILDER, pr);
    let mut args = vec![hex(&pr)];
    args.extend(POLICY.iter().map(|s| (*s).to_owned()));
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let (ok, v) = gate(&g.dir, &args);
    assert!(!ok);
    let (pass, detail) = row(&v, "gate", None);
    assert!(
        !pass && detail.ends_with("under --validator manager --validator security --min-passes 2, not accepted"),
        "{detail}"
    );
    let out = run(&g.dir, &args);
    let text = String::from_utf8(out.stdout).expect("utf-8");
    assert!(text.contains("\nFAIL  gate         ") && text.ends_with("gate: a check failed\n"), "{text}");
    // A manager fail blocks it even with enough passes.
    g.pass(SECURITY, pr);
    assert!(gate(&g.dir, &args).0);
    g.evidence(MANAGER, pr, false);
    assert!(!gate(&g.dir, &args).0);
}

#[test]
fn typed_and_untyped_pr_claims_are_read_as_scripts_merge_reads_them() {
    let tmp = tempfile::tempdir().expect("tmp");
    let mut g = Ground::new(tmp.path());
    let s = sha('b');
    let typed = g.claim(
        BUILDER,
        &format!("PR #9 typed @ {s}: x Weave proposal {}", w()),
        &["type:pr", "pr", "pr:9", "branch:typed", &format!("sha:{s}"), &format!("weave:{}", w())],
    );
    let (ok, v) = gate(&g.dir, &[&hex(&typed), "--pr", "9"]);
    assert!(ok, "{v}");
    assert_eq!((v["pr"]["branch"].as_str(), v["pr"]["weave_proposal"].as_str()), (Some("typed"), Some(w().as_str())));

    let cases: Vec<(ContributionId, &str, &str)> = vec![
        // Its typed sha disagrees with its statement.
        (
            g.claim(
                BUILDER,
                &format!("PR #9 typed @ {s}: x"),
                &["type:pr", "pr", "pr:9", "branch:typed", &format!("sha:{}", sha('d'))],
            ),
            "9",
            "typed fields don't conform",
        ),
        (g.claim(BUILDER, &format!("PR #9 t @ {s}: x"), &["type:bracken.pr", "pr"]), "9", "typed bracken.pr, not pr"),
        (g.claim(BUILDER, &format!("PR #9 t @ {s}: x"), &["pr"]), "10", "is for PR #9, not #10"),
        (g.claim(BUILDER, &format!("PR #9 t @ {s}: x"), &["note"]), "9", "isn't tagged pr"),
        (g.claim(BUILDER, &format!("PR #9 t @ {}: x", "a".repeat(39)), &["pr"]), "9", "isn't 'PR #<n>"),
        (g.claim(BUILDER, &format!("PR #09 t @ {s}: x"), &["pr"]), "9", "is for PR #09, not #9"),
    ];
    for (id, n, why) in cases {
        let (ok, v) = gate(&g.dir, &[&hex(&id), "--pr", n]);
        let (pass, detail) = row(&v, "claim", None);
        assert!(!ok && !pass && detail.contains(why), "{why}: {detail}");
    }
}

#[test]
fn only_the_author_manager_or_owner_supersede_and_others_are_named_as_ignored() {
    let tmp = tempfile::tempdir().expect("tmp");
    let mut g = Ground::new(tmp.path());
    let check = |g: &Ground, id: &ContributionId| gate(&g.dir, &[&hex(id), "--pr", "1"]);

    let pr = g.pr(1, &sha('a'));
    let by_other = g.supersede(OTHER, pr);
    let (ok, v) = check(&g, &pr);
    assert!(ok, "another writer's supersede doesn't count: {v}");
    let n = notes(&v);
    assert!(
        n.contains(&format!(
            "pr claim {} is superseded by {} by other: ignored",
            &hex(&pr)[..12],
            &hex(&by_other)[..12]
        )),
        "{n}"
    );
    g.supersede(REVIEWER, pr);
    assert!(check(&g, &pr).0, "nor a reviewer's");

    for who in [BUILDER, MANAGER, OWNER] {
        let pr = g.pr(1, &sha('a'));
        assert!(check(&g, &pr).0);
        g.supersede(who, pr);
        let (ok, v) = check(&g, &pr);
        assert!(!ok && row(&v, "claim", None).1.contains("isn't current"), "superseded by {who}: {v}");
    }
    let pr = g.pr(1, &sha('a'));
    g.retract(BUILDER, pr);
    assert!(!check(&g, &pr).0, "retracted");

    // --triage-by and --owner name who counts.
    let pr = g.pr(1, &sha('a'));
    g.supersede(OTHER, pr);
    assert!(check(&g, &pr).0);
    assert!(!gate(&g.dir, &[&hex(&pr), "--owner", "other"]).0);
    assert!(!gate(&g.dir, &[&hex(&pr), "--triage-by", "other"]).0);
}

#[test]
fn findings_must_be_triaged_and_confirmed_ones_deferred_by_the_triager() {
    let tmp = tempfile::tempdir().expect("tmp");
    let mut g = Ground::new(tmp.path());
    let pr = g.pr(2, &sha('a'));
    let check = |g: &Ground| gate(&g.dir, &[&hex(&pr)]);
    let f = g.finding(pr);
    let (ok, v) = check(&g);
    let (_, detail) = row(&v, "findings", None);
    assert!(!ok && detail.starts_with(&format!("untriaged (no manager evidence): {}", &hex(&f)[..12])), "{detail}");
    assert_eq!(v["findings"][0]["triage"], "untriaged");

    // The builder's triage doesn't count; the manager's pass confirms it, which blocks until deferred.
    g.evidence(BUILDER, f, false);
    assert!(!check(&g).0);
    g.pass(MANAGER, f);
    let (ok, v) = check(&g);
    assert!(!ok && row(&v, "findings", None).1.contains("confirmed but not deferred"), "{v}");
    // A deferral by the builder doesn't count.
    let t = g.claim(BUILDER, "later", &["task", "deferred"]);
    g.relate(BUILDER, t, RelationKind::DependsOn, f);
    assert!(!check(&g).0);
    // Nor a manager task that isn't tagged deferred.
    let t = g.claim(MANAGER, "later", &["task"]);
    g.relate(MANAGER, t, RelationKind::DependsOn, f);
    assert!(!check(&g).0);
    let t = g.claim(MANAGER, "later", &["task", "deferred"]);
    g.relate(MANAGER, t, RelationKind::DependsOn, f);
    let (ok, v) = check(&g);
    assert!(ok, "{v}");
    assert!(row(&v, "findings", None).1.ends_with(&format!("{}->{}", &hex(&f)[..12], &hex(&t)[..12])), "{v}");
    assert_eq!(v["findings"][0]["task"], hex(&t));
    // Retracting the deferral blocks again; a rejected finding doesn't block.
    g.retract(MANAGER, t);
    assert!(!check(&g).0);
    let f2 = g.finding(pr);
    g.evidence(MANAGER, f2, false);
    g.retract(REVIEWER, f);
    let (ok, v) = check(&g);
    assert!(ok && row(&v, "findings", None).1.starts_with("1 against the claim"), "{v}");
    // Who triages is --triage-by.
    assert!(!gate(&g.dir, &[&hex(&pr), "--triage-by", "builder"]).0);
}

#[test]
fn the_owner_review_names_the_claim_and_sha_on_its_first_line() {
    let tmp = tempfile::tempdir().expect("tmp");
    let mut g = Ground::new(tmp.path());
    let s = sha('a');
    let pr = g.pr(4, &s);
    let id = hex(&pr);
    let args = [id.as_str(), "--pr", "4", "--require-owner-review"];
    let out = run(&g.dir, &[id.as_str(), "--require-owner-review"]);
    assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("needs --pr or --batch"));

    let (ok, v) = gate(&g.dir, &args);
    assert!(!ok && row(&v, "owner-review", None).1.starts_with("no current owner-review claim by manager"), "{v}");
    g.claim(BUILDER, &format!("Owner review of {id} @ {s}"), &["owner-review"]);
    assert!(!gate(&g.dir, &args).0, "the builder's doesn't count");
    g.claim(MANAGER, &format!("Owner review of {id}\nat {s}"), &["owner-review"]);
    assert!(!gate(&g.dir, &args).0, "the sha isn't on the first line");
    g.claim(MANAGER, &format!("Owner review of {id} @ {s}0"), &["owner-review"]);
    assert!(!gate(&g.dir, &args).0, "a longer hex string isn't the sha");
    g.claim(MANAGER, &format!("Owner review of {id} @ {s}"), &["note"]);
    assert!(!gate(&g.dir, &args).0, "not tagged owner-review");
    let review = g.claim(MANAGER, &format!("Owner review of {id} @ {s}: approved"), &["owner-review"]);
    let (ok, v) = gate(&g.dir, &args);
    assert!(ok, "{v}");
    assert!(row(&v, "owner-review", None).1.starts_with(&format!("owner-review {}", &hex(&review)[..12])));
    g.supersede(OTHER, review);
    let (ok, v) = gate(&g.dir, &args);
    assert!(ok && notes(&v).contains("owner-review"), "{v}");
    g.supersede(MANAGER, review);
    assert!(!gate(&g.dir, &args).0);
}

#[test]
fn only_the_owners_own_undelegated_approval_supporting_the_claim_counts() {
    let tmp = tempfile::tempdir().expect("tmp");
    let mut g = Ground::new(tmp.path());
    let pr = g.pr(5, &sha('a'));
    let id = hex(&pr);
    let args = [id.as_str(), "--require-owner-approval"];
    let naming = [id.as_str(), "--require-owner-approval", "--approval-names-claim"];
    assert!(!gate(&g.dir, &args).0);

    // The manager's quote, a delegated approval, the owner's approval supported by the manager, and one of
    // another claim: none counts.
    let quote = g.claim(MANAGER, &format!("Approval of {id}: go"), &["approval"]);
    g.relate(MANAGER, quote, RelationKind::Supports, pr);
    let delegated = g.claim(OWNER, &format!("Approval of {id}: go"), &["approval", "delegated"]);
    g.relate(OWNER, delegated, RelationKind::Supports, pr);
    let a = g.claim(OWNER, &format!("Approval of {id}: go"), &["approval"]);
    g.relate(MANAGER, a, RelationKind::Supports, pr);
    let task = g.claim(MANAGER, "a task", &["task"]);
    let of_task = g.claim(OWNER, &format!("Approval of {}: go", hex(&task)), &["approval"]);
    g.relate(OWNER, of_task, RelationKind::Supports, task);
    let not_tagged = g.claim(OWNER, &format!("Approval of {id}: go"), &["note"]);
    g.relate(OWNER, not_tagged, RelationKind::Supports, pr);
    let (ok, v) = gate(&g.dir, &args);
    assert!(!ok && row(&v, "owner", None).1.starts_with("no current approval owner wrote"), "{v}");

    // The owner's own, without naming the claim: enough for --require-owner-approval, not with naming.
    let plain = g.claim(OWNER, "go ahead", &["approval"]);
    g.relate(OWNER, plain, RelationKind::Supports, pr);
    let (ok, v) = gate(&g.dir, &args);
    assert!(ok && row(&v, "owner", None).1.contains(&hex(&plain)[..12]), "{v}");
    assert!(!gate(&g.dir, &naming).0);
    let named = g.claim(OWNER, &format!("Approval of {id}: go"), &["approval"]);
    g.relate(OWNER, named, RelationKind::Supports, pr);
    let (ok, v) = gate(&g.dir, &naming);
    assert!(ok && row(&v, "owner", None).1.contains(&hex(&named)[..12]), "{v}");
    // Superseded by the owner, it stops counting; by anyone else, it is named and ignored.
    g.supersede(OTHER, named);
    let (ok, v) = gate(&g.dir, &naming);
    assert!(ok && notes(&v).contains("the owner's approval"), "{v}");
    g.supersede(OWNER, named);
    assert!(!gate(&g.dir, &naming).0);
    g.retract(OWNER, plain);
    assert!(!gate(&g.dir, &args).0);
}

fn experiment(g: &mut Ground, expires: Option<&str>) -> ContributionId {
    let mut text = "Experiment: try it\nrule: do the thing".to_owned();
    if let Some(e) = expires {
        text.push_str(&format!("\nexpires: {e}"));
    }
    g.claim(MANAGER, &text, &["experiment"])
}

fn agents_md(dir: &Path, text: &str) -> PathBuf {
    let path = dir.join("AGENTS.md");
    std::fs::write(&path, text).expect("written");
    path
}

#[test]
fn cited_experiments_must_be_current_and_unexpired_or_kept() {
    let tmp = tempfile::tempdir().expect("tmp");
    let gdir = tmp.path().join("g");
    let mut g = Ground::new(&gdir);
    let pr = g.claim(BUILDER, "x", &["note"]);
    let active = experiment(&mut g, Some("2099-01-01"));
    let expired = experiment(&mut g, Some("2020-01-01"));
    let check = |text: &str| {
        let file = agents_md(tmp.path(), text);
        gate(&gdir, &[&hex(&pr), "--check-experiments-in", file.to_str().expect("utf-8")])
    };
    let short = |id: &ContributionId| hex(id)[..12].to_owned();

    // An active one, cited in upper case, inside punctuation: current. The expired one, cited nowhere, is a note.
    let (ok, v) = check(&format!("Running: `{}` (until then)\n", short(&active).to_uppercase()));
    assert!(ok, "{v}");
    assert!(row(&v, "experiments", None).1.ends_with(&format!("cites only current experiments: {}", short(&active))));
    assert!(
        notes(&v).contains(&format!(
            "have lapsed unless a manager decision citing the metrics supports them: {} (ended",
            short(&expired)
        )),
        "{v}"
    );
    assert_eq!(v["experiments"]["cited"][0], hex(&active));
    // No experiments cited is fine; an unreadable file isn't.
    assert!(check("nothing here 0123456789abcdef0 (not an id)").0);
    let (ok, v) = gate(&gdir, &[&hex(&pr), "--check-experiments-in", "/nonexistent/AGENTS.md"]);
    assert!(!ok && row(&v, "experiments", None).1.contains("couldn't read"), "{v}");

    // Expired and cited: lapsed, unless a current manager decision supports it.
    let (ok, v) = check(&format!("- {} rules\n", short(&expired)));
    assert!(!ok && row(&v, "experiments", None).1.contains(&format!("{} lapsed (ended 20", short(&expired))), "{v}");
    let d = g.claim(BUILDER, "keep it", &["decision"]);
    g.relate(BUILDER, d, RelationKind::Supports, expired);
    assert!(!check(&format!("- {}\n", short(&expired))).0, "the builder's decision doesn't keep it");
    let d = g.claim(MANAGER, "keep it", &["decision"]);
    let support = g.relate(MANAGER, d, RelationKind::Supports, expired);
    let (ok, v) = check(&format!("- {}\n", short(&expired)));
    assert!(ok && !notes(&v).contains("lapsed"), "{v}");
    g.retract(MANAGER, support);
    assert!(!check(&format!("- {}\n", short(&expired))).0);

    // Malformed, retracted, superseded, unknown on a Running line, and not an experiment.
    let malformed = experiment(&mut g, Some("2026-02-30"));
    let (ok, v) = check(&format!("{}\n", short(&malformed)));
    assert!(
        !ok && row(&v, "experiments", None).1.contains("is malformed (its expires date 2026-02-30 isn't a real date)"),
        "{v}"
    );
    assert!(notes(&v).contains("malformed, so when they end can't be read"), "{v}");
    let retracted = experiment(&mut g, None);
    g.retract(MANAGER, retracted);
    assert!(row(&check(&short(&retracted)).1, "experiments", None).1.contains("is retracted"));
    let old = experiment(&mut g, None);
    let new = experiment(&mut g, None);
    g.relate(MANAGER, new, RelationKind::Supersedes, old);
    let (_, v) = check(&short(&old));
    assert!(row(&v, "experiments", None).1.contains(&format!("is superseded by {}", short(&new))), "{v}");
    let (ok, v) = check("Running: 0123abcd0123 (gone)\n");
    assert!(!ok && row(&v, "experiments", None).1.contains("0123abcd0123 doesn't name one contribution"), "{v}");
    let (ok, v) = check(&format!("* Running: {}\n", short(&pr)));
    assert!(!ok && row(&v, "experiments", None).1.contains("isn't an experiment"), "{v}");
    // An id that isn't an experiment's, off a Running line, isn't a citation.
    assert!(check(&format!("see {}\n", short(&pr))).0);
}

#[test]
fn an_experiment_ends_on_its_expires_or_after_fourteen_days_and_never_past_twenty_eight() {
    let tmp = tempfile::tempdir().expect("tmp");
    let gdir = tmp.path().join("g");
    let mut g = Ground::new(&gdir);
    let pr = g.claim(BUILDER, "x", &["note"]);
    let none = experiment(&mut g, None);
    let far = experiment(&mut g, Some("2099-01-01"));
    let typed = g.claim(
        MANAGER,
        "Experiment\nrule: r\nexpires: 2099-01-01",
        &["type:experiment", "experiment", "metric:m", "baseline:1", "target:2", "expires:2099-01-01"],
    );
    let file = agents_md(
        tmp.path(),
        &[none, far, typed].iter().map(|i| hex(i)[..12].to_owned()).collect::<Vec<_>>().join(" "),
    );
    let at = |today: &str| {
        gate(&gdir, &[&hex(&pr), "--check-experiments-in", file.to_str().expect("utf-8"), "--today", today])
    };
    let now = std::time::SystemTime::now();
    let day = |secs: u64| {
        humantime::format_rfc3339_seconds(now + std::time::Duration::from_secs(secs)).to_string()[..10].to_owned()
    };
    assert!(at(&day(0)).0);
    assert!(at(&day(10 * 86_400)).0);
    let (ok, v) = at(&day(20 * 86_400));
    let (_, detail) = row(&v, "experiments", None);
    assert!(
        !ok && detail.contains(&format!("{} lapsed", &hex(&none)[..12])) && !detail.contains(&hex(&far)[..12]),
        "{detail}"
    );
    let (ok, v) = at(&day(40 * 86_400));
    let (_, detail) = row(&v, "experiments", None);
    for id in [none, far, typed] {
        assert!(!ok && detail.contains(&format!("{} lapsed", &hex(&id)[..12])), "{detail}");
    }
    assert!(!run(&gdir, &[&hex(&pr), "--today", "2026-13-01"]).status.success());
}

/// A timestamp is its author's claim (finding `1f8a1ccb6f14`): an experiment stamped in the year 10000, or at
/// the largest time a contribution can hold, is malformed, never a panic, and blocks only where it's cited.
#[test]
fn an_experiment_stamped_past_the_year_9999_is_malformed_not_a_crash() {
    let tmp = tempfile::tempdir().expect("tmp");
    let gdir = tmp.path().join("g");
    let mut g = Ground::new(&gdir);
    let pr = g.claim(BUILDER, "x", &["note"]);
    let active = experiment(&mut g, Some("2099-01-01"));
    let mut far = Vec::new();
    for ts in [253_402_300_800_000, u64::MAX] {
        let heads: Vec<ContributionId> = g.store.graph().heads().collect();
        let body = Body::Claim { statement: "Experiment: x\nrule: r".into(), tags: vec!["experiment".into()] };
        let c = Contribution::create(g.store.info().ground, &g.ids[OTHER], heads, ts, body);
        far.push(c.id());
        assert!(g.store.add(c).expect("added"), "a new contribution");
    }
    let file = agents_md(tmp.path(), &format!("Running: {}\n", &hex(&active)[..12]));
    let out = run(&gdir, &[&hex(&pr), "--check-experiments-in", file.to_str().expect("utf-8")]);
    assert!(out.status.success(), "{} {}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let (ok, v) = gate(&gdir, &[&hex(&pr), "--check-experiments-in", file.to_str().expect("utf-8")]);
    assert!(ok, "{v}");
    for id in &far {
        assert!(notes(&v).contains(&format!("{} (it ends after the year 9999", &hex(id)[..12])), "{v}");
    }
    let cited: Vec<String> = far.iter().map(|id| hex(id)[..12].to_owned()).collect();
    let file = agents_md(tmp.path(), &cited.join(" "));
    let (ok, v) = gate(&gdir, &[&hex(&pr), "--check-experiments-in", file.to_str().expect("utf-8")]);
    let (_, detail) = row(&v, "experiments", None);
    assert!(!ok && detail.matches("is malformed (it ends after the year 9999").count() == 2, "{detail}");
}

fn batch_statement(main: &str, tree: &str, members: &[(u64, &ContributionId, &str)]) -> String {
    let items: Vec<String> =
        members.iter().enumerate().map(|(k, (n, c, s))| format!("{} PR #{n} {} @ {s}", k + 1, hex(c))).collect();
    format!("Batch of {} on main {main} tree {tree}, tested in this order: {}", members.len(), items.join("; "))
}

#[test]
fn a_batch_is_read_and_every_member_checked() {
    let tmp = tempfile::tempdir().expect("tmp");
    let mut g = Ground::new(tmp.path());
    let (sa, sb) = (sha('a'), sha('b'));
    let (main, tree) = (sha('0'), "f".repeat(64));
    let one = g.pr(11, &sa);
    let two = g.pr(12, &sb);
    let text = batch_statement(&main, &tree, &[(11, &one, &sa), (12, &two, &sb)]);
    let batch = g.claim(MANAGER, &text, &["batch"]);
    let mut args = vec!["--batch".to_owned(), hex(&batch)[..12].to_owned()];
    args.extend(POLICY.iter().map(|s| (*s).to_owned()));
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let (ok, v) = gate(&g.dir, &args);
    assert!(ok, "{v}");
    assert_eq!(v["batch"]["id"], hex(&batch));
    assert_eq!(v["batch"]["main"], main);
    assert_eq!(v["batch"]["tree"], tree);
    let members = v["batch"]["members"].as_array().expect("members");
    assert_eq!(members.len(), 2);
    assert_eq!((members[0]["place"].as_u64(), members[0]["pr"].as_u64()), (Some(1), Some(11)));
    assert_eq!(
        (members[1]["claim"].as_str(), members[1]["sha"].as_str()),
        (Some(hex(&two).as_str()), Some(sb.as_str()))
    );
    assert_eq!(members[1]["branch"], "feat-12");
    for m in [1, 2] {
        for name in ["claim", "gate", "findings"] {
            assert!(row(&v, name, Some(m)).0, "member {m} {name}");
        }
    }
    let text_out = String::from_utf8(run(&g.dir, &args).stdout).expect("utf-8");
    assert!(text_out.contains("== member 1: PR #11 (") && text_out.contains("== member 2: PR #12 ("), "{text_out}");

    // A member's untriaged finding fails that member only, and the gate.
    let f = g.finding(two);
    let (ok, v) = gate(&g.dir, &args);
    assert!(!ok && row(&v, "findings", Some(1)).0 && !row(&v, "findings", Some(2)).0, "{v}");
    assert_eq!(v["batch"]["members"][1]["ok"], false);
    g.evidence(MANAGER, f, false);
    assert!(gate(&g.dir, &args).0);

    // A member whose sha isn't the batch's, the builder's batch, a malformed one, a superseded one.
    let wrong = batch_statement(&main, &tree, &[(11, &one, &sb)]);
    let wrong = g.claim(MANAGER, &wrong, &["batch"]);
    let (ok, v) = gate(&g.dir, &["--batch", &hex(&wrong)]);
    assert!(!ok && row(&v, "claim", Some(1)).1.contains("the batch lists"), "{v}");
    let wrong_pr = batch_statement(&main, &tree, &[(13, &one, &sa)]);
    let wrong_pr = g.claim(MANAGER, &wrong_pr, &["batch"]);
    assert!(!gate(&g.dir, &["--batch", &hex(&wrong_pr)]).0);
    let builders = g.claim(BUILDER, &text, &["batch"]);
    let (ok, v) = gate(&g.dir, &["--batch", &hex(&builders)]);
    assert!(!ok && row(&v, "batch", None).1.contains("isn't a current manager claim tagged batch"), "{v}");
    assert!(v["batch"].is_null());
    for bad in [
        text.replace("Batch of 2", "Batch of 3"),
        text.replace("; 2 PR", "; 3 PR"),
        text.replace(" tested in this order", " tested in order"),
        text.replace(&main, "0"),
    ] {
        let b = g.claim(MANAGER, &bad, &["batch"]);
        let (ok, v) = gate(&g.dir, &["--batch", &hex(&b)]);
        assert!(!ok && !row(&v, "batch", None).0, "{bad}");
    }
    g.supersede(OTHER, batch);
    let (ok, v) = gate(&g.dir, &args);
    assert!(ok && notes(&v).contains("batch claim"), "{v}");
    g.supersede(MANAGER, batch);
    let (ok, v) = gate(&g.dir, &args);
    assert!(!ok && row(&v, "batch", None).1.contains("is superseded"), "{v}");
    assert!(!run(&g.dir, &["--batch", &hex(&batch), "--pr", "11"]).status.success(), "--pr is the members'");
}

#[test]
fn text_from_the_ground_is_escaped() {
    let tmp = tempfile::tempdir().expect("tmp");
    let mut g = Ground::new(tmp.path());
    let pr = g.claim(BUILDER, &format!("PR #6 evil\u{1b}[2K\rforged @ {}: x", sha('a')), &["pr"]);
    let out = run(&g.dir, &[&hex(&pr), "--pr", "6"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = String::from_utf8(out.stdout).expect("utf-8");
    assert!(!text.contains('\u{1b}') && !text.contains('\r'), "{text:?}");
    assert!(text.contains("evil\\u{1b}[2K\\u{d}forged"), "{text}");
}

fn cache_state(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir.join("cache")) {
        for e in entries.flatten() {
            out.push((e.path(), std::fs::read(e.path()).unwrap_or_default()));
        }
    }
    out.sort();
    out
}

fn bracken(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_bracken"))
        .args(args)
        .env("BRACKEN_DIR", dir)
        .env_remove("BRACKEN_AGENT")
        .env_remove("BRACKEN_FULL_CHECK")
        .output()
        .expect("bracken runs")
}

/// An object overwritten after the snapshot cached it fools a cached read, which never reads it again; the
/// gate reads every object, so it refuses the replica.
#[test]
fn an_object_overwritten_under_the_snapshot_makes_the_gate_refuse() {
    let tmp = tempfile::tempdir().expect("tmp");
    let mut g = Ground::new(tmp.path());
    let pr = g.pr(8, &sha('a'));
    let f = g.finding(pr);
    assert!(bracken(&g.dir, &["log", "--json"]).status.success(), "writes the snapshot");
    assert!(g.dir.join("cache").join("snapshot").is_file(), "the snapshot exists");
    assert!(!gate(&g.dir, &[&hex(&pr)]).0, "the finding blocks");

    // The finding's object is replaced with the bytes of the pr claim's: a cached read still sees the finding.
    let path = |id: &ContributionId| {
        let h = hex(id);
        g.dir.join("objects").join(&h[..2]).join(&h[2..])
    };
    std::fs::write(path(&f), std::fs::read(path(&pr)).expect("readable")).expect("overwritten");
    let cached = bracken(&g.dir, &["show", &hex(&f), "--json"]);
    assert!(cached.status.success(), "a cached read trusts the snapshot: {}", String::from_utf8_lossy(&cached.stderr));
    let out = run(&g.dir, &[&hex(&pr)]);
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("the full check of"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.stdout.is_empty(), "no verdict on a replica that fails its check");
}

/// A doctored index (its `--current` hidden set and its references emptied) makes a served read show a
/// retracted pr claim as current; the gate never reads the index or the snapshot, nor writes the cache.
#[test]
fn a_doctored_index_or_snapshot_cant_change_the_gates_answer() {
    let tmp = tempfile::tempdir().expect("tmp");
    let mut g = Ground::new(tmp.path());
    let pr = g.pr(9, &sha('a'));
    g.retract(BUILDER, pr);
    let (ok, v) = gate(&g.dir, &[&hex(&pr), "--pr", "9"]);
    assert!(!ok && row(&v, "claim", None).1.contains("isn't current"), "{v}");
    // Reads build the index and the snapshot.
    for _ in 0..2 {
        assert!(bracken(&g.dir, &["log", "--tag", "pr", "--current", "--json"]).status.success());
    }
    let index = std::fs::read_dir(g.dir.join("cache"))
        .expect("a cache")
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("index-v") && n.ends_with(".sqlite"))
        })
        .max()
        .expect("an index");
    let conn = rusqlite::Connection::open(&index).expect("opens");
    // Rows deleted whole leave no checksum to fail: the index stays "fresh".
    conn.execute_batch("DELETE FROM hidden; DELETE FROM ref;").expect("doctored");
    drop(conn);
    // A served read is fooled: the retracted pr claim is current, and not retracted.
    let served = bracken(&g.dir, &["log", "--tag", "pr", "--current", "--json"]);
    assert!(served.status.success());
    let served: Value = serde_json::from_slice(&served.stdout).expect("json");
    let shown = served.as_array().expect("a list").iter().find(|c| c["id"] == hex(&pr));
    assert_eq!(shown.map(|c| c["retracted"].clone()), Some(Value::Bool(false)), "the doctored index answers: {served}");
    // And a garbage snapshot beside it.
    std::fs::write(g.dir.join("cache").join("snapshot"), b"BKSNAP3 forged").expect("written");
    let before = cache_state(&g.dir);
    let (ok2, v2) = gate(&g.dir, &[&hex(&pr), "--pr", "9"]);
    assert_eq!((ok2, row(&v2, "claim", None)), (ok, row(&v, "claim", None)));
    assert_eq!(cache_state(&g.dir), before, "the gate neither reads nor rewrites the cache");
    // BRACKEN_FULL_CHECK makes no difference to it.
    let full = Command::new(env!("CARGO_BIN_EXE_bracken"))
        .args(["gate", &hex(&pr), "--pr", "9", "--json"])
        .env("BRACKEN_DIR", &g.dir)
        .env("BRACKEN_FULL_CHECK", "1")
        .output()
        .expect("runs");
    assert_eq!(full.stdout, run(&g.dir, &[&hex(&pr), "--pr", "9", "--json"]).stdout);
}

#[test]
fn the_gate_creates_no_cache() {
    let tmp = tempfile::tempdir().expect("tmp");
    let mut g = Ground::new(tmp.path());
    let pr = g.pr(1, &sha('a'));
    let before = cache_state(&g.dir);
    assert!(gate(&g.dir, &[&hex(&pr), "--pr", "1"]).0);
    assert_eq!(cache_state(&g.dir), before);
    assert!(!g.dir.join("cache").join("snapshot").exists(), "no snapshot written");
}
