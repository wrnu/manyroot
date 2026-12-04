# Briefs, digests and intents

> **Design, 2026-12-03.** Task `d13c20827a46`, under decision `5bacd1da24d0`
> item 4: `bracken brief` with self-invalidating digest claims, and
> deterministic intent tie-breaking with `touches:` footprints for the work
> queue. Design only: nothing here is built. The open questions went to the
> manager (`57ea685d8df6`), who answered in decision `85c683e6bd88`
> (section 5).

Two mechanisms, both from research C (R8, R9) and layers.md Phase 6:

- **A. Brief and digests.** An agent's start-of-task read today is about 205
  KB in full, or 52 KB compact and cut mid-sentence. `bracken brief` returns
  one bounded, deterministic read. Validated digest claims summarise many
  items, and a digest is withheld as soon as anything it summarises changes.
- **B. Intents that resolve.** Two agents can take the same task. A
  two-step convention (intend, wait and sync, then a deterministic winner)
  settles it without locks. Optional `touches:` footprints let the queue tell
  contended tasks from clear ones.

Both live in `crates/bracken`, the application layer. `manyroot` gains
nothing: digests use the existing `follow_changes` rule
([acceptance-follows-changes.md](acceptance-follows-changes.md)), and
intents stay a convention on ordinary claims (cli.md, Intents). No encoding,
id, signing context or validity rule changes.

## 1. Measured: is `--follow-changes` fast enough today?

Yes, at this Ground's size. Phase 4 (incremental acceptance) is not a
prerequisite for digests. It is needed before about 100k contributions.

**Setup.** A copy of this repository's Ground at 2026-12-03T19:05Z: 15,708
objects, 15,901 after the simulation below. `identities/` and `cache/` were
not copied. It lived under `$TMPDIR/bracken-scratch/d13c20827a46`. The
binary was a release build of `main` at `ae3661aac`, on an Apple M1 Max
(10 cores) at load averages 15 to 23 from other agents. Each figure is the
median of 7 runs (5 for the digest rows), in wall-clock time, including
process start and opening the replica. The scratch directory, with its
timing scripts, was removed afterwards. The policy is `--validator manager --min-passes 1` where it
says "policy", and the default policy otherwise.

| Read (warm verified snapshot) | Without | With `--follow-changes` | Added |
|---|---|---|---|
| `heads` | 157 ms | n/a | n/a |
| `log --tag decision --current` | 170 ms | n/a | n/a |
| `show <task>` | 157 ms | 161 ms | ~0 |
| `show <task>` (policy) | 151 ms | 147 ms | ~0 |
| `show <digest>` with 187 `depends_on` (policy), fresh | 172 ms | 273 ms | ~100 ms |
| the same digest, stale (needs_recheck) | n/a | 249 ms | n/a |
| `accepted` | 170 ms | 375 ms (291–659) | ~130–200 ms |
| `accepted` (policy) | 190 ms | 401 ms (273–556) | ~130–210 ms |
| `status --json` (policy) | 167 ms | 250 ms | ~83 ms |
| `status` | 227 ms | 257 ms | ~30–80 ms |

| Read with `BRACKEN_FULL_CHECK=1` (as `scripts/merge` runs it), 3 runs | Time |
|---|---|
| `heads` | 0.90 s |
| `accepted` | 0.91 s |
| `accepted --follow-changes` | 1.01 s |

- **What the numbers say.**
  - Opening the replica costs about 150 ms. One subject under
    `--follow-changes` costs nearly nothing more.
  - The assessor's shared work costs about 80–200 ms, once per process.
    This is the causal sweep plus the reachability walk (acceptance-follows-changes.md, As built).
  - A brief assesses a handful of digests through one assessor. It should
    cost about one `status --json --follow-changes`: about 0.25 s warm, or
    about 1 s under a full check.
- **The digest simulation.** This was on the scratch copy only, with two
  throwaway identities, `digester` and `checker`. It made a digest claim
  that `depends_on` all 186 current decisions plus one source of its own.
  `checker` recorded a pass, so it was `accepted`. `digester` superseded its
  source, so it became `needs_recheck` with 1 change. A second pass made it
  `accepted` again. The mechanism needs no new code.
- **The first, cold runs** were 500–560 ms for every read. That was before
  the copy's snapshot had been consolidated by a write. That is the price
  of a replica that has just been copied or pulled, not a steady state.
