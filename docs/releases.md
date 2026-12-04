# Releases

## Stages

Nothing is released yet. Every merge to `main` runs checks only and deploys nothing.

| Stage | What it is | Status |
|---|---|---|
| `main` | Merged once the Ground's merge gate passed (GitHub Actions CI observes every push and PR, and doesn't gate) | In use |
| Tagged pre-release | A `v<version>-pre.<n>` tag on a `main` commit | `TODO(owner)` when there's something to hand out |
| Published crates | `manyroot` and `bracken` on crates.io, under `MIT OR Apache-2.0` | `TODO(owner)` |

Each step past `main` needs the owner's go, recorded in the Ground as a claim `--tag approval`.

## Release path by change class

The classes and the risky ones are defined in [development.md](development.md). Any PR the manager authored also needs the independent review (AGENTS.md, section 5).

| Class | Review | Extra steps |
|---|---|---|
| docs, process | security | none |
| cli, library | security | upgrade the pinned binary afterwards (see below) |
| merge-gate tooling: all of `scripts/`, `.github/` | security, independent | the change runs its own checks on the PR before it merges |
| crypto | security, independent | none |
| protocol, storage | security, independent | the manager's go, logged as `owner-review`; a migration note below; upgrade the pinned binary afterwards |

**After merging task 50c98a2de33e** (`bracken id scope` gains `--kind`, `--relation` and `--tag`; `scripts/team-server ready` judges a builder's writes through them and decides retirement by public key; answer `7ac9072e2a5c`): upgrade the pinned binary right after the merge. Until then, `ready` says the pinned bracken's `id scope` has no `--kind` and refuses every identity whose key the server holds. A key-file identity is unaffected. No protocol or format change, and the server's own checks are unchanged.

**After merging task bfc942cd7ced** (research crates move to `research/`; `scripts/code-scope`, `bracken-scope` and the light run are gone; owner decision `c8bbb2886be3`, superseding `464d3ccca45e` and `73f2ba4c08e5`): no binary upgrade, and no protocol or format change. The manager re-pins main's Weave policy right after the merge, since `scripts/test-table`'s hash, which the policy pins, changed: a new version of line main's policy through `scripts/weave line policy main`, citing the owner's decision (`scripts/weave-pin` is the Ground's pin, which doesn't change): until then the Weave gate can't count a head, and every head takes git's counted run. `scripts/verify-seq --light` and `scripts/test-table --split -p`, `--light` and `--remote -p` are refused, and `scripts/merge` counts no light pass, so a head whose only counted pass is light needs the full run again. `scripts/tree-scope key` now leaves out everything under `docs/` but keeps `docs/protocol.md` and `docs/design/weave-freeze.md`, so a tree key recorded before the merge can differ from the same tree's key after it: a `--reuse` or batch pass across the merge fails closed and needs a fresh run. Old worktrees' `target/` hold stale `bracken-scope`, `bracken-demo` and `bracken-experiment` builds that `scripts/cleanup` clears as usual.

**After merging task 3b96803d923c** (`scripts/weave-propose` reads gh's JSON apart from its stderr, and `scripts/weave-gate` reads `weave green`'s the same way): no binary upgrade. Builders run the main checkout's copy, so the fix takes effect when the main checkout is on the merge. Until then, with gh 2.105.0 or later, `weave-propose` refuses every PR as a fork (gotcha `d532678d900c`): say so in the `pr` claim, and the merge falls back to the import. `weave-gate` still refuses when `weave green` warns on stderr that a record doesn't decode.

**After merging task fdbc081f07db** (protocol.md reworded, and docs/design/protocol-v2.md added; owner decision `ea6f5419a31e`): no migration, no binary upgrade, no format change. protocol.md gains text only: the invariant that project rules never affect validity, Acceptance named as the reference policy, and the two agility invariants. No rule's meaning, no byte, id, signing context, golden vector or fixture changes, and v1 Grounds read exactly as before. Protocol v2 is a design on paper; its freeze needs the owner's own approval and its own migration note.

**After merging task 7d140f132b1a** (PR 2 of 3: the index store as a cache behind the read API, docs/design/index-store.md; SQLite through rusqlite, decision `f294933b4244`): no protocol or format change, and no migration step. Encoding, ids, signing and validity are as before, nothing in `objects/`, `agents/` or `ground.json` changes, and crates/manyroot is unchanged: the store syncs as it did. The index is derived data in `.bracken/cache/` beside the snapshot. It is `index-v1-<generation>.sqlite`, with its `-wal` and `-shm`, which stay there between commands, plus `clock`, the small file whose mtime each read takes as the filesystem's time. None of it is ever committed: the repo's `.gitignore` ignores `.bracken/cache/`, `cache/` holds its own `.gitignore` of `*`, and scripts/ground-guards refuses any path under `.bracken/` outside `ground.json`, `agents/*.json` and `objects/`. Reads still go through the snapshot or the full open, as today. The first command to open the Ground with the new binary builds the index alongside them, a plain read included, but not `bracken view`, which never writes `cache/`. The pinned binary and the team server may stay on an older binary against the same Ground: they never look at the index, and what they write is found by the next new binary's open through freshness. Upgrade the pinned binary right after the merge, since crates/bracken changed, so the main Ground's index is kept fresh by every write and not only by later opens. On the first open after the upgrade the build is a one-off of about a tenth of a second at today's 15k contributions, on top of the full open that read already does (note `799ce5d903e9`); after that, every command keeps the index fresh: a write costs about 6 ms more CPU and a read about 3.5 ms more on a small Ground (release builds, question `a9016692b85e`), and a write about 26 ms more at this Ground's 15k contributions (note `6212cb4b2784`), with no read using the index until PR 3. In tests, the main cost is each index commit's directory fsyncs (a write's shard directory, and `objects/` for a shard new to the index), which main never makes: on the box's ext4 each is a journal commit that parallel tests queue behind. The test table's nextest time measured 1.32 to 1.68 times main's in PR 2's paired runs on one box (decision `3cacdd00ad77`), and 1.04 to 1.08 times in PR 3a's, on faster boxes (docs/design/index-store.md section 6). To drop the index, delete `.bracken/cache/index-*` (its `-wal` and `-shm` included) and `.bracken/cache/clock` with no `bracken` command running, and the next command rebuilds them. `BRACKEN_FULL_CHECK` compares it with the full recompute, and `bracken verify` rebuilds it.

