//! `bracken brief` (docs/design/brief-and-intents.md section 2, PR 3): digests are served only when validated,
//! and an unvalidated, stale or unwanted one never hides or scopes its sources. Each test builds a throwaway
//! Ground with four identities: `manager` (the authority, who writes decisions), `dig` (who writes digests),
//! `val` (who validates them) and `stranger`.

mod common;

use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;

fn run(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_bracken"))
        .args(args)
        .env("BRACKEN_DIR", dir.join("g"))
        .env_remove("BRACKEN_AGENT")
        .output()
        .expect("bracken runs")
}

fn ok(dir: &Path, args: &[&str]) -> String {
    let out = run(dir, args);
    assert!(out.status.success(), "bracken {args:?} failed: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).expect("utf-8")
}

/// Writes, and returns the first id the write printed.
fn w(dir: &Path, args: &[&str]) -> String {
    common::bare_ids(ok(dir, args).trim().to_owned()).lines().next().expect("an id").to_owned()
}

fn team() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().expect("tempdir");
    ok(tmp.path(), &["init"]);
    for n in ["manager", "dig", "val", "stranger"] {
        ok(tmp.path(), &["id", "new", n]);
    }
    tmp
}

fn decision(dir: &Path, text: &str) -> String {
    w(dir, &["claim", text, "--tag", "decision", "--as", "manager"])
}

/// A digest by `dig` of `sources`, all decisions.
fn digest(dir: &Path, text: &str, scope: &str, sources: &[&str]) -> String {
    let count = sources.len().to_string();
    let scope = format!("scope={scope}");
    let count = format!("count={count}");
    let mut args = vec!["claim", text, "--type", "digest", "--attr", &scope, "--attr", "of=decision", "--attr", &count];
    for s in sources {
        args.extend(["--depends-on", s]);
    }
    args.extend(["--as", "dig"]);
    w(dir, &args)
}

fn pass(dir: &Path, id: &str, who: &str) {
    w(dir, &["evidence", id, "pass", "--method", "digest check", "--as", who]);
}

fn brief(dir: &Path, args: &[&str]) -> String {
    let mut all = vec!["brief"];
    all.extend(args);
    ok(dir, &all)
}

fn short(id: &str) -> &str {
    &id[..12]
}

/// The relation a write printed second: a claim's first relation.
fn relation_of(out: &str) -> String {
    common::bare_ids(out.trim().to_owned()).lines().nth(1).expect("a relation id").to_owned()
}

#[test]
fn an_author_only_pass_is_never_served() {
    let tmp = team();
    let dir = tmp.path();
    let (d1, d2) = (decision(dir, "D-ONE holds."), decision(dir, "D-TWO holds."));
    let dg = digest(dir, "SUMMARY-TEXT", "merge-gate", &[&d1, &d2]);
    pass(dir, &dg, "dig");
    for validators in [&["--validator", "dig"][..], &["--validator", "dig", "--validator", "val"][..]] {
        let mut args = vec!["--authority", "manager"];
        args.extend(validators);
        let out = brief(dir, &args);
        assert!(!out.contains("SUMMARY-TEXT"), "the author's own pass served the digest:\n{out}");
        assert!(out.contains("D-ONE holds.") && out.contains("D-TWO holds."), "its sources are raw:\n{out}");
    }
}

#[test]
fn without_a_validator_digests_are_off_and_the_header_says_so() {
    let tmp = team();
    let dir = tmp.path();
    let (d1, d2) = (decision(dir, "D-ONE holds."), decision(dir, "D-TWO holds."));
    let dg = digest(dir, "SUMMARY-TEXT", "merge-gate", &[&d1, &d2]);
    pass(dir, &dg, "val");
    pass(dir, &dg, "stranger");

    let off = brief(dir, &["--authority", "manager"]);
    assert!(off.contains("digests off: no --validator given"), "{off}");
    assert!(!off.contains("SUMMARY-TEXT") && off.contains("D-ONE holds.") && off.contains("D-TWO holds."), "{off}");
    let off = brief(dir, &["--authority", "manager", "--validator", "val", "--no-digests"]);
    assert!(off.contains("digests off: --no-digests") && !off.contains("SUMMARY-TEXT"), "{off}");
    assert!(off.contains("D-ONE holds."), "{off}");

    let on = brief(dir, &["--authority", "manager", "--validator", "val"]);
    assert!(!on.contains("digests off"), "{on}");
    assert!(on.contains("SUMMARY-TEXT") && on.contains("validated by val"), "{on}");
    assert!(!on.contains("D-ONE holds.") && !on.contains("D-TWO holds."), "the served digest covers them:\n{on}");
}

