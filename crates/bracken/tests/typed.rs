//! Typed conventions (task `8c9ad9bd4518`): `type:`, `key:value` and `ref:` tags, checked at write by
//! `bracken claim`, with references made parents, and reported, never refused, on read.

mod common;

use std::path::Path;
use std::process::{Command, Output};

use manyroot::{Body, Store};
use serde_json::Value;

const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

fn run(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_bracken"))
        .args(args)
        .current_dir(dir)
        .env_remove("BRACKEN_DIR")
        .env_remove("BRACKEN_AGENT")
        .output()
        .expect("bracken runs")
}

fn ok(dir: &Path, args: &[&str]) -> String {
    let out = run(dir, args);
    assert!(out.status.success(), "bracken {args:?} failed: {}", String::from_utf8_lossy(&out.stderr));
    common::bare_ids(String::from_utf8(out.stdout).expect("utf-8").trim().to_owned())
}

fn refused(dir: &Path, args: &[&str]) -> String {
    let out = run(dir, args);
    assert!(!out.status.success(), "bracken {args:?} unexpectedly succeeded");
    assert!(out.stdout.is_empty(), "a refused write printed {:?}", String::from_utf8_lossy(&out.stdout));
    String::from_utf8(out.stderr).expect("utf-8")
}

fn json(dir: &Path, args: &[&str]) -> Value {
    serde_json::from_str(&ok(dir, args)).expect("json")
}

fn ground() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().expect("tempdir");
    ok(tmp.path(), &["init"]);
    ok(tmp.path(), &["id", "new", "alice"]);
    tmp
}

fn count(dir: &Path) -> usize {
    json(dir, &["log", "--json"]).as_array().expect("a list").len()
}

#[test]
fn a_typed_write_records_its_tags_relations_and_references_as_parents_in_one_call() {
    let tmp = ground();
    let dir = tmp.path();
    let task = ok(dir, &["claim", "Do the thing", "--type", "task", "--attr", "agent=builder-x", "--as", "alice"]);
    // Something after the task, so the task is no longer a causal head: only the reference makes it a parent.
    let later = ok(dir, &["claim", "Unrelated", "--tag", "note", "--as", "alice"]);

    let statement = format!("PR #12 typed-x @ {SHA}: Typed things");
    let written = ok(
        dir,
        &[
            "claim",
            &statement,
            "--type",
            "pr",
            "--attr",
            "pr=12",
            "--attr",
            "branch=typed-x",
            "--attr",
            &format!("sha={SHA}"),
            "--ref",
            &format!("task={}", &task[..10]),
            "--implements",
            &task[..10],
            "--as",
            "alice",
        ],
    );
    let ids: Vec<&str> = written.lines().collect();
    assert_eq!(ids.len(), 2, "the claim and its implements relation: {written}");
    let pr = json(dir, &["show", ids[0], "--json"]);
    let tags: Vec<&str> = pr["body"]["tags"].as_array().unwrap().iter().map(|t| t.as_str().unwrap()).collect();
    let task_ref = format!("ref:task={task}");
    let sha_tag = format!("sha:{SHA}");
    assert_eq!(tags, ["type:pr", "pr", "pr:12", "branch:typed-x", sha_tag.as_str(), task_ref.as_str()]);
    let parents: Vec<&str> = pr["parents"].as_array().unwrap().iter().map(|p| p.as_str().unwrap()).collect();
    assert!(parents.contains(&task.as_str()) && parents.contains(&later.as_str()), "{parents:?}");
    assert_eq!(pr["typed"]["type"], "pr");
    assert_eq!(pr["typed"]["data"]["pr"], "12");
    assert_eq!(pr["typed"]["refs"][0]["role"], "task");
    assert_eq!(pr["typed"]["refs"][0]["id"], task.as_str());
    assert_eq!(pr["typed"]["problems"], serde_json::json!([]));
    let relation = json(dir, &["show", ids[1], "--json"]);
    assert_eq!(relation["body"]["kind"], "implements");
    assert_eq!(
        (relation["body"]["from"].as_str(), relation["body"]["to"].as_str()),
        (Some(ids[0]), Some(task.as_str()))
    );

    // Readers of plain tags find it, as they find untyped pr claims.
    let prs = json(dir, &["log", "--tag", "pr", "--json"]);
    assert_eq!(prs.as_array().unwrap().len(), 1);

    // A finding with its contradicts relation, in one call; the gate's findings check sees it.
    let finding = ok(
        dir,
        &[
            "claim",
            "src/x.rs:3 drops the error",
            "--type",
            "finding",
            "--attr",
            "severity=medium",
            "--attr",
            "label=confirmed",
            "--attr",
            "at=src/x.rs:3",
            "--contradicts",
            ids[0],
            "--as",
            "alice",
        ],
    );
    let finding = finding.lines().next().unwrap();
    let found = json(dir, &["findings", ids[0], "--triager", "alice", "--json"]);
    assert_eq!(found["findings"][0]["id"], finding);
}

