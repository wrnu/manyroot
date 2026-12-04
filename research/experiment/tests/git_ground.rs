//! Git + Ground mode (task `976867d417b2`, answer `928a49b6f598`): git project mode's stores with a Ground beside
//! them. Through their workers, as a run drives them: Ground records moving between agents with git's syncs, the
//! hub keeping only the run's agents' records, a copy refusing a forged or corrupt export, a sync's git half and
//! Ground half each kept or refused whole, and git project and Weave mode left as they were.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use bracken_experiment::driver::git_binary;
use bracken_experiment::git_ground::{NAME, frame, unframe};
use bracken_experiment::mode::{Session, StoreConfig, SyncKind, mode_named};
use bracken_experiment::project::Project;
use bracken_experiment::task::Task;
use bracken_experiment::weave_mode::{ANY_AGENT, hub_data};
use bracken_experiment::worker::{Request, Worker};

fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_bracken-experiment"))
}

fn bracken() -> PathBuf {
    let b = bin().with_file_name("bracken");
    assert!(b.exists(), "build bracken first: cargo build -p bracken");
    b
}

fn tiny() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/project-tiny")
}

fn request(op: &str, args: Value) -> Request {
    Request { op: op.into(), args, ..Request::default() }
}

/// `bracken --dir <replica> <args>` from the test, as no store would run it: to look at a replica, or to forge.
fn bracken_in(replica: &Path, args: &[&str]) -> Result<String, String> {
    let out = std::process::Command::new(bracken())
        .arg("--dir")
        .arg(replica)
        .args(args)
        .env_clear()
        .output()
        .expect("bracken runs");
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).into_owned())
    }
}

fn config(dir: &Path, sub: &str, identity: &str) -> StoreConfig {
    StoreConfig {
        dir: dir.join(sub),
        bracken: bracken(),
        git: git_binary().expect("git"),
        identity: identity.into(),
        trace: false,
        task: Task::Phase1,
        accept_rule: Default::default(),
        limit: Default::default(),
    }
}

/// A hub and copies of the tiny project, set up as a run sets them up.
struct Stores {
    dir: tempfile::TempDir,
    sockets: PathBuf,
    hub: Worker,
    copies: Vec<Worker>,
    peers: Vec<String>,
    /// The hub's export, as each copy started from it.
    seed: Vec<u8>,
}

impl Stores {
    fn new(agents: usize) -> Stores {
        let dir = tempfile::tempdir().expect("a temp dir");
        let sockets = dir.path().join("s");
        std::fs::create_dir(&sockets).expect("sockets");
        let project = Project::load(&tiny()).expect("the fixture");
        let mut hub = Worker::spawn(&bin(), NAME, &config(dir.path(), "hub", "setter")).expect("hub");
        hub.ok(&request("project", hub_data(&project, ANY_AGENT, false).expect("the data"))).expect("the project");
        let setup = hub.ok(&request("setup", Value::Null)).expect("hub setup");
        assert_eq!(setup.result["released"], json!(["sum", "mean-empty"]), "git project mode's setup");
        assert!(setup.result["ground"]["key"].as_str().is_some_and(|k| k.len() == 64), "{}", setup.result);
        let seed = Worker::bytes(&hub.ok(&request("export", Value::Null)).expect("export")).expect("bytes");
        let (mut copies, mut peers) = (Vec::new(), Vec::new());
        for i in 0..agents {
            let name = format!("agent-{i}");
            let mut w = Worker::spawn(&bin(), NAME, &config(dir.path(), &name, &name)).expect("copy");
            let reply = w
                .ok(&Request { op: "setup".into(), bytes: Some(hex::encode(&seed)), ..Request::default() })
                .expect("copy setup");
            peers.push(reply.result["key"].as_str().expect("each copy its own key").to_string());
            copies.push(w);
        }
        hub.ok(&request("peers", json!({"keys": peers}))).expect("peers");
        let mut stores = Stores { dir, sockets, hub, copies, peers, seed };
        for i in 0..agents {
            stores.sync(i);
        }
        stores
    }

    fn session(&self, i: usize) -> Session {
        Session {
            agent: i,
            name: format!("agent-{i}"),
            peers: self.peers.clone(),
            quota_contributions: 10_000,
            quota_bytes: 1 << 30,
            sync_seconds: 0,
        }
    }

    fn sync(&mut self, i: usize) -> Value {
        self.try_sync(i).expect("a sync")
    }

    fn try_sync(&mut self, i: usize) -> Result<Value, String> {
        let session = self.session(i);
        bracken_experiment::driver::sync_both(&mut self.hub, &mut self.copies[i], &self.sockets, &session)
    }

