//! Reads served from the index (PR 3b of task `7d140f132b1a`, decision `684eeb79d3fb`): `heads`, `show` and
//! `log` answered from the index print the full path's bytes, which `BRACKEN_FULL_CHECK` compares in one
//! process, text and `--json` alike; what the index can't answer (a read it doesn't serve, an index that
//! isn't fresh, anything the full open would refuse) goes to the full path; a damaged index is set aside
//! and rebuilt; a served read records the stamps of shards a write left dirty; the full check writes
//! nothing. A debug-only hook (`BRACKEN_TEST_SERVED`) says on stderr how each read was answered.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use manyroot::{Body, ContributionId, Identity, RelationKind, Store, Verdict};

/// A small deterministic generator (xorshift64*).
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 33) as usize % n.max(1)
    }
}

const PEOPLE: [&str; 3] = ["manager", "builder", "reviewer"];
const TAGS: [&str; 5] = ["pr", "finding", "task", "decision", "note"];

/// Adds about `n` contributions through `Store` alone: tagged claims, evidence, every relation kind,
/// supersessions by the author and by others, retractions (of retractions too), and intents, live,
/// expired and delivered.
fn grow(dir: &Path, seed: u64, n: usize) {
    let mut store = Store::open(dir).expect("valid");
    let ids: Vec<Identity> = PEOPLE.iter().map(|p| store.identity(p).expect("an identity")).collect();
    let mut rng = Rng(seed);
    for i in 0..n {
        let who = rng.below(ids.len());
        let me = ids[who].agent_id();
        let all: Vec<ContributionId> = store.graph().topo_order();
        let pick = |rng: &mut Rng| all[rng.below(all.len())];
        let own = |kind: Option<bool>| -> Vec<ContributionId> {
            all.iter()
                .filter(|id| {
                    let c = store.graph().get(id).expect("present");
                    c.author() == me && kind.is_none_or(|subject| c.body().is_subject() == subject)
                })
                .copied()
                .collect()
        };
        let body = match (all.len(), rng.below(16)) {
            (0..=3, _) | (_, 0..=3) => {
                let mut tags = vec![TAGS[rng.below(TAGS.len())].to_owned()];
                if rng.below(3) == 0 {
                    tags.push(TAGS[rng.below(TAGS.len())].to_owned());
                    tags.dedup();
                }
                let statement = if rng.below(5) == 0 {
                    format!("claim {seed}-{i}\nwith a second line and a control \u{1b}[31m character")
                } else {
                    format!("claim {seed}-{i}")
                };
                Body::Claim { statement, tags }
            }
            (_, 4) => Body::Artifact {
                name: format!("artifact {i}"),
                media_type: "text/plain".into(),
                content: format!("content {i}").into_bytes(),
            },
            (_, 5..=7) => Body::Evidence {
                target: pick(&mut rng),
                verdict: if rng.below(3) == 0 { Verdict::Fail } else { Verdict::Pass },
                method: "check".into(),
                details: if rng.below(2) == 0 { String::new() } else { format!("details {i}") },
            },
            (_, 8..=11) => {
                let (from, to) = (pick(&mut rng), pick(&mut rng));
                if from == to {
                    continue;
                }
                let kinds = [
                    RelationKind::Supersedes,
                    RelationKind::Supersedes,
                    RelationKind::Implements,
                    RelationKind::Contradicts,
                    RelationKind::DependsOn,
                    RelationKind::Refines,
                    RelationKind::Supports,
                    RelationKind::Tests,
                ];
                Body::Relation { from, kind: kinds[rng.below(kinds.len())], to, note: String::new() }
            }
            (_, 12) => {
                // The author's own supersession, which counts.
                let subjects = own(Some(true));
                if subjects.len() < 2 {
                    continue;
                }
                let (to, from) = (subjects[rng.below(subjects.len())], subjects[rng.below(subjects.len())]);
                if from == to {
                    continue;
                }
                Body::Relation { from, kind: RelationKind::Supersedes, to, note: "replaced".into() }
            }
            (_, 13) => {
                // An intent on something, live or expired, and sometimes its delivery.
                let target = pick(&mut rng);
                let until = if i % 2 == 0 { "until:2999-01-01T00:00:00Z" } else { "until:2020-01-01T00:00:00Z" };
                let tags = vec!["intent".to_owned(), until.to_owned()];
                let claim =
                    store.contribute(&ids[who], Body::Claim { statement: format!("intent {i}"), tags }).expect("valid");
                store
                    .contribute(
                        &ids[who],
                        Body::Relation { from: claim, kind: RelationKind::Refines, to: target, note: String::new() },
                    )
                    .expect("valid");
                if i % 3 == 0 {
                    let work = store
                        .contribute(&ids[who], Body::Claim { statement: format!("work {i}"), tags: vec![] })
                        .expect("valid");
                    Body::Relation { from: work, kind: RelationKind::Implements, to: target, note: String::new() }
                } else {
                    continue;
                }
            }
            _ => {
                let mine = own(None);
                if mine.is_empty() {
                    continue;
                }
                Body::Retract { target: mine[rng.below(mine.len())], reason: "withdrawn".into() }
            }
        };
        store.contribute(&ids[who], body).expect("valid");
    }
}

