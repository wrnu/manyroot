//! Git + Ground mode (task `976867d417b2`, the middle arm of decision `5bacd1da24d0` item 2's eval: Git vs
//! Git + Ground vs Weave; design answer `928a49b6f598`): git project mode's code substrate, unchanged, with a
//! Bracken Ground beside it as the agents' shared record of claims, relations, evidence and retractions.
//!
//! Each store holds two things in its own directory: git project mode's ([`GitProjectStore`]: the hub's bare
//! repository, or a copy's clone and working tree under `work/`) and a Ground replica under `.bracken/`, outside
//! the working tree the file tools reach. The hub's replica is initialised empty, with the setter's identity; a
//! copy's joins it and makes its own identity, so every agent signs with its own key, and the hub keeps only
//! contributions signed by the run's agents.
//!
//! A sync is git project mode's four transfers, then, only if they all succeeded, one Bracken sync session for
//! the Ground ([`SyncKind::TransfersAndSession`]), relayed through the driver as Bracken and Weave mode relay
//! theirs: `bracken serve --stdio` on the hub with the run's keys as its allow list and each agent's quotas,
//! deadline and byte budget. Each half is checked by its receiver before any of it is kept (git's bundle checks;
//! Bracken's signature and validity checks), so neither side reaches the other's files. A copy's setup takes one
//! export framed as [`frame`] holds it: the hub's git bundle and its Ground bundle, each checked as it is taken.
//!
//! The Ground tools are Bracken mode's, under names of their own (`ground_` and Bracken's name), with Bracken
//! mode's argument rules and its plan of each command ([`crate::bracken_mode::plan`]); `ground_brief` runs
//! `bracken brief`. bracken runs from its absolute path with a cleared environment, in the store's directory.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use crate::args::{Args, short};
use crate::bracken_mode::{BrackenMode, KINDS, RELATIONS, VERDICTS};
use crate::git_project::{GitProjectMode, GitProjectStore};
use crate::mode::{Mode, Session, Store, StoreConfig, SyncKind, ToolSpec, Transfer};
use crate::task::Task;

/// The mode's name, as the plan and the workers know it; `run --mode git-ground --project` picks it.
pub const NAME: &str = "git-ground";

/// The first bytes of a framed export ([`frame`]).
const MAGIC: &[u8] = b"git-ground export 1\n";

/// How long one Ground sync session may take, in seconds, and the bytes it may move: Bracken mode's.
const SYNC_DEADLINE: u32 = 60;
const SYNC_BUDGET: u64 = 32 * 1024 * 1024;

/// The bytes of output a brief aims at: well under any backend's bound on a tool result.
const BRIEF_BUDGET: usize = 12_000;
const LEVELS: [&str; 3] = ["ids", "summary", "full"];

/// The Ground tools that are Bracken mode's, each by its name here and Bracken mode's.
pub const GROUND: [(&str, &str); 7] = [
    ("ground_news", "news"),
    ("ground_log", "log"),
    ("ground_show", "show"),
    ("ground_claim", "claim"),
    ("ground_relate", "relate"),
    ("ground_evidence", "evidence"),
    ("ground_retract", "retract"),
];

pub struct GitGroundMode;

fn tool(name: &'static str, description: &'static str, properties: Value, required: &[&str]) -> ToolSpec {
    ToolSpec {
        name,
        description,
        input_schema: json!({"type": "object", "properties": properties, "required": required, "additionalProperties": false}),
    }
}