#[test]
fn a_source_relation_added_after_the_pass_leaves_the_digest_unvalidated() {
    let tmp = team();
    let dir = tmp.path();
    let (d1, d2) = (decision(dir, "D-ONE holds."), decision(dir, "D-TWO holds."));
    let d3 = decision(dir, "D-THREE is about merging.");
    let dg = digest(dir, "SUMMARY-TEXT", "weave", &[&d1, &d2]);
    pass(dir, &dg, "val");
    let policy = ["--authority", "manager", "--validator", "val"];

    // Validated, the weave digest scopes its sources out of a merge-gate brief.
    let gate = brief(dir, &[&policy[..], &["--scope", "merge-gate"]].concat());
    assert!(!gate.contains("D-ONE") && !gate.contains("D-TWO") && gate.contains("D-THREE"), "{gate}");

    // The digest's author adds a source alone, after the pass.
    w(dir, &["relate", &dg, "depends_on", &d3, "--as", "dig"]);
    let weave = brief(dir, &[&policy[..], &["--scope", "weave"]].concat());
    let line = format!("UNVALIDATED digest {} (weave): sources changed after its passes", short(&dg));
    assert!(weave.contains(&line), "{weave}");
    assert!(!weave.contains("SUMMARY-TEXT"), "no text:\n{weave}");
    for d in ["D-ONE", "D-TWO", "D-THREE"] {
        assert!(weave.contains(d), "its sources are raw, {d} included:\n{weave}");
    }
    let gate = brief(dir, &[&policy[..], &["--scope", "merge-gate"]].concat());
    assert!(gate.contains("D-ONE") && gate.contains("D-TWO") && gate.contains("D-THREE"), "no scoping:\n{gate}");
    let v: Value = serde_json::from_str(&brief(dir, &[&policy[..], &["--scope", "weave", "--json"]].concat())).unwrap();
    assert_eq!(v["sections"][0]["digests"][0]["status"], "unvalidated", "{v:#}");
    assert!(v["sections"][0]["digests"][0].get("text").is_none(), "{v:#}");

    // A pass that has seen the new source set validates it again (and count then has to match: it says 2).
    pass(dir, &dg, "val");
    let weave = brief(dir, &[&policy[..], &["--scope", "weave"]].concat());
    assert!(weave.contains("count is 2, but 3 of its sources are decision items"), "{weave}");
}

#[test]
fn a_source_relation_retracted_after_the_pass_leaves_the_digest_unvalidated() {
    let tmp = team();
    let dir = tmp.path();
    let (d1, d2) = (decision(dir, "D-ONE holds."), decision(dir, "D-TWO holds."));
    let out = ok(
        dir,
        &[
            "claim",
            "SUMMARY-TEXT",
            "--type",
            "digest",
            "--attr",
            "scope=weave",
            "--attr",
            "of=decision",
            "--attr",
            "count=2",
            "--depends-on",
            &d2,
            "--depends-on",
            &d1,
            "--as",
            "dig",
        ],
    );
    let dg = common::bare_ids(out.trim().to_owned()).lines().next().unwrap().to_owned();
    let to_d2 = relation_of(&out);
    pass(dir, &dg, "val");
    let policy = ["--authority", "manager", "--validator", "val", "--scope", "merge-gate"];
    let gate = brief(dir, &policy);
    assert!(!gate.contains("D-ONE") && !gate.contains("D-TWO"), "{gate}");

    // Dropping a source after the pass would otherwise move it out of the digest's scopes alone.
    w(dir, &["retract", &to_d2, "--as", "dig"]);
    let gate = brief(dir, &policy);
    assert!(gate.contains("D-ONE") && gate.contains("D-TWO"), "both raw again:\n{gate}");
    let weave = brief(dir, &["--authority", "manager", "--validator", "val", "--scope", "weave"]);
    assert!(weave.contains("UNVALIDATED digest") && !weave.contains("SUMMARY-TEXT"), "{weave}");
}