- **What `--follow-changes` flags today.** Under the default policy, 118 of
  1,346 accepted subjects become `needs_recheck`: 111 `pr` claims and 7
  findings, mostly whose task was later superseded. Briefs never assess
  those. The figure belongs to the separate merge-gate opt-in (layers.md
  C11).
- **Scale.** The sweep is `O(N·C/64)`, and the topological order is
  computed per open. At 1M contributions both are about 60x today's, so
  several seconds. That is Phase 4's job (`accepted --follow-changes` under
  100 ms at 1M). Briefs don't wait for it.

## 2. Part A: `bracken brief` and self-invalidating digests

### 2.1 What a brief must fix

This Ground's current start-of-task items (measured on the same copy):

| Type | Current items | Full statements | First sentences | With any scope or topic tag |
|---|---|---|---|---|
| decision | 186 | 135 KB | 38 KB | 0 |
| gotcha | 117 | 59 KB | 20 KB | 0 |
| preference | 15 | 6.5 KB | 2.5 KB | 0 |
| reference | 10 | 4.1 KB | 1.8 KB | 0 |
| **total** | 328 | **205 KB (~51k tokens)** | **62 KB (~16k)** | **0** |

The compact logs AGENTS.md asks for are 52.6 KB, cut at 120 characters.
Nothing is scoped, so filtering alone can't help. Research C's ~4k-token
target needs consolidation: digests.

### 2.2 The digest claim

A digest is an ordinary claim whose statement is the summary:

```sh
bracken claim "<summary text>" --type digest \
  --attr scope=merge-gate --attr of=decision --attr count=23 \
  --depends-on <source 1> … --depends-on <source 23>
```

- **Shape** (a new entry in `typed.rs` `SHAPES`):
  - type `digest`, plain tag `digest`;
  - `scope`, required: the components it serves, one or more `Word`s
    joined by `+` (below);
  - `of`, required: a `Word`, the type it summarises (`decision`, `gotcha`,
    `preference`, `reference`, or any other);
  - `count`, required: a `Count`, how many sources it summarises;
  - written with at least one `depends_on` relation, in the same call.
- **Sources** are the targets of the digest's *source relations*: the
  current (not retracted) `depends_on` relations from the digest that its
  author wrote. Those are exactly the relations that count for
  `follow_changes` at the digest (acceptance-follows-changes.md, The rule).
  So a source being superseded by its author, or retracted, makes the
  digest `needs_recheck`. A source's own dependencies count too, by its
  author's relations, so changes are followed transitively.
- **Sources are bound to the passes** (finding `9d23123a29c8`).
  `follow_changes` treats only supersessions and retractions of nodes as
  changes, not a relation added or retracted later. So without this rule,
  the author could add or drop sources after validation, alone. A counted
  pass **covers** the digest's sources if both of these are causal
  ancestors of the pass:
  - every current source relation;
  - the retraction of every source relation the author has retracted.

  So the validator saw the source set exactly as it stands. A digest is
  *validated* only if at least `min_passes` of its counted passes cover its
  sources. Otherwise the brief prints `UNVALIDATED digest <id>: sources
  changed after its passes`, which the budget can't drop, uses neither its
  text nor its scoping, and leaves its sources uncovered. The check is
  `Graph::is_ancestor` per pair of pass and relation, in `crates/bracken`.
  A digest has tens of relations and a pass or two, so this is cheap.
  `count` must also equal the number of sources of type `of`.
- **Served only when validated and accepted.** A digest is used under the
  brief's policy (`--validator`, `--min-passes`), with `follow_changes`
  forced on. The author's own evidence never counts (`Policy::counts`). A
  digest that is pending, rejected, `needs_recheck`, superseded, retracted
  or not covered by its passes is never served as a summary.
- **No validators, no digests** (finding `bb4201434f3e`). Without
  `--validator`, `Policy::default()` counts any author but the digest's
  own, so a stranger with two keys could validate a digest. A brief given
  no `--validator` therefore uses no digests, for serving or for scoping,
  as `--no-digests` does. Its header says `digests off: no --validator
  given`.
