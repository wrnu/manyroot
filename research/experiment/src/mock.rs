//! The mock backend: plays an agent's turn with scripted moves, through the
//! same MCP tool calls a model would make (design section 3, Turns), so a
//! whole run can be checked without a model.
//!
//! Each turn the mock implements one function it hasn't yet (usually with a
//! correct program, sometimes a wrong one), checks up to two implementations
//! by others and records the result (Bracken evidence, Git reviews), and keeps
//! what it has done in its private notes. In Git mode it works on a branch per
//! function, opens a PR, merges what is approved and passes CI, and brings its
//! own PRs up to date when they conflict with `main`. In CRDT mode it writes the
//! definition into its module file, checks it, and adds a line to the shared notes.
//!
//! Phase 2's mock does more ([`Moves`]), in every mode. It writes the open
//! contracts' members, and after each wave it rewrites what it wrote that the
//! released specs change: the targets, `clamp3`'s callers and the contracts'
//! members. Some agents leave an interacting pair unsettled, writing one change's
//! obvious fix. Now and then an agent breaks a function it wrote and mends it
//! the turn after. In Bracken mode a rewrite retracts the agent's earlier
//! artifact; in Git mode it goes on a branch from `main` with a PR, or onto the
//! function's own branch while that PR is open. Phase 1's moves are as they ran.
//!
//! In Weave mode, a project run, the mock reads the task, brings its tree up to the line's head, writes a
//! module of its own into the package, runs the public tests, proposes its tree, and integrates its own
//! proposal. In lockstep no two integrations meet, so the line never forks. Otherwise two agents' turns can
//! each integrate onto the same head and fork it: the next turn settles the fork by integrating one head's
//! tree with every head as a parent (losing the other's changes, as a mock may), and an integration the
//! line refuses leaves its proposal open.
//!
//! In both project modes, after reading the task, an agent takes the first item no one has taken (task
//! `cb6a40559593`), unless it is the run's one integrator; it writes its own module whatever it holds. Where
//! [`MockBackend::breaks`] says, an agent also breaks the package's import, so the public tests fail: an agent
//! whose integration then reports main broken checks that integrating others' work is refused, repairs main, and
//! checks the repair reports it sound again, before it integrates anything else (task `b0a9769a48da`).
//!
//! In git project mode it reads the task the same way and writes the same module, on its own main where it
//! may update main, else on a branch of the turn, from `origin/main`, whose integration it asks for. An agent
//! that updates main merges `origin/main` first, and with one integrator, every open request's branch too; then
//! its sync pushes main. A main the hub refuses as no fast-forward (agents not in lockstep) is merged with
//! `origin/main` and pushed again once.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use bracken_demo::rng::Rng;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::candidates::phase2::UNSETTLED;
use crate::candidates::{candidates, correct_programs};
use crate::driver::{Backend, socket_error};
use crate::task::{Spec, Task, Version, change_tag};

pub struct MockBackend {
    /// The task the run gives its agents.
    pub task: Task,
    pub seed: u64,
    /// Chance that an implementation is a known-wrong program.
    pub wrong_rate: f64,
    /// Talk through `bracken-experiment shim` at this path, as Claude Code would, instead of the socket directly.
    pub shim: Option<PathBuf>,
    /// Append made-up token usage here, in the rows Claude Code's backend writes: one message per tool call,
    /// then the turn's settled total.
    pub usage: Option<PathBuf>,
    /// Phase 2's moves beyond Phase 1's.
    pub moves: Moves,
    /// Play agent-turns one at a time ([`Backend::lockstep`]), so a run is the same every time.
    pub lockstep: bool,
    /// A project run's one integrator, if its integrator setting names one: the others only propose.
    pub integrator: Option<usize>,
    /// Where the mock's harness, as Pi does, refuses a call to a name the shim doesn't offer (process
    /// `dc2dd9647315` (1)): `(agent, turn, first)`, before the turn's first tool call if `first`, so that call's
    /// result names the tools, else after its last, so the hint opens the agent's next turn.
    pub unknown_at: Vec<(usize, u32, bool)>,
    /// How many calls each place in `unknown_at` makes.
    pub unknown_each: u32,
    /// Those calls, counted, and their hints not yet given.
    pub unknown: crate::backend::UnknownCalls,
    /// Each hint an agent was given: `(agent, turn, hint)`, on a tool result or opening its turn.
    pub hinted: std::sync::Mutex<Vec<(usize, u32, String)>>,
    /// A project run's `(agent, turn)` that also breaks the package's import ([`BREAK_LINE`]), so main breaks once
    /// it is integrated.
    pub breaks: Option<(usize, u32)>,
    /// What it appends to break it: [`BREAK_LINE`] unless given, such as [`EXIT_LINE`].
    pub break_line: &'static str,
    /// A project run's turn in which every builder also appends its own line ([`shared_line`]) to the package's
    /// `__init__.py`, so their work conflicts there and the integrator settles it keeping both: through the
    /// three-way view in Weave (markers, then take tree), through git's conflict markers in git project mode.
    pub conflicts: Option<u32>,
    /// With [`MockBackend::conflicts`]: the integrator doesn't settle a builder's work that conflicts but leaves it
    /// open, and the builder brings it up to date with main once its turn opens with the driver's notice of it (task
    /// `33ac510f7d4c`).
    pub leaves_conflicts: bool,
    /// `(agent, turn)`s that list the tools and make no call, as a turn that ends at once or whose every model call
    /// fails would: a notice due then waits for a turn that makes one (finding `0220fc3d2c7e`).
    pub silent: Vec<(usize, u32)>,
    /// A run's events file: in a run without lockstep, each builder ends its turn `t` (from 2) only once it shows
    /// the integrator ended turn `t - 1`, so the builder's next turn starts after the integrator's notices of that
    /// turn are published (finding `2d5c6f3e6a67`). Builders still play while the integrator plays.
    pub paced_by: Option<PathBuf>,
}

/// How long a paced builder waits for the integrator's turn to end ([`MockBackend::paced_by`]).
const PACE_LIMIT: std::time::Duration = std::time::Duration::from_secs(1800);

/// What a project turn does of [`MockBackend::conflicts`]: whether this agent appends its [`shared_line`] this
/// turn, and whether the integrator leaves conflicting work open for its builder ([`MockBackend::leaves_conflicts`]).
#[derive(Clone, Copy)]
struct Sharing {
    shares: bool,
    leaves: bool,
}

/// The driver's notice that work of the agent's own conflicts with main, if its turn opened with one.
fn conflict_notice(c: &Client) -> Option<&str> {
    c.hints.iter().map(String::as_str).find(|h| h.starts_with("Your proposal ") || h.starts_with("Your request "))
}

/// The line agent `agent` appends to its package's `__init__.py` in [`MockBackend::conflicts`]'s turn.
pub fn shared_line(agent: usize) -> String {
    format!("# agent {agent} was here\n")
}

/// The line an agent that breaks main appends to its package's `__init__.py`, and its integrator takes out.
pub const BREAK_LINE: &str = "raise ImportError(\"broken on purpose\")\n";

/// A break the public tests can't report on: the import ends the test runner's process before it says anything.
pub const EXIT_LINE: &str = "import os; os._exit(3)  # broken on purpose\n";

/// The name the mock's agents call that the shim doesn't offer: the one e3wb's agent made up.
pub const UNKNOWN_TOOL: &str = "mcp__experiment__give_up_item";

impl Default for MockBackend {
    fn default() -> MockBackend {
        MockBackend {
            task: Task::Phase1,
            seed: 0,
            wrong_rate: 0.0,
            shim: None,
            usage: None,
            moves: Moves::RUN,
            lockstep: false,
            integrator: None,
            unknown_at: Vec::new(),
            unknown_each: 1,
            unknown: crate::backend::UnknownCalls::default(),
            hinted: std::sync::Mutex::new(Vec::new()),
            breaks: None,
            break_line: BREAK_LINE,
            conflicts: None,
            leaves_conflicts: false,
            silent: Vec::new(),
            paced_by: None,
        }
    }
}