fn ground(dir: &Path, seed: u64, n: usize) {
    let store = Store::init(dir, "served").expect("a Ground");
    for p in PEOPLE {
        store.create_identity(p).expect("an identity");
    }
    grow(dir, seed, n);
    // At least one live intent, and one delivered (an implements relation by its author ends it).
    let mut store = Store::open(dir).expect("valid");
    let manager = store.identity("manager").expect("one");
    let task = Body::Claim { statement: "a spec".into(), tags: vec!["task".into()] };
    let target = store.contribute(&manager, task).expect("valid");
    for (who, delivered) in [("builder", false), ("reviewer", true)] {
        let who = store.identity(who).expect("one");
        let tags = vec!["intent".to_owned(), "until:2999-01-01T00:00:00Z".to_owned()];
        let intent = store.contribute(&who, Body::Claim { statement: "on it".into(), tags }).expect("valid");
        let refines = Body::Relation { from: intent, kind: RelationKind::Refines, to: target, note: String::new() };
        store.contribute(&who, refines).expect("valid");
        if delivered {
            let work = store.contribute(&who, Body::Claim { statement: "work".into(), tags: vec![] }).expect("valid");
            let implements =
                Body::Relation { from: work, kind: RelationKind::Implements, to: target, note: String::new() };
            store.contribute(&who, implements).expect("valid");
        }
    }
}

fn bracken(dir: &Path, env: &[(&str, &str)], args: &[&str]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_bracken"));
    cmd.args(args).env("BRACKEN_DIR", dir).env("BRACKEN_TEST_SERVED", "1");
    for var in ["BRACKEN_AGENT", "BRACKEN_FULL_CHECK", "BRACKEN_TEST_ABORT_BEFORE_INDEX"] {
        cmd.env_remove(var);
    }
    for (k, v) in env {
        cmd.env(k, v);
    }
    cmd.output().expect("runs")
}

/// How a read was answered, from the test hook's line on stderr: "served", "compared", "not compared"
/// (the full check, the index not answering), or "full" (no line: the full path, outside the full check).
fn how(out: &Output) -> &'static str {
    let err = String::from_utf8_lossy(&out.stderr);
    for how in ["served", "compared", "not compared"] {
        if err.lines().any(|l| l == format!("bracken: read {how}")) {
            return how;
        }
    }
    "full"
}

/// A read's exit, stdout without the lines that count from the clock, and how it was answered.
fn read(dir: &Path, env: &[(&str, &str)], args: &[&str]) -> (bool, String, &'static str) {
    let out = bracken(dir, env, args);
    let stdout = String::from_utf8(out.stdout.clone()).expect("utf-8");
    let stdout: Vec<&str> =
        stdout.lines().filter(|l| !l.contains("\"age_ms\"") && !l.contains(" ago  until ")).collect();
    (out.status.success(), stdout.join("\n"), how(&out))
}

fn full(dir: &Path, args: &[&str]) -> (bool, String, &'static str) {
    read(dir, &[("BRACKEN_FULL_CHECK", "1")], args)
}

fn ok(dir: &Path, args: &[&str]) -> String {
    let out = bracken(dir, &[], args);
    assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).expect("utf-8")
}

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|s| (*s).to_owned()).collect()
}