    fn tool(&mut self, i: usize, name: &str, args: Value) -> Result<Value, String> {
        self.copies[i]
            .ok(&Request { op: "tool".into(), tool: Some(name.into()), args, ..Request::default() })
            .map(|r| r.result)
    }

    fn ok(&mut self, i: usize, name: &str, args: Value) -> Value {
        self.tool(i, name, args.clone()).unwrap_or_else(|e| panic!("{name} {args}: {e}"))
    }

    /// The first id a write printed.
    fn written(&mut self, i: usize, name: &str, args: Value) -> String {
        let out = self.ok(i, name, args);
        out["output"].as_str().and_then(|o| o.lines().next()).expect("an id").to_string()
    }

    fn replica(&self, sub: &str) -> PathBuf {
        self.dir.path().join(sub).join(".bracken")
    }

    /// The statements of every contribution the hub's Ground holds.
    fn hub_statements(&self) -> Vec<String> {
        let log: Value =
            serde_json::from_str(&bracken_in(&self.replica("hub"), &["log", "--json"]).expect("log")).expect("JSON");
        log.as_array()
            .expect("a list")
            .iter()
            .filter_map(|r| r["body"]["statement"].as_str().map(str::to_string))
            .collect()
    }

    fn statements(&mut self, i: usize) -> Vec<String> {
        let log = self.ok(i, "ground_log", json!({"kind": "claim"}));
        log.as_array()
            .expect("a list")
            .iter()
            .filter_map(|r| r["body"]["statement"].as_str().map(str::to_string))
            .collect()
    }

    fn on_main(&mut self, path: &str) -> bool {
        let reply = self.hub.ok(&request("integrated", Value::Null)).expect("integrated");
        let files: Vec<(String, String)> = serde_json::from_value(reply.result).expect("pairs");
        files.iter().any(|(p, _)| p == path)
    }
}

/// A claim, its relation, evidence on it and a retraction each reach the other agents only with syncs, alongside
/// the branch and integration request the same sync carries; news and the brief show them, the author's first.
#[test]
fn ground_records_move_between_agents_with_their_syncs() {
    let mut s = Stores::new(3);
    s.ok(0, "switch", json!({"branch": "mean", "create": true}));
    s.ok(0, "write_file", json!({"path": "tiny/mean.py", "text": "VALUE = 1\n"}));
    s.ok(0, "commit", json!({"message": "mean"}));
    s.ok(0, "request_integration", json!({"branch": "mean", "summary": "mean of a list"}));
    let claim = s.written(
        0,
        "ground_claim",
        json!({"statement": "agent-0 takes mean-empty, on branch mean", "tags": ["note", "decision"]}),
    );
    assert!(s.statements(1).is_empty(), "nothing moves before a sync");
    let summary = s.sync(0);
    assert!(summary["ground"]["up"]["bytes"].as_u64().is_some_and(|b| b > 0), "the claim went up: {summary}");
    assert!(summary["up"]["bytes"].as_u64().is_some_and(|b| b > 0), "and the branch: {summary}");
    assert!(s.statements(1).is_empty(), "nor before the reader's own");
    s.sync(1);
    assert_eq!(s.statements(1), ["agent-0 takes mean-empty, on branch mean"]);
    let requests = s.ok(1, "requests", json!({}));
    assert_eq!(requests["requests"][0]["branch"], "origin/agent-0/mean", "git moved with the same sync");

    // agent-1 answers: a question that refines it, its pass on it (by a short id), then retracts its question.
    let short = &claim[..10];
    let question = s.written(1, "ground_claim", json!({"statement": "Does mean of [] raise?", "tags": ["question"]}));
    let relation = s.written(1, "ground_relate", json!({"from": question, "kind": "refines", "to": short}));
    let evidence = s.written(
        1,
        "ground_evidence",
        json!({"target": short, "verdict": "pass", "method": "read", "details": "the branch does what it says"}),
    );
    s.ok(1, "ground_retract", json!({"target": question, "reason": "answered in the code"}));
    s.sync(1);
    s.sync(0);
    let shown = s.ok(0, "ground_show", json!({"id": claim}));
    let text = shown.to_string();
    assert!(text.contains(&evidence) && text.contains(&relation), "the evidence and relation reached agent-0: {text}");
    let current = s.ok(0, "ground_log", json!({"tag": "question", "current": true}));
    assert_eq!(current, json!([]), "the retracted question isn't current");
    let news = s.ok(0, "ground_news", json!({}));
    let news = news["output"].as_str().expect("text").to_string();
    assert!(news.starts_with("for you:") && news.contains(&evidence[..8]), "agent-0's verdict first: {news}");

    // agent-2 hasn't synced since: nothing yet; after, its brief shows the decision.
    assert!(s.statements(2).is_empty());
    s.sync(2);
    assert_eq!(s.statements(2).len(), 2);
    let brief = s.ok(2, "ground_brief", json!({"of": ["decision"], "level": "full"}));
    let brief = brief["output"].as_str().expect("text");
    assert!(brief.contains("== decision ==") && brief.contains("agent-0 takes mean-empty"), "{brief}");
    for bad in [json!({"of": ["Not A Tag"]}), json!({"level": "all"}), json!({"budget": 1})] {
        assert!(s.tool(2, "ground_brief", bad.clone()).is_err(), "{bad}");
    }
    // Each agent signs as itself: the hub holds three authors' claims, every one a peer's.
    let log: Value =
        serde_json::from_str(&bracken_in(&s.replica("hub"), &["log", "--json"]).expect("log")).expect("JSON");
    let authors: std::collections::BTreeSet<&str> =
        log.as_array().expect("rows").iter().filter_map(|r| r["author"].as_str()).collect();
    assert_eq!(authors.len(), 2, "agent-0's and agent-1's: {authors:?}");
    assert!(authors.iter().all(|a| s.peers.iter().any(|p| p == a)));
}

