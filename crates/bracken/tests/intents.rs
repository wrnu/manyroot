//! The intent winner rule, `intend --renew` and `--touches`, and `--contender` and `--max-for`
//! (docs/design/brief-and-intents.md, sections 3.2 to 3.5 and PR 4's tests).

mod common;

use std::path::Path;
use std::process::Command;
use std::time::{Duration, SystemTime};

use serde_json::Value;

fn run(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_bracken"))
        .args(args)
        .current_dir(dir)
        .env_remove("BRACKEN_DIR")
        .env_remove("BRACKEN_AGENT")
        .output()
        .unwrap()
}

fn bracken(dir: &Path, args: &[&str]) -> String {
    let out = run(dir, args);
    assert!(out.status.success(), "bracken {args:?} failed: {}", String::from_utf8_lossy(&out.stderr));
    common::bare_ids(String::from_utf8(out.stdout).unwrap().trim().to_owned())
}

fn bracken_fails(dir: &Path, args: &[&str]) -> String {
    let out = run(dir, args);
    assert!(!out.status.success(), "bracken {args:?} unexpectedly succeeded");
    String::from_utf8(out.stderr).unwrap()
}

/// `show`, text and `--json`, served from the index and compared byte for byte with the full open's, whose
/// winner, roots and marks it must reproduce (docs/design/index-store.md, Served reads).
fn served_matches_full(dir: &Path, target: &str, extra: &[&str]) {
    for json in [false, true] {
        let mut args = vec!["show", target];
        args.extend_from_slice(extra);
        if json {
            args.push("--json");
        }
        let out = Command::new(env!("CARGO_BIN_EXE_bracken"))
            .args(&args)
            .current_dir(dir)
            .env_remove("BRACKEN_DIR")
            .env_remove("BRACKEN_AGENT")
            .env("BRACKEN_FULL_CHECK", "1")
            .env("BRACKEN_TEST_SERVED", "1")
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{args:?}: {err}");
        assert!(err.contains("read compared"), "{args:?} wasn't served and compared: {err}");
    }
}

fn json(dir: &Path, args: &[&str]) -> Value {
    serde_json::from_str(&bracken(dir, args)).unwrap()
}

/// The first id a write printed: the intent, of an intent and its relations.
fn first(ids: String) -> String {
    ids.lines().next().unwrap().to_owned()
}

/// `who` intends `target` with `bracken intend`, and the intent's id.
fn intend(dir: &Path, who: &str, target: &str, extra: &[&str]) -> String {
    let mut args = vec!["intend", target, "--as", who];
    args.extend_from_slice(extra);
    first(bracken(dir, &args))
}

/// An intent written by hand, as the convention allows any client to: a claim tagged `intent` with the
/// given expiry, refining `target` and written with `extra` (such as `--supersedes <id>`).
fn hand_intent(dir: &Path, who: &str, target: &str, until: SystemTime, extra: &[&str]) -> String {
    let until = format!("until:{}", humantime::format_rfc3339_seconds(until));
    let mut args =
        vec!["claim", "intent: by hand", "--tag", "intent", "--tag", &until, "--refines", target, "--as", who];
    args.extend_from_slice(extra);
    first(bracken(dir, &args))
}

fn from_now(secs: i64) -> SystemTime {
    let now = SystemTime::now();
    if secs >= 0 { now + Duration::from_secs(secs as u64) } else { now - Duration::from_secs(secs.unsigned_abs()) }
}

/// `show --json`'s winner on `target` under `extra` filters, or `None`.
fn winner(dir: &Path, target: &str, extra: &[&str]) -> Option<String> {
    let mut args = vec!["show", target, "--json"];
    args.extend_from_slice(extra);
    json(dir, &args)["winner"].as_str().map(str::to_owned)
}

/// The live intents `show --json` lists on `target`.
fn intents(dir: &Path, target: &str, extra: &[&str]) -> Vec<Value> {
    let mut args = vec!["show", target, "--json"];
    args.extend_from_slice(extra);
    json(dir, &args)["intents"].as_array().unwrap().clone()
}