**After merging PR 3a of task 7d140f132b1a** (index schema version 2, serve's index commit, and a new index file made in WAL mode; decision `684eeb79d3fb`): no protocol or format change, and no migration step. Upgrade the pinned binary right after the merge, since crates/bracken changed. Schema version 2 adds one SQLite index, so the first command with the new binary builds `.bracken/cache/index-v2-1.sqlite` beside the version 1 file, a one-off of about a tenth of a second at today's 15k contributions. An older binary, the team server's included, keeps using `index-v1-*`; once none runs against the Ground, delete `.bracken/cache/index-v1-*` (its `-wal` and `-shm` included) with no `bracken` command running. A new index file is now made under a private name beginning with `.` and linked into place; a crash in between can leave such a file in `cache/`, which nothing reads and which is safe to delete. `bracken serve` now indexes what it imports.

**After merging PR 3b of task 7d140f132b1a** (reads served from the index; decision `684eeb79d3fb`):
no protocol or format change, no schema change, and no migration step. Upgrade the pinned binary right
after the merge, since crates/bracken changed. `heads`, `show` (unless `--follow-changes`) and `log`
(unless `--open` or `--since <cursor>`) are then answered from `.bracken/cache/index-v2-*.sqlite` when
it's fresh: about 10–30 ms on the main Ground, against about 140 ms. Everything else reads as before.
crates/manyroot gains read-only helpers (`Store::agents_at`, `ground_info_at`, `read_object_at`,
`list_objects_at`) and is otherwise unchanged. With `BRACKEN_FULL_CHECK` such a read runs both ways
and fails if the bytes differ, so `scripts/merge`, `scripts/verify-seq` and `scripts/ground-guards`
compare the two on every read they make. A served read writes `cache/clock` and may record shard stamps
in the index, as every read already did. If a served read ever looks wrong, `BRACKEN_FULL_CHECK=1` on the
same command shows the full path's answer and says where the two differ; deleting
`.bracken/cache/index-*` (with no `bracken` command running) sends every read to the full path until
the next command rebuilds it.

## Needs the owner's go

Only these need the owner's own approval, which the owner signs with `scripts/owner-approve` in a terminal (AGENTS.md, section 1; task `9b65c13e9d66`, owner decision `c8bbb2886be3`):

- A frozen-format change (a golden vector, a pinned fixture value, `crates/tree/tests/fixtures/`), or the join cutover.
- Model runs or spending beyond an approved budget; a new paid service or a schedule.
- Which models or providers agents run on.
- A new repository.
- Repository visibility, licence, branch protection, access, or publishing (crates or otherwise).
- Destructive history, data or key actions: force-pushing `main`, deleting or rewriting Ground objects, moving root or owner keys.

Everything else, protocol-class merges and pinned-binary upgrades included, the manager decides and records as a claim tagged `decision` (and, for a protocol change, an `owner-review` claim naming the `pr` claim and head, which `scripts/merge` checks).

## Test reports

For a change that can be seen or felt, the manager records evidence on the `pr` claim with `--method "manual test @ <sha>"` and a short report in `--details`: what was run, what was expected, and what happened.

## Upgrading the pinned binary

The team coordinates through `.bracken-bin/bin/bracken`, built from `main`. After a merge that changes the CLI or library:

```sh
# main checkout, on a main pulled through ground-checkpoint (process 9.3), between merges
scripts/ground-checkpoint && git push origin main     # process section 9.3
cargo install --locked --path crates/bracken --root .bracken-bin --force
scripts/bk log > /dev/null && echo "new binary opens the Ground"
```

If the new binary can't open the Ground, reinstall the previous commit's binary (`prev="$TMPDIR/prev-<old sha>"; git worktree add --detach "$prev" <old sha>`, then `cargo install --locked --path "$prev/crates/bracken" --root .bracken-bin --force` and `git worktree remove "$prev"`), and treat the merge as a protocol break.

**Upgrade after merging task c3d2a3297a71** (`log --current`, `claim --supersedes`, `--as` accepted everywhere). The docs and skill use these as soon as it merges, but `scripts/bk` runs the pinned binary, so upgrade it right after the merge. Until then the old recipes still apply: to find the current entry, read `scripts/bk log --tag <tag>`, drop the lines marked `(retracted)` and take the last one; to supersede, contribute the claim, then `relate <new> supersedes <old>`; and leave `--as` off read commands.

**Upgrade after merging task f5231b1cde7f** (`log --tag` compact by default, `--since <date>`, `log --open`). AGENTS.md and the process point to these as soon as it merges, but `scripts/bk` runs the pinned binary, so upgrade it right after the merge. Until then, add `--compact` to `log --tag` reads and use `--limit N`; `--open` and a date for `--since` fail on the old binary. Anything that read `log --tag`'s full text lines needs `--full` now (`--json` is unchanged).

**Upgrade after merging task d4e958fd6719** (labelled ids from every write, `--json` on writes). `scripts/bk-evidence` and `scripts/merge` read either form, so they work before and after the upgrade. Until it, writes print bare ids, the claim's first and then its relation's, one per line.

**Upgrade after merging task e75a246bf541** (`evidence --details-file`). From that merge, `scripts/bk-evidence` passes the output tail through a file, and it refuses to run, naming this step, until the pinned binary has `--details-file`. Upgrade right after the merge. Until then, wait for the upgrade (it takes minutes) rather than record evidence by hand, which would put the output back on a command line and lose the real exit code.

**Upgrade after merging task dea48fd16754** (`findings <claim>`, the merge gate's findings check as one CLI read). `scripts/merge` kept its own copy of the check until the pin had `findings`; a second PR, #205, then switched it to read `findings` (answer `945b6e49fa35`). From that switch on, `scripts/merge` refuses to decide its findings check on a pin without `findings` (its read fails), so a rollback of the pin past that merge needs the switch reverted too.

**Upgrade after merging task ac538d60e8f9** (the verified snapshot, owner decision `96e282819607`). Every read then goes through `.bracken/cache/snapshot` (docs/cli.md, The verified snapshot), about nine times less CPU at this size (1.0 s to 0.11 s per read on 9,708 contributions). Nothing in the Ground changes and no migration is needed: an older binary never looks in `cache/`, which ignores itself in git and is in `.gitignore`, and the first read after the upgrade builds the snapshot with a full check. The trade: a cached object overwritten or made unreadable on disk later isn't noticed by a cached read (a deleted one, or one replaced by a link or a directory, is). `scripts/merge`, `scripts/verify-seq` and `scripts/ground-guards` set `BRACKEN_FULL_CHECK=1` on their own Ground reads from this merge on, never for the tests they run, and `scripts/test-table` clears it before running cargo; an older pin ignores it and checks everything anyway, so they keep full checks before and after the upgrade.

## Protocol and storage migrations

Each protocol or storage change adds an entry here: what changed, whether existing Grounds still open, and if not, how to carry them forward. Re-encoding a contribution changes its id, so it has to be signed again, and that needs its author's private key. Without the keys, old contributions stay readable only by a binary that still understands the old format. So a protocol change either keeps reading the old format, or migrates while every key still exists.

The protocol guard (`crates/manyroot/tests/protocol_guard.rs`, see "Protocol guard" in [protocol.md](protocol.md)) fails on changes to what it pins (listed there). Updating its pinned values or rebuilding its fixture Ground is part of the protocol change, never a way to make the tests pass: it needs the same review and go (the manager's, logged as `owner-review`), and the entry here names the fixture that keeps the old format.

### 2026-11-22: objects are read and signatures verified in parallel when a replica is opened (task 7a3d17f979c3, store-perf-4)

What changed (protocol class: `crates/manyroot/src/graph.rs`): `Graph::check` now calls a private `check_rules`, which takes the signature's validity as a closure asked at the same place in the same order of rules as before. A crate-private `check_presigned`, `insert_presigned` and `import_presigned` pass in a validity worked out in advance. `Store::open`, and `Store::open_trusting_with` for the objects a snapshot lacks, read and decode the object files and verify every signature on all cores (strict Ed25519, as before), then check and insert in the same order as before; a damaged object is reported as the first in listing order, as reading one at a time reported it. So a full check (`BRACKEN_FULL_CHECK=1`, `bracken verify`, the merge gate) and the first read after objects arrive spend a fraction of the time on signatures. No public API changes, and no change to encoding, ids, the signing context, validity rules, bundle or sync formats, golden vectors or fixtures: `protocol_guard` passes unchanged, and `graph::presigned_oracle` compares the check from before the split, kept verbatim, with the new paths on random and adversarial graphs.

Existing Grounds open unchanged: nothing on disk changes, so there is no migration, and older binaries reach the same verdicts. Upgrade the pinned binary after the merge (crates/manyroot changed). Lazy payloads, also planned for this step, aren't in it: they would change `Body::Artifact`'s public field, which Weave's frozen `crates/tree` and `protocol_guard` read, so they wait for protocol v2's out-of-line payloads (note `4c1ab0e1a0f8`).

### 2026-11-22: the snapshot's entries carry their id and hash, decoded in parallel (task 7a3d17f979c3, store-perf-3)

What changed: the snapshot cache moves from `BKSNAP2` to `BKSNAP3`. Each entry is now framed with its id, its encoding's length and its own blake3 hash, and the segment checksum covers that framing. So a read checks every id against `objects/` before it reads the encoding, and hashes and decodes encodings in parallel, in batches of about 64 MiB. Every encoding is still decoded by `Contribution::decode`, which enforces the single canonical encoding, and its id must match the framed one. `bracken show` no longer builds the current view of the whole Ground; it decides only for the contributions it prints (`HiddenOne`, tested against `CurrentView`). No protocol change; objects, `ground.json` and `agents/` are untouched.

Upgrade: as with `BKSNAP2` below, the **first command on each replica after the upgrade does one full check** and rewrites the snapshot as `BKSNAP3`. An older binary on the same replica, `BKSNAP2` or `BKSNAP1`, stays correct: each binary refuses the others' versions and falls back to its own full check, so every switch between versions costs one full check and nothing else. Upgrade the pinned binary after the merge (crates/bracken changed).

### 2026-11-22: the verified snapshot appends segments (task 7a3d17f979c3, PR #56)

What changed: `.bracken/cache/snapshot`, the replica's own derived cache (decision `96e282819607`), never committed or synced, moves from one whole-file encoding (`BKSNAP1`) to a header and checksummed segments (`BKSNAP2`), appended per write and compacted when the tail outgrows the first segment (docs/cli.md, The verified snapshot). No protocol change: no encoding, id, signing, validity, bundle or sync format, vector or fixture changes. Objects, `ground.json` and `agents/` are untouched. `manyroot` gains `Store::open_trusting_with`; `Store::open_trusting` behaves as before.

Existing Grounds open unchanged. A new binary doesn't read a `BKSNAP1` snapshot, so the **first command on each replica after the upgrade does one full check** (every object read and its signature checked, about 10–13 s on this repository's Ground, 40 s at 50,000 objects / 200 MiB) and rewrites the snapshot as `BKSNAP2`. After that every command reads through it as before. Nothing to run by hand; `bracken verify` does the same at a time of your choosing.

**An older binary on the same replica stays correct.** It doesn't read `BKSNAP2` either, so it falls back to its own full check and rewrites the snapshot as `BKSNAP1` by its temp-file rename; the newer binary then does the same in reverse. Each switch between versions costs one full check, and neither binary ever trusts the other's file. So during the pinned-binary upgrade, a builder's own `target/debug/bracken` or an older `.bracken-bin` on the main Ground only costs time. Upgrade the pinned binary after the merge as usual (crates/bracken and crates/manyroot changed). Rollback: reinstall the previous binary; its first command does one full check.

### 2026-11-19: one AGENTS.md, no delegated approvals, process changes as experiments (task 9b65c13e9d66)

Process and merge-gate tooling, no format, record or fixture change; every Ground opens and reads as before,
and the pinned binary needn't change.
- **AGENTS.md** is the one doc agents follow, at most 12 KB (`crates/bracken/tests/agents_md.rs`).
  `docs/builder.md` is a pointer; the old `docs/development.md` and builder card are in `docs/archive/`, and
  `docs/development.md` keeps only live settings.
- **`scripts/owner-approve --delegated` is gone**, refused with a message. `scripts/merge --owner-approval`
  and its frozen check count only an approval the owner ran: one tagged `delegated` no longer counts for a
  merge. Earlier delegated approvals stay as records.
- **Experiments and metrics.** `scripts/metrics` (read-only) prints the week's metrics claim for the manager
  to record; `scripts/merge` prints a `note  experiments` line naming lapsed experiments, never failing.
- **Migration:** none. The manager stops passing `--delegated`; a gated action waits for the owner to run
  `scripts/owner-approve`. After the merge, builders read AGENTS.md (briefs say "Read AGENTS.md first").

### 2026-11-19: removing a Weave integrator ends their stop, and a replayed fail a pass replaced may be overridden (task e2ab087e8d3e)

The owner's choices on docs/design/weave-authority.md (decision `51815720d632`): A5, B4 and B6. Pinned rules
only (weave-freeze.md 1.6): no format, encoding, id, golden vector or fixture changes, and the same records
are valid. Every existing Ground opens as before.
- **A5: G8 reads the line's current policy too** (finding `39cb855d11d0`). A decision that doesn't decode
  counts against its line only while its author integrates it under the policy in its own past and under
  the line's current policy, and a decision brings other lines into a judgement only on the same terms.
  So removing an integrator with `line policy` now ends a stop they started, for every reader that holds
  the removal, and a stale replica's past no longer gives them another. No verdict changes, only what
  refuses: an older binary still refuses where this one goes on, so the order of upgrades doesn't matter.
  **Still:** a line they author, or still integrate, that main's integrator merged into main can still stop
  main (accepted, decision `a2e0b9c241c7`).
- **B4: an objection from a fail a pass replaced may be answered `overridden`** (finding `6cad0100be83`).
  An evidence-backed objection whose fail's validator, in the answering decision's past, has later results
  for that manifest and method whose latest is a single pass (several concurrent latest results count as
  a fail, as in green, even if all passed; finding `91b445207f20`) now allows `overridden` as well as `accepted_breakage`. A fail replaced by another fail binds as
  before. This only adds an allowed answer, so every decision that qualified still does, but an older
  binary judges a decision answered this way unqualified, and the two show different heads. **Upgrade both
  Weave binaries, the pinned `.bracken-bin` and `~/bracken-weave`'s, before answering such an objection
  `overridden`**, and `scripts/weave-shadow` (which now does so for objections from outside line main's
  policy) runs only after both are.
- **B6: `weave green --manifest` lists what integrating that tree unchanged must answer** (`must_answer` in
  `--json`), and `weave review` and `weave green --manifest` mark an evidence-backed objection whose fail a
  pass replaced (`"replaced": true` in the basis; "replaced by a later pass" in text).

### 2026-11-19: the store fails closed on a bad agent directory, identity file or object listing (task c0eb61747345)

Neon's recommendation 2 (decision `c8bbb2886be3`, lead `0fe1e087ae37`). Storage hardening only: no change to
the encoding, ids, the signing context, the validity rules, bundles, sync, or any golden vector or fixture.
`Contribution::encode` gives the same bytes; it borrows the content instead of copying it, and each
contribution keeps its encoded length (`Contribution::encoded_len`), which `Graph::check`, sync's batching and
`bracken serve`'s quotas read instead of encoding again.
- **`Store::agents` fails closed** (`StoreError::Corrupt`) on an `agents/` entry that isn't a regular file
  named `<name>.json` for a valid name, whose `name` isn't its file's, a second entry for a name or a key, or a
  local identity whose key the directory lists under another name. Names starting with a dot are skipped.
  Every command that shows names reads it, and `bracken verify` now does too. `Store::open` still doesn't.
  `bracken view` reads the directory alone through `Store::directory`, with the same rules and without
  `identities/`, so it refuses such a directory as the CLI does where it used to pick or drop a name.
- **Identity files** (`Identity::load`, `Store::identities`) must be regular files named `<name>.json` for the
  valid name they hold.
- **Writes**: an object's temporary file has a random name, is synced before the rename and is removed if the
  write fails. `ground.json` and a new `agents/<name>.json` are written to a synced temporary file and linked
  into place, so neither follows a planted symlink, replaces a file or is left half-written.
- **Opening** refuses, as `Corrupt`, a shard of `objects/` that is a symlink or not a directory, any other
  entry there not named with a dot, and an object file that isn't a regular file, in `Store::open` and in the
  untrusted objects of `Store::open_trusting`. Before, a symlinked shard or object was followed and stray files
  were skipped.
- **No symlink is followed inside a replica** (round 2, findings `58b9903c1820`, `99f862b78057`,
  `23253fd20e5b`). `agents/`, `identities/`, `objects/`, every shard, `ground.json` and a `--key-dir` that is a
  symlink are refused on every read and write (`Corrupt`); only the replica's own directory is followed. Every
  directory under it is opened with `O_DIRECTORY | O_NOFOLLOW` and every file with `O_NOFOLLOW | O_NONBLOCK`,
  relative to its directory's descriptor, and a file's type is checked on the open descriptor, so a link or a
  FIFO swapped in after a listing is refused rather than followed or blocked on (`crates/manyroot/src/fsx.rs`,
  through `rustix`, which `crates/tree` already used). `Identity::save` writes a 0600 dot-named temporary file
  (no `.json`), synced, then hard-links it in place, so a key is never seen half-written. None of this
  repository's setups (the main Ground, `~/bracken-weave/manyroot`, the team server's `ground/` and `keys/`,
  worktree copies) uses a symlinked directory or `ground.json`.
- **Existing Grounds open unchanged** if they hold none of these. This repository's own `agents/`,
  `identities/` names and `objects/` were checked against a copy before the merge and pass. A replica that
  holds one now fails with an error naming the path: fix or remove that entry.
- **No migration.** Upgrade the pinned binary after the merge.

### 2026-11-19: Weave readers bound an unreadable record's cost, and a line name never reads as an id first (task fe2c9d96a787)

Two fixes from the hostile-writer review (task `ee121849975b`), accepted by the owner (decision
`a2e0b9c241c7`). Reader changes only: no format, encoding, id, golden vector or fixture changes, and the same
records are valid, count and are unreadable as before. Every existing Ground opens and reads as before.
- **A record of a version this build doesn't read costs about its own size** (findings `3832a3c04d2d`,
  `8b99e0d6d326`). Every command decoded each Weave record as its type, building every field at many times
  its size, and for a line or decision artifact that doesn't decode, G8 then read its top-level `v` and
  `line` by decoding the whole payload into a generic CBOR value, up to three times. So one 16 MB artifact
  by any writer, padded under an unknown key or inside a field of its type, cost every Weave command about
  1 GB and seconds. Now each record's `v` and `line` are read first, once, walking past the other values
  without building them (`PayloadHead` in `crates/tree/src/format.rs`), and only a record whose `v` is 1 is
  decoded as its type (`decode_bounded`, in `Index::build` and `Lines::build`). Only version 1 is ever
  valid, so this changes no record's validity, and the head reads what the generic value held, within the
  same bounds (256 levels of nesting): the refusals and warnings name the same records, lines and versions.
  **Still paid:** a record whose `v` is 1 is decoded as its type, as every valid record is, so a malformed
  version 1 padded inside its fields still costs a reader about what a valid record of that size would
  (the frozen format bounds neither). `weave check` now names the version of a record whose `v` isn't 1
  (`payload has format version 2; ...`), or says it has none, in place of the decoder's error.