/// The Ground tools as agents see them.
pub fn ground_tools() -> Vec<ToolSpec> {
    let id = json!({"type": "string", "description": "A record id, or the first 8 or more of its hex digits if no other id starts with them"});
    let text = json!({"type": "string"});
    let tags = json!({"type": "array", "items": text});
    vec![
        tool(
            "ground_news",
            "Records that reached your copy of the shared record since your last ground_news call (all of them the first time), one line each: short id, author, kind and tags, and the statement. Those that concern you come first, under \"for you:\" (others' verdicts on your records and contradictions of them), then the rest; oldest first within each. When they don't fit one page, they come oldest first, a page at a time",
            json!({}),
            &[],
        ),
        tool(
            "ground_brief",
            "A short start-of-turn read of the shared record: for each tag in `of` (decision, gotcha, preference and reference if not given), the current claims with that tag, then what concerns you. level picks how much of each claim: ids, summary (the default: its first sentence) or full",
            json!({"of": tags, "level": {"type": "string", "enum": LEVELS}}),
            &[],
        ),
        tool(
            "ground_log",
            "Records in your copy of the shared record, oldest first, as JSON; filter by kind or tag. With current, leave out what was retracted and what its own author superseded",
            json!({"kind": {"type": "string", "enum": KINDS}, "tag": text, "current": {"type": "boolean"}}),
            &[],
        ),
        tool(
            "ground_show",
            "One record, with the evidence on it and the relations that point to it",
            json!({"id": id}),
            &["id"],
        ),
        tool(
            "ground_claim",
            "Add a claim to the shared record: a statement, with optional tags (such as decision, note or question) and claims of yours it replaces. Claims are where agents talk to each other: everyone can read them with ground_log",
            json!({"statement": text, "tags": tags, "supersedes": {"type": "array", "items": id}}),
            &["statement"],
        ),
        tool(
            "ground_relate",
            "Link two records: from is the subject, kind how it relates to to, for example a claim that contradicts another, or refines it",
            json!({"from": id, "kind": {"type": "string", "enum": RELATIONS}, "to": id, "note": text}),
            &["from", "kind", "to"],
        ),
        tool(
            "ground_evidence",
            "Record your pass or fail verdict on a record, such as a claim that a branch is ready; method says how you judged it, details what you found. With a fail, depends_on lists records the target needs, each recorded as a depends_on relation from your evidence",
            json!({"target": id, "verdict": {"type": "string", "enum": VERDICTS}, "method": text, "details": text, "depends_on": {"type": "array", "items": id}}),
            &["target", "verdict", "method"],
        ),
        tool(
            "ground_retract",
            "Withdraw one of your records, with a reason; it then no longer counts",
            json!({"target": id, "reason": text}),
            &["target"],
        ),
    ]
}

impl Mode for GitGroundMode {
    fn name(&self) -> &'static str {
        NAME
    }

    /// Git project mode's tools, word for word, then the Ground's.
    fn tools(&self, task: Task) -> Vec<ToolSpec> {
        let mut tools = GitProjectMode.tools(task);
        tools.extend(ground_tools());
        tools
    }

    fn sync_kind(&self) -> SyncKind {
        SyncKind::TransfersAndSession
    }

    fn open(&self, config: StoreConfig) -> Box<dyn Store> {
        Box::new(GitGroundStore::new(config))
    }
}

/// One export holding a git bundle and a Ground bundle: [`MAGIC`], the git bundle's length as 8 bytes big-endian,
/// the git bundle, then the Ground bundle.
pub fn frame(git: &[u8], ground: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(MAGIC.len() + 8 + git.len() + ground.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&(git.len() as u64).to_be_bytes());
    out.extend_from_slice(git);
    out.extend_from_slice(ground);
    out
}

/// A framed export's two parts, `(git, ground)`; an error for anything [`frame`] didn't make.
pub fn unframe(bytes: &[u8]) -> Result<(&[u8], &[u8]), String> {
    let rest = bytes.strip_prefix(MAGIC).ok_or("the hub's export isn't a git and Ground export")?;
    let (len, rest) = rest.split_at_checked(8).ok_or("the hub's export is cut short")?;
    let len = u64::from_be_bytes(len.try_into().expect("8 bytes"));
    let len = usize::try_from(len).ok().filter(|&n| n <= rest.len()).ok_or("the hub's export is cut short")?;
    let (git, ground) = rest.split_at(len);
    if git.is_empty() || ground.is_empty() {
        return Err("the hub's export lacks its git or its Ground part".into());
    }
    Ok((git, ground))
}

pub struct GitGroundStore {
    config: StoreConfig,
    git: GitProjectStore,
    /// Bracken mode's store on the same directory: its replica is `.bracken/`, its files its own.
    ground: Box<dyn Store>,
}

impl GitGroundStore {
    pub fn new(config: StoreConfig) -> GitGroundStore {
        GitGroundStore {
            git: GitProjectStore::new(config.clone()),
            ground: BrackenMode::ONE_PASS.open(config.clone()),
            config,
        }
    }

    fn replica(&self) -> PathBuf {
        self.config.dir.join(".bracken")
    }