fn intent<'a>(list: &'a [Value], id: &str) -> &'a Value {
    list.iter().find(|i| i["id"] == id).unwrap_or_else(|| panic!("{id} isn't live: {list:?}"))
}

fn ground(dir: &Path, who: &[&str]) {
    bracken(dir, &["init", "--name", "intents"]);
    for w in who {
        bracken(dir, &["id", "new", w]);
    }
}

/// Two agents intend the same task concurrently, each on its own replica. After a sync each way, both
/// replicas, which received the two intents in opposite orders, name the same winner: the intent with the
/// smaller id, as neither saw the other's. `status` agrees with `show`, and the text marks the winner.
#[test]
fn concurrent_intents_give_the_same_winner_on_two_replicas_with_different_arrival_order() {
    let tmp = tempfile::tempdir().unwrap();
    let (laptop, server) = (tmp.path().join("laptop"), tmp.path().join("server"));
    std::fs::create_dir_all(&laptop).unwrap();
    std::fs::create_dir_all(&server).unwrap();
    ground(&laptop, &["alice"]);
    let task = bracken(&laptop, &["claim", "task: parse dates", "--as", "alice"]);
    let bundle = tmp.path().join("seed.mrb");
    bracken(&laptop, &["export", bundle.to_str().unwrap()]);
    bracken(&server, &["join", bundle.to_str().unwrap()]);
    bracken(&server, &["id", "new", "bob"]);

    let alice = intend(&laptop, "alice", &task, &[]);
    let bob = intend(&server, "bob", &task, &[]);
    // Each replica holds its own first: the laptop alice's, the server bob's.
    assert_eq!(winner(&laptop, &task, &[]), Some(alice.clone()));
    assert_eq!(winner(&server, &task, &[]), Some(bob.clone()));
    bracken(&server, &["sync", "../laptop"]);

    let expected = std::cmp::min(&alice, &bob).clone();
    for dir in [&laptop, &server] {
        assert_eq!(winner(dir, &task, &[]), Some(expected.clone()), "{}", dir.display());
        let list = intents(dir, &task, &[]);
        assert_eq!(list.len(), 2);
        for i in &list {
            assert_eq!(i["root"], i["id"], "neither renews anything");
            assert_eq!(i["winner"], i["id"] == expected.as_str());
            assert_eq!(i["ignored"], Value::Null);
        }
        let status = json(dir, &["status", "--json"]);
        let row = status["claims"].as_array().unwrap().iter().find(|c| c["claim"]["id"] == task.as_str()).unwrap();
        assert_eq!(row["winner"], expected.as_str());
        assert_eq!(status["contenders"], Value::Null);

        let text = bracken(dir, &["show", &task]);
        let section = text.split("live intents:\ncontenders: any author\n").nth(1).unwrap_or_else(|| panic!("{text}"));
        let marked: Vec<&str> = section.lines().filter(|l| l.ends_with("[winner]")).collect();
        assert_eq!(marked.len(), 1, "{text}");
        assert!(marked[0].contains(&expected[..12]), "{text}");
        let compact = bracken(dir, &["status"]);
        assert!(compact.contains("live intents:\ncontenders: any author\n"), "{compact}");
        let marked: Vec<&str> = compact.lines().filter(|l| l.contains("[winner]")).collect();
        assert!(marked.len() == 1 && marked[0].starts_with("intent ") && marked[0].contains(&expected[..8]));
        let full = bracken(dir, &["status", "--full"]);
        assert!(full.starts_with("contenders: any author\n"), "{full}");
        assert_eq!(full.lines().filter(|l| l.contains("[winner]")).count(), 1, "{full}");
    }
}