/// Every form of the reads the index serves.
/// Every form of the reads the index serves; with `personal`, only those personal to the caller (`log
/// --since`). `show` for a sample of contributions, every intent's target among them.
fn served_reads(dir: &Path, personal: bool) -> Vec<Vec<String>> {
    if personal {
        return vec![
            strings(&["log", "--since", "2000-01-01", "--limit", "30"]),
            strings(&["log", "--since", "2000-01-01", "--json"]),
            strings(&["log", "--since", "2000-01-01", "--current", "--full"]),
        ];
    }
    let mut out: Vec<Vec<String>> = vec![
        strings(&["heads"]),
        strings(&["heads", "--json"]),
        strings(&["heads", "--compact"]),
        strings(&["log"]),
        strings(&["log", "--json"]),
        strings(&["log", "--compact"]),
        strings(&["log", "--current"]),
        strings(&["log", "--current", "--json"]),
        strings(&["log", "--current", "--compact"]),
        strings(&["log", "--kind", "evidence", "--limit", "7"]),
        strings(&["log", "--kind", "relation", "--current", "--json"]),
        strings(&["log", "--author", "builder", "--limit", "9", "--compact"]),
        strings(&["log", "--author", "reviewer", "--current", "--json", "--limit", "4"]),
        strings(&["log", "--since", "2000-01-01", "--limit", "10"]),
        strings(&["log", "--since", "2000-01-01T00:00:00Z", "--json", "--limit", "10"]),
        strings(&["log", "--since", "2999-01-01", "--limit", "10"]),
        strings(&["log", "--since", "2000-01-01", "--full", "--current"]),
        strings(&["log", "--limit", "0"]),
        strings(&["log", "--limit", "100000", "--json"]),
    ];
    for tag in TAGS {
        out.push(strings(&["log", "--tag", tag]));
        out.push(strings(&["log", "--tag", tag, "--full"]));
        out.push(strings(&["log", "--tag", tag, "--current", "--limit", "5", "--json"]));
        out.push(strings(&["log", "--tag", tag, "--current"]));
    }
    let g = Store::open(dir).expect("valid").graph().clone();
    for (i, id) in g.topo_order().into_iter().enumerate() {
        let refined = g.referrers(&id).any(|r| matches!(r.body(), Body::Relation { kind: RelationKind::Refines, .. }));
        if i % 7 != 0 && !refined {
            continue;
        }
        let hex = id.to_hex();
        out.push(vec!["show".into(), hex[..12].to_owned()]);
        out.push(vec!["show".into(), hex.clone(), "--json".into()]);
    }
    let order = g.topo_order();
    for id in [order[0], order[order.len() / 2], *order.last().expect("some")] {
        out.push(vec![
            "show".into(),
            id.to_hex(),
            "--validator".into(),
            "reviewer".into(),
            "--min-passes".into(),
            "1".into(),
        ]);
        out.push(vec!["show".into(), id.to_hex(), "--min-passes".into(), "2".into(), "--json".into()]);
    }
    out
}

/// Each read served from the index gives what the full path gives, which the full check compares byte for
/// byte in one process.
fn agree(dir: &Path, agent: Option<&str>) -> usize {
    let env: Vec<(&str, &str)> = agent.map(|a| ("BRACKEN_AGENT", a)).into_iter().collect();
    let all = served_reads(dir, agent.is_some());
    for args in &all {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let served = read(dir, &env, &args);
        assert_eq!(served.2, "served", "{args:?} is served");
        let mut check_env = env.clone();
        check_env.push(("BRACKEN_FULL_CHECK", "1"));
        let checked = read(dir, &check_env, &args);
        assert!(checked.0, "{args:?} fails the full check");
        assert_eq!(checked.2, "compared", "{args:?} compared under the full check");
        assert_eq!(served, (checked.0, checked.1, "served"), "{args:?}");
        if served.1.contains("live intents:") || served.1.contains("\"until_ms\"") {
            INTENTS.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }
    all.len()
}

/// Whether some read compared showed a live intent.
static INTENTS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn index_file(dir: &Path) -> PathBuf {
    let mut files: Vec<PathBuf> = fs::read_dir(dir.join("cache"))
        .expect("cache/")
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("index-v2-") && n.ends_with(".sqlite"))
        })
        .collect();
    files.sort();
    files.pop().expect("an index file")
}

fn sql_count(dir: &Path, sql: &str) -> i64 {
    let conn = rusqlite::Connection::open(index_file(dir)).expect("opens");
    conn.query_row(sql, [], |r| r.get(0)).expect("a count")
}