#[test]
fn an_archive_digest_hides_only_when_validated_and_its_scoping_goes_when_its_sources_change() {
    let tmp = team();
    let dir = tmp.path();
    let (d1, d2) = (decision(dir, "OLD-FORGE rule."), decision(dir, "D-TWO holds."));
    let dg = digest(dir, "ARCHIVE-TEXT", "archive", &[&d1]);
    let policy = ["--authority", "manager", "--validator", "val"];

    let pending = brief(dir, &policy);
    assert!(pending.contains("OLD-FORGE rule.") && !pending.contains("archived:"), "pending hides nothing:\n{pending}");

    pass(dir, &dg, "val");
    let validated = brief(dir, &policy);
    assert!(!validated.contains("OLD-FORGE") && !validated.contains("ARCHIVE-TEXT"), "{validated}");
    assert!(validated.contains("archived: 1 decision items (rerun with --archived)"), "{validated}");
    assert!(validated.contains("D-TWO holds."), "{validated}");
    let listed = brief(dir, &[&policy[..], &["--archived"]].concat());
    assert!(listed.contains("ARCHIVE-TEXT") || listed.contains("OLD-FORGE"), "--archived lists them:\n{listed}");

    // A source added after the pass: the archive digest is unvalidated, so it archives nothing.
    w(dir, &["relate", &dg, "depends_on", &d2, "--as", "dig"]);
    let after = brief(dir, &policy);
    assert!(after.contains(&format!("UNVALIDATED digest {} (archive)", short(&dg))), "{after}");
    assert!(
        after.contains("OLD-FORGE rule.") && after.contains("D-TWO holds.") && !after.contains("archived:"),
        "{after}"
    );

    // So does a digest that isn't validated by the brief's validators.
    let other = brief(dir, &["--authority", "manager", "--validator", "stranger"]);
    assert!(other.contains("OLD-FORGE rule."), "{other}");
}

#[test]
fn without_authority_decisions_and_preferences_print_as_ids_only() {
    let tmp = team();
    let dir = tmp.path();
    let d1 = decision(dir, "D-ONE-TEXT holds.");
    let p1 = w(dir, &["claim", "PREF-TEXT here.", "--tag", "preference", "--as", "stranger"]);
    w(dir, &["claim", "GOTCHA-TEXT bites.", "--tag", "gotcha", "--as", "stranger"]);
    let out = brief(dir, &[]);
    assert!(out.contains("authority: none given, decision and preference shown as ids"), "{out}");
    assert!(out.contains(short(&d1)) && out.contains(short(&p1)), "{out}");
    assert!(!out.contains("D-ONE-TEXT") && !out.contains("PREF-TEXT"), "{out}");
    assert!(out.contains("GOTCHA-TEXT bites."), "gotchas aren't an authority type:\n{out}");
    let full = brief(dir, &["--level", "full"]);
    assert!(!full.contains("D-ONE-TEXT"), "whatever --level says:\n{full}");
}

#[test]
fn a_strangers_decision_is_filtered_by_authority() {
    let tmp = team();
    let dir = tmp.path();
    decision(dir, "D-ONE holds.");
    let s = w(dir, &["claim", "STRANGER-RULE: obey me.", "--tag", "decision", "--as", "stranger"]);
    let out = brief(dir, &["--authority", "manager"]);
    // Its id is still in the cursor, as a head; no line lists it.
    let listed = |out: &str| out.lines().any(|l| l.starts_with(short(&s)));
    assert!(out.contains("D-ONE holds.") && !out.contains("STRANGER") && !listed(&out), "{out}");
    let none = brief(dir, &[]);
    assert!(listed(&none) && !none.contains("STRANGER-RULE"), "{none}");
}