/// An intent written after its author saw another's loses, whatever the ids: the earlier one's root is its
/// causal ancestor. Each way round, so the ids can't decide it.
#[test]
fn a_causally_later_intent_loses() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    ground(dir, &["alice", "bob"]);
    for (earlier, later) in [("alice", "bob"), ("bob", "alice")] {
        let task = bracken(dir, &["claim", &format!("task: {earlier} first"), "--as", "alice"]);
        let first = intend(dir, earlier, &task, &[]);
        let second = intend(dir, later, &task, &[]);
        assert_eq!(winner(dir, &task, &[]), Some(first.clone()), "{earlier} intended first");
        assert_eq!(intent(&intents(dir, &task, &[]), &second)["winner"], false);
    }
}

/// `intend --renew` supersedes the author's live intent with a new one that keeps its root, so a holder
/// who renews after someone else intended still holds the task. The superseded intent is no longer listed.
#[test]
fn a_renewal_keeps_its_rank() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    ground(dir, &["alice", "bob"]);
    let task = bracken(dir, &["claim", "task: parse dates", "--as", "alice"]);
    let alice = intend(dir, "alice", &task, &["--for", "30m"]);
    let bob = intend(dir, "bob", &task, &[]);
    assert_eq!(winner(dir, &task, &[]), Some(alice.clone()));

    // Labelled lines: the intent, its refines relation, then its supersedes relation to the old one.
    let out = run(dir, &["intend", &task, "--renew", "--for", "2h", "--touches", "src/dates.rs", "--as", "alice"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let lines: Vec<String> = String::from_utf8(out.stdout).unwrap().lines().map(str::to_owned).collect();
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert!(lines[0].starts_with("claim ") && lines[1].ends_with("(refines)") && lines[2].ends_with("(supersedes)"));
    let renewed = lines[0].split(' ').nth(1).unwrap().to_owned();
    let relation = lines[2].split(' ').nth(1).unwrap();
    let relation = json(dir, &["show", relation, "--json"]);
    assert_eq!((relation["body"]["from"].as_str(), relation["body"]["to"].as_str()), (Some(&*renewed), Some(&*alice)));

    let list = intents(dir, &task, &[]);
    let ids: Vec<&str> = list.iter().map(|i| i["id"].as_str().unwrap()).collect();
    assert_eq!(ids, [bob.as_str(), renewed.as_str()], "the old intent is superseded");
    let r = intent(&list, &renewed);
    assert_eq!(r["root"], alice.as_str());
    assert_eq!(r["winner"], true, "the renewal is later than bob's, but ranks by alice's first intent");
    assert_eq!(r["touches"], "src/dates.rs");
    assert_eq!(winner(dir, &task, &[]), Some(renewed.clone()));
    assert!(bracken(dir, &["show", &task]).contains(&format!("[winner] renews {}", &alice[..12])));

    // Renewing again keeps the same root, through both supersessions.
    let again = first(bracken(dir, &["intend", &task, "--renew", "--as", "alice"]));
    assert_eq!(intent(&intents(dir, &task, &[]), &again)["root"], alice.as_str());
    assert_eq!(winner(dir, &task, &[]), Some(again));
    served_matches_full(dir, &task, &[]);
    // bob renewing keeps bob's rank, which is still second.
    let bob2 = first(bracken(dir, &["intend", &task, "--renew", "--as", "bob"]));
    assert_eq!(intent(&intents(dir, &task, &[]), &bob2)["root"], bob.as_str());
    assert_eq!(intent(&intents(dir, &task, &[]), &bob2)["winner"], false);
}

/// The root walk stays on the task and on intents that were live when superseded. An intent that supersedes
/// an old intent on another task, a retracted intent, or one whose `until:` is before its own `until:` minus
/// `--max-for`, is its own root: written after bob's, it loses to bob's instead of winning outright.
#[test]
fn a_supersession_off_the_task_of_a_retracted_or_of_a_stale_intent_is_its_own_root() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    ground(dir, &["alice", "bob"]);

    // An old intent on another task, written before bob's intent on this one.
    let other = bracken(dir, &["claim", "task: format dates", "--as", "alice"]);
    let task = bracken(dir, &["claim", "task: parse dates", "--as", "alice"]);
    let elsewhere = intend(dir, "alice", &other, &[]);
    let bob = intend(dir, "bob", &task, &[]);
    let moved = hand_intent(dir, "alice", &task, from_now(3600), &["--supersedes", &elsewhere]);
    let list = intents(dir, &task, &[]);
    assert_eq!(intent(&list, &moved)["root"], moved.as_str(), "a supersession off the task doesn't step back");
    assert_eq!(winner(dir, &task, &[]), Some(bob.clone()));

    // A retracted intent on this task, written before bob's.
    let task = bracken(dir, &["claim", "task: print dates", "--as", "alice"]);
    let retracted = intend(dir, "alice", &task, &[]);
    bracken(dir, &["retract", &retracted, "--as", "alice"]);
    let bob = intend(dir, "bob", &task, &[]);
    let revived = hand_intent(dir, "alice", &task, from_now(3600), &["--supersedes", &retracted]);
    assert_eq!(intent(&intents(dir, &task, &[]), &revived)["root"], revived.as_str());
    assert_eq!(winner(dir, &task, &[]), Some(bob.clone()));

    // An intent on this task that had lapsed: its until is more than --max-for (4h) before the new one's.
    let task = bracken(dir, &["claim", "task: store dates", "--as", "alice"]);
    let lapsed = hand_intent(dir, "alice", &task, from_now(-3600), &[]);
    let bob = intend(dir, "bob", &task, &[]);
    let late = hand_intent(dir, "alice", &task, from_now(3 * 3600 + 50 * 60), &["--supersedes", &lapsed]);
    assert_eq!(intent(&intents(dir, &task, &[]), &late)["root"], late.as_str());
    assert_eq!(winner(dir, &task, &[]), Some(bob.clone()));
    // Under a reader's longer --max-for, the same two signed expiries are close enough, and the root steps
    // back: the walk reads only the two until: values and the reader's --max-for, never the clock.
    let wide = ["--max-for", "8h"];
    assert_eq!(intent(&intents(dir, &task, &wide), &late)["root"], lapsed.as_str());
    assert_eq!(winner(dir, &task, &wide), Some(late.clone()));
    served_matches_full(dir, &task, &[]);
    served_matches_full(dir, &task, &wide);
}