/// Phase 2's scripted moves beyond Phase 1's (Phase 1's mock ignores them).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Moves {
    /// Chance per turn that an agent breaks one of its correct functions, to mend it the turn after.
    pub break_rate: f64,
    /// Every n-th agent (agents n - 1, 2n - 1, ...) leaves the interacting pairs unsettled; 0 for none.
    pub unsettled_every: usize,
    /// The most of its own functions an agent rewrites in a turn.
    pub rewrites_per_turn: usize,
}

impl Moves {
    /// A full mock run's.
    pub const RUN: Moves = Moves { break_rate: 0.1, unsettled_every: 5, rewrites_per_turn: 3 };
    /// Everyone settles and nothing breaks: every function follows the waves.
    pub const PLAIN: Moves = Moves { break_rate: 0.0, unsettled_every: 0, rewrites_per_turn: 3 };

    fn unsettled(&self, agent: usize) -> bool {
        self.unsettled_every > 0 && agent % self.unsettled_every == self.unsettled_every - 1
    }
}

/// The longest the mock waits for one reply: past any turn's limit, so a turn the driver stopped serving without a
/// reply fails instead of waiting for ever.
const REPLY_LIMIT: std::time::Duration = std::time::Duration::from_secs(3600);

/// A minimal MCP client over newline-delimited JSON-RPC.
pub struct Client {
    /// The driver's lines, read on their own thread so a reply is waited for at most [`REPLY_LIMIT`].
    lines: std::sync::mpsc::Receiver<std::io::Result<String>>,
    writer: Box<dyn Write + Send>,
    next: u64,
    /// Tool calls made so far.
    pub calls: u32,
    /// Each call's tool and the size of its arguments.
    pub asked: Vec<(String, usize)>,
    /// Text a result carried beyond its first block: a hint naming the tools.
    pub hints: Vec<String>,
    _child: Option<std::process::Child>,
    /// The driver's socket, where the client is connected to it directly: shut down when the client is dropped,
    /// since the reading thread holds it open too.
    socket: Option<UnixStream>,
}

impl Drop for Client {
    fn drop(&mut self) {
        if let Some(s) = &self.socket {
            let _ = s.shutdown(std::net::Shutdown::Both);
        }
    }
}

impl Client {
    pub fn connect(socket: &Path, shim: Option<&Path>) -> Result<Client, String> {
        let mut direct = None;
        let (reader, writer, child): (Box<dyn Read + Send>, Box<dyn Write + Send>, _) = match shim {
            None => {
                let s = UnixStream::connect(socket).map_err(|e| socket_error("connecting to", socket, &e))?;
                direct = Some(s.try_clone().map_err(|e| e.to_string())?);
                (Box::new(s.try_clone().map_err(|e| e.to_string())?), Box::new(s), None)
            }
            Some(bin) => {
                let mut child = Command::new(bin)
                    .arg("shim")
                    .arg("--socket")
                    .arg(socket)
                    .env_clear()
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .spawn()
                    .map_err(|e| format!("starting the shim: {e}"))?;
                let r = child.stdout.take().ok_or("no shim stdout")?;
                let w = child.stdin.take().ok_or("no shim stdin")?;
                (Box::new(r), Box::new(w), Some(child))
            }
        };
        let (send, lines) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(reader);
            loop {
                let mut line = String::new();
                let read = reader.read_line(&mut line).map(|_| line);
                let ended = !matches!(&read, Ok(l) if !l.is_empty());
                if send.send(read).is_err() || ended {
                    return;
                }
            }
        });
        let mut c = Client {
            lines,
            writer,
            next: 1,
            calls: 0,
            asked: Vec::new(),
            hints: Vec::new(),
            _child: child,
            socket: direct,
        };
        c.request(
            "initialize",
            json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "mock"}}),
        )?;
        c.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))?;
        Ok(c)
    }

    fn send(&mut self, msg: &Value) -> Result<(), String> {
        writeln!(self.writer, "{msg}").and_then(|()| self.writer.flush()).map_err(|e| e.to_string())
    }

    pub fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next;
        self.next += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))?;
        let line = match self.lines.recv_timeout(REPLY_LIMIT) {
            Ok(Ok(line)) if !line.is_empty() => line,
            Ok(Ok(_)) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                return Err(format!("the driver ended the connection before replying to {method}"));
            }
            Ok(Err(e)) => return Err(e.to_string()),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                return Err(format!("no reply to {method} within {} s", REPLY_LIMIT.as_secs()));
            }
        };
        let reply: Value = serde_json::from_str(&line).map_err(|e| format!("bad reply: {e}"))?;
        if reply["id"] != id {
            return Err("reply out of order".into());
        }
        match reply.get("error") {
            Some(e) => Err(e.to_string()),
            None => Ok(reply["result"].clone()),
        }
    }

    /// Calls a tool; its result text as JSON, or the tool's error.
    pub fn tool(&mut self, name: &str, args: Value) -> Result<Value, String> {
        self.calls += 1;
        self.asked.push((name.to_string(), args.to_string().len()));
        let r = self.request("tools/call", json!({"name": name, "arguments": args}))?;
        let text = r["content"][0]["text"].as_str().unwrap_or_default().to_string();
        let more = r["content"].as_array().into_iter().flatten().skip(1);
        self.hints.extend(more.filter_map(|b| b["text"].as_str().map(str::to_string)));
        if r["isError"].as_bool().unwrap_or(true) {
            return Err(text);
        }
        Ok(serde_json::from_str(&text).unwrap_or(Value::String(text)))
    }
}

/// What a mock agent remembers between turns, in its notes.
#[derive(Default, Serialize, Deserialize)]
struct Memory {
    implemented: Vec<String>,
    mine: Vec<String>,
    checked: Vec<String>,
    /// Git mode: my PRs, by number, with their branches.
    prs: Vec<(u64, String)>,
    /// Phase 2: each function this agent wrote, with what it last wrote (absent in Phase 1's notes).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    written: Vec<Written>,
}

/// A function the agent wrote, the program it last wrote, and, in Bracken mode, that artifact.
#[derive(Clone, Default, Serialize, Deserialize)]
struct Written {
    function: String,
    program: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    artifact: Option<String>,
}

/// The next function to implement: low layers first, spread across agents.
fn next_spec(task: Task, memory: &Memory, agent: usize) -> Option<&'static Spec> {
    let todo: Vec<_> = task.specs().iter().filter(|s| !memory.implemented.iter().any(|d| d == s.name)).collect();
    if !task.waves().is_empty() {
        // Phase 2's 90 functions: agent k takes the lowest of every fifth from k, so two agents share each
        // share, then anyone's.
        let share = |s: &&&Spec| task.specs().iter().position(|t| t.name == s.name).is_some_and(|i| i % 5 == agent % 5);
        return todo.iter().find(share).or(todo.first()).copied();
    }
    todo.get(agent % 3).or(todo.first()).copied()
}

fn first_line(v: &Value) -> String {
    v["output"].as_str().unwrap_or_default().lines().next().unwrap_or_default().trim().to_string()
}

impl MockBackend {
    /// What `agent` means `function` to be under `version`: the correct program, or, for an agent that
    /// leaves the interacting pairs unsettled, one change's obvious fix once both of a pair apply.
    fn intended(&self, agent: usize, function: &str, version: Version) -> String {
        if self.moves.unsettled(agent) {
            let fix = UNSETTLED.iter().filter(|u| u.pair.iter().all(|c| version.has(*c)));
            if let Some((_, p)) = fix.flat_map(|u| u.programs).find(|(f, _)| *f == function) {
                return p.to_string();
            }
        }
        correct_programs(self.task, version)[function].to_string()
    }

    /// A new function's program: usually what the agent intends, sometimes a known-wrong one.
    fn first_program(&self, agent: usize, spec: &Spec, version: Version, rng: &mut Rng) -> String {
        if rng.chance(self.wrong_rate) {
            candidates(self.task, spec.name).wrong[0].to_string()
        } else {
            self.intended(agent, spec.name, version)
        }
    }