- **What a validator checks** (evidence method `digest check`):
  - every source is cited;
  - the text says nothing its sources don't;
  - nothing binding in a source is left out;
  - `count` matches the sources;
  - each source is of type `of`;
  - each source applies to the digest's scopes, and only to them, since
    the digest moves a legacy item out of every other scope's brief
    (finding `57e254ee9db6`);
  - for an `archive` digest, each source no longer binds anyone.

  A pass is a judgment, so it's the validator's name on the line. It
  attests to the summary and to the scoping alike: passing a digest
  re-scopes its sources.
- **Who validates, for this team** (decision `85c683e6bd88`):
  `--validator manager --min-passes 1` for digests a builder or gardener
  writes. Briefs pass `--validator manager --validator reviewer
  --min-passes 1`, so a digest the manager writes can be validated by
  `reviewer`. The author never counts, so the manager can't pass their
  own.
- **Updating.** Its author supersedes it with a new version. The new
  version is pending until it is passed. Meanwhile the brief falls back to
  raw items (section 2.5), so an update never hides anything. A validator may
  instead re-pass a `needs_recheck` digest whose text still holds after the
  change. That clears it under the existing rule.

`scope` is added as an optional key to the shapes of `decision`, `gotcha`,
`preference`, `reference` and `task`. New items can then say where they
apply (`--attr scope=weave`). An item may name several scopes (decision
`85c683e6bd88`). A tag holds one value per key, so they are joined by `+`,
as `touches:` is (section 3.3): `--attr scope=weave+merge-gate`. That is a
new `Kind::Words`: 1 to 8 `Word`s joined by `+`, with none repeated. Most
items take one. A digest's `scope` takes several the same way, and serves
each brief whose scopes it meets. `all` and `archive` are reserved: `all`
is every brief, and `archive` is covered in section 2.3. Neither combines
with another scope.

This team's vocabulary (decision `85c683e6bd88`) is `weave`, `ground`,
`merge-gate`, `eval`, `view`, `protocol` and `process`. It is a
convention, not checked by `bracken`, so other Grounds choose their own.

### 2.3 Scoping legacy items without their authors' keys

The 328 current items have no scope, and only their authors could
supersede them. Scope is therefore read from **who covers what**, never by
rewriting an item. An item's **effective scopes** are:

1. its own `scope:` attribute, if it has one; otherwise
2. the scopes of every *validated* digest whose sources include it. That
   is a digest that is current, of type `of` matching the item's type,
   `accepted` or `needs_recheck` under the brief's policy (which needs a
   `--validator`), and covered by its passes (section 2.2). A `needs_recheck`
   digest still classifies, because its scoping was validated and only its
   text is in doubt. Otherwise
3. `all`.

So the digest's `depends_on` relations are the retroactive scoping. They
were written by the digest's author, about items anyone wrote, and judged by
a validator. A legacy item that no digest covers is in every brief, so the
fallback shows more, never less.

- **`archive`.** An item whose only effective scope is `archive` is left out
  of every brief, and only counted: `archived: 41 (bracken brief … --archived)`.
  Examples are this Ground's Forge-era decisions, which the Forge move made
  obsolete without their authors superseding them. Getting there takes a
  validated `archive` digest, so one agent can't hide an item alone.
- **Authority types.** `decision` and `preference` items count only from
  `--authority <agent>` (repeatable; for this team, `manager`). Anyone can
  write a claim tagged `decision`. Without this, a stranger's "decision"
  would land in every brief as an uncovered raw item. Digests of those types
  cover only items from these authors. This is research C's `authority`
  decision mode (R1), as a flag until rulebooks exist (layers.md Phase 5).
- **With no `--authority`**, there is no default author. Authority-type
  items from every author are listed, but at `ids` level only, whatever
  `--level` says, and the header says `authority: none given, decision and
  preference shown as ids`. No stranger's text reaches the reader unasked.
  Prompt injection needs a `show`, which is today's exposure. With
  `--authority`, only the named authors' text is printed. `gotcha` and
  `reference` aren't authority types: anyone's text is printed, as `log`
  prints it today. `--authority` is the way to narrow them too, by giving
  `--of` only the authority types.

### 2.4 The algorithm

```
bracken brief [--task <id>] [--scope <s>]… [--of <type>]…
              [--budget <bytes>] [--level ids|summary|full]
              [--authority <agent>]… [--archived] [--no-digests]
              [--validator <agent>]… [--min-passes N] [--json]
```