/// `--renew` refuses, writing nothing, when the author's intent on the task has expired by the writer's
/// clock or was retracted, or when there is none: that work is taken afresh, as a new contender.
#[test]
fn renew_refuses_an_expired_or_retracted_intent() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    ground(dir, &["alice", "bob"]);
    let task = bracken(dir, &["claim", "task: parse dates", "--as", "alice"]);
    let log = || bracken(dir, &["log", "--json"]);

    let before = log();
    let e = bracken_fails(dir, &["intend", &task, "--renew", "--as", "alice"]);
    assert!(e.contains("no intent") && e.contains("without --renew"), "{e}");
    assert_eq!(log(), before, "a refused renewal wrote something");

    let expired = hand_intent(dir, "alice", &task, from_now(-60), &[]);
    let before = log();
    let e = bracken_fails(dir, &["intend", &task, "--renew", "--as", "alice"]);
    assert!(e.contains("expired") && e.contains(&expired[..12]), "{e}");
    assert_eq!(log(), before, "a refused renewal wrote something");

    let retracted = intend(dir, "alice", &task, &[]);
    bracken(dir, &["retract", &retracted, "--as", "alice"]);
    let before = log();
    let e = bracken_fails(dir, &["intend", &task, "--renew", "--as", "alice"]);
    assert!(e.contains("retracted") && e.contains(&retracted[..12]), "{e}");
    assert_eq!(log(), before, "a refused renewal wrote something");

    // bob's live intent is no one else's to renew.
    intend(dir, "bob", &task, &[]);
    let e = bracken_fails(dir, &["intend", &task, "--renew", "--as", "alice"]);
    assert!(e.contains("retracted"), "{e}");
    // Taken afresh, it is a new contender, behind bob.
    let fresh = intend(dir, "alice", &task, &[]);
    assert_eq!(intent(&intents(dir, &task, &[]), &fresh)["root"], fresh.as_str());
    assert_eq!(intent(&intents(dir, &task, &[]), &fresh)["winner"], false);
}