#[test]
fn served_reads_print_the_full_paths_bytes() {
    for seed in [1, 2] {
        let tmp = tempfile::tempdir().expect("a temp dir");
        let dir = tmp.path().join("g");
        ground(&dir, seed, 140);
        // No index yet: the full check has none to compare, and makes none; the full path answers, and
        // builds it.
        assert_eq!(full(&dir, &["heads"]).2, "not compared", "the full check finds no index of its own");
        assert_eq!(read(&dir, &[], &["heads"]).2, "full");
        assert!(agree(&dir, None) > 60);
        assert!(INTENTS.load(std::sync::atomic::Ordering::Relaxed), "a live intent among what was compared");
        // Personal to the caller, with --since.
        agree(&dir, Some("builder"));
        agree(&dir, Some("nobody-here"));

        // New work through Store alone (an older binary): not served until a refresh has indexed it.
        grow(&dir, seed + 100, 40);
        assert_eq!(read(&dir, &[], &["heads"]).2, "full");
        agree(&dir, None);
        // A write through the CLI leaves its shard dirty; the reads after it list that shard and serve.
        ok(&dir, &["claim", "a claim through the CLI", "--tag", "pr", "--as", "builder"]);
        agree(&dir, Some("reviewer"));
    }
}

#[test]
fn what_the_index_cant_answer_goes_to_the_full_path() {
    let tmp = tempfile::tempdir().expect("a temp dir");
    let dir = tmp.path().join("g");
    ground(&dir, 7, 60);
    ok(&dir, &["log"]);
    let g = Store::open(&dir).expect("valid").graph().clone();
    let last = g.topo_order().last().expect("some").to_hex();

    // Reads outside the served set.
    for args in [
        vec!["log", "--open"],
        vec!["log", "--since", last.as_str()],
        vec!["log", "--since", ""],
        vec!["show", last.as_str(), "--follow-changes"],
        vec!["findings", last.as_str()],
        vec!["status"],
    ] {
        let out = bracken(&dir, &[], &args);
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(how(&out), "full", "{args:?}");
    }

    // Errors are the full path's to word, served or not.
    for args in [
        vec!["show", "0000"],
        vec!["show", "zz"],
        vec!["show", "12"],
        vec!["log", "--author", "nobody"],
        vec!["log", "--full"],
        vec!["log", "--since", "2026-13-45"],
        vec!["show", last.as_str(), "--validator", "nobody"],
    ] {
        let normal = bracken(&dir, &[], &args);
        let checked = bracken(&dir, &[("BRACKEN_FULL_CHECK", "1")], &args);
        assert!(!normal.status.success(), "{args:?} fails");
        assert_eq!(how(&normal), "full", "{args:?}");
        assert_eq!(String::from_utf8_lossy(&normal.stderr), String::from_utf8_lossy(&checked.stderr), "{args:?}");
        assert_eq!(normal.stdout, checked.stdout, "{args:?}");
    }

    // What a full open would refuse is refused: the index doesn't answer for a replica that isn't sound.
    let objects = dir.join("objects");
    let stray = objects.join("stray");
    fs::write(&stray, b"not a shard").expect("a stray file");
    let out = bracken(&dir, &[], &["heads"]);
    assert!(!out.status.success(), "a stray file in objects/ refuses the read");
    assert_eq!(how(&out), "full");
    fs::remove_file(&stray).expect("removed");
    assert_eq!(read(&dir, &[], &["heads"]).2, "served", "and the index serves again");

    // An empty directory that isn't a shard's name is accepted, as the full open accepts it; a file in
    // one is refused, as the full open refuses it.
    let odd = objects.join("Zz");
    fs::create_dir(&odd).expect("a directory");
    let empty = read(&dir, &[], &["heads"]);
    assert!(empty.0);
    fs::write(odd.join("x"), b"x").expect("a file");
    let out = bracken(&dir, &[], &["heads"]);
    assert!(!out.status.success(), "a file outside a shard refuses the read");
    assert_eq!(how(&out), "full");
    fs::remove_dir_all(&odd).expect("removed");

    // A misnamed or non-regular file in a shard: refused.
    let hex = last.clone();
    let shard = objects.join(&hex[..2]);
    let misnamed = shard.join("not-an-id");
    fs::write(&misnamed, b"x").expect("a file");
    let out = bracken(&dir, &[], &["heads"]);
    assert!(!out.status.success(), "a misnamed object refuses the read");
    fs::remove_file(&misnamed).expect("removed");
    #[cfg(unix)]
    {
        let link = shard.join("0".repeat(62));
        std::os::unix::fs::symlink(shard.join(&hex[2..]), &link).expect("a link");
        let out = bracken(&dir, &[], &["heads"]);
        assert!(!out.status.success(), "a link in a shard refuses the read");
        fs::remove_file(&link).expect("removed");
    }

    // A deleted object: not served, and the full path says so.
    let object = shard.join(&hex[2..]);
    let bytes = fs::read(&object).expect("an object");
    fs::remove_file(&object).expect("removed");
    let out = bracken(&dir, &[], &["heads"]);
    assert_ne!(how(&out), "served", "an object gone is never served");
    fs::write(&object, &bytes).expect("put back");
    ok(&dir, &["log"]);
    assert_eq!(read(&dir, &[], &["heads"]).2, "served");

    // More rows than reading their objects is worth (the limit lowered for the test): the full path.
    let low = [("BRACKEN_TEST_MAX_ROWS", "20")];
    assert_eq!(read(&dir, &low, &["log", "--limit", "20"]).2, "served");
    let all = read(&dir, &low, &["log", "--json"]);
    assert_eq!(all.2, "full", "every row of a Ground past the limit");
    assert_eq!(all, (true, full(&dir, &["log", "--json"]).1, "full"));
}