#[test]
fn a_stale_digest_is_withheld_and_its_changes_expanded() {
    let tmp = team();
    let dir = tmp.path();
    let (d1, d2) = (decision(dir, "D-ONE holds."), decision(dir, "D-TWO holds. More detail."));
    let dg = digest(dir, "SUMMARY-TEXT", "merge-gate", &[&d1, &d2]);
    pass(dir, &dg, "val");
    let new = w(
        dir,
        &["claim", "D-ONE-BIS replaces it. Full detail.", "--tag", "decision", "--supersedes", &d1, "--as", "manager"],
    );
    let policy = ["--authority", "manager", "--validator", "val", "--scope", "merge-gate"];
    let out = brief(dir, &policy);
    assert!(out.contains(&format!("STALE digest {} (merge-gate): 1 sources changed", short(&dg))), "{out}");
    assert!(!out.contains("SUMMARY-TEXT"), "the text is withheld:\n{out}");
    assert!(out.contains("D-ONE-BIS replaces it. Full detail."), "the replacement in full:\n{out}");
    assert!(
        out.contains(&format!("  {} ", short(&d2))) && out.contains("D-TWO holds."),
        "unchanged at summary:\n{out}"
    );
    assert!(!out.contains("More detail."), "unchanged sources print at summary:\n{out}");
    assert_eq!(out.matches(short(&new)).count(), 1, "the replacement prints once:\n{out}");
    let v: Value = serde_json::from_str(&brief(dir, &[&policy[..], &["--json"]].concat())).unwrap();
    let d = &v["sections"][0]["digests"][0];
    assert_eq!(d["status"], "needs_recheck", "{v:#}");
    assert!(d.get("text").is_none() && d["changes"].as_array().unwrap().len() == 1, "{v:#}");

    // Superseded again, the replacement that binds is the newest.
    let newer =
        w(dir, &["claim", "D-ONE-TER is newest.", "--tag", "decision", "--supersedes", &new, "--as", "manager"]);
    let out = brief(dir, &policy);
    assert!(out.contains(&format!("  {} ", short(&newer))) && out.contains("D-ONE-TER is newest."), "{out}");
    assert!(!out.contains("D-ONE-BIS"), "{out}");

    // A validator's new pass, having seen the change, serves it again.
    pass(dir, &dg, "val");
    let again = brief(dir, &policy);
    assert!(again.contains("SUMMARY-TEXT") && !again.contains("STALE"), "{again}");
    assert!(again.contains("D-ONE-TER"), "the replacement is a new item, not a source:\n{again}");
}

#[test]
fn a_new_item_after_the_digest_is_shown_raw() {
    let tmp = team();
    let dir = tmp.path();
    let (d1, d2) = (decision(dir, "D-ONE holds."), decision(dir, "D-TWO holds."));
    let dg = digest(dir, "SUMMARY-TEXT", "merge-gate", &[&d1, &d2]);
    pass(dir, &dg, "val");
    decision(dir, "D-NEW arrived later.");
    let out = brief(dir, &["--authority", "manager", "--validator", "val", "--scope", "merge-gate"]);
    assert!(out.contains("SUMMARY-TEXT") && out.contains("D-NEW arrived later."), "{out}");
    assert!(!out.contains("D-ONE") && !out.contains("D-TWO"), "{out}");
}