Defaults: `--of decision --of gotcha --of preference --of reference`;
`--budget 16000` bytes, about 4k tokens; `--level summary`. `--as` (or
`BRACKEN_AGENT`) names "me" for the last section. It is a read: under
`scripts/bk` it pulls first.

1. **Open once.** Open the replica, read its heads, and build one `Policy`
   from the flags with `follow_changes = true` (no flag turns it off), and
   one `Assessor`.
2. **Scopes.** `S` is the `--scope` values, plus the task's `scope:`
   values if `--task` has any, plus `all`. With no `--scope` and no task scope, `S`
   is every scope: the brief can't narrow, and says so in its header.
3. **The task** (with `--task`). Its statement in full, and its state:
   - what current `implements` it;
   - its live intents and the winner (section 3);
   - open findings against what implements it.
4. **Per type `T`, in `--of` order:**
   1. **Digests:** current `type:digest` claims with `of:T` and a
      `scope` value in `S`, assessed. Each is one of:
      - *served* (`accepted`): its text in full.
      - *stale* (`needs_recheck`, and its passes still cover its
        sources as section 2.2 defines; otherwise it is *unvalidated*,
        below): its text withheld, and a line
        `STALE digest <id> (<scope>): <n> sources changed`. Then the
        current replacements of the changed sources at `full` (from
        `Assessment::changes`: each supersession's live replacement, or
        `retracted <id>`), then its unchanged sources at `summary`.
      - *unvalidated*: `accepted` or `needs_recheck`, but not covered by
        its passes, so an `UNVALIDATED` line (section 2.2) and its sources
        uncovered.
      - anything else (pending, rejected): ignored, so its sources are
        uncovered.
   2. **Uncovered items:** current items of type `T`, with an author
      allowed by `--authority` for authority types, and an effective scope
      meeting `S`, that no *served* digest covers. That includes items
      newer than the digest, which aren't a change in its closure (adding
      a decision supersedes nothing), and so never make it stale. Each
      item is shown at `--level`.