/// `intend` refuses a `--for` beyond `--max-for` minus 5 minutes, so 3h55m by default, writing nothing.
#[test]
fn intend_refuses_a_for_beyond_max_for_minus_five_minutes() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    ground(dir, &["alice"]);
    let task = bracken(dir, &["claim", "task: parse dates", "--as", "alice"]);
    let before = bracken(dir, &["log", "--json"]);
    for (duration, max_for) in [("3h56m", "4h"), ("4h", "4h"), ("56m", "1h"), ("1s", "5m")] {
        let e = bracken_fails(dir, &["intend", &task, "--for", duration, "--max-for", max_for, "--as", "alice"]);
        assert!(e.contains("not recorded") && e.contains("--max-for") && e.contains("skew"), "{e}");
    }
    let e = bracken_fails(dir, &["intend", &task, "--for", "3h56m", "--as", "alice"]);
    assert!(e.contains("at most 3h 55m"), "{e}");
    assert_eq!(bracken(dir, &["log", "--json"]), before, "a refused intend wrote something");
    intend(dir, "alice", &task, &["--for", "3h55m"]);
    intend(dir, "alice", &task, &["--for", "55m", "--max-for", "1h"]);
    intend(dir, "alice", &task, &["--for", "7h", "--max-for", "8h"]);
}

/// An intent whose `until:` is more than `--max-for` after the reader's clock, and with `--contender` an
/// intent by anyone else, are still listed but don't contend: the next contender wins.
#[test]
fn an_until_beyond_max_for_and_a_non_contender_are_ignored() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    ground(dir, &["alice", "bob", "mallory"]);
    let task = bracken(dir, &["claim", "task: parse dates", "--as", "alice"]);
    // mallory squats first, until the year 2999.
    let squat = hand_intent(dir, "mallory", &task, from_now(1000 * 365 * 86400), &[]);
    let alice = intend(dir, "alice", &task, &[]);
    let bob = intend(dir, "bob", &task, &[]);

    let list = intents(dir, &task, &[]);
    assert_eq!(list.len(), 3, "an ignored intent is still listed");
    assert_eq!(intent(&list, &squat)["ignored"], "until beyond max-for");
    assert_eq!(winner(dir, &task, &[]), Some(alice.clone()));
    let text = bracken(dir, &["show", &task]);
    assert!(text.lines().any(|l| l.contains(&squat[..12]) && l.ends_with("[ignored: until beyond max-for]")), "{text}");
    // A reader with a long enough --max-for counts it, and it was first.
    assert_eq!(winner(dir, &task, &["--max-for", "2000y"]), Some(squat.clone()));

    // Only bob contends: alice's earlier intent is ignored.
    let only_bob = ["--contender", "bob"];
    let list = intents(dir, &task, &only_bob);
    assert_eq!(intent(&list, &alice)["ignored"], "not a contender");
    assert_eq!(winner(dir, &task, &only_bob), Some(bob.clone()));
    let shown = json(dir, &["show", &task, "--json", "--contender", "bob"]);
    assert_eq!(shown["contenders"].as_array().unwrap().len(), 1);
    let text = bracken(dir, &["show", &task, "--contender", "bob"]);
    assert!(text.contains("live intents:\ncontenders: bob\n"), "{text}");
    let status = json(dir, &["status", "--json", "--contender", "bob", "--contender", "alice"]);
    let row = status["claims"].as_array().unwrap().iter().find(|c| c["claim"]["id"] == task.as_str()).unwrap();
    assert_eq!(row["winner"], alice.as_str());
    assert!(bracken(dir, &["status", "--contender", "bob"]).contains("contenders: bob\n"));
    served_matches_full(dir, &task, &[]);
    served_matches_full(dir, &task, &only_bob);
    // An unknown contender is an error, as an unknown validator is.
    assert!(!bracken_fails(dir, &["show", &task, "--contender", "nobody"]).is_empty());
}