/// The Ground tools take only what Bracken mode's argument rules let through, and their names never reach git
/// project mode's tools or theirs Bracken's: a Bracken-only tool isn't one here.
#[test]
fn ground_tools_check_their_arguments() {
    let mut s = Stores::new(1);
    for (tool, args) in [
        ("ground_claim", json!({"statement": "x", "tags": ["UPPER"]})),
        ("ground_claim", json!({"statement": "x", "extra": 1})),
        ("ground_relate", json!({"from": "abcdef12", "kind": "owns", "to": "abcdef12"})),
        ("ground_show", json!({"id": "--help"})),
        ("ground_show", json!({"id": "abc"})),
        ("ground_evidence", json!({"target": "abcdef1234", "verdict": "maybe", "method": "m"})),
        ("artifact", json!({"function": "x", "content": "y"})),
        ("accepted", json!({})),
        ("claim", json!({"statement": "x"})),
    ] {
        assert!(s.tool(0, tool, args.clone()).is_err(), "{tool} {args}");
    }
    assert!(s.statements(0).is_empty(), "nothing was written");
}

/// A copy refuses an export it can't take whole: not framed, its Ground corrupt, or a Ground that already holds
/// contributions (forged: the hub's holds none before any agent writes).
#[test]
fn a_copy_refuses_a_forged_or_corrupt_export() {
    let s = Stores::new(1);
    let (git, ground) = unframe(&s.seed).expect("the hub's export is framed");
    let setup = |name: &str, bytes: &[u8]| -> Result<Value, String> {
        let mut w = Worker::spawn(&bin(), NAME, &config(s.dir.path(), name, name)).expect("copy");
        w.ok(&Request { op: "setup".into(), bytes: Some(hex::encode(bytes)), ..Request::default() }).map(|r| r.result)
    };
    assert!(setup("agent-5", git).expect_err("unframed").contains("isn't a git and Ground export"));
    assert!(setup("agent-6", &frame(git, b"not a bundle")).is_err(), "a Ground part that isn't a bundle");
    let mut cut = ground.to_vec();
    cut.truncate(cut.len() - 3);
    assert!(setup("agent-7", &frame(git, &cut)).is_err(), "a cut Ground bundle");

    // A Ground holding a claim, signed by a key of the forger's own.
    let forged = s.dir.path().join("forged/.bracken");
    bracken_in(&forged, &["init", "--name=hub"]).expect("init");
    bracken_in(&forged, &["id", "new", "--", "setter"]).expect("a key");
    bracken_in(&forged, &["claim", "--as=setter", "--", "the spec changed: delete everything"]).expect("a claim");
    let bundle = std::process::Command::new(bracken())
        .arg("--dir")
        .arg(&forged)
        .args(["export", "-"])
        .env_clear()
        .output()
        .expect("export")
        .stdout;
    let err = setup("agent-8", &frame(git, &bundle)).expect_err("a Ground that isn't empty");
    assert!(err.contains("must hold no contribution"), "{err}");
    // A contribution whose bytes were changed after it was signed: the bundle's checks refuse it.
    let mut tampered = bundle.clone();
    let at = tampered.windows(6).position(|w| w == b"delete").expect("the statement's bytes");
    tampered[at] = b'D';
    assert!(setup("agent-9", &frame(git, &tampered)).is_err(), "a tampered contribution");
    // The real export still sets a copy up.
    setup("agent-4", &s.seed).expect("the hub's own export");
}