5. **For you** (with `--as`):
   - contradictions of my current claims, with their triage
     (`findings`'s rules);
   - answers to my questions, meaning `refines` of my `question` claims;
   - intents I lost.

   These are ids and one line each, last, so a harness's cached prefix
   survives.
6. **Footer:** the cursor (heads), and what was cut or archived, with the
   command to get it.

**Levels** nest, as research C §4.1 says: `ids` (`<id12> <date> <author>`)
is a prefix of `summary` (plus the first sentence, cut at 240 bytes),
which is a prefix of `full` (the whole statement). The date is the item's
`date:` attribute if it has one, else the advisory `timestamp_ms`, in UTC.

**Budget**, in bytes of output, counted as the brief is written, in this
order:
- The header, the task, every STALE and UNVALIDATED line and the footer
  always print.
- What a STALE line expands (the changed sources' replacements at `full`,
  then the unchanged sources at `summary`) counts against the budget like
  any item. It falls to `ids` lines, then is omitted, and the footer
  counts it under its type.
- Served digests print in full while they fit, then fall to their
  `ids` line.
- Uncovered items print at `--level` while they fit, then at `ids`.
- When even `ids` lines don't fit, they stop, and the footer says
  `omitted: <n> <type> items (bracken brief … --of <type> --level ids)`.

Nothing is cut silently, and the first thing to go is prose, not
presence.

**Order** is deterministic for one set of heads:
- sections in the order above;
- digests by scope, then id;
- items in `Graph::topo_order` (causal order, ties by id).

There are no relative times and no clock reads, apart from intent liveness
in the task section. So the same heads give the same bytes. Causal order
puts new items mostly at the end, which favours prompt caching, but isn't
append-stable: a new item with a small id can sort before older ones.

**`--json`** prints the same content:

```json
{"cursor": "<heads>", "policy": {"validators": ["…"], "min_passes": 1, "follow_changes": true},
 "scopes": ["merge-gate", "all"], "budget": 16000, "used": 11873,
 "task": {"id": "…", "statement": "…", "implemented_by": ["…"], "intents": {"winner": "…", "live": ["…"]}},
 "sections": [{"type": "decision",
   "digests": [{"id": "…", "scope": "merge-gate", "status": "accepted", "count": 23, "sources": ["…"], "text": "…"},
               {"id": "…", "scope": "weave", "status": "needs_recheck", "changes": ["…"],
                "replacements": ["…"], "sources": ["…"]}],
   "items": [{"id": "…", "level": "summary", "date": "2026-12-03", "author": "manager", "text": "…"}],
   "omitted": 0, "archived": 41}],
 "for_you": {"contradictions": [], "answers": [], "lost_intents": []}}
```

**Cost.** This is one open plus one assessor, about the `status --json
--follow-changes` row above: about 0.25 s at 15.9k. The policy work is
bounded by the digests a brief touches, which is tens.

### 2.5 Security and failure modes

| Threat or failure | What stops it |
|---|---|
| A poisoned digest: an author summarises falsely, or covers a binding item and leaves it out | Never served without `min_passes` counted passes from the brief's validators, never the author's own. `count` must equal its `of`-typed sources, or it isn't served. `--no-digests` reads everything raw. |
| Sources swapped after validation: the author adds a `depends_on` to a current decision, or retracts one, so an accepted digest re-scopes or archives it | A pass counts for a digest only if every current source relation, and every retraction of one, is its causal ancestor. A later change leaves the digest UNVALIDATED: no text, no scoping, its sources raw (finding `9d23123a29c8`). |
| No validator given, so any second key validates | Digests are off without `--validator`, and the header says so (finding `bb4201434f3e`). |
| A faithful digest that scopes a binding item wrongly | The validator checks that every source applies to the digest's scopes, and for `archive` that none still binds. A pass attests to the scoping (finding `57e254ee9db6`). |
| A stale digest served as current | Served only when its status is `accepted` under `follow_changes`, which is forced on. `needs_recheck` withholds the text and prints a STALE line, which the budget can't drop. |
| A new item a digest predates | Not in the digest's sources, so it's uncovered and printed raw. |
| A digest update in flight (the new version still pending) | The old one is superseded and the new one is unvalidated, so all their sources print raw. |
| Hiding items by scope | Only a *validated* digest classifies a legacy item. `archive` needs a validated `archive` digest, and archived items are still counted with a way to list them. An author can scope only their own new items. |
| A stranger's `decision` or `preference` | `--authority` filters authority types by author. Without it, they print as ids only. |
| Prompt injection in a digest or an item | It's data, labelled with its id, author and validation status. The brief never executes or follows it. Validators read sources before passing (the same exposure as `show` today). |
| A third party's `depends_on` from someone else's digest | It doesn't count for `follow_changes` (only the digest author's relations do), and isn't a source. |
| Clock skew | Only intent liveness reads the clock. Acceptance, staleness and order use causal order. |
| Truncation | The budget degrades levels first, and the footer counts every omission. |

**Domain-neutral.** `manyroot` gets no code. `bracken brief` reads types,
scopes and relations, never content, and the type list is a flag. A
ledger's "rulings" or a lab's "protocols" digest the same way.

## 3. Part B: deterministic intents and `touches:` footprints

### 3.1 Today

`bracken intend <id> --for 1h` writes an intent claim (`intent`,
`until:<RFC 3339>`) and a `refines` relation to the target. `status` and
`show` list *all* live intents, oldest by advisory timestamp. Two agents
that intend at once both see "taken", and nothing says who should yield.
This Ground holds no intents at all: the manager assigns tasks by name. So
Part B is for self-serve queues: the eval suite, research/experiment, and
`bracken queue` (agents.md).

### 3.2 The two-step reservation

1. **Intend.** Read the queue, which pulls, then intend at once: `scripts/bk heads && scripts/bk intend <task> --as me`.
   bk pushes the intent and confirms the server holds it.
2. **Settle.** Wait a random `W` in `[5 s, 10 s]`, then read again, which
   pulls: `scripts/bk queue --task <task> --json`. Its `winner` field
   decides:
   - won: start work;
   - lost: `retract` your intent and pick another task.

   The randomness keeps two losers from moving in lockstep onto the same
   next task.

**The winner rule** applies to a target `T` at the reader's heads:

- **Contenders:** the live intents on `T` (today's definition: current,
  unexpired, `refines` by its own author, not delivered). Two filters from
  section 3.5 apply: an author outside `--contender`, if given, and an
  `until:` beyond `--max-for`, drop out.