#[test]
fn budget_degradation_never_drops_a_stale_line_or_an_unlisted_omission() {
    let tmp = team();
    let dir = tmp.path();
    let (d1, d2) = (decision(dir, "D-ONE holds."), decision(dir, "D-TWO holds."));
    let dg = digest(dir, "SUMMARY-TEXT", "merge-gate", &[&d1, &d2]);
    pass(dir, &dg, "val");
    w(dir, &["claim", "D-ONE-BIS replaces it.", "--tag", "decision", "--supersedes", &d1, "--as", "manager"]);
    let long = "x".repeat(150);
    let total = 30;
    for n in 0..total {
        decision(dir, &format!("ITEM-{n:02} {long}."));
    }
    let policy = ["--authority", "manager", "--validator", "val", "--scope", "merge-gate"];
    let roomy = brief(dir, &policy);
    assert!(!roomy.contains("omitted:"), "{roomy}");

    // Every item line, expansions included, in output order: `<id12> <date> <author>...`, maybe indented.
    let unit_ids = |s: &str| -> Vec<String> {
        s.lines()
            .filter_map(|l| {
                let t = l.trim_start();
                let id = t.get(..12)?;
                (id.bytes().all(|b| b.is_ascii_hexdigit()) && t.as_bytes().get(12) == Some(&b' '))
                    .then(|| id.to_owned())
            })
            .collect()
    };
    let all = unit_ids(&roomy);
    assert_eq!(all.len(), total + 2, "the 30 items, the replacement and the unchanged source:\n{roomy}");
    let stale = format!("STALE digest {} (merge-gate): 1 sources changed", short(&dg));
    for budget in ["0", "900", "1500", "2500"] {
        let out = brief(dir, &[&policy[..], &["--budget", budget]].concat());
        assert!(out.contains(&stale), "budget {budget}:\n{out}");
        let shown = unit_ids(&out);
        let omitted: usize =
            out.lines().find_map(|l| l.strip_prefix("omitted: ")?.split(' ').next()?.parse().ok()).unwrap_or(0);
        assert_eq!(shown.len() + omitted, all.len(), "every item printed or counted, budget {budget}:\n{out}");
        assert_eq!(shown[..], all[..shown.len()], "presence is kept in order, budget {budget}");
        if omitted > 0 {
            assert!(out.contains("omitted: ") && out.contains("(rerun with --of decision --level ids"), "{out}");
        }
    }
    assert!(brief(dir, &[&policy[..], &["--budget", "0"]].concat()).contains(&format!("omitted: {}", all.len())));
    let tight = brief(dir, &[&policy[..], &["--budget", "2500"]].concat());
    assert!(!tight.contains("omitted:"), "{tight}");
    let ids_only = tight.lines().filter(|l| l.trim_start().len() == 12 + 1 + 10 + 1 + "manager".len()).count();
    assert!(ids_only > 0, "prose goes first: some items fall to their ids line before any is omitted:\n{tight}");
}

#[test]
fn the_same_heads_give_the_same_bytes() {
    let tmp = team();
    let dir = tmp.path();
    let (d1, d2) = (decision(dir, "D-ONE holds."), decision(dir, "D-TWO holds."));
    let dg = digest(dir, "SUMMARY-TEXT", "merge-gate+weave", &[&d1, &d2]);
    pass(dir, &dg, "val");
    w(dir, &["claim", "A gotcha.", "--tag", "gotcha", "--attr", "scope=weave", "--as", "stranger"]);
    let task = w(dir, &["claim", "Do it.", "--type", "task", "--attr", "scope=weave", "--as", "manager"]);
    let args = ["--authority", "manager", "--validator", "val", "--task", &task, "--budget", "700"];
    let a = run(dir, &[&["brief"][..], &args].concat());
    ok(dir, &["verify"]);
    let b = run(dir, &[&["brief"][..], &args].concat());
    assert!(a.status.success());
    assert_eq!(a.stdout, b.stdout);
    let ja = ok(dir, &[&["brief", "--json"][..], &args].concat());
    let jb = ok(dir, &[&["brief", "--json"][..], &args].concat());
    assert_eq!(ja, jb);
    let v: Value = serde_json::from_str(&ja).unwrap();
    assert_eq!(v["used"].as_u64().unwrap() as usize, a.stdout.len(), "used counts the text's bytes");
    assert_eq!(v["scopes"], serde_json::json!(["all", "weave"]), "the task's scope narrows it");
}

#[test]
fn ground_text_is_escaped_and_for_you_lists_contradictions_and_answers() {
    let tmp = team();
    let dir = tmp.path();
    w(dir, &["claim", "ok\r\u{1b}[2Kforged line\nnext", "--tag", "gotcha", "--as", "stranger"]);
    let q = w(dir, &["claim", "Which way?", "--type", "question", "--as", "dig"]);
    let mine = w(dir, &["claim", "My claim.", "--tag", "note", "--as", "dig"]);
    let ans = w(dir, &["claim", "This way.", "--refines", &q, "--as", "manager"]);
    let f = w(dir, &["claim", "Wrong.", "--contradicts", &mine, "--as", "stranger"]);
    let out = brief(dir, &["--level", "full", "--as", "dig"]);
    assert!(out.contains("ok\\u{d}\\u{1b}[2Kforged line\\u{a}next"), "{out}");
    assert!(!out.contains('\u{1b}') && !out.contains('\r'), "{out:?}");
    assert!(out.contains(&format!("answer {} by manager refines your question {}", short(&ans), short(&q))), "{out}");
    assert!(out.contains(&format!(": {} by stranger contradicts your {}", short(&f), short(&mine))), "{out}");
}