- **A line name never reads as an id first** (finding `2bb70bcae1d2`, task `3b9ab8a4a918`). `--line`,
  `--into`, `line policy <line>` and `line merge <line>` tried a text as an id prefix before looking for a
  line of that name, so a writer who wrote a contribution whose id starts with a hex-like name of one of
  the root's lines could take the name over or stop it. Now a name reaches the counted marker's author's
  lines first, and a text is read as an id prefix only when none of them has that name; an id that a
  name of theirs shadows takes a longer prefix. `weave line create` and `weave line policy --name` refuse
  a name of 4 or more hex digits, of either case, writing nothing. `weave check` lists a line of the
  marker's author's with such a name as `name_reads_as_id`, so it exits 1 while one exists.
- **Old and new binaries.** They agree wherever no line of the root's has a hex-like name, which is every
  Ground we hold today (the finding found none), and an older binary pays the old cost for an unreadable
  record of another version, but counts the same ones. **Migration:** none for the records; upgrade the pinned `.bracken-bin`
  and `~/bracken-weave`'s binary after the merge, as for any CLI change. After the upgrade, the manager
  checks that `scripts/weave weave check --json` lists no `name_reads_as_id`; if one appears, reach that
  line by its id, since an older binary reads its name as an id first.

### 2026-11-19: the gate's scripts hold against another writer (task ab5acf6b2ae5)