#[test]
fn a_refused_write_writes_nothing_and_says_what_to_fix() {
    let tmp = ground();
    let dir = tmp.path();
    let target = ok(dir, &["claim", "Something", "--as", "alice"]);
    let before = count(dir);
    let cases: &[(&[&str], &str)] = &[
        (&["claim", "x", "--tag", "task,deferred"], "give each tag its own --tag"),
        (&["claim", "x", "--tag", "Finding"], "isn't a tag"),
        (&["claim", "x", "--tag", "two words"], "space"),
        (&["claim", "x", "--type", "fidning"], "there is no type fidning"),
        (&["claim", "x", "--type", "finding", "--attr", "severity=low", "--attr", "label=possible"], "--contradicts"),
        (
            &["claim", "x", "--type", "finding", "--attr", "severity=huge", "--contradicts", &target],
            "severity is one of",
        ),
        (&["claim", "x", "--type", "pr", "--attr", "pr=1"], "needs the key branch"),
        (
            &[
                "claim",
                "PR #2 b @ 0123456789abcdef0123456789abcdef01234567: t",
                "--type",
                "pr",
                "--attr",
                "pr=1",
                "--attr",
                "branch=b",
                "--attr",
                "sha=0123456789abcdef0123456789abcdef01234567",
            ],
            "PR #1 b @",
        ),
        (&["claim", "x", "--type", "decision", "--attr", "source=owner", "--attr", "date=2026-02-30"], "date"),
        (&["claim", "x", "--type", "task", "--tag", "deferred"], "--depends-on"),
        (&["claim", "x", "--attr", "severity=low", "--attr", "severity=high"], "given twice"),
        (&["claim", "x", "--type", "pr", "--tag", "type:finding"], "two types"),
        (&["claim", "x", "--attr", "noequals"], "KEY=VALUE"),
        (&["claim", "x", "--attr", "a:b=c"], "holds no ':'"),
        (&["claim", "x", "--ref", "task=ffff0000"], "--ref task=ffff0000"),
        (&["claim", "x", "--tag", "ref:task=abc"], "full 64-digit id"),
        (&["claim", "x", "--type", "note", "--contradicts", "ffff0000"], "--contradicts ffff0000"),
    ];
    for (args, why) in cases {
        let args: Vec<&str> = args.iter().copied().chain(["--as", "alice"]).collect();
        let err = refused(dir, &args);
        assert!(err.contains(why), "{args:?}: wanted {why:?} in {err}");
    }
    assert_eq!(count(dir), before, "a refused write wrote something");
}