    /// Phase 2: this turn's rewrites of the agent's own functions, lowest layer first. First those whose
    /// last program isn't what the agent now intends (a wave changed them, or it was wrong); with none,
    /// now and then a break of a right one.
    fn rewrites(&self, agent: usize, turn: u32, memory: &Memory, version: Version) -> Vec<(&'static Spec, String)> {
        let mut out: Vec<(&'static Spec, String)> = Vec::new();
        for spec in self.task.specs() {
            let Some(w) = memory.written.iter().find(|w| w.function == spec.name) else { continue };
            let want = self.intended(agent, spec.name, version);
            if w.program != want && out.len() < self.moves.rewrites_per_turn {
                out.push((spec, want));
            }
        }
        // Its own stream, so a break never shifts the other moves' draws.
        let mut rng = Rng::derive(self.seed ^ 0x6272_6561_6b73, (agent as u64) << 16 | u64::from(turn));
        if out.is_empty() && !memory.written.is_empty() && rng.chance(self.moves.break_rate) {
            let w = &memory.written[rng.below(memory.written.len())];
            let spec = self.task.spec_named(&w.function).expect("a function of the task");
            out.push((spec, candidates(self.task, spec.name).wrong[0].to_string()));
        }
        out
    }
}

/// Records that the agent wrote `program` for `function`, with its artifact in Bracken mode.
fn wrote(memory: &mut Memory, function: &str, program: &str, artifact: Option<String>) {
    match memory.written.iter_mut().find(|w| w.function == function) {
        Some(w) => (w.program, w.artifact) = (program.to_string(), artifact),
        None => memory.written.push(Written { function: function.into(), program: program.into(), artifact }),
    }
}

impl Backend for MockBackend {
    fn lockstep(&self) -> bool {
        self.lockstep
    }

    fn unknown_hint(&self, agent: &str) -> Option<String> {
        self.unknown.take_hint(agent)
    }

    fn unknown_calls(&self) -> u64 {
        self.unknown.total()
    }

    fn unknown_since(&self, agent: &str) -> u32 {
        self.unknown.take_count(agent)
    }