Hostile-writer fixes, PR 1, scripts only (decision `a2e0b9c241c7`): no record's bytes, validity rule, format
or fixture changes, every Ground opens and reads as before, and the pinned binary needn't change. What
changes is what the merge gate's scripts accept (docs/design/weave-freeze.md 2.5, the last four rows).
- **Supersedes.** `scripts/merge` (the pr claim, a batch claim, an owner-review, the owner's approvals) and
  `scripts/weave-gate`'s switch count another identity's supersede only when manager or owner wrote it;
  anyone else's is ignored and named (finding `20a7646f3579`). A takeover's newer pr claim needs the
  manager's supersede of the old one to stop it counting.
- **What Weave leaves out.** `scripts/weave-gate` takes git's counted run when git's merge holds a submodule,
  or a root entry other than `.bracken/` that could fold to start with `.bracken` (finding `81648e74e519`).
- **Timeouts.** Every Weave read the gate makes runs under `timeout` or `gtimeout`, `WEAVE_GATE_TIMEOUT`
  seconds (120 by default), and fails closed when it runs out; with neither tool on `PATH` the gate doesn't
  run (report `0b5600268856`).
- **Objections.** `scripts/weave-shadow` answers, once, `overridden`, discussion objections from identities
  outside line main's policy (finding `598258717737`). It reads the policy with a new read through
  `scripts/weave`: exactly `weave line policy <line> --dry-run` with no `--owner-decision`, given a fixed
  all-zero placeholder that never reaches a record (answer `f47f2f255c75`).
- **Migration:** none. A supersede of a gate claim that a non-manager wrote no longer stops a merge: the
  manager supersedes a taken-over pr claim itself.

### 2026-11-17: an unreadable Weave record stops only the lines that judge it (task ca6338ee7701)

G8 of docs/design/weave-freeze.md, a reader change shipped before any Weave v2 is written (decisions
`bae92c497714` Q4, `0290487abd90`). No record's bytes, validity rule, golden vector or fixture changes, and
every existing Ground opens and reads as before; what changes is which commands refuse, and what they say.
- **Scoped per line.** A policy version that doesn't decode counts only against the line of the counted
  version it supersedes (in a relation its own author signed, as before). `integrate`, `validate`, `line
  policy`, `line merge` and now `weave green` refuse only when a line they judge holds one: the lines they
  name, the default line, and the lines a decision on those brings in when its author integrates its line
  under the policy in force for it: its parents' lines, decoded or not, and so on through parents whose
  authors integrate theirs, such as another line's decision a line merge took in (keeping finding
  `5d50422b9e11`'s fail-open closed). A parent that doesn't decode brings its line in whoever wrote it,
  since a build that reads it may find its author integrates that line under a policy version this one
  can't read (finding `0783a2caf192`). A decision by anyone else brings no line in, since it can't qualify
  whatever its parents are (finding `c9da29e1ac4b`). So a writer who integrates no line a command judges
  can't stop it: another writer's line no longer stops main, unless main's integrator merges it in. Every
  command judges the default line, so one on main still stops them all.
- **Decisions too.** A decision that doesn't decode counts the same way only when its payload's `v`, read
  as generic CBOR, is a version this build doesn't read (above 1), it isn't retracted, its top-level `line`
  names a counted version in its causal past, and its author is an integrator under the policy in force
  there. Any other, a malformed version 1 included, is ignored and listed by `weave check`, as before
  (finding `9c0ae448ee12`). `line policy` refuses only for a policy version, never for a decision, which
  changes no policy: so the line's author can still remove an integrator who wrote one. That doesn't lift
  the stop: the decision is judged under the policy in its own past, which still names its author, so the
  line's other commands refuse until bracken reads its version or its author retracts it. Any integrator
  of a line a command judges, main's included, can stop it this way, and removing them doesn't end it.
- **The refusal names the version.** A payload's `v` is read first as generic CBOR, so a version 2 with
  other fields says `payload has format version 2; this build reads version 1` instead of `not in canonical
  encoding`. `weave check` still prints the decoder's own error.
- **`weave green` refuses** where it warned, and `scripts/weave-gate` refuses explicitly (`line main's
  judgement holds a record this binary can't read`) when `weave head --line main` warns of one, in place of
  the refusal it got by accident from that warning breaking green's JSON (gotcha `098c2193c7ab`).
- **Old and new binaries.** Nothing on our Grounds triggers either rule today, so they agree. An older
  binary refuses more, Ground-wide, and warns on green instead of refusing; the gate's check matches its
  warning too, so the gate fails closed across the upgrade. **Migration:** upgrade both binaries that read
  the Weave Ground (the pinned `.bracken-bin` and `~/bracken-weave`'s) after the merge, as for any CLI
  change, and in any case before a v2 record is written (weave-freeze.md section 3, step 2); never roll
  back below this release once a v2 exists.

### 2026-11-17: a Weave line name reaches only the counted marker's author's lines (task b4a9456b4e88)

Gap G9 of docs/design/weave-freeze.md (section 2.4). A reader change only: no format, encoding, id, golden
vector or fixture changes, and the same records are valid and count as before. What changes is which line
a **name** names. `--line <name>`, `--into`, `line policy <name>` and `line merge <name>` now resolve a name
only among the current lines whose first policy version is by the counted marker's author (the root, since
option A), the author the default-line rule already uses. Before, a name named every line of that name, so
any writer could stop `--line main` readers by opening a second line called `main` (2.5, the duplicate
line name).
- **What readers see.** A line anyone else opens is reached by its id only, and isn't judged when a
  command names its name. Two lines of one name by the marker's author still make the name refused as
  shared. A name only others' lines carry is refused, listing their ids. With no counted marker, no name
  reaches a line. New: `weave line list [--json]` lists every current line with its author, marking the
  default line and each line a name doesn't reach (`reach`: `name`, `name_shared` or `id_only`).
  `weave check` lists a line by anyone else that shares a name with one of the marker's author's lines as
  `name_by_id_only`, so it exits 1 while one exists.
- **`scripts/weave-gate`.** Its `taken_over` check is unchanged: it still refuses when `weave head --line
  main` doesn't name the default line. A second `main` opened by someone else no longer makes that happen,
  so it's no longer a stop at the gate; a second `main` by the root's key holder still is.
- **Old and new binaries.** They agree on every Ground where each name is carried by lines of one author,
  the marker's. A line opened by anyone else is reached by its id only on a newer binary, and by its name
  too on an older one, which also refuses a name such a line shares with one of the marker's author's. Nothing to migrate:
  upgrade the pinned binary and `~/bracken-weave`'s. After the upgrade, the manager checks with
  `scripts/weave weave line list` that every line a script names by name (today only `main`) is marked
  `name`, and that `scripts/weave weave head --line main` names the same line as `scripts/weave weave head`.

### 2026-11-11: only the Weave Ground's root's marker counts (task 8ffd4b252d9a)

Option A of docs/design/weave-marker.md (owner decision `d01c83b654d1`), closing the forged-marker
takeover (finding `26d9361e0a9f`). A Weave reader is given the Ground's **root**, one AgentId, and only a
marker that root signed can count; among the root's markers, the old rule picks (causally first, smallest
id among concurrent ones). `Index::build` takes the root, and the ancestry used for counting covers the
root's markers only, so a marker someone else placed earlier can't keep the root's from counting. No
record's bytes change: the formats, ids and the weave-v1 fixture's pinned values are as they were.
- **Where the root comes from.** A replica's `weave-root` file beside `ground.json`. `weave init` writes it
  for its signer; `weave root set <AgentId> [--replace <current>]` sets it. A replica without one has no
  counted marker: no default line, and every `bracken weave` write refuses. In this repository,
  `scripts/weave`, `weave-gate` and `weave-shadow` also check the Weave Ground's id and the replica's root
  against the committed pin `.config/weave-root`, read from `refs/heads/main` (`scripts/weave-pin`), and
  refuse on any mismatch; `scripts/weave` lets through only `weave root set <the pinned root>`.