/// A type given as `--tag type:<name>` carries its plain tag as `--type` does, so readers of plain tags
/// find it (finding 9ffe5c0c74ff).
#[test]
fn a_type_given_as_a_tag_carries_its_plain_tag() {
    let tmp = ground();
    let dir = tmp.path();
    let pr = format!("PR #3 b @ {SHA}: t");
    let sha = format!("sha:{SHA}");
    let cases: &[(&str, &[&str], &str)] = &[
        (&pr, &["type:pr", "pr:3", "branch:b", &sha], "pr"),
        ("A task", &["type:task"], "task"),
        ("rule: r", &["type:experiment", "metric:m", "baseline:1", "target:2", "expires:2026-12-01"], "experiment"),
        ("Metrics", &["type:metric", "week:2026-11-16"], "metrics"),
    ];
    for (statement, tags, plain) in cases {
        let mut args = vec!["claim", statement];
        for t in *tags {
            args.extend(["--tag", t]);
        }
        args.extend(["--as", "alice"]);
        let id = ok(dir, &args);
        let found = json(dir, &["log", "--tag", plain, "--json"]);
        assert!(found.as_array().unwrap().iter().any(|c| c["id"] == id.as_str()), "{plain}: {found}");
        assert_eq!(json(dir, &["show", &id, "--json"])["typed"]["problems"], serde_json::json!([]), "{plain}");
    }
}

/// Reading typed tags stays linear in a claim's tag count: tags come from anyone, and every `--json` read
/// reads them (findings ddd0f2e67b5d, 2f7ae1d99d44). Quadratic, 200k tags took minutes.
#[test]
fn a_claim_with_a_great_many_tags_reads_in_bounded_time() {
    let tmp = ground();
    let dir = tmp.path();
    let mut store = Store::open(&dir.join(".bracken")).expect("store");
    let alice = store.identity("alice").expect("alice");
    let mut tags: Vec<String> = (0..200_000).map(|n| format!("t{n}")).collect();
    tags.extend((0..1000).map(|n| format!("Bad{n}")));
    tags.push("type:pr".into());
    let id = store.contribute(&alice, Body::Claim { statement: "x".into(), tags }).expect("valid").to_hex();
    drop(store);
    let start = std::time::Instant::now();
    let c = json(dir, &["show", &id, "--json"]);
    ok(dir, &["log", "--json"]);
    let took = start.elapsed();
    assert!(took < std::time::Duration::from_secs(60), "two reads took {took:?}");
    let problems = c["typed"]["problems"].as_array().unwrap();
    assert!(problems.len() <= 21 && problems.last().unwrap().as_str().unwrap().ends_with("more"), "{problems:?}");
}

#[test]
fn untyped_claims_keep_working() {
    let tmp = ground();
    let dir = tmp.path();
    let note = ok(dir, &["claim", "A note", "--tag", "note", "--tag", "finding", "--as", "alice"]);
    let c = json(dir, &["show", &note, "--json"]);
    assert_eq!(c["body"]["tags"], serde_json::json!(["note", "finding"]));
    assert!(c.get("typed").is_none(), "{c}");
    // A key:value tag alone is typed data, as an intent's until: is.
    let until = ok(dir, &["claim", "x", "--tag", "until:2999-01-01T00:00:00Z", "--as", "alice"]);
    assert_eq!(json(dir, &["show", &until, "--json"])["typed"]["data"]["until"], "2999-01-01T00:00:00Z");
    // --supersedes still works beside the new flags.
    let newer = ok(dir, &["claim", "A newer note", "--type", "note", "--supersedes", &note, "--as", "alice"]);
    assert_eq!(newer.lines().count(), 2, "{newer}");
}

/// Contributions written some other way, by an older client or another Ground, are as valid as ever: a read
/// reports what doesn't conform and never refuses it.
#[test]
fn a_read_reports_what_does_not_conform_and_never_refuses_it() {
    let tmp = ground();
    let dir = tmp.path();
    let target = ok(dir, &["claim", "Something", "--as", "alice"]);
    ok(dir, &["claim", "Later", "--as", "alice"]);
    let mut store = Store::open(&dir.join(".bracken")).expect("store");
    let alice = store.identity("alice").expect("alice");
    let tags = vec![
        "type:pr".to_owned(),
        "pr:x".to_owned(),
        format!("ref:task={target}"),
        "task,deferred".to_owned(),
        "t\u{1b}[31m:v".to_owned(),
    ];
    let id = store.contribute(&alice, Body::Claim { statement: "PR whatever".into(), tags }).expect("valid");
    drop(store);
    let c = json(dir, &["show", &id.to_hex(), "--json"]);
    let problems: Vec<&str> = c["typed"]["problems"].as_array().unwrap().iter().map(|p| p.as_str().unwrap()).collect();
    let all = problems.join("\n");
    for want in ["comma", "\"t\\u{1b}[31m:v\"", "pr:x", "needs the key branch", "isn't a parent"] {
        assert!(all.contains(want), "wanted {want:?} in {all}");
    }
    ok(dir, &["log"]);
    ok(dir, &["verify"]);
}