    /// Runs `bracken --dir <own replica> <argv>` in the store's directory, with an empty environment.
    fn bracken(&mut self, argv: &[String], stdin: Option<&[u8]>) -> Result<Vec<u8>, String> {
        let child = Command::new(&self.config.bracken)
            .arg("--dir")
            .arg(self.replica())
            .args(argv)
            .env_clear()
            .current_dir(&self.config.dir)
            .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("starting bracken: {e}"))?;
        let out = crate::mode::communicate(child, stdin).map_err(|e| format!("running bracken: {e}"))?;
        if out.status.success() {
            Ok(out.stdout)
        } else {
            let err = String::from_utf8_lossy(&out.stderr);
            Err(format!("bracken {}: {}", argv.first().map_or("", String::as_str), short(err.trim())))
        }
    }

    fn save(&self, file: &str, text: &str) -> Result<(), String> {
        std::fs::write(self.config.dir.join(file), text).map_err(|e| format!("writing {file}: {e}"))
    }

    /// A new identity for this store, named as the store signs; its public key, saved as `key.txt`.
    fn new_identity(&mut self) -> Result<String, String> {
        let key = self.bracken(&["id".into(), "new".into(), "--".into(), self.config.identity.clone()], None)?;
        let key = String::from_utf8_lossy(&key).trim().to_string();
        self.save("key.txt", &key)?;
        Ok(key)
    }

    /// The hub's Ground: empty, with the setter's identity, which signs nothing.
    fn setup_hub_ground(&mut self) -> Result<Value, String> {
        self.bracken(&["init".into(), "--name=hub".into()], None)?;
        let key = self.new_identity()?;
        self.save("setter.txt", &key)?;
        Ok(json!({"key": key}))
    }

    /// A copy's Ground: the hub's joined, after Bracken checks it, which must hold nothing yet: before any agent
    /// has written, the hub's holds no contribution. Then this agent's own identity.
    fn setup_copy_ground(&mut self, bundle: &[u8]) -> Result<String, String> {
        let path = self.config.dir.join("join.mrb");
        std::fs::write(&path, bundle).map_err(|e| format!("writing the Ground bundle: {e}"))?;
        let joined = self.bracken(&["join".into(), "--".into(), path.to_string_lossy().into_owned()], None);
        let _ = std::fs::remove_file(&path);
        joined?;
        let log = self.bracken(&["log".into(), "--json".into()], None)?;
        let log: Value = serde_json::from_slice(&log).map_err(|e| format!("bracken printed bad JSON: {e}"))?;
        if log.as_array().is_none_or(|l| !l.is_empty()) {
            return Err("the hub's Ground as joined must hold no contribution".into());
        }
        // No setter's claim states anything here: the task is git project mode's. The file says so for the
        // Bracken store's readers.
        self.save("setter.txt", "")?;
        self.new_identity()
    }

    /// The `ground_brief` tool: `bracken brief` as this agent, within [`BRIEF_BUDGET`].
    fn brief(&mut self, args: &Value) -> Result<Value, String> {
        let a = Args::new(args, &["of", "level"])?;
        let level = a.choice_opt("level", &LEVELS)?.unwrap_or("summary");
        let mut argv = vec![
            "brief".to_string(),
            format!("--as={}", self.config.identity),
            format!("--budget={BRIEF_BUDGET}"),
            format!("--level={level}"),
        ];
        argv.extend(a.tags("of")?.into_iter().map(|t| format!("--of={t}")));
        // Every author here is one of the run's agents (the hub keeps no one else's), so each one's decisions and
        // preferences count, in full: without an authority bracken prints them as ids only.
        let log = self.bracken(&["log".into(), "--json".into()], None)?;
        let log: Value = serde_json::from_slice(&log).map_err(|e| format!("bracken printed bad JSON: {e}"))?;
        let authors: std::collections::BTreeSet<&str> = log
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| r["author"].as_str())
            .filter(|k| k.len() == 64 && k.bytes().all(|b| b.is_ascii_hexdigit()))
            .collect();
        argv.extend(authors.into_iter().map(|k| format!("--authority={k}")));
        let out = self.bracken(&argv, None)?;
        Ok(json!({"output": String::from_utf8_lossy(&out)}))
    }
}

/// Bracken mode's name for Ground tool `name`, if it is one.
fn bracken_tool(name: &str) -> Option<&'static str> {
    GROUND.iter().find(|(ours, _)| *ours == name).map(|(_, theirs)| *theirs)
}

impl Store for GitGroundStore {
    fn project(&mut self, data: &Value) -> Result<Value, String> {
        self.git.project(data)
    }

    fn peers(&mut self, keys: &[String]) -> Result<Value, String> {
        let mut out = self.git.peers(keys)?;
        out["peers"] = json!(keys.len());
        Ok(out)
    }

    fn releases(&self) -> Option<usize> {
        self.git.releases()
    }

    fn setup(&mut self, hub_export: Option<&[u8]>) -> Result<Value, String> {
        match hub_export {
            None => {
                let mut out = self.git.setup(None)?;
                out["ground"] = self.setup_hub_ground()?;
                Ok(out)
            }
            Some(bytes) => {
                let (git, ground) = unframe(bytes)?;
                self.git.setup(Some(git))?;
                let key = self.setup_copy_ground(ground)?;
                Ok(json!({"key": key}))
            }
        }
    }