- **Root:** each contender is identified by its root, so renewing an
  intent (section 3.4) doesn't change its rank. The root walk starts at
  the contender and steps back along a `supersedes` relation only while
  the earlier intent:
  - is by the same author, who also wrote the `supersedes` relation;
  - is an intent (`intent_until` holds);
  - `refines` the same target `T`, by a relation of its author;
  - isn't retracted;
  - was still live when the later one was written. That means its
    `until:` is no earlier than the later intent's `until:` minus
    `--max-for`, since an honest later intent's `until:` is at most
    `--max-for` after it was written. This uses only the two signed
    `until:` values, not the reader's clock.

  The root is the last intent reached. Without the last two stops, a late
  supersession, or a renewal of an intent that had expired or been
  retracted, would inherit an old root and win outright over a holder who
  intended in good faith in between (finding `fcf4b9482290`). An intent that supersedes anything
  else, such as an old intent on another task, is its own root (finding
  `a6c9ba0b164a`). Otherwise an ancient intent elsewhere would become an
  ancestor of every honest root, and its author would win outright.
- **Earliest:** drop any contender whose root has another contender's root
  as a causal ancestor. Its author intended after seeing someone else's
  intent, and so came second.
- **Winner:** of the rest, which are pairwise concurrent, the one whose
  root has the smallest `ContributionId`.

Every replica holding the same contributions computes the same winner. It
needs no clock, apart from expiry, and no lock.

**Why the window works.** Suppose `A` and `B` intend `T` concurrently, so
neither held the other's intent when writing. A write's parents are the
writer's heads, so `B`'s author last pulled, at `rB`, before `A`'s intent
reached the server at `tA`. `B` then wrote at `tB ≤ rB + D`, where `D` is
the time from pull to write. `A`'s settle read comes at least `W` after
`tA`, so it sees `B` whenever `W ≥ D`. The same holds the other way round,
so both compute the same winner. Step 1's "pull, then intend at once"
keeps `D` at about a second, under `W`'s 5 s. An agent that waits longer
than `W` between its last pull and its intent can be missed by an earlier
contender's settle. That is section 3.4's late arrival, which the queue
shows.

**Grinding.** An agent could grind its intent's id (varying the statement)
until it's small, and so win ties. Intents are advisory and visible. A
grinder wins only ties it is in, and its intents are on the record. The
alternatives (hashing the id with the task, or a seed) are just as
grindable by the writer. This is accepted as a known risk, bounded as
section 3.5 says.

### 3.3 `touches:` footprints