/// brief-and-intents.md 2.2 (PR 2): a digest is written with its scope, of and count keys and its depends_on
/// relations in one call, and a write missing any of them, or with a bad scope, writes nothing.
#[test]
fn a_digest_is_written_with_its_sources_and_refused_without_them() {
    let tmp = ground();
    let dir = tmp.path();
    let d1 = ok(
        dir,
        &[
            "claim",
            "Use X",
            "--type",
            "decision",
            "--attr",
            "source=manager",
            "--attr",
            "date=2026-12-03",
            "--as",
            "alice",
        ],
    );
    let d1 = d1.lines().next().unwrap().to_owned();
    let d2 = ok(dir, &["claim", "Use Y", "--tag", "decision", "--as", "alice"]);
    let base = ["claim", "X and Y", "--type", "digest", "--attr", "of=decision", "--as", "alice"];
    fn with<'a>(base: &[&'a str], extra: &[&'a str]) -> Vec<&'a str> {
        base.iter().chain(extra).copied().collect()
    }
    let before = count(dir);
    let cases: &[(&[&str], &str)] = &[
        (&["--attr", "scope=weave", "--attr", "count=2"], "--depends-on <id>"),
        (&["--attr", "scope=weave", "--depends-on", &d1, "--depends-on", &d2], "needs the key count"),
        (&["--attr", "count=2", "--depends-on", &d1], "needs the key scope"),
        (&["--attr", "scope=weave", "--attr", "count=0", "--depends-on", &d1], "count is a positive whole number"),
        (&["--attr", "scope=weave+weave", "--attr", "count=2", "--depends-on", &d1], "the scope weave is given twice"),
        (&["--attr", "scope=all+weave", "--attr", "count=2", "--depends-on", &d1], "all is reserved"),
        (&["--attr", "scope=eval+archive", "--attr", "count=2", "--depends-on", &d1], "archive is reserved"),
    ];
    for (extra, why) in cases {
        let err = refused(dir, &with(&base, extra));
        assert!(err.contains(why), "{extra:?}: wanted {why:?} in {err}");
    }
    assert_eq!(count(dir), before, "a refused digest wrote something");

    let written = ok(
        dir,
        &with(
            &base,
            &["--attr", "scope=weave+merge-gate", "--attr", "count=2", "--depends-on", &d1, "--depends-on", &d2],
        ),
    );
    let ids: Vec<&str> = written.lines().collect();
    assert_eq!(ids.len(), 3, "the digest and its two depends_on relations: {written}");
    let digest = json(dir, &["show", ids[0], "--json"]);
    assert_eq!(digest["typed"]["type"], "digest");
    assert_eq!(digest["typed"]["data"]["scope"], "weave+merge-gate");
    assert_eq!(digest["typed"]["problems"], serde_json::json!([]));
    for (relation, to) in ids[1..].iter().zip([&d1, &d2]) {
        let r = json(dir, &["show", relation, "--json"]);
        assert_eq!((r["body"]["kind"].as_str(), r["body"]["to"].as_str()), (Some("depends_on"), Some(to.as_str())));
    }
    let found = json(dir, &["log", "--tag", "digest", "--json"]);
    assert_eq!(found.as_array().unwrap().len(), 1, "readers of the plain tag find it");
}