    /// The hub's main and its Ground, whole, framed: what a new copy starts from.
    fn export(&mut self) -> Result<Vec<u8>, String> {
        let git = self.git.export()?;
        let ground = self.bracken(&["export".into(), "-".into()], None)?;
        Ok(frame(&git, &ground))
    }

    fn import(&mut self, _bytes: &[u8]) -> Result<Value, String> {
        Err("this store syncs by push and fetch, then a Ground session".into())
    }

    fn push(&mut self) -> Result<Transfer, String> {
        self.git.push()
    }

    fn receive(&mut self, session: &Session, push: Transfer) -> Result<Value, String> {
        self.git.receive(session, push)
    }

    fn send(&mut self, session: &Session, have: &Value) -> Result<Transfer, String> {
        self.git.send(session, have)
    }

    fn fetch(&mut self, answer: Transfer) -> Result<Value, String> {
        self.git.fetch(answer)
    }

    fn sync_client(&mut self, socket: &Path, relay: &Path) -> Result<Value, String> {
        crate::bracken_mode::sync_client(
            &self.config.bracken,
            &self.replica(),
            &self.config.dir,
            socket,
            relay,
            SYNC_DEADLINE,
            SYNC_BUDGET,
        )
    }

    fn sync_server(&mut self, socket: &Path, session: &Session) -> Result<Value, String> {
        crate::bracken_mode::sync_server(
            &self.config.bracken,
            &self.replica(),
            &self.config.dir,
            socket,
            session,
            SYNC_DEADLINE,
            SYNC_BUDGET,
        )
    }

    fn tool(&mut self, name: &str, args: &Value) -> Result<Value, String> {
        if name == "ground_brief" {
            return self.brief(args);
        }
        match bracken_tool(name) {
            Some(theirs) => self.ground.tool(theirs, args),
            None => self.git.tool(name, args),
        }
    }

    fn tree_files(&mut self) -> Result<Vec<(String, Vec<u8>)>, String> {
        self.git.tree_files()
    }

    fn own_main(&mut self) -> Result<Vec<(String, Vec<u8>)>, String> {
        self.git.own_main()
    }

    fn release_changes(&mut self, release: usize) -> Result<Value, String> {
        self.git.release_changes(release)
    }

    fn line_head(&mut self) -> Result<Value, String> {
        self.git.line_head()
    }

    fn integrated(&mut self) -> Result<Vec<(String, String)>, String> {
        self.git.integrated()
    }

    fn record(&mut self, tool: &str, args: &Value, result: &Value) -> Result<Value, String> {
        self.git.record(tool, args, result)
    }

    fn record_sync(&mut self) -> Result<Value, String> {
        self.git.record_sync()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_framed_export_splits_back_and_nothing_else_does() {
        let framed = frame(b"git bytes", b"ground bytes");
        assert_eq!(unframe(&framed), Ok((&b"git bytes"[..], &b"ground bytes"[..])));
        assert!(unframe(b"git bytes").is_err(), "no magic");
        assert!(unframe(&framed[..MAGIC.len() + 4]).is_err(), "a cut length");
        let mut long = framed.clone();
        long[MAGIC.len()..MAGIC.len() + 8].copy_from_slice(&u64::MAX.to_be_bytes());
        assert!(unframe(&long).is_err(), "a length past the end");
        assert!(unframe(&frame(b"", b"ground")).is_err() && unframe(&frame(b"git", b"")).is_err(), "a part missing");
    }

    /// Git project mode's tools come first, word for word; the Ground's have names of their own, none of git
    /// project mode's, and each Bracken-mode-backed one is a tool Bracken mode has.
    #[test]
    fn the_tools_are_git_project_modes_then_the_grounds() {
        let git = GitProjectMode.tools(Task::Phase1);
        let all = GitGroundMode.tools(Task::Phase1);
        assert_eq!(serde_json::to_value(&all[..git.len()]).ok(), serde_json::to_value(&git).ok());
        let ground: Vec<&str> = all[git.len()..].iter().map(|t| t.name).collect();
        assert_eq!(ground.len(), GROUND.len() + 1);
        assert!(ground.iter().all(|n| n.starts_with("ground_") && !git.iter().any(|g| g.name == *n)));
        let bracken = BrackenMode::ONE_PASS.tools(Task::Phase1);
        for (_, theirs) in GROUND {
            assert!(bracken.iter().any(|t| t.name == theirs), "{theirs} is Bracken mode's");
        }
        assert!(ground.contains(&"ground_brief"));
    }
}