- **Old and new binaries.** On every Ground we hold, the rules agree: `~/bracken-weave/manyroot` and its
  backups have one marker, by `weave-integrator`, the pinned root. They differ only on a Ground holding a
  marker by someone else, where an older binary still counts it the old way. `weave check` now prints the
  root and lists a marker not by it as `not_by_root`; `--json` adds `ground` and `root`.
- **Migration: rollout step 2, the manager's, right after the merge.** Upgrade both binaries that read the
  Weave Ground (the pinned `.bracken-bin` and `~/bracken-weave`'s). Until the next step every script that
  reads the Weave Ground refuses, so Weave-gated merges fall back to git's counted run, and no merge is
  shadowed or backed up. Then run `scripts/weave weave root set
  6bc92b401e36be06cf432a65cb2cbd7cc765c56b6ad40a3c0c5ffb9c24c6298b`, never by hand; `scripts/weave` checks
  it wrote the pin. Check that `scripts/weave weave check` names the same marker (`488c40418f98`) and no
  problem, and `scripts/weave weave head --line main` the same line; then shadow this merge. A backup made
  before this step lacks `weave-root`; once put back at `~/bracken-weave/manyroot` (by the manager, with the
  owner's go: no script restores one), the same command sets it.

### 2026-11-04: signing through a trait, and a server that signs (task 9fdcbbc35806)

Part A step 2 of docs/design/agent-keys.md. In `manyroot`, a contribution can be signed through the
`Signer` trait (`Contribution::create_with`, `Store::contribute_with`), which `Identity` implements, and
`ContributionContent` gains `encode` and a canonical-only `decode`. No byte changes: the encoding, ids, the
signing context and the validity rules are as they were, the protocol guard's vectors and fixture Ground
are unchanged, and every existing Ground opens. New in the CLI: `bracken serve --keys/--scopes/--signed`
and its `POST /v1/<ground>/sign` request, `bracken id new --key-dir`, and `BRACKEN_SIGN_URL` and
`BRACKEN_SIGN_TOKEN_FILE` for writes (docs/cli.md, Keys a server holds). An older binary can't sign for a
server-held identity, but reads and verifies its contributions like any other. Nothing to migrate:
existing identities keep their key files and sign from them. Upgrade the pinned binary before
`scripts/team-server key` is used, since `scripts/bk` then needs it to sign through the server.

### 2026-10-31: Weave line policies gain executors

Task `7fbf11b1a6a5` (plan `cc496dcee0e3`, part one). A line policy has an
optional `executors` field, naming the checks that run in a box or on the
Mac through a pinned runner script.

- **Existing Grounds open unchanged.** The field is left out when empty, so
  every existing line version, and the `weave-v1` fixture, encodes and
  hashes as before.
- **Upgrade every reader first, and never roll back.** A line version with
  executors doesn't decode with a build from before this change, and such a
  build skips it silently: it reads the line under the version before, with
  no executors, and could count results or move the line under a policy no
  longer in force (finding `5d50422b9e11`). So before anyone writes a policy
  with executors, every binary that reads a Weave Ground, the pinned
  `.bracken-bin` one and `~/bracken-weave`'s included, must be at least this
  version, and none is ever reinstalled below it, the rollback above
  included. From this version on, a line version that doesn't decode is
  reported, and `validate`, `integrate`, `line policy` and `line merge`
  refuse until the binary is upgraded.

### 2026-10-31: Weave merges text files line by line

Task `7cbd0a0ce7d0` (design `68b57f9aed6d`, answers `c8a511445626` and `55e0a67c68a2`). Not a format change: no record, field or validity rule changes, and views never recompute a merge, so every existing Weave Ground opens and means what it did.

- **What changed:** `weave line merge` and `weave integrate` merge a conflicting file line by line when its three versions are text (docs/design/weave.md, *Per-file merge*).
- **Merges already recorded:** none needs migrating. An integrator's resolution of a conflict's key still comes first, so each recomputes the same tree. A new merge of the same heads may now succeed where one fell back or stopped before.
- **Bounded:** a file merges line by line only if each side's diff leaves at most 10,000 lines of the base and of the side once their common first and last lines are set aside, and the merge fits one file version. Over either, it stays a per-file conflict, as before (findings `933f535c9476` and `d189e282cdee`, answer `47a1c1088fd6`).
- **New dependency:** imara-diff 0.2.0, licensed Apache-2.0 only, not MIT OR Apache-2.0 like this repository. It can be distributed with this repository under either of its licences, but anything that ships imara-diff, such as a built `bracken` binary, must carry a copy of the Apache-2.0 licence for it (its section 4; the crate has no NOTICE file). Nothing is published yet, so there is nothing to do now; publishing needs the owner's go anyway. Its dependencies, hashbrown, foldhash and memchr, were already in `Cargo.lock`.
- **Pinned:** imara-diff, exactly. The format guard's line-merge vectors and its oracle's pinned list of cases where git differs fail on any change to the crate or the algorithm. Updating them is a protocol-class change, never a way to make the tests pass.

### 2026-10-31: Weave's payload formats are pinned

Task `3be1b325a43e` (Weave build step 8, docs/design/weave.md section 5).
No format changes: this pins the formats Weave already writes, so that a
later change to them is caught.

- **Existing Grounds open unchanged.** No encoding, id, signing context,
  validity rule or body kind changed, in the coordination Ground or in
  Weave's records.
- **Pinned:** Weave's seven media types (file, manifest, marker, line,
  decision, proposal, resolution) are pinned twice:
  - by the golden vectors in `crates/tree/tests/format_guard.rs`, one record
    of each type with its bytes and content hash;
  - by the fixture Weave Ground `crates/tree/tests/fixtures/weave-v1`, which
    `crates/tree/tests/weave_fixture.rs` opens. It checks every id, every
    record's bytes, and every derived status: qualification, heads, green,
    counted results, reviews, goals and open objections.
- **The coordination Ground with Weave linked in:**
  - `crates/tree/tests/coordination_fixture.rs` opens the coordination
    fixture `ground-v1` from the library;
  - `crates/bracken/tests/coordination_fixture.rs` opens it through the
    binary.

  Both compare every status, the accepted layer and its conflicts with
  `ground-v1-acceptance.json`, under one pass and two. The binary's test also
  checks that `weave check` finds nothing and that reading writes nothing.
- **A later change to a Weave format, or to how the fixture reads, is
  protocol class:** an independent review, the manager's go logged as
  `owner-review`, and an entry here naming what changed. Rebuilding
  `weave-v1` (its ignored `write_weave_v1_fixture` test) or editing a pinned
  value is part of that change, never a way to make a test pass. Add new
  cases to the scenario's end, so that the existing ids stay as they are.

### 2026-10-27: supersession counts only when the relation's author wrote the target

Decision `4c55e65bc290` (point 4), answering `3d381dfdb8a9`. A
`supersedes` relation used to count when its author wrote the new
contribution (`from`), so anyone could retire anyone's claim by writing a
replacement. It now counts only when its author wrote the old one (`to`);
the replacement may be anyone's. As before, a supersession holds only while
the replacement is live: if the accepted replacement is retracted, or fails
validation under a policy, the replaced claim is current again. When the
replacement is someone else's, that's now in their hands (or a validator's),
not the replaced claim's author's.

- **Existing Grounds open unchanged.** No validity rule, encoding or id
  changed: only derived state (supersession, `superseded` status, divergence,
  contradictions between current subjects, `log --current`).
- **What changes:** derived state only where a `supersedes` relation's author
  didn't write its target, or wrote its target but not its replacement. On
  this repo's Ground (947 contributions, 60 supersedes relations, every one
  written by the author of both ends), every subject's status, `log
  --current`, `conflicts` and `accepted` are identical before and after.
- **Fixture:** `ground-v1` gained ten contributions appended after the
  original 23, whose ids and bytes are unchanged. A binary from before this
  change opens the extended fixture, but derives different statuses for the
  appended cases.
- **The demo** (`crates/demo`) follows the rule: an agent accepts other
  agents' fixes of its own implementations, and a wip takeover `refines` the
  stale claim instead of superseding it. Demo results from before this
  change, including PR #4's and PR #10's first compare table, count more
  divergences (docs/demo.md).
- **No re-signing or data migration.** Upgrade the pinned binary with the
  owner's go.

### 2026-10-27: sync wire format, version 1

Task `7a85f54c214d`. Adds the sync messages and session (protocol.md,
"Sync"). `bracken sync` between two local directories now runs a session and
exchanges only what each side lacks.

- **Existing Grounds open unchanged.** Contributions, bundles and storage are
  unchanged, so no migration is needed.
- **Pinned in the guard:** one message of every type, then (appended) the
  id-list size of 65 536 ids per `heads`, `offer` or `need` message, the
  `result` bounds (1 024 rejected, 256-byte reasons) and the 44-byte minimum
  `batch_bytes`.

### 2026-10-27: store writes refuse symlinked shards

Task `26a5c735230d`, in sync step 2 (task `57072a4ea13f`). A write refuses
an `objects/` directory or shard that is a symlink or not a directory,
creates its temporary file new, and replaces rather than follows a symlink at
the object's path.

- **Existing Grounds open unchanged.** Reading is unchanged; only a replica
  whose `objects/` or a shard is a symlink stops accepting writes, with an
  error naming the path. Replace the symlink with a real directory.
- **No migration.** Upgrade the pinned binary after the merge.

## Rollback

- A bad merge: revert it on `main` through a PR. Ground contributions it caused stay: they're history. If they're wrong, contribute corrections or retractions.
- A bad pinned binary: reinstall the previous one (above).
- A leaked identity key: tell the owner. Stop using that identity, create a new one under a new name, and record a `decision` saying which key is compromised, from which date. If the key is inside a contribution, the checkpoint keeps stopping until the old identity file is moved out of `.bracken/identities/` (process section 9.3).