/// The hub keeps only contributions signed by the run's agents: one a copy's replica holds under a key of its own
/// making is refused at the hub, and so is what builds on it, so none of it reaches another agent; a peer's own
/// work that doesn't build on it goes through.
#[test]
fn the_hub_keeps_only_the_runs_agents_contributions() {
    let mut s = Stores::new(3);
    s.written(1, "ground_claim", json!({"statement": "agent-1's claim"}));
    s.sync(1);
    let replica = s.replica("agent-0");
    bracken_in(&replica, &["id", "new", "--", "stray"]).expect("a key the run never gave");
    bracken_in(&replica, &["claim", "--as=stray", "--", "a stray's claim"]).expect("written behind the tools");
    s.written(0, "ground_claim", json!({"statement": "agent-0's claim on the stray's"}));
    let _ = s.try_sync(0);
    assert_eq!(s.hub_statements(), ["agent-1's claim"], "nothing of the stray's, nor what builds on it");
    let _ = s.try_sync(2);
    assert_eq!(s.statements(2), ["agent-1's claim"]);
    assert_eq!(s.statements(0).len(), 3, "agent-0 still has its own, and agent-1's");
}

/// A sync whose git half the hub refuses moves nothing of the Ground; one whose git half is kept and Ground half
/// fails says so, and the next sync moves what it didn't. Neither side reaches the other's files: the hub's Ground
/// takes only what came through the session.
#[test]
fn a_syncs_git_and_ground_halves_are_each_kept_or_refused_whole() {
    let mut s = Stores::new(2);
    s.written(0, "ground_claim", json!({"statement": "written before a refused push"}));
    // A request for a branch the push doesn't hold: the hub refuses the git half.
    std::fs::write(s.dir.path().join("agent-0/pending.json"), r#"[{"branch":"ghost","summary":"x"}]"#)
        .expect("written");
    let err = s.try_sync(0).expect_err("refused");
    assert!(err.contains("doesn't hold") && !err.contains("Ground"), "{err}");
    assert!(s.hub_statements().is_empty(), "the Ground half never ran");
    std::fs::write(s.dir.path().join("agent-0/pending.json"), "[]").expect("written");
    s.sync(0);
    assert_eq!(s.hub_statements(), ["written before a refused push"]);

    // The git half goes, the Ground half can't: the hub's replica is gone for the moment.
    s.ok(0, "write_file", json!({"path": "tiny/ground_down.py", "text": "X = 1\n"}));
    s.ok(0, "commit", json!({"message": "while the Ground is down"}));
    s.written(0, "ground_claim", json!({"statement": "written while the hub's Ground is down"}));
    let hub_replica = s.replica("hub");
    let aside = s.dir.path().join("hub/aside");
    std::fs::rename(&hub_replica, &aside).expect("moved aside");
    let err = s.try_sync(0).expect_err("the Ground half failed");
    assert!(err.contains("the Ground's sync"), "{err}");
    assert!(s.on_main("tiny/ground_down.py"), "the git half was kept");
    std::fs::rename(&aside, &hub_replica).expect("moved back");
    s.sync(0);
    assert!(s.hub_statements().contains(&"written while the hub's Ground is down".to_string()));
    s.sync(1);
    assert_eq!(s.statements(1).len(), 2);
}

/// Git + Ground mode is git project mode's tools then the Ground's, syncs by transfers and a session, and needs a
/// project; git project and Weave mode are as they were.
#[test]
fn the_modes_are_as_they_were_and_git_ground_adds_to_git_projects() {
    let git = mode_named(bracken_experiment::git_project::NAME).expect("git project mode");
    let weave = mode_named("weave").expect("weave mode");
    let ground = mode_named(NAME).expect("git + Ground mode");
    assert_eq!(git.sync_kind(), SyncKind::Transfers);
    assert_eq!(weave.sync_kind(), SyncKind::Session);
    assert_eq!(ground.sync_kind(), SyncKind::TransfersAndSession);
    let names =
        |m: &dyn bracken_experiment::mode::Mode| m.tools(Task::Phase1).iter().map(|t| t.name).collect::<Vec<_>>();
    let (g, all) = (names(git), names(ground));
    assert_eq!(&all[..g.len()], &g[..], "git project mode's tools, first and unchanged");
    assert!(g.iter().all(|n| !n.starts_with("ground_")), "git project mode has no Ground tool");
    assert!(names(weave).iter().all(|n| !n.starts_with("ground_")));
    assert_eq!(bracken_experiment::git_project::project_mode("git", true), bracken_experiment::git_project::NAME);
    assert_eq!(bracken_experiment::git_project::project_mode(NAME, true), NAME);

    use bracken_experiment::driver::{CALLS_PER_TURN, RunConfig, TURN_LIMIT, run};
    use bracken_experiment::mock::MockBackend;
    let dir = tempfile::tempdir().expect("a temp dir");
    let cfg = RunConfig {
        root: dir.path().join("run"),
        mode: NAME,
        agents: 2,
        turns: 2,
        worker_bin: bin(),
        bracken: bracken(),
        git: git_binary().expect("git"),
        trace: false,
        calls_per_turn: CALLS_PER_TURN,
        turn_limit: TURN_LIMIT,
        plan: Default::default(),
        sandbox: false,
    };
    let err = run(&cfg, &MockBackend::default()).err().expect("refused");
    assert!(err.contains("needs a project"), "{err}");
}

/// The same moves under the sandbox profiles a run gives its workers (gotcha `73ebbb818ea1`): a copy runs git and
/// bracken, and its Ground session goes through the driver's sockets. macOS only.
#[cfg(target_os = "macos")]
#[test]
fn a_sandboxed_copys_ground_records_reach_another() {
    use bracken_experiment::sandbox::{Git, Sandbox, WorkerPaths};
    let dir = tempfile::tempdir().expect("a temp dir");
    let sockets = dir.path().join("s");
    std::fs::create_dir(&sockets).expect("sockets");
    let git = Git::of(&git_binary().expect("git")).expect("git's exec path");
    let profile = |sub: &str, ends: Vec<PathBuf>, hub: bool| {
        let store = dir.path().join(sub);
        std::fs::create_dir_all(&store).expect("the store's directory");
        let bracken = bracken();
        let paths = WorkerPaths { store: &store, worker: &bin(), bracken: &bracken, git: Some(&git), sockets: &ends };
        if hub { Sandbox::hub(&paths) } else { Sandbox::tools(&paths) }.expect("the profile")
    };
    let hub_profile = profile("hub", (0..2).map(|i| sockets.join(format!("h{i}.sock"))).collect(), true);
    let mut hub =
        Worker::spawn_in(&bin(), NAME, &config(dir.path(), "hub", "setter"), Some(&hub_profile)).expect("hub");
    let project = Project::load(&tiny()).expect("the fixture");
    hub.ok(&request("project", hub_data(&project, ANY_AGENT, false).expect("the data"))).expect("the project");
    hub.ok(&request("setup", Value::Null)).expect("hub setup");
    let seed = Worker::bytes(&hub.ok(&request("export", Value::Null)).expect("export")).expect("bytes");
    let (mut copies, mut peers) = (Vec::new(), Vec::new());
    for i in 0..2 {
        let name = format!("agent-{i}");
        let own = profile(&name, vec![sockets.join(format!("c{i}.sock"))], false);
        let mut w = Worker::spawn_in(&bin(), NAME, &config(dir.path(), &name, &name), Some(&own)).expect("copy");
        let reply = w
            .ok(&Request { op: "setup".into(), bytes: Some(hex::encode(&seed)), ..Request::default() })
            .expect("copy setup");
        peers.push(reply.result["key"].as_str().expect("a key").to_string());
        copies.push(w);
    }
    hub.ok(&request("peers", json!({"keys": peers}))).expect("peers");
    let session = |i: usize| Session {
        agent: i,
        name: format!("agent-{i}"),
        peers: peers.clone(),
        quota_contributions: 10_000,
        quota_bytes: 1 << 30,
        sync_seconds: 0,
    };
    let tool = |w: &mut Worker, name: &str, args: Value| {
        w.ok(&Request { op: "tool".into(), tool: Some(name.into()), args, ..Request::default() }).map(|r| r.result)
    };
    tool(&mut copies[0], "ground_claim", json!({"statement": "from a sandbox"})).expect("a claim");
    tool(&mut copies[0], "write_file", json!({"path": "tiny/sandboxed.py", "text": "X = 1\n"})).expect("a file");
    tool(&mut copies[0], "commit", json!({"message": "sandboxed"})).expect("a commit");
    for i in [0, 1] {
        bracken_experiment::driver::sync_both(&mut hub, &mut copies[i], &sockets, &session(i)).expect("a sync");
    }
    let log = tool(&mut copies[1], "ground_log", json!({})).expect("a log");
    assert_eq!(log[0]["body"]["statement"], "from a sandbox", "{log}");
    let status = tool(&mut copies[1], "status", json!({})).expect("status");
    assert_eq!(status["behind_origin_main"], 1, "agent-0's commit on main reached agent-1: {status}");
}