/// When the winner's intent expires, undelivered, the task is handed back: the next contender wins, and
/// with none left, nothing holds it and `status --all` lists it as idle again.
#[test]
fn expiry_hands_the_task_back() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    ground(dir, &["alice", "bob"]);
    let task = bracken(dir, &["claim", "task: parse dates", "--as", "alice"]);
    // Wide enough apart that a loaded machine reads each step before the next expiry: an until is written
    // to the whole second, so alice's can end up to a second sooner than --for says.
    let alice = intend(dir, "alice", &task, &["--for", "8s"]);
    let bob = intend(dir, "bob", &task, &["--for", "16s"]);
    assert_eq!(winner(dir, &task, &[]), Some(alice.clone()));
    let until_ms = |id: &str| json(dir, &["show", id, "--json"])["body"]["tags"][1].as_str().unwrap().to_owned();
    let wait_past = |id: &str| {
        let until = until_ms(id);
        let at = humantime::parse_rfc3339(until.strip_prefix("until:").unwrap()).unwrap();
        while SystemTime::now() <= at + Duration::from_millis(100) {
            std::thread::sleep(Duration::from_millis(200));
        }
    };
    wait_past(&alice);
    assert_eq!(winner(dir, &task, &[]), Some(bob.clone()), "alice's expiry hands the task to bob");
    wait_past(&bob);
    assert_eq!(winner(dir, &task, &[]), None);
    let status = json(dir, &["status", "--all", "--json"]);
    let idle: Vec<&str> =
        status["unimplemented"].as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap()).collect();
    assert!(idle.contains(&task.as_str()), "{status}");
}

/// `intend --touches` records `touches:<footprint>` after checking it as a footprint and as a tag: relative
/// '/'-separated paths joined by '+', or '*' alone, with no space, comma or control character. A refused
/// footprint writes nothing.
#[test]
fn touches_is_checked_before_anything_is_written() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    ground(dir, &["alice"]);
    let task = bracken(dir, &["claim", "task: parse dates", "--as", "alice"]);
    let before = bracken(dir, &["log", "--json"]);
    let seventeen = vec!["a"; 17].join("+");
    let long = "a/".repeat(130);
    for bad in [
        "",
        "/etc/passwd",
        "a/../b",
        "a//b",
        "./a",
        "a b",
        "a,b",
        "a\tb",
        "a\u{1b}[2Kb",
        "*+docs",
        "src/*",
        seventeen.as_str(),
        long.as_str(),
    ] {
        let e = bracken_fails(dir, &["intend", &task, "--touches", bad, "--as", "alice"]);
        assert!(e.contains("not recorded: --touches"), "{bad:?}: {e}");
        assert!(!e.contains('\u{1b}'), "an escape reached the terminal: {e:?}");
    }
    assert_eq!(bracken(dir, &["log", "--json"]), before, "a refused footprint wrote something");

    for good in ["crates/bracken/src+docs/cli.md", "*", "ledger/assets/cash"] {
        let i = intend(dir, "alice", &task, &["--touches", good]);
        let shown = json(dir, &["show", &i, "--json"]);
        let tags: Vec<&str> = shown["body"]["tags"].as_array().unwrap().iter().map(|t| t.as_str().unwrap()).collect();
        assert_eq!(tags[2], format!("touches:{good}"));
        assert_eq!(intent(&intents(dir, &task, &[]), &i)["touches"], good);
    }
}