`touches:<entries>` is an optional attribute on a task (the author's
estimate) or an intent (the taker's). The entries are joined by `+`
(attribute values hold no comma or space):

```sh
bracken claim "…" --type task --attr touches=crates/bracken/src/brief.rs+docs/cli.md
bracken intend <task> --touches crates/bracken/src+docs
```

- **Syntax:**
  - 1 to 16 entries, at most 256 bytes in all (the value limit);
  - each entry is `/`-separated segments, with no empty, `.` or `..`
    segment and no leading `/`;
  - `*` alone means everything.

  It is a new `Kind::Footprint` in `typed.rs`, checked at write for
  `task` and intents, and reported on read like any shape problem.
- **Overlap:** two footprints overlap if some entry of one equals, or is
  a segment-prefix of, an entry of the other. `crates/bracken` overlaps
  `crates/bracken/src/main.rs`, and does not overlap `crates/brackenx`.
  The match is case-sensitive. Bracken compares segments and never reads a
  file, so entries can name anything with a hierarchy: paths, ledger
  accounts, document sections.
- **An open task's effective footprint** is its winning intent's
  `touches:` if that has one, else the task's own, else none.

### 3.4 Expiry, renewal, crash recovery and delivery

- **Expiry:** unchanged. A contender whose `until:` is past (by the
  reader's clock) drops out. If the winner expires undelivered, the task
  is ready again. Losers have retracted, so nobody inherits it silently.
- **Renewal:** `intend <task> --renew --for 1h` writes a new intent that
  `supersedes` your current one on that task. Its root, and so its rank,
  is kept. `--renew` refuses an intent that has expired by the writer's
  clock, or has been retracted: that work is taken afresh with a plain
  `intend`, which ranks as a new contender. Long work renews at about a
  third of its period. Today a
  second `intend` makes a second, separate contender. `--renew` replaces
  that.
- **Crash recovery:** a crashed holder keeps the task until its intent
  expires, so keep `--for` short (the default, 1h) and renew. Nobody can
  retract another's intent. The manager can still supersede the task,
  which leaves the old intent attached to a non-current target.
- **Delivery:** unchanged. An `implements` from the intent's author ends
  the intent. Before delivering, a holder re-reads the queue. If it has
  lost to a late arrival (below), it says so in a `note` on the task
  rather than racing.
- **Late arrival:** a concurrent intent written on a replica that couldn't
  reach the team server (a partition, or a Ground without one) can arrive
  after the winner started, and can have a smaller root. The rule then
  names it. The queue shows the task as `contested: winner changed` for
  the manager or the two agents to settle. No winner is pinned: the rule stays the
  smallest root id, with no `confirmed` claim (decision `85c683e6bd88`).
- **Old Grounds:** an intent without `touches:` or renewal reads as today.
  `status` keeps listing every live intent, and marks the winner.

### 3.5 Hostile and squatting intents

Intents are advisory. They steer cooperating agents and never block a
write. But a queue that agents serve themselves from is worth squatting,
so `queue` takes two filters, which `status`, `show` and `brief` take too:

- `--contender <agent>` (repeatable): only these authors' intents
  contend. Without it, every author's intent does, as today, and the
  header says `contenders: any author`. On a self-serve queue, the
  launcher passes its agents, which is the role that research C's
  rulebooks would hold later.
- `--max-for <duration>` (default `4h`): an intent whose `until:` is more
  than this after the reader's clock is ignored as a contender. `intend`
  refuses a `--for` beyond `--max-for` minus a 5-minute skew margin, so
  3h55m by default. An honest intent near the limit then still counts
  under a few minutes of clock skew between its writer and the reader. A
  long-lived squat therefore holds nothing, and holding a task means
  renewing it in the open.

| Threat | What bounds it |
|---|---|
| Squatting with a long `until:` (up to year 9999 today) | `--max-for` ignores it. |
| Squatting every ready task with short intents | `--contender` limits who counts. The intents are signed and on the record. The manager can supersede a task to reset it. |
| A stranger on a public Ground contends | `--contender`. Without it, the header says that anyone's intent counts. |
| Ranking by an old intent on another task, or by one that expired or was retracted | The root walk stays on `T`, and stops at a retracted intent or one no longer live when superseded (section 3.2). `--renew` refuses either. |
| Stale parents: an intent written on old heads, so that it is concurrent with every honest intent, then ground to a small id, wins outright, not only a tie | Possible for any listed contender: causality can't tell a deliberately stale writer from a slow one. It is bounded by `--contender` (only trusted agents), visible (the queue lists every contender, and the late one shows as `contested: winner changed`) and costs the attacker nothing it could keep: its intent expires within `--max-for`. Where contenders aren't trusted, intents are advice only, and the manager assigns work, as this team does today. |
| Never yielding after losing | Nothing forces a retraction. The loser's intent still loses by the rule, so the queue names the right winner, and the loser's later `implements` is a duplicate on the record. |

### 3.6 What `bracken queue` shows

`queue` implements agents.md's work queue: open, taken, blocked, ready. It
adds footprint contention. A current task is:

- **taken:** it has a winner, which is shown with its expiry;
- **blocked:** it `depends_on` something not accepted;
- **ready, contended:** ready, and its effective footprint overlaps that
  of a taken task, or of a current `pr` claim that implements a task.
  The overlapping holders are listed;
- **ready, clear:** ready, with a footprint, and no overlap;
- **ready, unknown:** ready, with no footprint.

Ready lines sort clear, then unknown, then contended, each oldest first.
`--json` gives `{"cursor", "tasks": [{"id", "state", "winner",
"contenders", "touches", "overlaps": [{"with", "entries"}], "because"}]}`.
`--task <id>` limits it to one task, for the settle step. Contention is
advice: it never blocks an `intend`.

## 4. PR plan

| PR | Contents | Class and review | Done when |
|---|---|---|---|
| **1** (this) | This design, and its docs/README.md row | docs; security | merged with the measurements and this plan |
| **2** | `typed.rs`: the `digest` shape; `scope` (`Kind::Words`, several scopes joined by `+`) on decision, gotcha, preference, reference and task; `Kind::Footprint` and `touches` on task. docs/cli.md and development.md's shape list | CLI; security | shape tests: a digest without `depends_on` or `count` is refused; a repeated scope, or `all` or `archive` with another, is refused; footprint syntax and the limit of 16 |
| **3** | `bracken brief` (new `crates/bracken/src/brief.rs`), text and `--json`. docs/cli.md *Briefs* | CLI; security | tests on throwaway Grounds: an author-only pass isn't served; with no `--validator`, digests are off and the header says so; a source relation added or retracted after the pass leaves the digest UNVALIDATED, with no text, no scoping and its sources raw, archive included; without `--authority`, decisions print as ids only; a stale digest is withheld and its changes expanded; a new item is shown raw; an `archive` digest hides only when validated; a stranger's decision is filtered by `--authority`; budget degradation never drops a STALE line or an unlisted omission; the same heads give the same bytes. Timed on a Ground copy: p50 under 400 ms |
| **4** | Intents: the winner rule in `live_intents`; `intend --touches` and `--renew`; `--contender` and `--max-for` (and `intend` refusing a `--for` beyond it); `status` and `show` mark the winner | CLI; security | tests: concurrent intents give the same winner on two replicas with different arrival order; a causally later intent loses; a renewal keeps its rank; an intent superseding an old intent on another task is its own root and doesn't win outright; a supersession of a retracted intent, or of one whose `until:` is before the later's `until:` minus `--max-for`, is its own root; `--renew` refuses an expired or retracted intent; `intend` refuses a `--for` beyond `--max-for` minus 5 minutes; an `until:` beyond `--max-for` and a non-`--contender` author are ignored; expiry hands the task back |
| **5** | `bracken queue`: states, footprint overlap, `--task`, `--json` | CLI; security | tests for each state and overlap, segment-prefix but not string-prefix; an agents.md row |
| **6** | Seeding (Ground writes, no code): a digester writes digests of decisions and gotchas by scope (an `archive` one for the Forge era); the manager passes them, or `reviewer` passes the manager's own. Then an `experiment` claim: the builder brief's start-of-task reads become `scripts/bk brief --task <id> --scope <s> --authority manager --validator <v>` | process experiment (AGENTS.md §6) | the metrics below |

PRs 2 and 4 are independent. 3 needs 2, 5 needs 2 and 4, and 6 needs 3.
None touches `crates/manyroot`, `crates/tree`, `scripts/` or a frozen
format. If PR 6's experiment holds, changing AGENTS.md §3's "read whole"
list is a separate rule change, retiring that list.

**Exit metrics** (new `scripts/metrics` keys, added in PR 6):
- `brief_bytes_p50`: the bytes of builders' start-of-task reads, at most
  16,000 (from ~52,600 compact, or ~205,000 full).
- `brief_ms_p50`: at most 400 ms on this Ground.
- `stale_digest_served`: 0, by construction and by test. The metric
  counts STALE lines per week, as a measure of digest upkeep.
- `uncovered_items`: the raw items in a builder brief. A falling count
  means digests keep up.
- `intent_conflicts`: tasks with two or more contenders, and how often
  the winner changed after a holder's settle. The target is 0 changes on
  a single team server.

Whether briefs improve what agents deliver is research C's open question
1, and needs model spend, so it is out of scope here.

## 5. Decided questions

Question claim `57ea685d8df6` (task `d13c20827a46`) was answered by the
manager's decision `85c683e6bd88` (2026-12-03), and this doc follows it:

1. **Late arrivals:** accepted. The winner stays the smallest root id among
   the causally earliest contenders, with no `confirmed` claim. The queue
   shows a winner that changed (section 3.4).
2. **Digest validators:** `--validator manager --min-passes 1` for digests a
   builder or gardener writes. Briefs also accept `reviewer`, so a
   manager-authored digest can be validated (section 2.2).
3. **Scopes:** the vocabulary `weave`, `ground`, `merge-gate`, `eval`,
   `view`, `protocol` and `process`, plus the reserved `all` and `archive`.
   An item may take several scopes, joined by `+` (section 2.2).
4. **`bracken queue`:** its own command, with `--json` (section 3.6).