/// Several scopes on every scoped type, and footprints on tasks (brief-and-intents.md 2.2, 3.3).
#[test]
fn scopes_and_footprints_are_checked_on_write() {
    let tmp = ground();
    let dir = tmp.path();
    let decision: &[&str] = &["--type", "decision", "--attr", "source=owner", "--attr", "date=2026-12-03"];
    let types: &[&[&str]] =
        &[decision, &["--type", "gotcha"], &["--type", "preference"], &["--type", "reference"], &["--type", "task"]];
    for ty in types {
        let args = |scope: &'static str| -> Vec<&str> {
            let mut a = vec!["claim", "x"];
            a.extend_from_slice(ty);
            a.extend(["--attr", scope, "--as", "alice"]);
            a
        };
        let id = ok(dir, &args("scope=weave+merge-gate"));
        let c = json(dir, &["show", &id, "--json"]);
        assert_eq!(c["typed"]["data"]["scope"], "weave+merge-gate", "{ty:?}");
        assert_eq!(c["typed"]["problems"], serde_json::json!([]), "{ty:?}");
        for (bad, why) in [("scope=weave+weave", "given twice"), ("scope=archive+weave", "archive is reserved")] {
            let err = refused(dir, &args(bad));
            assert!(err.contains(why), "{ty:?} {bad}: {err}");
        }
    }

    let before = count(dir);
    let sixteen = (0..16).map(|n| format!("d{n}")).collect::<Vec<_>>().join("+");
    let seventeen = format!("{sixteen}+d16");
    let cases: &[(&str, &str)] = &[
        ("touches=/etc", "starts with '/'"),
        ("touches=crates//x", "is empty, '.' or '..'"),
        ("touches=crates/../scripts", "is empty, '.' or '..'"),
        ("touches=./docs", "is empty, '.' or '..'"),
        ("touches=docs/", "is empty, '.' or '..'"),
        ("touches=*+docs", "stands alone"),
        ("touches=crates/*", "holds '*'"),
        (&format!("touches={seventeen}"), "17 entries"),
        (&format!("touches={}", "a".repeat(257)), "a value is 1 to 256 bytes"),
    ];
    for (attr, why) in cases {
        let err = refused(dir, &["claim", "x", "--type", "task", "--attr", attr, "--as", "alice"]);
        assert!(err.contains(why), "{attr}: wanted {why:?} in {err}");
    }
    assert_eq!(count(dir), before, "a refused task wrote something");
    for good in ["*", "crates/bracken/src/brief.rs+docs/cli.md", sixteen.as_str(), &"a".repeat(256)] {
        let id = ok(dir, &["claim", "x", "--type", "task", "--attr", &format!("touches={good}"), "--as", "alice"]);
        assert_eq!(json(dir, &["show", &id, "--json"])["typed"]["data"]["touches"], good);
    }
}

/// A scope or footprint written some other way is reported on read, never refused.
#[test]
fn a_read_reports_bad_scopes_and_footprints() {
    let tmp = ground();
    let dir = tmp.path();
    ok(dir, &["claim", "Something", "--as", "alice"]);
    let mut store = Store::open(&dir.join(".bracken")).expect("store");
    let alice = store.identity("alice").expect("alice");
    let tags = ["type:task", "task", "scope:weave+weave", "touches:docs+../up"].map(str::to_owned).to_vec();
    let task = store.contribute(&alice, Body::Claim { statement: "x".into(), tags }).expect("valid").to_hex();
    let tags = ["type:digest", "digest", "scope:all+archive", "of:decision"].map(str::to_owned).to_vec();
    let digest = store.contribute(&alice, Body::Claim { statement: "y".into(), tags }).expect("valid").to_hex();
    drop(store);
    let problems = |id: &str| {
        let c = json(dir, &["show", id, "--json"]);
        c["typed"]["problems"].as_array().unwrap().iter().map(|p| p.as_str().unwrap().to_owned()).collect::<Vec<_>>()
    };
    let p = problems(&task).join("\n");
    assert!(p.contains("scope:weave+weave: the scope weave is given twice"), "{p}");
    assert!(p.contains("touches:docs+../up: \"../up\": the segment \"..\""), "{p}");
    let p = problems(&digest).join("\n");
    assert!(p.contains("is reserved") && p.contains("needs the key count"), "{p}");
    ok(dir, &["log"]);
    ok(dir, &["verify"]);
}
