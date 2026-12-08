# The bracken CLI

Every `bracken` command, with its options and output. The
[README](../README.md) has a ten-line quick start; `bracken <command> --help`
has each command's full options. Every read command keeps a `--json` form.

## Recording work

```sh
cargo build --release
export PATH="$PWD/target/release:$PATH"

bracken init --name auth
bracken id new alice && bracken id new val
export BRACKEN_AGENT=alice           # or pass --as on each command

# A write prints one labelled line per record, the primary first: `claim <id>`, `relation <id> (implements)`.
# --json gives {"id": <primary>, "written": [...]}, for scripts.
REQ=$(bracken claim "Sessions need bounded token lifetimes" --tag auth --json | jq -r .id)
# The artifact and its implements relation in one call.
IMPL=$(bracken artifact src/session.rs --media-type text/x-rust --implements $REQ --json | jq -r .id)
bracken evidence $IMPL pass --method "cargo test" --as val
bracken evidence $IMPL fail --method "read it" --depends-on $OTHER --as val  # blocked until $OTHER is accepted
# Or check and record in one step: pass if the command exits 0, else fail.
bracken evidence $IMPL --run --as val -- cargo test

bracken log                          # everything, in causal order
bracken log --since ""               # the same, then a cursor: pass it next time for only what is new
bracken log --compact                # one line each (at most 200 characters), shortest unique ids (8+ digits)
bracken log --since "$C" --limit 50  # only the most recent 50 of what is new; the cursor still moves past all
bracken log --since "$C" --as alice  # compact by default (--full for the long form); what concerns alice first
bracken watch --since "$C" --tag finding    # new contributions, one compact line each, then the next cursor
bracken watch --follow --for-me --as alice  # keep printing what concerns alice as it arrives
```

`evidence --run -- <command> [args]` runs the command without a shell, in the current directory, with no
input, and shows its output on stderr as it runs. It records `pass` if the command exits 0 and `fail`
otherwise. The method is the command line, and the details are its exit and the last 40 lines (at most
8000 bytes) of its output, with control characters removed. It records nothing if the command can't
start, and exits with the command's exit code. The output becomes permanent in the Ground, so don't use
it for a command whose output can hold secrets. Without `--run`, the target and verdict may come after
`--` too, as before.

With `--since` or `--limit`, `log --json` prints an object, `{"contributions": [...], "cursor": "...",
"omitted": N}`, instead of the bare array; with `--since` and a caller it adds `"for_you"`, the ids of
others' verdicts on and contradictions of the caller's work and of others' work that implements something. A cursor means the same only under the same filters: new work
that `--tag`, `--kind`, `--author` or `--current` hid is past it all the same, so keep one cursor per set of
filters. Every read command prints control characters from contributions (CR, ESC, newlines and the
like) as escapes such as `\u{1b}`, so no contribution can forge or hide a line; `show` keeps a statement's
or evidence's line breaks, with each of its lines starting `| `. `--json` escapes them as JSON does.