#[test]
fn a_damaged_row_is_set_aside_and_rebuilt() {
    let tmp = tempfile::tempdir().expect("a temp dir");
    let dir = tmp.path().join("g");
    ground(&dir, 11, 50);
    ok(&dir, &["log"]);
    let want = full(&dir, &["log", "--tag", "task", "--json"]);
    assert_eq!(want.2, "compared");
    {
        let conn = rusqlite::Connection::open(index_file(&dir)).expect("opens");
        let n = conn.execute("UPDATE tag SET ck = zeroblob(8) WHERE tag = 'task'", []).expect("an update");
        assert!(n > 0, "a task tag to damage");
    }
    // The full check reports the damage.
    let damaged = full(&dir, &["log", "--tag", "task", "--json"]);
    assert!(!damaged.0, "the full check fails on a damaged row");
    // A read falls back to the full path, with the full path's answer, and sets the index aside, so the
    // full path's refresh rebuilds it.
    let fell_back = read(&dir, &[], &["log", "--tag", "task", "--json"]);
    assert_eq!(fell_back, (true, want.1.clone(), "full"));
    let again = read(&dir, &[], &["log", "--tag", "task", "--json"]);
    assert_eq!(again, (true, want.1, "served"), "rebuilt, and served again");
    assert_eq!(full(&dir, &["heads"]).2, "compared");
}

#[test]
fn a_read_records_the_shards_a_write_left_dirty_and_the_full_check_writes_nothing() {
    let tmp = tempfile::tempdir().expect("a temp dir");
    let dir = tmp.path().join("g");
    ground(&dir, 13, 30);
    ok(&dir, &["log"]);
    ok(&dir, &["claim", "dirty", "--as", "manager"]);
    let recorded = || sql_count(&dir, "SELECT count(*) FROM shard");
    let before = recorded();
    assert!(before < 256, "the write left its shard without a row");

    // The full check reads and compares, and writes nothing: no stamp, no clock.
    let clock = fs::metadata(dir.join("cache/clock")).expect("a clock").modified().expect("an mtime");
    std::thread::sleep(std::time::Duration::from_millis(2100));
    assert_eq!(full(&dir, &["heads"]).2, "compared");
    assert_eq!(recorded(), before, "the full check recorded nothing");
    assert_eq!(fs::metadata(dir.join("cache/clock")).expect("a clock").modified().expect("an mtime"), clock);

    // A served read lists the dirty shards, finds them as the index has them, and records each once it's
    // older than the racy margin; then nothing is dirty.
    assert_eq!(read(&dir, &[], &["heads"]).2, "served");
    assert_eq!(recorded(), 256, "every shard recorded");
    assert_eq!(read(&dir, &[], &["heads"]).2, "served");
    ok(&dir, &["claim", "another", "--as", "manager"]);
    assert_eq!(recorded(), 255, "a write leaves its shard dirty again");
}