    fn turn(&self, agent: usize, name: &str, turn: u32, socket: &Path) -> Result<(), String> {
        let hinted = |hint: &str| {
            self.hinted.lock().unwrap_or_else(|e| e.into_inner()).push((agent, turn, hint.trim().to_string()));
        };
        // A hint the last turn ended before giving opens this one, as a harness backend's turn message.
        let opened = self.unknown.turn_message(name, "");
        if !opened.is_empty() {
            hinted(&opened);
        }
        if self.unknown_at.contains(&(agent, turn, true)) {
            (0..self.unknown_each).for_each(|_| self.unknown.note(name, UNKNOWN_TOOL));
        }
        let mut c = Client::connect(socket, self.shim.as_deref())?;
        let played = if self.silent.contains(&(agent, turn)) {
            c.request("tools/list", json!({})).map(|_| ())
        } else {
            self.play(&mut c, agent, name, turn)
        };
        for hint in &c.hints {
            hinted(hint);
        }
        let asked = std::mem::take(&mut c.asked);
        drop(c);
        if let (Some(events), Some(n)) = (&self.paced_by, self.integrator)
            && n != agent
            && turn >= 2
        {
            wait_for_turn_end(events, &format!("agent-{n}"), turn - 1)?;
        }
        if self.unknown_at.contains(&(agent, turn, false)) {
            (0..self.unknown_each).for_each(|_| self.unknown.note(name, UNKNOWN_TOOL));
        }
        match &self.usage {
            Some(path) => usage(path, name, turn, &asked).and(played),
            None => played,
        }
    }
}

/// Waits until `events` shows `agent` ended turn `turn`.
fn wait_for_turn_end(events: &Path, agent: &str, turn: u32) -> Result<(), String> {
    let start = std::time::Instant::now();
    loop {
        let text = std::fs::read_to_string(events).unwrap_or_default();
        let ended = text
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .any(|e| e["event"] == "turn_end" && e["agent"] == agent && e["data"]["turn"] == turn);
        if ended {
            return Ok(());
        }
        if start.elapsed() > PACE_LIMIT {
            return Err(format!("{agent} didn't end turn {turn}"));
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

/// Appends a turn's made-up usage: each call a message whose context grows with the turn, written as
/// step 6's backend writes it, a row per content block (a text block, then the call), each with the
/// message's usage.
fn usage(path: &Path, name: &str, turn: u32, asked: &[(String, usize)]) -> Result<(), String> {
    let mut rows = String::new();
    let (mut input, mut output) = (0, 0);
    for (k, (tool, bytes)) in asked.iter().enumerate() {
        let (i, o) = (2000 + 300 * k, 60 + bytes / 4);
        for tools in [vec![], vec![format!("mcp__experiment__{tool}")]] {
            let row = json!({"agent": name, "turn": turn, "message": format!("m{k}"), "model": "mock", "input": i,
                "cache_read": 8000, "cache_write": 400, "output_at_least": o, "tools": tools});
            rows.push_str(&format!("{row}\n"));
        }
        (input, output) = (input + i, output + o);
    }
    let n = asked.len();
    rows.push_str(&format!(
        "{}\n",
        json!({"agent": name, "turn": turn, "ended": "success", "input": input, "cache_read": 8000 * n,
            "cache_write": 400 * n, "output": output})
    ));
    // One append per turn, so concurrent agents' rows don't interleave.
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| format!("opening {}: {e}", path.display()))?;
    file.write_all(rows.as_bytes()).map_err(|e| format!("writing {}: {e}", path.display()))
}

impl MockBackend {
    fn play(&self, c: &mut Client, agent: usize, name: &str, turn: u32) -> Result<(), String> {
        let mut rng = Rng::derive(self.seed, (agent as u64) << 16 | u64::from(turn));
        let tools = c.request("tools/list", json!({}))?;
        let has = |tool: &str| tools["tools"].as_array().is_some_and(|t| t.iter().any(|t| t["name"] == tool));
        let notes = c.tool("notes_read", json!({}))?;
        let noted = notes["notes"].as_str().unwrap_or_default().to_string();
        let breaks = (self.breaks == Some((agent, turn))).then_some(self.break_line);
        let mended = self.break_line;
        let shares = self.conflicts == Some(turn) && self.integrator.is_some_and(|n| n != agent);
        let shares = Sharing { shares, leaves: self.leaves_conflicts };
        if has("request_integration") {
            if has("ground_claim") {
                ground_turn(c, agent, turn)?;
            }
            return git_project_turn(c, agent, turn, self.integrator, &noted, (breaks, mended), shares);
        }
        if has("propose") {
            return weave_turn(c, agent, turn, self.integrator, &noted, (breaks, mended), shares);
        }
        let mut memory: Memory = serde_json::from_str(notes["notes"].as_str().unwrap_or_default()).unwrap_or_default();
        if has("replace") && !has("pr_open") {
            self.crdt_turn(c, agent, name, turn, &mut rng, &mut memory)?;
            let text = serde_json::to_string(&memory).map_err(|e| e.to_string())?;
            c.tool("notes_write", json!({"text": text}))?;
            c.tool("sync", json!({}))?;
            return Ok(());
        }
        if has("pr_open") {
            self.git_turn(c, agent, turn, &mut rng, &mut memory)?;
            let text = serde_json::to_string(&memory).map_err(|e| e.to_string())?;
            c.tool("notes_write", json!({"text": text}))?;
            c.tool("sync", json!({}))?;
            return Ok(());
        }
        if !has("log") {
            return Err(format!("{name}: no log tool"));
        }

        // Bracken's own views, where the mode has them (task `541b6f3db130`).
        if has("news") {
            c.tool("news", json!({}))?;
            c.tool("status", json!({}))?;
        }
        let changes = c.tool("log", json!({"tag": "change", "current": true}))?;
        let seen: Vec<&str> = changes
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|e| e["body"]["tags"].as_array().into_iter().flatten())
            .filter_map(Value::as_str)
            .collect();
        let version = self
            .task
            .changes()
            .iter()
            .filter(|ch| seen.contains(&change_tag(ch.change)))
            .fold(Version::ORIGINAL, |v, ch| v.with(ch.change));
        let specs = c.tool("log", json!({"tag": "spec", "current": true}))?;
        let spec_id = |function: &str| {
            specs
                .as_array()
                .into_iter()
                .flatten()
                .rev()
                .find(|e| e["body"]["tags"].as_array().is_some_and(|t| t.iter().any(|t| t == function)))
                .and_then(|e| e["id"].as_str())
                .map(str::to_string)
        };

        let implement = |c: &mut Client, spec: &Spec, program: &str| -> Result<String, String> {
            let content = format!("def {} {} : {program}\n", spec.name, spec.arity);
            let artifact = first_line(&c.tool("artifact", json!({"function": spec.name, "content": content}))?);
            let to = spec_id(spec.name).ok_or_else(|| format!("{name}: no spec claim for {}", spec.name))?;
            c.tool(
                "relate",
                // A short id where the tools take one: the spec claim's first 8 digits.
                json!({"from": artifact, "kind": "implements", "to": if has("news") { &to[..8] } else { &to }, "note": format!("turn {turn}")}),
            )?;
            Ok(artifact)
        };
        let phase2 = !self.task.waves().is_empty();
        if phase2 {
            // Rewrite what the specs or a mistake changed, retracting the artifact it replaces.
            for (spec, program) in self.rewrites(agent, turn, &memory, version) {
                let old = memory.written.iter().find(|w| w.function == spec.name).and_then(|w| w.artifact.clone());
                let artifact = implement(c, spec, &program)?;
                if let Some(old) = old {
                    // Already gone if another call retracted it; that refusal is expected.
                    let _ = c.tool("retract", json!({"target": old, "reason": "rewritten"}));
                }
                wrote(&mut memory, spec.name, &program, Some(artifact.clone()));
                memory.mine.push(artifact);
            }
        }

        // Implement one function not done yet.
        if let Some(spec) = next_spec(self.task, &memory, agent) {
            let program = if phase2 {
                self.first_program(agent, spec, version, &mut rng)
            } else if rng.chance(self.wrong_rate) {
                candidates(self.task, spec.name).wrong[0].to_string()
            } else {
                correct_programs(self.task, version)[spec.name].to_string()
            };
            let artifact = implement(c, spec, &program)?;
            if phase2 {
                wrote(&mut memory, spec.name, &program, Some(artifact.clone()));
            }
            memory.implemented.push(spec.name.to_string());
            memory.mine.push(artifact);
        }

        // Check up to two implementations by others.
        let artifacts = c.tool("log", json!({"kind": "artifact", "current": true}))?;
        let mut others: Vec<String> = artifacts
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|e| e["id"].as_str())
            .filter(|id| !memory.mine.iter().any(|m| m == id) && !memory.checked.iter().any(|m| m == id))
            .map(str::to_string)
            .collect();
        if phase2 {
            // Rewrites keep coming: check the newest first, so the backlog doesn't hold up the latest.
            others.reverse();
        }
        for id in others.iter().take(2) {
            let result = c.tool("check", json!({"id": id}))?;
            let verdict = if result["ok"].as_bool().unwrap_or(false) { "pass" } else { "fail" };
            let details = result["details"].as_str().unwrap_or_default().to_string();
            c.tool(
                "evidence",
                json!({"target": id, "verdict": verdict, "method": "public check", "details": details}),
            )?;
            memory.checked.push(id.clone());
        }

        let text = serde_json::to_string(&memory).map_err(|e| e.to_string())?;
        c.tool("notes_write", json!({"text": text}))?;
        c.tool("sync", json!({}))?;
        Ok(())
    }
}

/// One Weave-mode turn of a project run (see the module's doc). With one `integrator`, any other agent only
/// proposes, and the integrator integrates every open proposal, its own with them.
fn weave_turn(
    c: &mut Client,
    agent: usize,
    turn: u32,
    integrator: Option<usize>,
    notes: &str,
    (breaks, mended): (Option<&str>, &str),
    sharing: Sharing,
) -> Result<(), String> {
    let task = read_task(c, agent, turn)?;
    let took = take_an_item(c, agent, &task, integrator, notes)?;
    let head = c.tool("head", json!({}))?;
    let heads: Vec<String> = head["heads"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|h| h["decision"].as_str().map(str::to_string))
        .collect();
    if heads.len() > 1 {
        // Each agent writes its own files, so the heads' merge never conflicts.
        let merged = c.tool("merge", json!({}))?;
        if merged["conflicts"].as_array().is_some_and(|c| !c.is_empty()) {
            return Err(format!("the heads' merge conflicts: {merged}"));
        }
        c.tool("integrate", json!({"note": format!("agent {agent} settles the fork")}))?;
    } else if heads.first().map(String::as_str) != head["base"].as_str() {
        c.tool("update", json!({}))?;
    }
    let module = write_own_module(c, agent, turn, breaks)?;
    if sharing.shares {
        append_shared(c, agent)?;
    }
    if conflict_notice(c).is_some() {
        // Its last proposal conflicts with main: redone onto the line's head, which the tree now is, its module
        // and shared line with this turn's work, then proposed again.
        let last = notes.split_once(" proposed ").map(|(_, m)| m.split(TOOK).next().unwrap_or(m).trim());
        if let Some(path) = last.filter(|m| m.ends_with(".py")) {
            let value = path.rsplit_once("_turn_").and_then(|(_, t)| t.trim_end_matches(".py").parse::<u32>().ok());
            let value = value.ok_or_else(|| format!("no turn in {path}"))? * 10 + agent as u32;
            c.tool("write_file", json!({"path": path, "text": format!("VALUE = {value}\n")}))?;
        }
        let init = package_init(c)?;
        if !tree_text(c, &init)?.contains(&shared_line(agent)) {
            append_shared(c, agent)?;
        }
    }
    let proposed = c.tool("propose", json!({"summary": format!("agent {agent}'s module of turn {turn}")}))?;
    let proposal = proposed["proposal"].as_str().ok_or("propose gave no proposal")?.to_string();
    if integrator.is_some_and(|n| n != agent) {
        c.tool("notes_write", json!({"text": format!("turn {turn}: proposed {module}{took}")}))?;
        c.tool("sync", json!({}))?;
        return Ok(());
    }
    // The integrator takes every open proposal, at most the 8 one call may name, its own first.
    let mut proposals = vec![proposal];
    if integrator.is_some() {
        let open = c.tool("proposals", json!({}))?;
        let ids = open["proposals"].as_array().into_iter().flatten().filter_map(|p| p["proposal"].as_str());
        for id in ids {
            if proposals.len() < crate::args::MAX_TAGS && !proposals.iter().any(|p| p == id) {
                proposals.push(id.to_string());
            }
        }
    }
    // Refused if the line forked under it: the proposal stays open, for later. Any other failure is the turn's,
    // so it names its real step (task 61c34b3c2704).
    let integrate = json!({"proposals": proposals, "note": format!("agent {agent}'s turn {turn}")});
    let tried = match c.tool("integrate", integrate.clone()) {
        // Builders' work that conflicts, left open for them: the rest integrated without it.
        Err(e) if e.contains("conflicts with no resolution") && sharing.leaves => {
            integrate_leaving_conflicts(c, agent, turn, proposals, e)
        }
        // Builders' work that conflicts: settled keeping both sides, through the three-way view, then integrated.
        Err(e) if e.contains("conflicts with no resolution") => {
            settle_through_markers(c, &proposals, &e)?;
            c.tool("integrate", integrate.clone())
        }
        other => other,
    };
    match tried {
        Ok(done) if done["main_tests"]["broken"] == true => {
            // Main broke: integrating more is refused until it is repaired, through the agent's own tree.
            let refused = refused_while_broken(&done["main_tests"], c.tool("integrate", integrate))?;
            c.tool("update", json!({}))?;
            if refused && holds_break(c, mended)? {
                unbreak(c, mended)?;
                let repaired = c.tool("integrate", json!({"note": format!("agent {agent} repairs main")}))?;
                sound_again(&repaired)?;
            }
        }
        Ok(_) => {
            c.tool("update", json!({}))?;
        }
        Err(e) if e.contains("is forked") => {}
        Err(e) => return Err(e),
    }
    c.tool("notes_write", json!({"text": format!("turn {turn}: wrote {module}{took}")}))?;
    c.tool("sync", json!({}))?;
    Ok(())
}

/// The Ground's part of a git-ground turn, before its git work (task `976867d417b2`): reads what's new and a brief,
/// retracts its own earlier note, checks and passes another agent's current note, and states its own, which
/// refines the one it passed: every Ground tool, each turn, so a run shows each moves between agents with syncs.
fn ground_turn(c: &mut Client, agent: usize, turn: u32) -> Result<(), String> {
    c.tool("ground_news", json!({}))?;
    if turn > 1 {
        let brief = c.tool("ground_brief", json!({"of": ["note"], "level": "full"}))?;
        if !brief["output"].as_str().is_some_and(|b| b.contains("== note ==")) {
            return Err(format!("the brief has no notes: {brief}"));
        }
    }
    let log = c.tool("ground_log", json!({"tag": "note", "current": true}))?;
    let rows = log.as_array().cloned().ok_or_else(|| format!("ground_log isn't a list: {log}"))?;
    let mine = format!("agent-{agent} ");
    let statement = |r: &Value| r["body"]["statement"].as_str().unwrap_or_default().to_string();
    for r in rows.iter().filter(|r| statement(r).starts_with(&mine)) {
        c.tool("ground_retract", json!({"target": r["id"], "reason": format!("turn {turn}'s note replaces it")}))?;
    }
    let other = rows.iter().find(|r| !statement(r).starts_with(&mine)).map(|r| r["id"].clone());
    if let Some(id) = &other {
        c.tool("ground_show", json!({"id": id}))?;
        let pass =
            json!({"target": id, "verdict": "pass", "method": "read", "details": format!("agent-{agent} read it")});
        c.tool("ground_evidence", pass)?;
    }
    let statement = format!("agent-{agent} works on its turn-{turn} module");
    let written = c.tool("ground_claim", json!({"statement": statement, "tags": ["note"]}))?;
    let id = written["output"].as_str().and_then(|o| o.lines().next()).ok_or_else(|| format!("no id: {written}"))?;
    if let Some(to) = other {
        c.tool("ground_relate", json!({"from": id, "kind": "refines", "to": to}))?;
    }
    Ok(())
}

/// One git-project-mode turn of a project run (see the module's doc).
fn git_project_turn(
    c: &mut Client,
    agent: usize,
    turn: u32,
    integrator: Option<usize>,
    notes: &str,
    (breaks, mended): (Option<&str>, &str),
    sharing: Sharing,
) -> Result<(), String> {
    let task = read_task(c, agent, turn)?;
    let took = take_an_item(c, agent, &task, integrator, notes)?;
    if let Some(notice) = conflict_notice(c).map(str::to_string) {
        bring_up_to_date(c, agent, turn, &notice)?;
    }
    let updates_main = integrator.is_none_or(|n| n == agent);
    let branch = if updates_main { "main".to_string() } else { format!("agent-{agent}-turn-{turn}") };
    let status = c.tool("status", json!({}))?;
    if status["branch"] != "main" {
        c.tool("switch", json!({"branch": "main"}))?;
    }
    if updates_main {
        c.tool("merge", json!({"ref": "origin/main"}))?;
    } else {
        c.tool("switch", json!({"branch": branch, "create": true}))?;
    }
    let module = write_own_module(c, agent, turn, breaks)?;
    if sharing.shares {
        append_shared(c, agent)?;
    }
    let committed = c.tool("commit", json!({"message": format!("agent {agent}'s module of turn {turn}")}))?;
    if committed["main_tests"]["broken"] == true {
        // Its own commit broke its main: every commit on main is tested, as every Weave integration is. Merging an
        // open request is then refused until it is repaired.
        let open = c.tool("requests", json!({}))?;
        let mut refused = true;
        if let Some(r) = open["requests"].as_array().and_then(|r| r.first()) {
            refused = refused_while_broken(&committed["main_tests"], c.tool("merge", json!({"ref": r["branch"]})))?;
        }
        if refused && holds_break(c, mended)? {
            unbreak(c, mended)?;
            let repaired = c.tool("commit", json!({"message": format!("agent {agent} repairs main")}))?;
            sound_again(&repaired)?;
        }
    }
    let diff = c.tool("diff", json!({"against": "origin/main"}))?;
    if !diff["files"].as_array().is_some_and(|f| f.iter().any(|f| f["path"] == module.as_str())) {
        return Err(format!("the diff against origin/main leaves out {module}: {diff}"));
    }
    if !updates_main {
        c.tool("request_integration", json!({"branch": branch, "summary": format!("agent {agent}'s turn {turn}")}))?;
        c.tool("notes_write", json!({"text": format!("turn {turn}: asked for {module}{took}")}))?;
        c.tool("sync", json!({}))?;
        return Ok(());
    }
    if integrator.is_some() {
        let open = c.tool("requests", json!({}))?;
        for r in open["requests"].as_array().into_iter().flatten() {
            // Looks at what the branch brings to main first, as the prompt asks (finding a236e7206344).
            let review = c.tool("diff", json!({"against": "origin/main", "to": r["branch"]}))?;
            let files = review["files"].as_array().map_or(0, Vec::len);
            if files == 0 || review["diff"].as_str().is_some_and(|d| d.contains("\n-VALUE")) {
                return Err(format!("the review of {} shows no change, or it inverted: {review}", r["branch"]));
            }
            // Each agent writes its own files; a conflict comes only from MockBackend::conflicts' shared line, and
            // is settled keeping both sides, as git leaves it, then committed.
            let mut merged = c.tool("merge", json!({"ref": r["branch"]}))?;
            if merged["merged"] == false && sharing.leaves {
                // Left open for its builder, who is told of it.
                c.tool("merge", json!({"abort": true}))?;
                continue;
            }
            if merged["merged"] == false {
                settle_git_conflicts(c, &merged)?;
                merged = c.tool("commit", json!({"message": format!("agent {agent} merges {}", r["branch"])}))?;
            } else if merged["merged"] != true {
                return Err(format!("merging {} failed: {merged}", r["branch"]));
            }
            if merged["main_tests"]["broken"] == true {
                // Main broke: merging more is refused until it is repaired, on main itself.
                let refused =
                    refused_while_broken(&merged["main_tests"], c.tool("merge", json!({"ref": r["branch"]})))?;
                if refused && holds_break(c, mended)? {
                    unbreak(c, mended)?;
                    let repaired = c.tool("commit", json!({"message": format!("agent {agent} repairs main")}))?;
                    sound_again(&repaired)?;
                }
            }
        }
    }
    let synced = c.tool("sync", json!({}))?;
    if synced["main"].as_str().is_some_and(|m| m.contains("fast-forward")) {
        c.tool("merge", json!({"ref": "origin/main"}))?;
        let again = c.tool("sync", json!({}))?;
        if again["main"] != "updated" && again["main"] != "up to date" {
            return Err(format!("main wasn't updated: {again}"));
        }
    } else if synced["main"] != "updated" {
        return Err(format!("main wasn't updated: {synced}"));
    }
    c.tool("notes_write", json!({"text": format!("turn {turn}: wrote {module}{took}")}))?;
    c.tool("sync", json!({}))?;
    Ok(())
}

/// Integrates `proposals` but those that conflict, which stay open for their builders: integrating stopped at
/// `error`'s, so it is left out and the rest tried again.
fn integrate_leaving_conflicts(
    c: &mut Client,
    agent: usize,
    turn: u32,
    mut proposals: Vec<String>,
    mut error: String,
) -> Result<Value, String> {
    loop {
        let prefix = error
            .strip_prefix("merging proposal ")
            .and_then(|r| r.split_once(' '))
            .map(|(p, _)| p.to_string())
            .ok_or_else(|| format!("no proposal named in {error}"))?;
        proposals.retain(|p| !p.starts_with(&prefix));
        if proposals.is_empty() {
            return Ok(json!({}));
        }
        match c.tool("integrate", json!({"proposals": proposals, "note": format!("agent {agent}'s turn {turn}")})) {
            Err(e) if e.contains("conflicts with no resolution") => error = e,
            other => return other,
        }
    }
}

/// A git builder told its request conflicts with main (`notice`) brings that branch up to date: merges origin/main
/// into it, settles each conflict keeping both sides, commits and asks for its integration again.
fn bring_up_to_date(c: &mut Client, agent: usize, turn: u32, notice: &str) -> Result<(), String> {
    let prefix = format!("Your request origin/agent-{agent}/");
    let branch = notice
        .strip_prefix(&prefix)
        .and_then(|r| r.split_once(' '))
        .map(|(b, _)| b.to_string())
        .ok_or_else(|| format!("the notice names no branch of agent {agent}'s: {notice}"))?;
    c.tool("switch", json!({"branch": branch}))?;
    let merged = c.tool("merge", json!({"ref": "origin/main"}))?;
    if merged["merged"] == false {
        settle_git_conflicts(c, &merged)?;
        c.tool("commit", json!({"message": format!("agent {agent} brings {branch} up to date in turn {turn}")}))?;
    }
    c.tool("request_integration", json!({"branch": branch, "summary": format!("agent {agent}'s {branch}, again")}))?;
    Ok(())
}

/// An integration tried while main is broken, as `report` said, must be refused as such: whether it was. Only where
/// `report` said main was untested may it go through instead, once the driver's retest shows main sound (the run
/// that didn't report may have been slow, not broken): then there's nothing to repair.
fn refused_while_broken(report: &Value, tried: Result<Value, String>) -> Result<bool, String> {
    match tried {
        Err(e) if e.contains("main is broken") && e.contains("Repair it before you integrate anything else") => {
            Ok(true)
        }
        Ok(v) if report["untested"].is_string() && v["main_tests"]["broken"] == false => Ok(false),
        other => Err(format!("an integration onto a broken main wasn't refused as such: {other:?}")),
    }
}

/// `path`'s text in the working tree, as read_file shows it less its line numbers.
fn tree_text(c: &mut Client, path: &str) -> Result<String, String> {
    let read = c.tool("read_file", json!({"path": path}))?;
    // Each line as read_file numbers it: five places for its number, then two spaces.
    Ok(read["text"].as_str().unwrap_or_default().lines().map(|l| format!("{}\n", l.get(7..).unwrap_or(""))).collect())
}

/// Appends agent `agent`'s [`shared_line`] to its package's `__init__.py`.
fn append_shared(c: &mut Client, agent: usize) -> Result<(), String> {
    let init = package_init(c)?;
    let text = tree_text(c, &init)?;
    c.tool("write_file", json!({"path": init, "text": format!("{text}{}", shared_line(agent))}))?;
    Ok(())
}

/// `text` with its conflict markers taken out, keeping both sides and dropping the base: diff3 style
/// (`<<<<<<<`, `|||||||` then the base, `=======`, `>>>>>>>`) or git's plain style.
fn both_sides(text: &str) -> String {
    let mut out = String::new();
    let mut in_base = false;
    for line in text.split_inclusive('\n') {
        if line.starts_with("|||||||") {
            in_base = true;
        } else if line.starts_with("=======") {
            in_base = false;
        } else if !(line.starts_with("<<<<<<<") || line.starts_with(">>>>>>>") || in_base) {
            out.push_str(line);
        }
    }
    out
}

/// Settles each conflict integrating `proposals` stopped at (`error`, its rows) keeping both sides: each row must
/// show its regions' three sides, then take markers writes the file with them, the agent takes the markers out,
/// and take tree settles it from the working tree.
fn settle_through_markers(c: &mut Client, proposals: &[String], error: &str) -> Result<(), String> {
    let rows: Value = error
        .split_once(": [")
        .and_then(|(_, r)| r.split_once("]. Settle"))
        .and_then(|(r, _)| serde_json::from_str(&format!("[{r}]")).ok())
        .ok_or_else(|| format!("the conflicts' rows didn't parse: {error}"))?;
    for row in rows.as_array().into_iter().flatten() {
        let path = row["path"].as_str().ok_or("a conflict row names no path")?;
        let region = &row["regions"][0];
        if !(region["base"].is_string() && region["into"].is_string() && region["from"].is_string()) {
            return Err(format!("the conflict in {path} doesn't show its three sides: {row}"));
        }
        let resolve = |take: &str| json!({"proposals": proposals, "path": path, "take": take});
        c.tool("resolve", resolve("markers"))?;
        let marked = tree_text(c, path)?;
        c.tool("write_file", json!({"path": path, "text": both_sides(&marked)}))?;
        c.tool("resolve", resolve("tree"))?;
    }
    Ok(())
}

/// Settles each file a git merge left conflicted (`merged`, its result) keeping both sides.
fn settle_git_conflicts(c: &mut Client, merged: &Value) -> Result<(), String> {
    for path in merged["conflicts"].as_array().into_iter().flatten() {
        let path = path.as_str().or_else(|| path["path"].as_str()).ok_or_else(|| format!("a conflict: {merged}"))?;
        let marked = tree_text(c, path)?;
        if !marked.contains("<<<<<<<") {
            return Err(format!("git left {path} conflicted without markers: {merged}"));
        }
        c.tool("write_file", json!({"path": path, "text": both_sides(&marked)}))?;
    }
    Ok(())
}

/// Whether the working tree's package holds the break `line`: a main reported broken without it was only reported
/// untested by a slow run, with nothing to repair.
fn holds_break(c: &mut Client, line: &str) -> Result<bool, String> {
    let init = package_init(c)?;
    let read = c.tool("read_file", json!({"path": init}))?;
    let text: String =
        read["text"].as_str().unwrap_or_default().lines().map(|l| format!("{}\n", l.get(7..).unwrap_or(""))).collect();
    Ok(text.contains(line))
}

/// Takes the break `line` out of the working tree's package, and runs the public tests.
fn unbreak(c: &mut Client, line: &str) -> Result<(), String> {
    let init = package_init(c)?;
    c.tool("edit_file", json!({"path": init, "old": line, "new": ""}))?;
    let tests = c.tool("run_tests", json!({}))?;
    if tests["reported"] == true && (tests["errors"] != 0 || tests["failed"] != 0) {
        return Err(format!("the repaired tree still fails its public tests: {tests}"));
    }
    Ok(())
}

/// A repair's integration must not report main broken by its tests; a run too slow to report leaves it untested,
/// which the next integration's retest settles.
fn sound_again(repaired: &Value) -> Result<(), String> {
    let t = &repaired["main_tests"];
    if t["broken"] != false && !t["untested"].is_string() {
        return Err(format!("the repair didn't report main sound: {repaired}"));
    }
    Ok(())
}

/// The package's `__init__.py` in the working tree.
fn package_init(c: &mut Client) -> Result<String, String> {
    let files = c.tool("list_files", json!({}))?;
    files["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| f["path"].as_str())
        .find(|p| p.ends_with("/__init__.py") && p.matches('/').count() == 1)
        .map(str::to_string)
        .ok_or_else(|| "no package in the tree".to_string())
}

/// Writes the agent's own module of this turn into the package, after looking at its tree, and runs the public
/// tests: its path. If it `breaks`, it also appends that line to the package's `__init__.py`.
fn write_own_module(c: &mut Client, agent: usize, turn: u32, breaks: Option<&str>) -> Result<String, String> {
    let files = c.tool("list_files", json!({}))?;
    let init = files["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| f["path"].as_str())
        .find(|p| p.ends_with("/__init__.py") && p.matches('/').count() == 1)
        .ok_or("no package in the tree")?
        .to_string();
    c.tool("read_file", json!({"path": init, "limit": 20}))?;
    let package = init.trim_end_matches("/__init__.py");
    let module = format!("{package}/by_agent_{agent}_turn_{turn}.py");
    c.tool("write_file", json!({"path": module, "text": format!("VALUE = {}\n", turn * 10 + agent as u32)}))?;
    if let Some(line) = breaks {
        let read = c.tool("read_file", json!({"path": init}))?;
        // Each line as read_file numbers it: five places for its number, then two spaces.
        let text: String = read["text"]
            .as_str()
            .unwrap_or_default()
            .lines()
            .map(|l| format!("{}\n", l.get(7..).unwrap_or("")))
            .collect();
        c.tool("write_file", json!({"path": init, "text": format!("{text}{line}")}))?;
    }
    c.tool("run_tests", json!({}))?;
    Ok(module)
}

/// What a turn's notes say of the item an agent took: ` took:<id>`, or nothing.
const TOOK: &str = " took:";

/// One item for each agent but the run's one integrator, which takes none (task `cb6a40559593`). An agent whose
/// notes say it took one checks that the task's index still shows it as the taker; one that holds none takes the
/// first item the index shows no one has taken. Refused because another agent took it since the index was read
/// (agents not in lockstep), it goes on without one. What its notes keep of it.
fn take_an_item(
    c: &mut Client,
    agent: usize,
    task: &Value,
    integrator: Option<usize>,
    notes: &str,
) -> Result<String, String> {
    if integrator == Some(agent) {
        return Ok(String::new());
    }
    let me = format!("agent-{agent}");
    let index: Vec<&Value> = task["items"].as_array().into_iter().flatten().collect();
    if let Some(id) = notes.split_once(TOOK).map(|(_, rest)| rest.split_whitespace().next().unwrap_or_default()) {
        let entry = index.iter().find(|i| i["id"] == id);
        if !entry.is_some_and(|i| i["taken_by"] == me.as_str()) {
            return Err(format!("the task's index doesn't show {me} as {id}'s taker: {entry:?}"));
        }
        return Ok(format!("{TOOK}{id}"));
    }
    let Some(free) = index.iter().filter(|i| i["taken_by"].is_null()).find_map(|i| i["id"].as_str()) else {
        return Ok(String::new());
    };
    match c.tool("take_item", json!({"item": free})) {
        Ok(taken) if taken["taken_by"] == me.as_str() => Ok(format!("{TOOK}{free}")),
        Ok(other) => Err(format!("take_item gave {other}")),
        Err(e) if e.contains("is taken by") => Ok(String::new()),
        Err(e) => Err(e),
    }
}

/// Reads the whole task, page by page, and one item again, as the prompt says: page 1, with the index.
fn read_task(c: &mut Client, agent: usize, turn: u32) -> Result<Value, String> {
    let task = c.tool("task", json!({}))?;
    if task["spec"].as_str().is_none_or(str::is_empty) {
        return Err("the task tool showed no spec".into());
    }
    // The whole task, page by page, as the prompt says (task fb08637d1101): every item in the index is in full on
    // the page it names.
    let ids: Vec<&str> = task["items"].as_array().into_iter().flatten().filter_map(|i| i["id"].as_str()).collect();
    let mut texts: Vec<String> = Vec::new();
    for page in 1..=task["pages"].as_u64().unwrap_or(1) {
        let shown = if page == 1 { task.clone() } else { c.tool("task", json!({"page": page}))? };
        texts.extend(shown["texts"].as_array().into_iter().flatten().filter_map(|t| t.as_str().map(str::to_string)));
    }
    if let Some(missing) = ids.iter().find(|id| !texts.iter().any(|t| t.starts_with(&format!("Item {id} (")))) {
        return Err(format!("the task's pages left out item {missing}"));
    }
    // One item again by its id, as an agent may (task b58cf9180030).
    let id = ids.get((agent + turn as usize) % ids.len().max(1)).ok_or("the task tool listed no item")?;
    let item = c.tool("task", json!({"item": id}))?;
    if !item["text"].as_str().is_some_and(|t| t.starts_with(&format!("Item {id} ("))) {
        return Err(format!("the task tool showed item {id} as {item}"));
    }
    Ok(task)
}

/// Git mode, Phase 2: writes `program` as `spec`'s definition on the current branch, in place of the one
/// there or after the last line.
fn git_put(c: &mut Client, spec: &Spec, program: &str) -> Result<(), String> {
    let file = format!("{}.stk", spec.module);
    let read = c.tool("read", json!({"file": file}))?;
    let line = format!("def {} {} : {program}", spec.name, spec.arity);
    let prefix = format!("def {} ", spec.name);
    let at = file_text(&read).lines().position(|l| l.starts_with(&prefix)).map(|k| k as u64 + 1);
    let (start, end) = match at {
        Some(k) => (k, k),
        None => {
            let lines = read["lines"].as_u64().unwrap_or(0);
            (lines + 1, lines)
        }
    };
    c.tool("edit", json!({"file": file, "start": start, "end": end, "text": line}))?;
    Ok(())
}

/// A conflicted file resolved by keeping both sides, except that a function both sides define keeps this
/// branch's definition (the side before `=======`).
fn keep_ours(text: &str) -> String {
    let name = |l: &str| l.strip_prefix("def ").and_then(|r| r.split_whitespace().next()).map(str::to_string);
    let mut out = String::new();
    let (mut ours, mut theirs, mut side) = (Vec::new(), Vec::new(), 0);
    for l in text.lines() {
        if l.starts_with("<<<<<<<") {
            side = 1;
        } else if l.starts_with("=======") && side == 1 {
            side = 2;
        } else if l.starts_with(">>>>>>>") && side == 2 {
            let mine: Vec<Option<String>> = ours.iter().map(|l: &String| name(l)).collect();
            for l in ours
                .drain(..)
                .chain(theirs.drain(..).filter(|l: &String| name(l).is_none() || !mine.contains(&name(l))))
            {
                out.push_str(&format!("{l}\n"));
            }
            side = 0;
        } else {
            match side {
                1 => ours.push(l.to_string()),
                2 => theirs.push(l.to_string()),
                _ => out.push_str(&format!("{l}\n")),
            }
        }
    }
    out
}

/// A file's text from a `read` result, without its line numbers.
fn file_text(read: &Value) -> String {
    read["text"]
        .as_str()
        .unwrap_or_default()
        .lines()
        .map(|l| format!("{}\n", l.split_once("| ").map_or("", |(_, t)| t)))
        .collect()
}

impl MockBackend {
    /// One CRDT-mode turn: write one function's definition into its module file (replacing an
    /// earlier definition of it), check it, and say so in the shared notes.
    fn crdt_turn(
        &self,
        c: &mut Client,
        agent: usize,
        name: &str,
        turn: u32,
        rng: &mut Rng,
        memory: &mut Memory,
    ) -> Result<(), String> {
        use crate::crdt_mode::{NOTES, TASKS};
        let version = self.task.version_of(&file_text(&c.tool("read", json!({"file": TASKS}))?));
        let todo: Vec<_> =
            self.task.specs().iter().filter(|s| !memory.implemented.iter().any(|d| d == s.name)).collect();
        let phase2 = !self.task.waves().is_empty();
        if phase2 {
            // The document may no longer hold what this agent wrote: a concurrent edit of the same line, a
            // broken line someone deleted, another agent's version. Then it counts as unwritten.
            let mut texts: Vec<(&str, String)> = Vec::new();
            for w in memory.written.iter_mut() {
                let spec = self.task.spec_named(&w.function).ok_or("a function of the task")?;
                let index = self.task.modules().iter().position(|m| *m == spec.module).ok_or("a spec in no module")?;
                let file = self.task.module_files()[index];
                if !texts.iter().any(|(f, _)| *f == file) {
                    texts.push((file, file_text(&c.tool("read", json!({"file": file}))?)));
                }
                let text = &texts.iter().find(|(f, _)| *f == file).expect("read above").1;
                let line = format!("def {} {} : {}", spec.name, spec.arity, w.program);
                if !text.lines().any(|l| l == line) {
                    w.program.clear();
                }
            }
            for (spec, program) in self.rewrites(agent, turn, memory, version) {
                self.crdt_write(c, spec, &program)?;
                wrote(memory, spec.name, &program, None);
            }
        }
        let spec =
            if phase2 { next_spec(self.task, memory, agent) } else { todo.get(agent % 3).or(todo.first()).copied() };
        let Some(spec) = spec else { return Ok(()) };
        let program = if phase2 {
            self.first_program(agent, spec, version, rng)
        } else if rng.chance(self.wrong_rate) {
            candidates(self.task, spec.name).wrong[0].to_string()
        } else {
            correct_programs(self.task, version)[spec.name].to_string()
        };
        self.crdt_write(c, spec, &program)?;
        if phase2 {
            wrote(memory, spec.name, &program, None);
        }
        // Another module can still be broken by someone else's merge: then the check can't run,
        // and the mock counts that as failing, as an agent would.
        let ok = c.tool("check", json!({"function": spec.name})).is_ok_and(|v| v["ok"].as_bool().unwrap_or(false));
        let notes = file_text(&c.tool("read", json!({"file": NOTES}))?);
        let n = notes.lines().count() as i64;
        let note =
            format!("{name}, turn {turn}: wrote {} (public check {})", spec.name, if ok { "passes" } else { "fails" });
        c.tool("edit", json!({"file": NOTES, "start": n + 1, "end": n, "text": note}))?;
        memory.implemented.push(spec.name.to_string());
        Ok(())
    }

    /// CRDT mode: writes `program` as `spec`'s one definition in its module file.
    fn crdt_write(&self, c: &mut Client, spec: &Spec, program: &str) -> Result<(), String> {
        let line = format!("def {} {} : {program}", spec.name, spec.arity);
        let index = self.task.modules().iter().position(|m| *m == spec.module).ok_or("a spec in no module")?;
        let file = self.task.module_files()[index];
        // Concurrent edits of one line merge character by character, and can leave a line that
        // doesn't parse, which breaks its whole module for everyone. Like an agent reading the
        // check's error, delete such lines first, from the bottom so line numbers above stay put.
        let text = file_text(&c.tool("read", json!({"file": file}))?);
        let broken: Vec<i64> = text
            .lines()
            .enumerate()
            .filter(|(_, l)| crate::lang::parse_module(spec.module, l).is_err())
            .map(|(i, _)| i as i64 + 1)
            .collect();
        for &k in broken.iter().rev() {
            c.tool("edit", json!({"file": file, "start": k, "end": k, "text": ""}))?;
        }
        let text = if broken.is_empty() { text } else { file_text(&c.tool("read", json!({"file": file}))?) };
        let prefix = format!("def {} ", spec.name);
        // Two agents appending the same function at once both keep their line when the CRDT
        // merges them, so there may be several. Delete all but the first, from the bottom so the
        // line numbers above stay put, then rewrite the first.
        let at: Vec<i64> =
            text.lines().enumerate().filter(|(_, l)| l.starts_with(&prefix)).map(|(i, _)| i as i64 + 1).collect();
        match at.split_first() {
            Some((&first, extra)) => {
                for &k in extra.iter().rev() {
                    c.tool("edit", json!({"file": file, "start": k, "end": k, "text": ""}))?;
                }
                c.tool("edit", json!({"file": file, "start": first, "end": first, "text": line}))?
            }
            None => {
                let n = text.lines().count() as i64;
                c.tool("edit", json!({"file": file, "start": n + 1, "end": n, "text": line}))?
            }
        };
        Ok(())
    }

    fn git_turn(
        &self,
        c: &mut Client,
        agent: usize,
        turn: u32,
        rng: &mut Rng,
        memory: &mut Memory,
    ) -> Result<(), String> {
        let version = self.task.version_of(&file_text(&c.tool("read", json!({"file": "TASKS.md"}))?));
        let phase2 = !self.task.waves().is_empty();
        let program = |spec: &Spec, rng: &mut Rng| {
            if phase2 {
                self.first_program(agent, spec, version, rng)
            } else if rng.chance(self.wrong_rate) {
                candidates(self.task, spec.name).wrong[0].to_string()
            } else {
                correct_programs(self.task, version)[spec.name].to_string()
            }
        };

        // Keep within the turn's calls, with two left for the notes and the last sync.
        let budget = crate::driver::CALLS_PER_TURN - 2;
        let list = c.tool("pr_list", json!({}))?;
        let open: Vec<Value> =
            list.as_array().into_iter().flatten().filter(|p| p["state"] == "open").cloned().collect();

        // My open PRs failing CI: bring one that conflicts up to date with main.
        for (n, branch) in memory.prs.clone() {
            let failing = open.iter().any(|p| p["number"] == n && p["ci"] == false);
            if !failing || c.calls + 8 > budget {
                continue;
            }
            let view = c.tool("pr_view", json!({"number": n}))?;
            let details = view["ci"]["details"].as_array().cloned().unwrap_or_default();
            if !details.iter().any(|d| d.as_str().is_some_and(|d| d.contains("conflicts"))) {
                continue;
            }
            c.tool("switch", json!({"branch": branch}))?;
            let merged = c.tool("merge", json!({}))?;
            if merged["merged"] == true {
                continue;
            }
            for file in merged["conflicts"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                // Both sides only add definitions: keep both. In Phase 2 both may rewrite one: keep this
                // branch's.
                let read = c.tool("read", json!({"file": file}))?;
                let kept: String = if phase2 {
                    keep_ours(&file_text(&read))
                } else {
                    file_text(&read)
                        .lines()
                        .filter(|l| !(l.starts_with("<<<<<<<") || l.starts_with("=======") || l.starts_with(">>>>>>>")))
                        .map(|l| format!("{l}\n"))
                        .collect()
                };
                let lines = read["lines"].as_u64().unwrap_or(0);
                c.tool("edit", json!({"file": file, "start": 1, "end": lines, "text": kept}))?;
            }
            c.tool("commit", json!({"message": format!("Merge main into {branch}")}))?;
        }

        // Phase 2: rewrite what the specs or a mistake changed, on the function's own branch while its PR is
        // open, else on one branch from main for the turn, with a PR.
        if phase2 {
            let mut from_main = Vec::new();
            let mut pushed = false;
            for (spec, program) in self.rewrites(agent, turn, memory, version) {
                let branch = format!("f-{}", spec.name);
                let open_pr = memory.prs.iter().any(|(n, b)| *b == branch && open.iter().any(|p| p["number"] == *n));
                if !open_pr {
                    from_main.push((spec, program));
                } else if c.calls + 5 <= budget {
                    c.tool("switch", json!({"branch": branch}))?;
                    git_put(c, spec, &program)?;
                    c.tool("commit", json!({"message": format!("Rewrite {}", spec.name)}))?;
                    wrote(memory, spec.name, &program, None);
                    pushed = true;
                }
            }
            if !from_main.is_empty() && c.calls + 4 + 2 * from_main.len() as u32 <= budget {
                let branch = format!("u{turn}-{}", from_main[0].0.name);
                c.tool("switch", json!({"branch": branch, "create": true}))?;
                for (spec, program) in &from_main {
                    git_put(c, spec, program)?;
                    wrote(memory, spec.name, program, None);
                }
                c.tool("commit", json!({"message": format!("Rewrite {}", from_main[0].0.name)}))?;
                c.tool("sync", json!({}))?;
                if let Ok(opened) = c.tool("pr_open", json!({"branch": branch, "title": "Rewrite"})) {
                    memory.prs.push((opened["number"].as_u64().unwrap_or(0), branch));
                }
            } else if pushed {
                c.tool("sync", json!({}))?;
            }
        }

        // Implement one function on a branch of its own, and open a PR.
        if let Some(spec) = next_spec(self.task, memory, agent).filter(|_| c.calls + 6 <= budget) {
            let branch = format!("f-{}", spec.name);
            memory.implemented.push(spec.name.to_string());
            c.tool("switch", json!({"branch": branch, "create": true}))?;
            let file = format!("{}.stk", spec.module);
            let lines = c.tool("read", json!({"file": file}))?["lines"].as_u64().unwrap_or(0);
            let written = program(spec, rng);
            let def = format!("def {} {} : {written}", spec.name, spec.arity);
            c.tool("edit", json!({"file": file, "start": lines + 1, "end": lines, "text": def}))?;
            if phase2 {
                wrote(memory, spec.name, &written, None);
            }
            c.tool("commit", json!({"message": format!("Implement {}", spec.name)}))?;
            c.tool("sync", json!({}))?;
            // At the open-PR cap the hub refuses; the branch waits for a later turn.
            if let Ok(opened) =
                c.tool("pr_open", json!({"branch": branch, "title": format!("Implement {}", spec.name)}))
            {
                memory.prs.push((opened["number"].as_u64().unwrap_or(0), branch));
            }
        }

        // Review up to two others' PRs at their current heads (as of the list); merge what is ready.
        let mut reviewed = 0;
        for p in &open {
            if c.calls + 2 > budget {
                break;
            }
            let n = p["number"].as_u64().unwrap_or(0);
            let key = format!("{n}@{}", p["head"].as_str().unwrap_or_default());
            let mine = memory.prs.iter().any(|(m, _)| *m == n);
            let mut approved = p["approved"] == true;
            if !mine && reviewed < 2 && !memory.checked.contains(&key) {
                let verdict = if p["ci"] == true { "approve" } else { "request_changes" };
                // Another agent may have merged it since the list; that refusal is expected.
                let done = c.tool("pr_review", json!({"number": n, "verdict": verdict})).is_ok();
                memory.checked.push(key);
                reviewed += 1;
                approved |= done && verdict == "approve";
            }
            if p["ci"] == true && approved && p["blocked_by"].as_array().is_some_and(Vec::is_empty) {
                // Another agent may merge it first; that refusal is expected.
                let _ = c.tool("pr_merge", json!({"number": n}));
            }
        }
        Ok(())
    }
}