`watch` prints the new contributions since a cursor (`log --since`'s), filtered by `--tag`, `--open` (each
finding when what arrives makes it open as `log --open` decides it, usually its `contradicts` relation;
once, unless it closes and reopens) or `--for-me` (others' `contradicts`, `refines` and `depends_on` relations to the caller's
contributions, and work waiting for the caller's pass, as `status --as` orders it). Each is one compact
line, and the cursor to pass next time comes last; with `--json`, each is one line `{"contribution":
{...}, "cursor": "..."}`, the contribution as `log --json` has it with the cursor just past it, and a
`{"cursor": "..."}` line ends the output if what came last was filtered out. Without `--since` it starts
at the heads, so only what arrives from then on. A contribution that arrives late through sync is
reported once, however old its timestamp: the cursor counts what it has seen, not times. The cursor
names contributions by full id, so it means the same on every replica; treat it as opaque. With
`--follow` it re-reads the replica every `--interval` (5s, at least 2s) and keeps printing, and exits 0
once its reader goes away. Through `scripts/bk`, `watch` pulls from the team server first, and
`--follow` syncs before each look. Its output is other agents' text: check a contribution with `show`
before acting on it.

## Reading state

```sh
bracken accepted                     # what the default policy accepts
bracken accepted --min-passes 2 --validator val
bracken status                       # the review queue, one line each: waiting or ready first, oldest first,
                                     # then blocked, rejected, superseded, retracted, accepted; at most 40 lines
bracken status --as alice            # alice's work, contradictions of her claims, work waiting for her pass, the rest
bracken status --full                # per claim: what implements it, with passes and what blocked work needs
# A fail with --depends-on shows its work blocked, then ready once all it names is accepted (only each
# validator's latest fail counts for this). Ready isn't accepted: the fail counts until its author retracts it.
bracken status --all                 # plus the claims nothing implements yet
bracken intend $REQ --for 30m        # "I'm on this": shown in status and show until it ends
bracken intend $REQ --renew --for 1h # extend your live intent on it, keeping its rank
bracken status --contender alice --contender bob   # only their intents contend (see Intents)
bracken conflicts                    # divergences and contradictions
bracken findings $PR --json          # the merge gate's findings check for one claim: each finding linked to it,
                                     # untriaged, confirmed, deferred (with the task) or rejected, and which block
bracken show $REQ --json             # every read command supports --json
```

`findings <claim> [--triager NAME]` (manager by default) lists every contribution with a `contradicts`
relation to the claim that isn't retracted and has a link that still counts: live, or retracted by
someone other than the finding's author and the triager. Each gets its triage, from the triager's live
evidence only: `untriaged` (none), `confirmed` (a pass, whatever else), `deferred` (confirmed, with a live
`depends_on` of the triager's from a current task of theirs tagged `deferred`), or `rejected` (no pass).
Untriaged and confirmed ones block the claim. These are `log --open`'s rules, which share the code, but
`findings` looks at the claim itself, current or not, merged or not, as the merge gate does. `--json` gives
`{"claim", "triager", "triager_name", "findings": [{"id", "triage", "task", "blocks"}], "blocking"}`.

## The merge gate

`bracken gate` makes the Ground side of the merge gate's checks (decision `31bb0759ba3c`), the ones
`scripts/merge` has made in bash and jq, in one command: one `ok` or `FAIL` row per check, and exit 0 only
if every one is ok. It always opens the replica with a full check, every object read and verified, never
through the snapshot or the index, whatever `BRACKEN_FULL_CHECK` says, and writes nothing: a tampered cache
can't change its answer (an object overwritten under the snapshot makes it refuse the replica).

```sh
bracken gate $PR --pr 7 --validator manager --validator security --min-passes 2
bracken gate $PR --pr 7 --min-passes 3 --validator manager --validator security --validator reviewer \
  --require-owner-review --require-owner-approval --approval-names-claim --check-experiments-in AGENTS.md
bracken gate --batch $BATCH --validator manager --validator security --min-passes 2 --json
```

Who counts: `--triage-by` (manager by default) and `--owner` (owner by default). A claim the gate reads is
current if `log --current` shows it and neither of them superseded it; anyone else's supersede is ignored
and named on a `note  ignored` line (finding `20a7646f3579`). The checks:

- `claim`: the claim is current. With `--pr <n>`, it is a pr claim for PR #n, tagged pr: typed exactly `pr`
  with conforming typed fields, or untyped with a statement starting `PR #<n> <branch> @ <full sha>:`.
- `gate`, with `--min-passes` (and `--validator`, `--follow-changes`): accepted under that policy.
- `findings`: `findings --triager <--triage-by>`'s check: nothing untriaged, every confirmed one deferred.
- `owner-review`, with `--require-owner-review` (needs `--pr` or `--batch`): a current claim tagged
  owner-review by `--triage-by` whose first line names the claim's full id and the sha, each as a whole word.
- `owner`, with `--require-owner-approval`: a current claim tagged approval by `--owner`, not tagged
  delegated, that `--owner` related `supports` the claim itself; with `--approval-names-claim`, its
  statement also says `of <full id>:`, as `scripts/owner-approve` writes it.
- `experiments`, with `--check-experiments-in <file>`: each word of 8 to 64 hex digits in the file that
  prefixes the id of a claim ever tagged experiment, and each on a `Running:` line, names one current
  experiment that hasn't ended on `--today` (today, UTC, by default), or one a current decision of
  `--triage-by`'s supports. An experiment ends on its typed `expires` key, or its `expires: YYYY-MM-DD`
  line, or 14 days after it was written, and never more than 28 days after. Expired experiments nothing
  keeps, and malformed ones, are also `note  experiments` lines.
- `batch`, with `--batch <claim>` (instead of a claim): a current claim of `--triage-by`'s tagged batch,
  `Batch of <n> on main <sha> tree <key>, tested in this order: 1 PR #<n> <claim> @ <sha>; 2 ...`. Each
  member then gets the checks above (its rows under `== member <k>`), as a pr claim for its PR naming the
  sha the batch lists.

`--json` gives `{"ok", "full_check": true, "contributions", "today", "checks": [{"name", "ok", "detail",
"member"}], "notes": [{"name", "detail"}]}`, plus for a claim `"claim"`, `"pr"` (`{"pr", "branch", "sha",
"weave_proposal"}` or null) and `"findings"` (as `findings --json` lists them), for a batch `"batch"`
(`{"id", "main", "tree", "members": [{"place", "pr", "claim", "sha", "branch", "weave_proposal", "findings",
"ok"}]}`, or null if the batch claim doesn't count), and with `--check-experiments-in` `"experiments"`
(`{"file", "cited", "problems"}`). What the gate doesn't check is the forge and git: the PR's state on
GitHub, main, the test passes' scope, the Ground guards and the freeze's paths stay `scripts/merge`'s.

## Reads from the index

`heads`, `show` (unless `--follow-changes`) and `log` (unless `--open` or `--since <cursor>`) are
answered from the index in `cache/` without opening the store, when it holds exactly what `objects/`
holds (docs/design/index-store.md section 5, Served reads): tens of milliseconds where a full read takes
hundreds. Each read checks that with a stat of every shard and a listing of the ones that changed, and
reads only the printed rows' objects. Whatever the index can't answer for certain, the read answers as
below, through the snapshot, and words every error the same way. A `log` printing more than 1,000 rows
goes that way too. The output is the same either way, which `BRACKEN_FULL_CHECK` compares.

## The verified snapshot

Every read and write opens the replica through `cache/snapshot` in it (`.bracken/cache/snapshot`): the
contributions this replica's readers have already verified, in one file (owner decision `96e282819607`).
A read lists `objects/`, adds the snapshot's contributions without reading their objects or checking
them again, and reads and checks only the objects the snapshot lacks, every validity rule as a full open
checks them (protocol.md, Validity). A command that writes adds to the snapshot as it ends, so the
reads after it find nothing new and write nothing; a read adds to it only when objects arrived another
way, such as a git pull. At this repository's size that skips the signature checks and per-file reads
that are most of a read's cost.

- **Append-only.** The snapshot is a header and then segments, each a batch of contributions with its
  own checksum. A command that added contributions appends one segment holding just those, so a write
  costs about its own object's bytes, not the whole Ground's. When the segments after the first outgrow
  it (and 1 MiB), the next command that writes the snapshot, a read included, rewrites it as one segment.
- **Bounded reads.** Each entry in the snapshot is framed with its id, length and own hash. The id must
  name an object `objects/` lists before the entry's encoding is read, and an encoding is at most a
  contribution's largest size, so a read decodes at most what the replica holds. Encodings are hashed
  and decoded in parallel, in batches of about 64 MiB, each to a contribution with its framed id. A segment whose framing or checksum doesn't hold (a torn append), an empty one, or one
  repeating a contribution ends the read there: the contributions after it are read from their objects
  and checked, and the snapshot is rewritten whole. The read stops at the first contribution naming an
  object that's gone, reading nothing after it, and the snapshot is set aside for a full check.
- **The trade.** An object the snapshot holds isn't read again, so if its bytes are overwritten on disk
  later, or made unreadable, a cached read doesn't notice, where a full check refuses the replica. A
  deleted object is noticed, since every read lists `objects/`, and so is one replaced by a link, a
  directory or anything but a regular file. Anyone who can write `cache/` could hide or alter
  contributions from this replica's readers, but they could already write the replica, keys included.
- **Falling back.** A snapshot that doesn't fit the replica (damaged, of another Ground, naming an object
  that's gone or out of causal order) is ignored: the read is a full check, which then rewrites it. A
  new object that breaks a rule fails the read exactly as a full check does.
- **Forcing a full check.** `BRACKEN_FULL_CHECK=1` makes every read a full check that neither reads nor
  writes the snapshot. `scripts/merge`, `scripts/verify-seq` and `scripts/ground-guards` set it. A read
  the index serves (below) runs both ways in one process and prints the full check's output; if the
  index answered too, its output must be the same byte for byte, or the read fails.
  `bracken verify [--json]` re-reads and checks every object once, prints how many, and rewrites the
  snapshot; it fails, as a full check does, if any object is damaged or overwritten, and also if an
  `agents/` entry could misname an agent (one not named for its own valid name, or a second name for a key).
- **On disk.** `cache/` holds a `.gitignore` of `*`, so git never commits it, and nothing is written
  outside it. `cache/` is opened once without following a link, and everything in it is opened relative
  to it, without following a link or waiting on a FIFO, its type checked on the open file before a byte
  is read or written. A whole snapshot goes to a temporary file of its own, created fresh, then renamed
  into place; a segment is appended with one write. A `cache` that isn't a real directory is never read
  or written: the read is a full check. `bracken view` reads through the snapshot but never writes it. The snapshot is never synced: each replica builds its
  own.

## The web view

`bracken view [--port N]` serves a read-only web view of the replica on 127.0.0.1, with its JSON API
under `/api/` (the shapes are in [docs/design/visualizer.md](design/visualizer.md)) and new work
announced on `/api/events`. It never writes, reads no identity, and sends Ground text only as JSON, under
a Content-Security-Policy that allows no inline script.

`--bind <ip>` serves on the address you name instead, such as this machine's NetBird IP (owner decision
917816c72975). It's repeatable: one process can listen on one loopback and one other address, both at
`--port` (decision 5863740ca157).
- On a non-loopback address, anyone who can reach that network can read the whole Ground: there's no
  login, and it says so when it starts.
- It never binds every interface (`0.0.0.0`, `::`), a multicast or a broadcast address.
- Each listener has its own Host rules:
  - the loopback one answers to `127.0.0.1:<port>` and `localhost:<port>`;
  - the other answers to its own `<ip>:<port>` and any names given with `--host <name>`.

For example: `bracken view --bind 127.0.0.1 --bind <ip> --port 7392 --host <name>`.

`bracken view --runs <dir>` adds an experiment run to the view's Runs page: one mode's run directory, or a
directory of mode runs side by side. It reads each run's `report.json` once, at start, which
`bracken-experiment report --json <run> > <run>/report.json` writes, after checking it's for the run's
plan. It shows only that report and the plan's waves, and never serves a file. It looks no deeper than
the directory's children, refuses every symlink and any home directory, and is refused unless the view
listens on loopback only.

On the Weave Ground the view is `scripts/weave view [--port N]`: the pinned binary, in the foreground, on
127.0.0.1 only. `scripts/weave` lets `view` through only with `--port`, the policy options
(`--min-passes`, `--validator`, `--follow-changes`), `--as` and help. It refuses `--bind`, `--host`,
`--runs` and anything else ([design/weave-view.md](design/weave-view.md) section 6).

## Moving contributions between replicas

```sh
bracken sync ../other-checkout       # exchange with another replica on disk
bracken serve --tokens T --allow A --first-seen L   # serve this replica on 127.0.0.1
bracken serve ... --keys K --scopes S --signed L2   # and sign for the identities whose keys are in K
BRACKEN_TOKEN=... bracken sync http://127.0.0.1:<port>
bracken sync --exec ssh host bracken --dir <path> serve --stdio
bracken export ground.mrb            # or carry a bundle over any transport
bracken join ground.mrb              # create a new replica from a bundle
bracken import ground.mrb            # add a bundle to an existing replica
```

### Keys a server holds

A server can hold identities' keys and sign for them (docs/design/agent-keys.md, 4.1 and 4.2), so no key
of theirs sits in a replica's `identities/`. `bracken id new <name> --key-dir <dir>` makes an identity with
its private key in `<dir>` and only its public entry in the replica's `agents/`. `bracken serve --keys
<dir> --scopes <file> --signed <log>` binds each credential in `--tokens` to the key of the same name in
`<dir>` (which must be 0700), and answers `POST /v1/<ground>/sign`: the body is a contribution's content
in canonical encoding, the reply its 64-byte signature. It signs only if the content re-encodes to the same
bytes, is for its Ground and protocol 1, is authored by the token's own key, holds none of its keys (those in `<dir>/retired/` included, which it
reads for this check only and never signs with), and is
within that name's scope in `--scopes`, a TOML file it reads on every request:

```toml
[scope."builder-*"]          # a name, or a name's start and '*'; an exact name wins, then the longest
kinds = ["claim", "relation", "evidence", "retract"]   # absent: nothing
relations = ["implements", "refines"]                  # absent: none
forbidden_tags = ["decision", "approval"]              # and tags = [...]: the only tags allowed
```

Before it answers, it appends `{"id", "credential", "signed_ms"}` to `--signed` and syncs it, so every
signature it gave is in the log (a contribution it signed may still be refused by the client's replica
afterwards, and never stored). A key file moved out of `<dir>`, or into `<dir>/retired/`, is no longer signed with, nor is a key whose public
key is in `<dir>/retired.jsonl` (`{"name", "agent"}` lines) or `<dir>/retired/`, even if a copy is back in `<dir>`.

`bracken id scope <name> --scopes <file> [--json]` says what a server would sign for `<name>` under that
scopes file, parsed and matched by the server's own code: its kinds, relations and tags, or that it has no
scope. A file the server couldn't parse fails it, naming why; the server would then sign nothing. It reads
only the file, and needs no replica. `scripts/team-server ready` uses it. With `--kind <kind>`,
`--relation <kind>` or `--tag <tag>` (each repeatable), it also judges each by the server's own check: a
contribution of that kind, a relation of that kind, a claim carrying that tag (a `type:<name>` tag by its
type's names too). It prints `refused <kind|relation|tag> <which>: <why>` for each one refused, and exits 1
if any is; with no scope, all are. `--json` adds them as `refused`, a list of `{what, which, why}`.

A write command signs with the identity's file in `identities/` if there is one. Otherwise, with
`BRACKEN_SIGN_URL` (a loopback server's URL) and `BRACKEN_SIGN_TOKEN_FILE` set, it sends the content to
that server and checks the signature it gets back before adding the contribution; `scripts/bk` sets both
for its writes. The contribution is byte for byte what the key file would sign.

## Batch reads

`bracken batch` runs many reads on one opening of the replica, for scripts that would otherwise start
`bracken` once per lookup (`scripts/merge` does: one pull and one full check for all its reads). Each line
of stdin is one request, a JSON array of the arguments after `bracken` of `log`, `show`, `findings` or
`heads`, with `--json`, and no `--dir` or `--as` (batch's own apply). It prints one JSON line per request, in
order: `{"ok": true, "result": <what that read prints alone>}` or `{"ok": false, "error": "<why>"}`, and
skips blank lines. A failed request fails alone; batch exits 0 unless it can't read stdin.

```sh
printf '%s\n' '["show", "'$PR'", "--json"]' '["log", "--tag", "pr", "--current", "--json"]' | bracken batch
```

## Typed claims

A claim's tags take three forms besides plain ones (`note`), each mapping one-to-one onto a field protocol v2
is to hold: `type:<name>` (at most one), `<key>:<value>` (one value per key; `type` and `ref` aren't keys)
and `ref:<role>=<id>` (the full id). `claim` refuses, writing nothing, a tag with a comma, a space, a control
character or a capital letter, a malformed typed tag, two types or two values for one key. `--type <name>`
(or `--tag type:<name>`) adds `type:<name>` and the type's plain tag, and checks the type's shape: the keys it needs, their values'
kinds, and the relations it is written with. A type `claim` doesn't know is refused, to catch a misspelt one.
`--attr key=value` adds `key:value`; `--ref role=<id>` (a unique prefix will do) adds `ref:role=<full id>`
and makes the id a parent, so the cited contribution is causally before the claim. `--contradicts`,
`--supports`, `--implements`, `--refines`, `--depends-on` and `--tests` (each repeatable) write relations
from the claim in the same call, after it, each printed on its own line. They are separate contributions:
if one fails, the claim and the relations before it stay (the Ground is append-only), the command exits 1
naming the claim, and the rest can be written with `relate`.

```sh
bracken claim "x.rs:3 drops the error" --type finding --attr severity=medium --attr label=confirmed --contradicts $PR
bracken claim "<summary>" --type digest --attr scope=merge-gate --attr of=decision --attr count=2 \
  --depends-on $D1 --depends-on $D2
bracken claim "<task>" --type task --attr scope=weave+merge-gate --attr touches=crates/bracken/src+docs/cli.md
```

A value holding several items joins them with `+`, as a tag holds one value per key. `scope` (on `digest`,
where it is needed, and `decision`, `gotcha`, `preference`, `reference` and `task`) is 1 to 8 scopes, none
repeated, where the reserved `all` and `archive` combine with no other. `touches` (on `task`) is a footprint
of 1 to 16 relative `/`-separated paths, at most 256 bytes, with no empty, `.`, `..` or `*` segment, or `*`
alone. A `digest` needs `scope`, `of` and `count`, and is written with its `--depends-on` sources; `brief`
reads digests (Briefs, below), and footprints are only recorded, by `--attr` and `intend --touches`
([brief-and-intents.md](design/brief-and-intents.md)).

These are client checks: validity never looks at tags, so a contribution written another way stays valid.
`show`, `log` and the other `--json` reads give a claim with any typed tag a `typed` field, `{"type", "data",
"refs": [{"role", "id"}], "problems"}`, where `problems` lists what doesn't conform (a reference that isn't a
parent included), at most 20 and then a count of the rest, and refuse nothing. A claim whose plain tags
break the syntax gets the field too. Reading tags is linear in their number. The shapes are listed in [development.md](development.md), Typed claims.

## Briefs

`bracken brief` is one bounded, deterministic start-of-task read ([brief-and-intents.md](design/brief-and-intents.md),
section 2). Per type (`--of`, by default decision, gotcha, preference and reference, in that order), it prints the
validated digests that serve the brief's scopes, then every current item of that type that no served digest
covers. It is a read: through `scripts/bk` it pulls first.

```sh
bracken brief --task $TASK --scope merge-gate --authority manager --validator manager --validator reviewer
bracken brief --of gotcha --level full --budget 32000   # gotchas only, in full, digests off
bracken brief ... --archived                            # also the items only an archive digest covers
bracken brief ... --json                                # the same content
```

- **Digests** are claims typed `digest` (Typed claims, above). Their sources are their current `depends_on`
  relations written by their own author. A digest is used only when the brief's policy (`--validator`,
  `--min-passes`, with follow-changes always on) assesses it `accepted` or `needs_recheck`, and its counted
  passes (never its author's own) from at least `--min-passes` validators *cover* its sources: every current
  source relation, and every retraction of one (or of a retraction), is a causal ancestor of the pass. Its
  `count` must also equal its sources of type `of`. Without `--validator`, or with `--no-digests`, no digest is
  used, and the header says `digests off: ...`.
  - *served* (accepted, validated): `digest <id> (<scope>) <date> <author>, <n> <type> items, validated by
    <validators>: <text>`, and its sources aren't listed again;
  - *stale* (needs_recheck, validated): `STALE digest <id> (<scope>): <n> sources changed`, its text withheld,
    then each change's live replacement in full (or `retracted <id>`) and its unchanged sources at `summary`;
  - *unvalidated* (accepted or needs_recheck, but not covered, or a wrong `count`): `UNVALIDATED digest <id>
    (<scope>): <why>`. Its text and its scoping are unused, so its sources print raw;
  - pending, rejected, superseded or retracted: ignored, so its sources print raw.
- **Scopes.** The brief serves `--scope` values, the task's `scope:` values and `all`; with none of the first
  two, every scope. An item's scopes are its own `scope:` if it has one, else those of every validated digest
  (served or stale) of its type that lists it, else `all`. An item whose only scope is `archive` is left out
  and counted in the footer, unless `--archived`. STALE and UNVALIDATED lines print for digests that meet the
  brief's scopes, and for `archive` digests.
- **Authority.** Decision and preference items count only from `--authority` authors (repeatable). Without
  `--authority`, those from every author print as ids only, whatever `--level`, and the header says so.
- **Levels** nest: `ids` is `<id12> <date> <author>` (the date is the item's `date:` attribute, else its
  timestamp's day in UTC), `summary` adds the first sentence (cut at 240 bytes), and `full` the whole statement.
  Every Ground string in the text is escaped as in `log`.
- **Budget** (`--budget`, 16000 bytes of output). The header, task, STALE and UNVALIDATED lines, "for you" and
  the footer always print. Then each other line (a STALE digest's expansion, a served digest, an uncovered
  item, in output order) gets its ids line while those fit; the rest are omitted and counted in the footer,
  `omitted: <n> <type> items (rerun with --of <type> --level ids, or a larger --budget)`. Then each line printed
  is raised to its level (`full` for a served digest or a replacement, `summary` for an unchanged source,
  `--level` for an item), in order, where that fits.
- **The task** (`--task`): its statement in full, what currently implements it with its status, its live
  intents, and the open findings against what implements it (triaged by `--triager`, manager by default).
- **For you** (`--as`): contradictions of your current claims, with their triage, and answers (`refines`
  relations from others' contributions) to your current `question` claims, at most 20 lines of each.
- **Determinism.** Sections in the order above, digests by scope then id, items in causal order. Nothing
  reads the clock except the task's live intents, so the same heads give the same bytes. The footer ends with
  the cursor (the causal heads, as `log --since` takes them).

`--json` gives `{"cursor", "policy": {"validators", "min_passes", "follow_changes"}, "digests_off", "scopes"
(null for every scope), "authority", "budget", "used" (the text's bytes), "level", "task"?: {"id", "author",
"author_name", "date", "statement", "implemented_by": [{"id", "kind", "author", "author_name", "status"}],
"intents": {"live": [{"id", "author", "until", "root", "winner"}]}, "open_findings": [{"id", "against", "triage"}]}, "sections":
[{"type", "digests": [{"id", "scope", "author", "author_name", "count", "sources", "validated_by", "status"
(accepted, needs_recheck or unvalidated), "level" and "text" (served), "changes" and "expanded" (stale), "reason"
(unvalidated)}], "items": [{"id", "level", "date", "author", "author_name", "text"?}], "omitted", "archived"}],
"for_you"?: {"caller", "contradictions": [{"relation", "from", "to", "author", "triage"}], "answers":
[{"relation", "from", "question"}]}}`. An omitted line's level is `omitted`. The task lists every live intent with
`show`'s marks (`[winner]`, `renews <root>`; see Intents) under the default rule, any author up to 4h out;
`--contender` and `--max-for` on `brief` come with `bracken queue` (brief-and-intents.md section 4, PR 5).

## Intents

**Intents** are a convention on ordinary contributions, not part of the protocol. An intent is a
claim tagged `intent` and `until:<RFC 3339 time>`, related to the contribution it's about by a
`refines` relation from the same author; `bracken intend <id> [--for 1h]` writes both. `status`
and `show` list an intent as live until it expires, its author retracts it, or its author relates
something that `implements` the contribution. Retracting that relation makes the intent live again.
A claim tagged `intent` without an expiry, or without a `refines` relation from its author, is an
ordinary claim. Like every timestamp, the expiry is advisory: it's the author's clock, so readers
treat it as a hint, not a lock.

When several intents are live on one contribution, one **holds** it, by a rule every replica holding the
same contributions computes alike, whatever order they arrived in, with no clock but expiry and no lock
([brief-and-intents.md](design/brief-and-intents.md) 3.2):

- **Contenders** are the live intents, less two filters that `status` and `show` take:
  `--contender <agent>` (repeatable; without it anyone's intent contends, and the output says
  `contenders: any author`), and `--max-for <duration>` (4h by default): an intent whose expiry is more
  than that after the reader's clock is ignored.
- **Root:** each contender ranks by its root. From the contender, the walk steps back along a
  `supersedes` relation while its author wrote exactly one that stands, to an earlier intent of theirs,
  a causal ancestor, that `refines` the same contribution, isn't retracted, and whose expiry is no
  earlier than the later one's minus `--max-for` (only the two signed expiries; never the clock). The last
  intent reached is the root. So a renewal keeps its rank, but an intent superseding one on another
  contribution, a retracted one or a lapsed one ranks as itself.
- **Earliest:** a contender whose root has another contender's root as a causal ancestor drops out: its
  author intended after seeing someone else's intent.
- **Winner:** of the rest, the one whose root has the smallest id.

The two-step reservation: pull, then `intend` at once; wait 5 to 10 s, read again, and start if you won,
or `retract` your intent if you lost. If the winner expires undelivered, the next contender wins, or
with none left, the contribution is free again.

`intend` takes `--for` (1h by default) up to `--max-for` (4h) minus a 5-minute margin for clock skew, so
3h55m by default; beyond that it's refused, writing nothing. `--renew` writes a new intent that also
`supersedes` your one live intent on the contribution, so it keeps that intent's rank; it is refused,
writing nothing, if yours expired (by your clock) or was retracted, or you hold none or several: take it
afresh with a plain `intend`, which ranks as a new contender. `--touches <footprint>` records
`touches:<footprint>` on the intent, checked as the tag parser and `touches` on a task check it (see
Typed claims). Bracken only compares footprints, and never reads a file they name.

`show` prints each live intent with its marks: `[winner]`, `[ignored: not a contender]` or
`[ignored: until beyond max-for]`, and `renews <root>` when it ranks by an intent it renewed; `status`
lists them under `live intents:` the same way, after a `contenders:` line. In `--json` each intent has
`root`, `winner` (true or false), `ignored` (the reason, or null) and `touches` (or null); `show --json`
and each claim of `status --json` have `winner` (the winning intent's id, or null), and `show --json` and
`status --json` have `contenders` (the `--contender` keys, or null for any author) and `max_for_ms`.

## Metrics

`bracken metrics` prints the week's process metrics and every experiment's state, read from the Ground and,
inside a git checkout, its main line (task `511eec021049`, decision `31bb0759ba3c`). It is
`scripts/metrics` in Rust: the same numbers, under the same `--json` keys, by the rules `scripts/metrics`'s
header states, and a test runs both on shared fixtures and requires their JSON to agree. It reads only; with
`--post` it also writes one claim.

```sh
bracken metrics                         # last complete week (Monday to Sunday, UTC) before today
bracken metrics --week 2026-11-30 --json
bracken metrics --reviews --all --json  # review calibration over the whole history
bracken metrics --post --as runner      # print the line and record it as a claim typed metric
```

- `--week <Monday>` and `--today <day>` (YYYY-MM-DD, UTC) pick the week, by default the last complete one
  before today; a week that isn't a Monday, or a date that isn't a real day, is refused. `--ref` names the
  main line (by default `origin/main`, else `main`) in the git checkout holding the current directory.
  Outside git, or with neither ref, the git-derived counts (`prs_merged`, `reverts`, `follow_up_fixes`,
  the reverts in `escapes_14d`) are 0, their ratios null and `builder_pass_minutes` null, so a Ground holding
  no code reads too.
- `--json` prints `{week, prs_merged, reverts, follow_up_fixes, findings_real, findings_rejected,
  findings_untriaged, review_rounds_per_pr, gate_misfires, owner_asks_gated, owner_asks_other,
  experiments_active, builder_pass_minutes, escapes_14d, perf_claims_without_ab, experiments: [{id, metric,
  ends, days_left, state, missing}], findings_real_per_pr, findings_rejected_per_pr}`. A ratio is null over
  nothing; a whole number prints without a fraction.
- `--reviews` prints review calibration instead of the week's line, seven lines: finding precision (real /
  (real + rejected), three places) by reviewer, model, severity and class, and the overlap of reviewer's and
  security's findings on pr heads both reviewed. It reads live records only. With `--json` it adds the
  object's `reviews` key, `{window, findings, by_reviewer, by_model, by_severity, by_class, dual_review}`,
  every other key unchanged; `--all` (with `--reviews`, not `--week`) widens only `reviews` to all history.
- `--post` signs as `--as` (`scripts/metrics --post` passes `runner`) and takes none of `--json`, `--reviews`
  and `--all`. It checks the identity can sign before it reads anything: if not, it prints and writes
  nothing. It prints the line, then records it as a claim typed `metric` whose keys are the week and every
  number (null ones left out), and prints `claim <id>`. It reads the replica as it is: pulling from the
  team server first, and pushing the claim, stay `scripts/metrics`'s.

The text output makes every Ground string printable (`\u{1b}` for an escape, as `log` does); `--json` keeps
it as it is. Every pattern is matched by hand in linear time, with no backtracking regex, so a long statement
or method costs linear time (findings `748a1bed6afa`, `e59772be2e46`, `96f7365f6008`). JSON object keys are
sorted, unlike `scripts/metrics`'s, which keeps jq's order.

## Weave

`bracken weave` keeps source trees in a Weave Ground: file versions and manifests imported from git,
lines and their decisions, proposals, merges, and the checks that make a line green. The spec is
[docs/design/weave.md](design/weave.md); this section follows `bracken weave <command> --help`. In this
repository the Weave Ground is reached only through `scripts/weave`, which picks the Ground and refuses
what an identity may not run (AGENTS.md).

```sh
bracken weave init --dir <new dir> --as alice     # the Weave marker and a `main` line
bracken weave import --from-git HEAD --as alice   # or --index; --dry-run lists what it would write
bracken weave propose --from-git HEAD --summary "..." --as alice   # against the line's head, or --base
bracken weave integrate --proposals <id> --as alice                # integrator only
bracken weave head                                # the line's head and its manifest
bracken weave verify --git HEAD                   # the head against a commit's tree; non-zero if they differ
```

Every command takes `--dir` and `--as`, and `--line <id or name>` where it reads or writes a line (the
default line otherwise). Every read has `--json`. A manifest is named by its content hash,
`blake3:<hex>`; a decision or proposal by its id.

| Command | What it does |
|---|---|
| `init [--purpose P]` | Creates a Weave Ground at `--dir`: the Weave marker and a `main` line, signed with `--as`, whose AgentId it writes as the Ground's root (`weave-root`). `--dir` must not exist yet and its parent must; refuses if the parent is inside a git checkout |
| `import (--from-git REV \| --index) [--repo R] [--dry-run]` | Records a git tree as file versions (only those new to the Ground) and one manifest. Takes git's view only: a commit's tree, or the index. Refuses, writing nothing, if anything looks like a secret |
| `checkout --manifest H <dir>` | Writes a manifest's tree into an empty directory. Never follows a symlink; on a failure part way, removes what it wrote |
| `diff A B` | The per-file difference between two manifests or decisions, with a unified diff of each changed text file |
| `verify --git REV [--at D \| --manifest H]` | Compares a manifest with a commit's tree: the same paths, modes and bytes, with the excluded root entries left out. Exits non-zero if they differ. Compares the line's head unless `--at` or `--manifest` names another |
| `check` | Prints the replica's root, then lists Weave payloads that are invalid or break the ancestor rule, manifests not yet complete, the root's markers past the one that counts, markers not by the root, and policy versions ignored for citing no owner decision. Exits non-zero when it lists any. `--json` adds `ground`, `root` and `marker` |
| `root set <AgentId> [--replace <AgentId>]` | Sets the replica's root, the one identity whose marker can count, in the file `weave-root` beside `ground.json` (`weave init` writes it for its signer). Refuses unless that AgentId signed a valid marker here, and, when a root is already set, unless `--replace` names it. In this repository only `scripts/weave`'s one exception runs it, and only to the committed pin `.config/weave-root` (docs/design/weave-marker.md, option A) |
| `head` | The line's head with its manifest, or every head of a forked line |
| `log [--limit N] [--since D]` | The line's decisions, newest first in causal order (20 by default): manifest, parents, breakage and note |
| `status [--index] [--at D]` | Git's `HEAD`, or its index, against the line's head (or `--at`, needed while the line is forked): each file added, modified, deleted or with its mode changed |
| `propose [--from-git REV \| --index] [--base D] [--summary S] [--dry-run]` | Records a tree (git's view, with import's refusals) and a proposal to integrate it onto the line, against a base decision, by default the line's head |
| `integrate` | Integrator: records the line's next decision, with every head of the line as a parent, so on a forked line it settles the fork. The tree is `--from-git REV` (default `HEAD`), `--index` or `--manifest H`, or `--proposals P...` merged in order onto the line's head, file by file against each one's base, with the resolutions the Ground holds; a conflict without one stops it, listed, and nothing is written. `--mirrors REV` (stage 2a) writes the merge only if it equals the commit's tree. `--run` runs the line's checks first, for your information only. `--answer`, `--breakage`, `--goal` and `--note` fill in the decision. Refuses if the decision wouldn't qualify |
| `green [--manifest H]` | The line's green under its current policy, and per head each check's counted results, with the fails a later attempt replaced. With `--manifest`, any manifest the replica holds, leaving out the integrators' own results |
| `review [--proposal P]` | Reviews of the line's heads and open proposals, and the objections the next move must answer, with the dispositions each allows |
| `validate --manifest H [--check NAME]... [--again] [--timeout S] [--runner DIR] [--dry-run]` | Validator: runs the line's named checks (default: all) on a manifest and records each result on it. A check runs through the sandboxed check runner unless it has an executor: a `box` check runs on a remote box, and a `mac` check on this Mac, unsandboxed ([weave.md](design/weave.md), *Checks outside the sandbox*). Such a check needs `--runner`, the directory its runner script is in. Only for one of the line's validators; refuses a check you already have a latest result for unless `--again` |
| `line create <name> --owner-decision ID` | Creates a line: its first policy version, signed by `--as`, who alone can change it. `--integrator`, `--validator`, `--goal-setter`, `--check NAME=ARGV`, `--executor NAME=KIND:SCRIPT` (a check that runs outside the sandbox: `box` on a remote box, `mac` on this Mac, unsandboxed) and the guardrails `--max-known`, `--max-age`, `--protected` set the policy |
| `line policy <line> --owner-decision ID` | Writes a new version of the line's policy, superseding every current version. Only the line's author can; an option not given keeps the current value, and `--clear` empties a list |
| `line merge <from> --into <line> [--base D] [--dry-run]` | Integrator: merges one line's head into another's, file by file against their merge base. With every conflict resolved, writes the merged manifest and a decision whose parents are both heads; otherwise lists the conflicts and writes nothing |
| `resolve <path>` | Writes a resolution for the conflict at one path of a merge, named as `line merge` (`--into`, `--from`) or `integrate` (`--proposals`) names it: `--take into\|from\|<resolution>`, `--delete`, or `--file F`. `--markers F` writes nothing to the Ground, only a file with the conflicting regions between markers, to edit and give to `--file` |

A policy version, from `line create` or `line policy`, counts only if it cites an owner decision with
`--owner-decision`. In a merge, a text file both sides changed merges line by line, three-way; it
conflicts only where both sides changed the same or adjacent lines differently. A file that isn't
text (over 8 MiB, not UTF-8, or holding a NUL), or whose diff on either side is longer than 10,000
lines once their common first and last lines are set aside (`MAX_DIFF_LINES`,
`crates/tree/src/text_merge.rs`), conflicts as a whole file. So does a mode conflict or a delete
against a change; each needs a resolution.
