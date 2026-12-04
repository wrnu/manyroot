# The index store

> **Decided, 2026-11-23.** SQLite in WAL mode, through `rusqlite` 0.43 (features
> `bundled` and `fallible_uint`), in `crates/bracken` next to `snapshot.rs`
> (decision `f294933b4244`, answer `76aa001b623d`). This note is PR 1 of task
> `7d140f132b1a`, which builds Phase 3 of [layers.md](layers.md) (owner decision
> `817afe6653a8`, item 2). The measurements are in note `799ce5d903e9`. PR 2 adds the
> index as a cache behind the existing read API. PR 3 serves reads from it, in
> three parts (decision `684eeb79d3fb`): 3a measured the write path's options;
> 3b serves `log`, `heads` and `show` from the index (section 5, Served reads);
> 3c adds the gate check. Rounds 2 and 3 revised sections 3–8 for the review
> findings (section 10).

## 1. What it is

The index is a local, derived and rebuildable store of what reads need. It covers
ids, kinds, authors, parents, children, heads, tags, references and the
`--current` hidden set. With it, `log`, `heads`, `show` and `--current` stop
rebuilding the whole graph on every process start.

It holds nothing that `objects/` doesn't. Deleting it loses nothing: the next open
rebuilds it. It is never committed and never synced. It changes no encoding, id,
signature or validity rule, and nothing in `crates/tree` or any frozen format.

It is research B's R1 ([research-b-performance.md](../research/2026-11/research-b-performance.md)
section 5.1), without the chain-cover tables. Those wait for Phase 4 (incremental
acceptance), along with the other derived updaters.

## 2. Measurements

A scratch benchmark, kept outside the repository, built each engine's index in
three cases:

- this repository's Ground, read-only (14,566 contributions);
- a synthetic Ground of 50k contributions;
- a synthetic Ground of 1M contributions.

The synthetic Grounds have the shape of the Phase 1 benchmark (`benches/ground`).
The index holds no payload bytes, so the Phase 1 bar's 200 MiB of objects doesn't
change it.

The runs used a release build on this shared Mac at load 85–155, so the numbers
are noisy. All times are milliseconds unless marked.

### 2.1 One process per read

Each read spawns a process that opens the index, runs the query and exits. The
table gives p50 / p95 of 30 runs, after a warm-up. A process that does nothing
takes 3.3 ms.

| Read | 14k SQLite | 14k LMDB | 1M SQLite | 1M LMDB |
|---|---|---|---|---|
| open | 4.1 / 5.3 | 3.8 / 7.0 | 4.0 / 6.0 | 4.2 / 6.5 |
| `show` (row, parents, referrers) | 5.9 / 9.3 | 6.0 / 12.4 | 4.2 / 5.1 | 3.6 / 4.8 |
| 8-hex prefix | 7.0 / 13.4 | 5.0 / 8.4 | 4.0 / 5.6 | 4.8 / 8.8 |
| `log --tag decision --current --limit 50` and its count | 5.4 / 8.2 | 5.1 / 8.3 | 8.6 / 15.9 | 10.1 / 12.3 |
| `--author`, newest 50 | 5.3 / 11.5 | 6.7 / 18.9 | 3.9 / 4.9 | 3.6 / 4.5 |
| `heads` | 5.4 / 18.7 | 5.7 / 9.5 | 4.0 / 5.9 | 5.1 / 10.0 |

At 50k, every read was 4.0–4.5 ms p50 on both engines, and p95 stayed under
9.2 ms.

Today's reads at 14k take 150–230 ms (report `a2b7afcac5db`). Both engines are
3–12x under the 50 ms bar at 1M, and the index adds 1–7 ms to process start.

In the 1M synthetic Ground, the tag `decision` is on 8% of claims (24k rows), so
the full count dominates that read.

### 2.2 In process, warm, at 1M

Mean time per operation:

| Operation | SQLite | LMDB |
|---|---|---|
| point read by id | 5.5 µs | 1.7 µs |
| 8-hex prefix | 10.5 µs | 1.0 µs |
| `show` | 30 µs | 6 µs |
| tag, newest 50, `--current` | 30 µs | 24 µs |
| count of a 24k-row tag, `--current` | 3.8 ms | 5.6 ms |

LMDB is faster per lookup. Against process start, the difference doesn't matter.

### 2.3 Writes, rebuild and size

**Inserting one contribution per transaction** (p50 / p95):

- SQLite, `synchronous=NORMAL`: 0.06 / 0.09 ms;
- SQLite, `synchronous=FULL`: 0.10 / 0.15 ms;
- LMDB: 5.7 / 9.0 ms.

LMDB issues `F_FULLFSYNC` on macOS. SQLite's `FULL` is a plain `fsync` unless
`PRAGMA fullfsync` is set.

Inserting 1000 contributions in one transaction at 1M took 76 ms with SQLite and
44 ms with LMDB.

**Rebuild** (10k contributions per transaction):

| Ground | SQLite | LMDB |
|---|---|---|
| 14k | 0.10 s | 0.57 s |
| 50k | 0.54 s | 1.14 s |
| 1M | 38 s | 54 s |

**Size.**

- SQLite takes 194–203 B per contribution at every N: 2.7 MiB at 14k and 194 MiB
  at 1M. That matches R1's estimate.
- LMDB's live pages are twice that. Its file was 232 MiB at 14k and 924 MiB at 1M.
  Pages are 16 KiB on Apple Silicon, and freed pages grow the file. The file never
  shrinks without a compacting copy.

### 2.4 Freshness cost

On this Ground's `objects/`:

- statting `objects/` and all 256 shard directories took 0.45 ms (p50);
- listing one shard took 0.07 ms;
- listing every shard took 17.6 ms, about 1.2 µs per entry.

At 1M a shard holds about 3,900 entries, and listing one took 5.2 ms.

### 2.5 Not yet measured

PR 2 adds these numbers:

- a cold page cache (after a reboot) at 1M;
- Linux (the remote test table);
- many concurrent readers.

## 3. Choice: SQLite WAL

Both engines meet the bar by a wide margin, so the choice rests on everything
else:

- **Files.** SQLite's are 2–5x smaller, and they don't grow with churn.
- **Writes.** Durable single writes cost about 100x less on macOS.
- **Safety.** `SQLITE_OPEN_NOFOLLOW` covers the index file and its `-wal` and
  `-shm`. LMDB needs a map size chosen up front, a reader-slot table cleaned
  after a crashed reader, and an `unsafe` open (heed's), where a second open in
  one process is undefined. SQLite needs none of these.
- **Debugging and views.** `PRAGMA quick_check` / `integrity_check` and the
  `sqlite3` CLI help debugging, and SQL serves Phase 4 and 6 views.
- **Supply chain.** SQLite adds 8 crates to `Cargo.lock`: `rusqlite`,
  `libsqlite3-sys`, `hashlink`, `fallible-iterator`, `fallible-streaming-iterator`,
  `smallvec`, `pkg-config` and `vcpkg` (Windows builds only).
  - `libsqlite3-sys` compiles the vendored amalgamation (public domain) with `cc`,
    which the workspace already locks.
  - Nothing is fetched at build time, and none of the 8 is a proc-macro.
  - heed would add about 15 crates, including `bincode` 1.x, the `phf_macros`
    proc-macro and a `doxygen-rs` build dependency.

## 4. Schema

**Files.** The index lives in `cache/index-v<schema_version>-<generation>.sqlite`,
with its `-wal` and `-shm` files.

- The generation starts at 1. A binary uses the highest generation of its own
  schema version (section 6, Rebuilds).
- A new file is made already in WAL mode, under a private name beginning with
  `.` beside it, and hard-linked into place; if another process linked first,
  its file is used. Processes that each created the file and switched it to
  WAL failed: SQLite returns SQLITE_BUSY for a journal-mode change without
  waiting, and a connection still in rollback-journal mode saw I/O errors. A
  command then only fell back to the full path, but a test failed (PR 3a).
- The index creates `cache/` and its `.gitignore` of `*` if they're missing, as the
  snapshot does today, so retiring the snapshot leaves them in place.

```sql
CREATE TABLE obj    (seq INTEGER PRIMARY KEY,        -- stable row key; insertion order, parents first
                     pos INTEGER NOT NULL UNIQUE,    -- Graph::topo_order position (see below)
                     id BLOB NOT NULL UNIQUE,        -- 32 bytes; prefix lookups are range scans
                     kind INTEGER NOT NULL,          -- claim, artifact, relation, evidence, retract
                     author INTEGER NOT NULL,        -- -> agent.n
                     ts_key INTEGER NOT NULL,        -- timestamp_ms XOR 2^63, as i64 (see below)
                     ck BLOB NOT NULL);              -- row checksum (section 6)
CREATE TABLE agent  (n INTEGER PRIMARY KEY, key BLOB NOT NULL UNIQUE, ck BLOB NOT NULL);
CREATE TABLE parent (child INTEGER, parent INTEGER, ck BLOB NOT NULL, PRIMARY KEY (child, parent)) WITHOUT ROWID;
CREATE TABLE child  (parent INTEGER, child INTEGER, ck BLOB NOT NULL, PRIMARY KEY (parent, child)) WITHOUT ROWID;
CREATE TABLE head   (seq INTEGER PRIMARY KEY, ck BLOB NOT NULL);
CREATE TABLE tag    (tag TEXT, seq INTEGER, ck BLOB NOT NULL, PRIMARY KEY (tag, seq)) WITHOUT ROWID;
CREATE INDEX obj_kind   ON obj(kind, pos);
CREATE INDEX obj_author ON obj(author, pos);
-- rkind: a relation kind, evidence pass, evidence fail, or retract
CREATE TABLE ref    (target INTEGER, rkind INTEGER, src INTEGER, ck BLOB NOT NULL,
                     PRIMARY KEY (target, rkind, src)) WITHOUT ROWID;
CREATE TABLE fwd    (src_end INTEGER, rkind INTEGER, rel INTEGER, to_end INTEGER, ck BLOB NOT NULL,
                     PRIMARY KEY (src_end, rkind, rel)) WITHOUT ROWID;     -- relations by `from`
CREATE INDEX fwd_to ON fwd(to_end, rkind);                                 -- and by `to` (version 2)
CREATE TABLE hidden (seq INTEGER PRIMARY KEY, ck BLOB NOT NULL);           -- what --current hides
CREATE TABLE shard  (n INTEGER PRIMARY KEY,          -- 0..255; no row means dirty
                     present INTEGER NOT NULL,       -- 0: reconciled as absent
                     mtime_s INTEGER, mtime_ns INTEGER, ctime_s INTEGER, ctime_ns INTEGER,
                     ino BLOB, dev BLOB,             -- u64s as 8 big-endian bytes
                     ck BLOB NOT NULL);
CREATE TABLE meta   (k TEXT PRIMARY KEY, v BLOB NOT NULL, ck BLOB NOT NULL);
                     -- schema_version, ground id, file (its own device and inode), key, ids, derived_stale, fs_clock
```

**Order.** Every answer that the full computation orders by `Graph::topo_order()`
(Kahn's algorithm, smallest id first among ready contributions) is ordered by
`pos`, which equals that position exactly. `seq` never orders output. `pos` is kept
exact like this:

- **Rebuild.** `pos` is the index in `topo_order()`.
- **Insert.** Kahn's state after emitting position *m* depends only on what was
  emitted, so inserting X changes no position up to *m* = max `pos` of X's
  parents. For several new contributions, *m* is the smallest such value over
  those whose parents are all already indexed. Positions after *m* are recomputed by running Kahn over the
  contributions after *m* plus the new ones, smallest id first, and only rows
  whose `pos` changed are rewritten. `pos` is `UNIQUE`, which SQLite checks row
  by row, so the rewrite takes two steps: the affected rows move to `-pos - 1`,
  then to their new values.
  - A contribution with no parents gives *m* = -1, so every position is
    recomputed. A new root is rare.
  - A local write's parents are every head of the store it was made in. When
    the index holds what that store holds, *m* is the last position, and X
    appends with no rewrite.
  - A pull of work concurrent with *S* local contributions rewrites at most *S*
    positions. A very old fork can rewrite up to N; that costs about what a
    rebuild costs, once.

**Integer widths.** SQLite integers are i64, and `fallible_uint` refuses a larger
u64.

- `timestamp_ms` is a u64 with no upper bound in the protocol, so it's stored as
  `ts_key = (timestamp_ms XOR 2^63) as i64`. That's lossless, and it orders as the
  u64 does, so `--since` comparisons hold for any value.
- Stat fields are stored whole: seconds and nanoseconds in separate columns, and
  inode and device as 8-byte big-endian blobs, compared only for equality.

**What each insert maintains.** A contribution is inserted the same way whether it
comes from a write, from freshness or from a rebuild. Inserting an id that is
already indexed is a no-op, so a write racing a freshness reconcile in another
process adds each row once.

- `obj` and `agent`;
- `parent` and `child`;
- `head`: its parents leave and it joins;
- `tag` for a claim: `INSERT OR IGNORE`, since a claim may repeat a tag;
- `ref` for a relation (both ends), evidence or a retraction, and `fwd` for a
  relation. A referrer's author comes from joining `obj` on `src`, and a
  relation's other end from `fwd`, which is what `CurrentView`'s `others` needs.
  `fwd` is keyed by `src_end`, but `others` asks by `to_end` as well, so PR 3a
  adds the index `fwd_to` on `fwd(to_end, rkind)`, as schema version 2. A
  version 1 file is left where it is: an older binary still uses it, and it
  can be deleted once none does;
- `pos`, as above.

Contributions found together by freshness are inserted in causal order across
shards: Kahn over the new set, smallest id first. A parent or referenced
contribution missing from the index means rebuild.

`hidden` is the one table not maintained row by row. A supersession or retraction
can hide or unhide contributions anywhere above it, and maintaining that
incrementally is Phase 4 (research B R2).

- In PR 2, the derived tables are brought up to date only when the index holds
  exactly what the store holds. Otherwise `derived_stale` is set until a later
  refresh, which then recomputes both whole.
  - "Exactly" is the same count and the same `ids` digest: the XOR of every
    indexed id's BLAKE3 hash keyed with `key`, a random 32 bytes each rebuild
    makes, kept in `meta` by each insert and compared with the store's. Ids
    arrive from others, who could choose some whose plain XOR collides (about
    256 solve it over GF(2)); keyed with a key they never see, two sets agree
    only by chance.
    A count alone isn't enough: another process can index what this store never
    listed while this store holds, in a shard its stamps call clean, as many that
    the index lacks (finding `cf0181613a78`).
  - A row after *m* that the order doesn't hold refuses the refresh instead of
    being skipped.
  - `pos`: the positions after *m* (above) are compared with
    `Graph::topo_order()`, which the full open has the graph for, and only rows
    whose `pos` changed are written (in two steps, since `pos` is unique). A
    local write reads no old row.
  - `hidden`: only a retraction or a supersession can change whether anything
    else is hidden. If none of the additions is one, each addition is hidden
    exactly when something it refers to is, and only those rows are decided.
    Otherwise `hidden` is recomputed whole from `CurrentView`.
  - Measured on a copy of this repository's Ground (14.9k contributions, 6.6k
    hidden), CPU time p50 of 20 interleaved runs against the pinned binary: a
    read costs 2–6 ms more (about 250 ms either way, the full open), and a
    `claim` 26 ms more (258 against 232 ms). Recomputing both whole cost 69 ms.
- A served read (PR 3b) reads `hidden` for the rows it answers. It serves only
  while `derived_stale` is 0, when `hidden` is `CurrentView`'s set for exactly
  what the index holds.

## 5. Freshness after a git pull (G5)

Objects can arrive outside Bracken: a git pull, a checkpoint, another tool, or an
older `bracken` binary. Each open finds them as follows.

**The rule for every open, freshness and rebuild alike:** *T* is read, and every
shard statted, before any listing of `objects/` or of a shard. That includes
`Store::open`'s own listing in PR 2. A stamp is only ever compared with, or
recorded from, a stat taken after *T* and before the listing it is reconciled
with.

1. **Read the filesystem's clock first.** Rewrite `cache/clock`, a small file,
   without fsync, and take its mtime as *T*.
   - This is git's racy-index rule, which compares an entry's mtime with a time
     from the same filesystem.
   - Taking *T* first, and from the filesystem rather than this process's wall
     clock, means neither a slow reconcile nor skew against a network
     filesystem's server can break it.
   - `cache/clock` is opened relative to `cache/`'s own descriptor with
     `O_NOFOLLOW` (and nonblocking, so a FIFO planted there can't hang the open),
     and must be a regular file.
   - If `cache/clock` can't be written or read, this open records no stamps,
     drops every stamp already recorded, and treats every shard as dirty
     (finding `e138686585be`), but still uses the index: every dirty shard is
     diffed, so the answers are right, only slower. That differs from a `cache/`
     this process can't write, which never touches the index at all (Opens that
     can't write, below).
2. **Stat `objects/`'s directories** (0.45 ms). In PR 2 this happens before
   `Store::open` lists anything.
3. **Find the dirty shards.**
   - **Clock step back first.** If *T* is earlier than the `fs_clock` recorded in
     `meta`, the filesystem clock stepped back: every shard is dirty on this open,
     and every shard row is cleared, before any stamp is compared.
   - That comparison is made under the write lock, against the `fs_clock` read
     there. A concurrent refresh may have recorded a later *T* of its own after
     this one took *T*, which is no step back, so the clock is read once more
     under the lock and only a value still earlier than `fs_clock` counts. The
     `fs_clock` recorded is never moved backwards except after a step back.
   - Otherwise, each of the 256 shards `00`–`ff` is decided. It is clean only if
     its row matches its current stamp (mtime, ctime, inode, device), or its row
     says absent and it is absent. Anything else is dirty: no row, a different
     stamp, a row for a shard that's gone, or a new shard.
   - ctime can't be set from user space, so a `touch -m` that resets mtime is
     still caught.
4. **List with `Store::open`'s own checks**, the code `crates/manyroot` exposes for
   this (unchanged; this work doesn't tighten `Store::open`). Those checks are:
   - **`objects/`**: opened without following a link. Its entries named with a dot
     are skipped. An entry that isn't UTF-8, isn't a directory, or is a link is
     `StoreError::Corrupt`.
   - **Any directory is accepted as a shard**, whatever its name. Its entries
     named with a dot (a write in flight) or not UTF-8 are skipped.
   - **Every other entry is read as an object.** A non-regular one (link,
     directory, FIFO) is refused, and so is a file whose path isn't its content's
     id.

   So freshness lists `objects/` itself on every open (257 entries, about 0.1 ms):
   - a stray file or symlinked shard refuses the open as `Store::open` does;
   - every dirty shard is listed;
   - every directory that isn't one of the 256 lowercase hex names is listed on
     every open. An empty one is accepted and any file in one refuses, exactly as
     `Store::open` does, because no such path can be an object's.

   Then each dirty shard's listing is diffed against the index's id range for that
   prefix. In PR 2 the store has already listed and checked every object, after
   step 2, so the diff runs against the store's ids.
5. **Index what the index lacks.** Each such file is read and fully checked, in
   causal order across shards, as `Store::open_trusting_with` checks objects
   missing from the snapshot today. The check covers its signature and every
   protocol rule.
   - **Make them durable first.** Before the transaction that adds them commits,
     fsync each added object file, each shard directory it was found in, and
     `objects/` if that shard is new to the index (the index holds nothing in
     it: the commit that indexed a shard's first object synced `objects/`). A
     write's own refresh does the same, except for the objects its own store
     wrote, which the store synced before their rename. Each is a plain `fsync`; on macOS one
     `F_FULLFSYNC` follows, on the last of them, which flushes the drive's cache
     for everything written before it, so it stands for a full sync of each
     (Rust's `File::sync_all` is the same `F_FULLFSYNC` per file). Another writer (git, an older binary,
     `serve`) may have renamed it in without a directory fsync, and the index must
     not commit a row, or a stamp, for a directory entry a power loss could take
     back.
   - A file that fails its check refuses the open, as today, and no stamp is
     recorded. git checkout writes files in place, so a concurrent open can see a
     truncated one.
   - An indexed id whose file is gone (a checkout that went backwards, or a shard
     removed whole) means rebuild, as a missing object sets the snapshot aside
     today.
   - An indexed id this store didn't list, whose file exists, was indexed by
     another process after this one listed. That's not an error, and inserting an
     id that's already indexed is a no-op, on every path.
6. **Record stamps and the clock.** In the same transaction, record `fs_clock` =
   *T*. A dirty shard's stamp, from step 2, is recorded only if its mtime and
   ctime are both more than 2 s older than *T*.
   - The margin covers coarse timestamps: Linux's coarse clock, and 1–2 s
     filesystems. Any write to that shard after step 2 lands at *T* or later, so it
     changes the stamp.
   - Otherwise the shard stays dirty, and the next open lists it again (5 ms at
     1M).
   - An absent shard is recorded as absent.
   - A rebuild follows the same steps. Its stamps come from step 2, taken before
     its own listing. Before it commits, it fsyncs every object it names, every
     shard directory those are in or whose stamp it records, and `objects/`
     (section 6, Order).
   - Stamps come only from step 2's stats. A refresh that waits for the lock
     rechecks `meta` and the shard rows it reads there, but never takes new stats
     after the listing and records them.

**Where stamps are recorded at all.** Only where the stamp is trustworthy:

- Unix;
- `cache/` and `objects/` on the same device;
- a local filesystem type from an allow-list: APFS, HFS+, ext4, xfs, btrfs, zfs and
  tmpfs, checked with `statfs`.

Network filesystems, FAT and exFAT, Windows and anything unknown record no stamps,
so every shard is always dirty. That's slower (a full listing, 18 ms at 14k) but
never wrong.

**Opens that can't write** never use the index at all. They read through the full
path, as today:

- `bracken view`, whose `Refresh::No` means it never writes;
- a replica whose `cache/` this process can't write.

Even `SQLITE_OPEN_READ_ONLY` writes on a writable `cache/`: SQLite recreates the
`-wal` and `-shm` files and writes read-marks to `-shm`. `immutable=1` would be
wrong for a file other processes change. So such an open never touches the index
files, and the clock-step check never needs a read-only form.

**What stays undetected:**

- an object's bytes overwritten in place (section 7);
- a write that the filesystem stamps with exactly a recorded (mtime, ctime) pair,
  after its clock went back and then forward again between two of this replica's
  opens. A step back that is still in effect is caught in step 3.

There is no git hook. Clones, checkpoints, other tools and older binaries are all
caught the same way.

**Served reads** (PR 3b, decision `684eeb79d3fb`). `heads`, `show` (except with
`--follow-changes`) and `log` (except with `--open` or `--since <cursor>`;
`--since <date>` is served) are answered from the index without opening the
store, when it can answer. `findings`, `status`, `batch` and every other read
keep the full path. A served read:

1. Opens the index only if its file is already there, under a `cache/` this
   process can write. Making one is the full path's.
2. Takes *T* and the shards' stamps first, as above. The full check's pass
   takes the stamps alone: it writes nothing, `cache/clock` included.
3. Reads, in one read transaction, `meta`: this schema version, the ground in
   `ground.json` (read and checked as an open reads it), this file's device and
   inode, `derived_stale` 0, and no clock step back. Then the shard rows, as in
   step 3. Without a trusted clock every shard is dirty, but the full check's
   pass judges the stamps a refresh with a clock recorded.
4. Lists `objects/` with `Store::open`'s own checks, through
   `Store::list_objects_at` in `crates/manyroot`, which shares the open's code.
   It lists the files of every dirty shard, of every shard absent when statted,
   and of every directory that isn't a shard's lowercase name. Every file must be
   a regular one named by its own id, in a shard, and each listed shard must hold
   exactly the ids the index holds for it. Clean shards are taken from the index.
5. Answers in that transaction. Every row used is checked against its `ck` and
   against the query that asked for it. The printed rows' objects are read as an
   open reads them, refused unless the content's id is the file's, and checked
   against their rows (kind, author, time). The answer is the same page the
   full path builds, printed through the same functions, so the bytes are the
   full path's.

Anything it can't answer for certain goes to the full path, which answers and
refreshes the index: no index, another version, ground or file, stale derived
tables, a clock step back, any listing that differs from the index or that the
full open would refuse, any row or object that disagrees, any user error (an
unknown name, a prefix that matches no id or several, a bad date), and a `log`
printing more than 1,000 rows, where reading one object per row is slower than
the full open's snapshot. A damaged row sets the index aside: `meta`'s ground is
deleted, so the full path's refresh rebuilds it in place. A file SQLite calls
corrupt gets the next generation, as section 6 says.

`log`'s count of rows left out by `--limit` is SQLite's count. Rows that aren't
printed aren't checked, the residual of section 6, Integrity checks.

**What a served read records.** A dirty shard whose listing matched the index has
its stamp recorded, under step 6's rules: more than 2 s older than *T*, its
directory synced first, and `fs_clock` recorded with it. That happens in a short
`BEGIN IMMEDIATE` transaction after the answer, waiting at most 50 ms for the
lock. It first checks that `meta`'s `ids` digest and file are still what the read
saw. After a write leaves its shard without a row, the next read lists that shard
(0.07 ms at 15k, 5 ms at 1M), and the reads after it don't. The record is best
effort, and the full check never makes it.

## 6. Writes, crashes, rebuilds and concurrency

**Order.** A write follows three steps:

1. Write the object to a temporary file, fsync it and rename it into its shard,
   as today. The store's durability is exactly main's: `write_object` syncs the
   file, not its directory.
2. The index transaction fsyncs the shard directory, and `objects/` when the
   shard is new to the index. The object itself was synced by step 1, in this
   process; any other object the refresh adds is fsynced too.
3. Commit the index transaction (`synchronous=NORMAL`).

**The index's commit is the one place its durability is enforced** (answer
`ddaf02041077`). Every path that commits, whether a write's refresh, a
freshness refresh or a rebuild, first fsyncs every object the transaction
names, those objects' shard directories, and `objects/` for a shard new to the
index. The one exception is an object the command's own store wrote: the store
synced it before its rename, in the same process, before the commit. Only
the full check's passes skip it: they are rolled back or in memory. Note
`b33068a95bbf` measured an earlier head that also synced directories in the
store, once per object for every `Store` write: it tripled the test table's
time in the box with fsync contention, for no gain, since nothing but the index
needs the entry to be durable.

**What it costs, and options A and B** (question `a9016692b85e`, decision
`3cacdd00ad77`; measured in PR 3a). Keeping the index on every command costs, in release builds on
a small Ground, about 6 ms more CPU per write (8.9 against 15.2 ms) and about
3.5 ms per read (8.4 against 11.9 ms). Of a read's share, opening the index
and its WAL is about 1 ms, the 256 shard stats and the clock about 1.2 ms, and
the reconcile about 1 ms; a write's refresh opens a second connection and
syncs.
In the test table the larger cost is the directory fsyncs above, which main
never makes: on ext4 each is a journal commit that parallel tests queue
behind. PR 2's paired runs on one box put its nextest time at 1.32 to 1.68
times main's (handling note `6e7cf0dfd0bb`). PR 3a measured two changes, each
against main in paired runs, with the target that the table's nextest time is
within 20% of main's:

- **(A) A write's refresh doesn't index.** The write leaves its shard dirty,
  and the next open's refresh indexes it and syncs each dirty shard once,
  however many writes came before. This changes the write order above.
- **(B) Only commands that read from the index refresh it**, with writes,
  `verify` and the full check.

Neither is adopted. On two boxes, each running every variant with the order
reversed between them, against main from just before the index (0e4d153d4),
the nextest time in seconds was: main 256 and 281, PR 3a's head 265 and 303
(4–8% over), A 304 and 264, B 293 and 269. Against today's main, which has
the index, on two more boxes: main 1,217 and 433, the head 1,264 and 456, A
1,324 and 491, B 1,696 and 455, A and B together 464 on the second. A run's
place in its box's order moves it more than either option does (one box
slowed at every run), A was slower than the head on three boxes of four,
and B's gain is within the noise. The head is within the 20% target, so the
write order stays. 3b adds no refresh to any command. A served read records the
stamps of the dirty shards it listed and found as the index has them (section 5,
Served reads), which is all of B a read needs.

A single `syncfs` per commit on Linux in place of per-path fsyncs was measured
no faster, and isn't pursued.

**Checkpoints.** Connections set `SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE`, so a
command doesn't checkpoint, which would fsync the WAL and the file, as it
closes. Instead, a commit that wrote checkpoints the WAL into the file and
truncates it to nothing (`wal_checkpoint(TRUNCATE)`) once it is past 256 KiB,
a few commands' worth. SQLite's autocheckpoint alone isn't enough here: with
no checkpoint on close the WAL is never restarted, and each process's first
connection rebuilds the WAL's index from the whole file and counts none of it
checkpointed. The WAL then grew without bound (17 MB after 300 claims), every
command read all of it, and every commit past 1,000 pages copied it all into
the file again, with three fsyncs. The `-wal` and `-shm` files stay in
`cache/` between commands. A refresh that records and adds nothing writes
nothing, so a read of a current index makes no commit and no checkpoint.

That transaction also deletes the shard's `shard` row, so the next open lists
that shard again. The write path never records a stamp taken after its own
rename: that stamp could cover other processes' objects that this store never
listed.

**Process crash.** A crash between steps 1–2 and step 3 leaves an object the
index lacks, in a shard whose stat has changed. The next open finds it, checks it
and indexes it.

**Power loss.** After step 2, the object is durable before its row can be.
With `synchronous=NORMAL` and no checkpoint on close, a power loss rolls back
whole recent commits, rows with the stamps recorded beside them, so the index
falls behind and freshness finds again what it lacks. The row
deletion holds even if step 2 were lost: if the index transaction survived and
the rename didn't, the shard has no row, so it is listed, the id is found
missing, and the index is rebuilt.

**The index never names an object that isn't on disk without that shard being
dirty.**

A crash inside the index transaction is SQLite's to recover: the WAL rolls back
an uncommitted transaction. With `NORMAL`, a power loss can drop the last
committed transactions, and freshness finds those objects again.

**Rebuilds.** A rebuild never unlinks or renames a database that may be open. That
is SQLite's documented corruption case.

- A rebuild, the first build included, runs in place in one `BEGIN IMMEDIATE`
  transaction: drop every trigger, view, index and table the file holds, ours
  or not, recreate the schema, refill it from the store, and write `meta` last
  but inside the same transaction.
  - Concurrent readers see the old index or the new one, never a half-built one.
  - A second process waiting on the lock rechecks `meta` once it holds the lock,
    and finds the index built.
  - A crash mid-rebuild rolls back, and the next open rebuilds.
- It happens when:
  - the file has no schema yet;
  - the ground id differs;
  - the file's own device or inode differs from the one in `meta` (section 7);
  - a parent or referenced contribution is missing;
  - an indexed object is gone.
- **SQLITE_CORRUPT or SQLITE_NOTADB**, from any statement, anything at the
  file's path that isn't a regular file (a directory, a link, a FIFO), or a
  schema a rebuild can't drop or recreate (a virtual table of a module this
  build lacks, finding `a713038d77ae`), means the file isn't touched again. The next generation's file (`-<g+1>`) is created beside it and
  used from then on.
  - Processes still holding the old file keep their handles, and nothing is
    unlinked under them.
  - `bracken verify` deletes older generations only when it can take an exclusive
    lock on each; otherwise it leaves them.
- **SQLITE_BUSY** (a lock not granted within `busy_timeout`) is never taken as
  damage. The command skips the index and reads through the full path.
- **Any other failure** to open or rebuild also falls back to the full path. It
  never loops.

**Schema versions.** Each binary opens only its own schema version's files.

- An older binary never sees a newer schema's file. It never rebuilds over it and
  never writes to it.
- Two versions on one Ground keep two indexes, each current by freshness, without
  rebuilding each other's.
- A `schema_version` inside a file that disagrees with its name is damage, and
  gets a new generation.

**Integrity checks.**

- `PRAGMA quick_check` costs time in proportion to the file, about 194 MiB at 1M,
  so it runs only in `bracken verify` and after a rebuild, never on an ordinary
  open.
- `PRAGMA cell_size_check=ON` is set on every connection, which is cheap. Damage
  that SQLite sees surfaces as SQLITE_CORRUPT and moves to a new generation, as
  above.
- **Row checksums** (decision `c489f7f9dea9`). SQLite keeps no page checksums,
  so every row of every table carries `ck`: the first 8 bytes of a blake3 hash
  over its other fields, encoded in a fixed order. The tables are `obj`,
  `agent`, `parent`, `child`, `head`, `tag`, `ref`, `fwd`, `hidden`, `shard` and
  `meta` (each key and its value).
  - A rewrite of `pos` rewrites that row's `ck`.
  - Every row a read or a refresh uses is checked against its `ck`: rows it
    returns, rows it joins through (an `agent` key, a `parent` or `child` edge),
    the `head` rows, the `shard` stamps freshness compares, and each `meta`
    value it reads (`schema_version`, ground, device and inode, `key`, `ids`,
    `derived_stale`, `fs_clock`).
  - `meta`'s checksums are checked before any of its values is compared, so a
    damaged `schema_version` is damage, not another version's file.
  - A returned row is also checked against the query that asked for it: the ids
    read for a shard must have that shard's prefix, so a row with a sound `ck`
    in the wrong place isn't taken as an answer.
  - A mismatch rebuilds the index in place, since the file itself is sound
    (SQLITE_CORRUPT moves to a new generation instead, as above), and that read
    falls back to the full path.

  This keeps the snapshot's guarantee that a damaged byte is detected and
  rebuilt (`crates/bracken/tests/snapshot.rs`), at a cost of one hash per row
  used. It isn't meant to resist forgery: anyone who can write `cache/` can
  recompute it (section 7).
- **Residual, accepted.** Structural damage that drops rows from a table or a
  secondary index, so a read never returns them, isn't caught by a row check.
  What catches it:
  - `BRACKEN_FULL_CHECK`, which compares every table and the order with the
    recompute;
  - the gate's check on the main Ground (PR 3);
  - `bracken verify`'s rebuild.

**Concurrency.** WAL readers each read a consistent snapshot while one writer
commits, and `busy_timeout` serialises writers. A reader that finds dirty shards
takes the write lock (`BEGIN IMMEDIATE`) and repeats the check inside it, so two
readers don't index the same objects twice.

**Read-only opens.** `bracken view` and replicas whose `cache/` this process can't
write never touch the index files. They read through the full path (section 5,
Opens that can't write).

**`bracken serve`** adds contributions through `Store::import`, outside
`Refreshing`. After an import that added something, and after its first-seen
log is written, serve makes the write path's commit (PR 3a): no stamps, the
shards' rows deleted, and every object the import wrote, synced by the store
before its rename, not synced again. It is best effort: if it fails, the next
open finds those objects by freshness, as before.

## 7. Trust and the oracle

The index has the snapshot's trust model (decision `96e282819607`,
[snapshot.rs](../../crates/bracken/src/snapshot.rs) header):

- it is this replica's own cache of its own verification;
- anyone who can write `cache/` can already write the replica;
- an object's bytes overwritten in place go unnoticed, as with the snapshot.

**Bound to its own file.** `meta` records the device and inode of the file the
index was built in. A file that arrives another way gets a new inode: a tracked
`cache/index-*.sqlite` force-added to git and checked out, or a copied Ground.
Its recorded device and inode don't match, so it's rebuilt from the store before any
answer is used. The snapshot has the same gap today; it is blocked in this
repository by ground-guards guard 1, but not in other repositories.

**Opening the file.**

- `cache/` is checked to be a real directory, not followed through a link, as
  today, by every open that may use the index, the full check's included
  (finding `32fc7df1acf4`). A linked `cache/` means no index.
- The database is opened with `SQLITE_OPEN_NOFOLLOW`. SQLite then refuses a link
  in any component of the path, and macOS's `/var` and `/tmp` are links, so the
  replica's path is canonicalised before opening.
- Every connection sets `trusted_schema=OFF` and `SQLITE_DBCONFIG_DEFENSIVE`, so
  nothing in the file's schema runs SQL functions and no write can corrupt the
  file through SQLite's own interfaces. Extension loading stays off.
- What syncing opens (object files and shard directories) is opened
  nonblocking and must be a file or a directory, so a FIFO can't hang a command.
- Generation numbers are checked: there is no generation after the last, and
  then the index isn't used.

**Oracle.**

- `bracken verify` rebuilds the index.
- With `BRACKEN_FULL_CHECK`, every read does a full `Store::open`, which stays
  the oracle. Then:
  - an index is built fresh in memory and compared with it, which checks the
    derivation;
  - the replica's own index is brought up to date inside a transaction that is
    rolled back, and compared too, which checks what freshness and the writes
    kept.

  The comparison covers every table (objects, parents, children, heads, tags,
  references, relations by `from`, hidden) and the order (`pos` against
  `topo_order()`). A disagreement fails the command, and nothing is written.
- For a read the index serves (section 5, Served reads), the full check also
  runs the served read, against the index as it is, writing nothing, then the
  full path. It prints the full path's bytes. If the index answered, its bytes
  must be the same, text and `--json` alike, or the command fails. So does a
  served read that fails where the full path doesn't. Both run in one process
  with one clock, so an intent's age reads the same in each. If `objects/`
  changes while they run (any shard's stamp moves), the two may rightly differ,
  and aren't compared. An index that isn't fresh, which the full check never
  refreshes, doesn't answer, and then only the full path runs.
  - A replica with no index yet, or one whose `cache/` this process can't
    write, has only the in-memory comparison: there is no index of its own to
    check, and the full check never creates one.
  - The replica's index may hold more than this process's store: another
    process can index what this store, opened earlier, never listed. Then,
    still holding the index's write lock, so nothing can index more, the full
    check lists the store again, brings the index up to date with that store
    in the same rolled-back transaction, and compares the two whole. Anything
    a store holds that the index lacks is always a disagreement, and so is an
    indexed contribution with no object.
- PR 3 adds a gate check that makes the same comparison on the main Ground.
- The snapshot is retired only if that equality holds on every test.

## 8. Compatibility and tests

There is no migration step.

- An older binary, the pinned one or the team server's, ignores the index files,
  and freshness (section 5) catches the objects it writes.
- The first open of an existing Ground with the new binary builds the index. At
  14k that takes about 0.1 s on top of today's full open.
- A served read (PR 3b) still reads each printed row's object file: about
  145 µs per file warm, so about 7 ms for 50 rows. The section 2 timings leave
  that out; section 9's include it.

Each property maps to a test, in PR 2 unless marked PR 3:

| Property | Test |
|---|---|
| Answers equal the full computation | the full-check comparison on generated Grounds after each operation below, every table and `pos` |
| Order across replicas | two replicas with concurrent work, pulled both ways: `pos` equals `topo_order()` on both; a pull that interleaves rewrites only the suffix; a new root recomputes all; an id already indexed is inserted once |
| Freshness: an object with no index update | an object written through `Store` alone (an older binary) is found |
| Freshness: removal | a head object deleted; a shard removed whole while unrecorded: both rebuild |
| Freshness: open's checks | matched to `Store::open` case by case: a stray file or symlinked shard in `objects/` refuses; an empty non-hex or uppercase directory is accepted and a file in one refuses; a link, directory, FIFO or misnamed file in a shard refuses (PR 3b: a served read's listing falls back, and the full path refuses) |
| T before any listing | an object written between the store's listing and the stamps would be recorded clean if stats came after the listing; with *T* and the stats first, the next open finds it |
| Freshness durability | objects found by freshness have their files and shard directories fsynced before the commit (counted through a test hook) |
| Racy window | a shard written within 2 s of *T* isn't recorded; a write after the listing in the same tick is found |
| Clock | stamps are judged against `cache/clock`'s mtime: a local clock offset changes nothing; with `fs_clock` ahead of *T*, every shard is dirty on that same open, before any stamp is compared; a `cache/clock` that can't be written records no stamps |
| Filesystems | an unlisted filesystem type records no stamps |
| mtime reset | a shard whose mtime is put back is still dirty (ctime) |
| Write order | a write's transaction leaves its shard without a row; the index transaction fsyncs the write's shard directory, `objects/` only for a shard new to the index, and every object it adds but those the write's own store synced (the store syncs only the file) |
| Sync before commit | with every sync failing, a first build, a rebuild, a freshness refresh and a write's refresh each commit nothing; with syncs working, each syncs every object it names, its shard and `objects/` |
| Reads write nothing | a refresh that records and adds nothing leaves the index file and its WAL byte for byte unchanged |
| The WAL stays bounded | across 80 commands that each commit, the WAL never passes twice the truncation limit; a refresh that writes nothing leaves even a WAL past the limit as it was |
| Process crash | a store dropped after the object write and before the index commit (and a real abort, through a debug-only hook) is repaired on the next open |
| Crash mid-rebuild | a rebuild rolled back leaves the old index or none, never half of one |
| Concurrency | several processes refreshing a stale, missing or damaged index at once agree, and each object is added once; eight connections opening a new index file at once all succeed, in WAL mode, leaving no private file (PR 3a) |
| Rebuild under an open connection | a rebuild, or a move to a new generation, while another connection reads: both answer what the full computation gives |
| Damage | a file that isn't a database moves to a new generation; a schema version or ground mismatch rebuilds; SQLITE_BUSY falls back without a rebuild |
| Value corruption | a byte changed in a row of each table fails that row's checksum on read, rebuilds the index, and the read's answer equals the full computation's (as `tests/snapshot.rs` does for the snapshot). The cases include an `agent` key, a `head` row, a `parent` and a `child` edge, a `shard` stamp, and each `meta` value: `schema_version`, ground, `file` (device and inode), `derived_stale`, `fs_clock`, `ids` and `key`. A row deleted with a clean stamp fails the full check |
| Schema versions | two schema versions alternating on one Ground don't rebuild each other's file |
| Widths | `timestamp_ms` = u64::MAX indexes, and orders after every smaller value |
| Read-only | `bracken view` and a replica with a read-only `cache/` leave every file under `cache/` unchanged, index files included, and answer as the full path does |
| Foreign file | a linked index file is never written through; a copied or checked-out index (another inode) is rebuilt |
| Found objects are checked | a forged or orphan object arriving by freshness refuses the open as `Store::open_trusting_with` does (PR 3) |
| serve | objects serve imports are found by the next open (PR 2); serve's own commit indexes them before any other command opens the replica (PR 3a) |
| Served reads print the full path's bytes | on generated Grounds with every relation kind, supersessions by authors and by others, retractions of retractions, and live, expired and delivered intents: every form of `heads`, `log` (`--kind`, `--tag`, `--author`, `--current`, `--limit`, `--compact`, `--full`, `--json`, `--since <date>`, personal to a caller or not) and `show` (sampled, every intent's target, custom policies) is served, and under the full check compared byte for byte; after new work through `Store` alone it isn't served until a refresh; after a CLI write it is (PR 3b) |
| Served reads fall back | reads outside the set; errors the full path words; a stray file, a file outside a shard, a misnamed object or a link in a shard; a deleted object; a `log` past its row limit: none served, each answered as the full path answers (PR 3b) |
| Damage on a served read | a damaged `tag` row: the full check fails; a read falls back with the full path's answer and sets the index aside; the next read is served from the rebuilt index (PR 3b) |
| A served read records, the full check doesn't | after a write and the margin, the full check's pass records no stamp and leaves `cache/clock` alone; a served read records every shard; a write leaves its shard dirty again (PR 3b) |

## 9. Exit metric

From [layers.md](layers.md) Phase 3:

- equality with the full recompute on every gate run for two weeks;
- reads under 50 ms at 14k and on a synthetic 1M Ground.

Each PR reports those numbers.

**PR 3b, served reads.** Whole-process wall time, release build, p50 / p95 in
ms, on this shared Mac under load (load average 20–30 at 15.9k, 50–80 at 1M).
The 15.9k Ground is a copy of this repository's (20 runs each). The 1M Ground is
`benches/ground`'s `--synthetic 1000000 --mib 200`, 761 MiB of objects (15 runs
each). The full path is the same binary with the index unusable, as today's reads
are. The PR's description has the full table.

| Read | 15.9k served | 15.9k full path | 1M served |
|---|---|---|---|
| `heads` | 8.8 / 16.5 | 141 / 149 | 18.4 / 31.7 |
| `log --tag decision --current --limit 50` | 18.4 / 21.7 | 155 / 172 | 37.5 / 54.3 |
| `log --author <a> --limit 50` | 15.1 / 26.7 | 157 / 196 | 37.3 / 62.4 |
| `log --current --limit 50` | 27.4 / 33.5 | 133 / 184 | 46.6 / 52.1 |
| `log --kind evidence --limit 50 --json` | 18.6 / 23.9 | 132 / 144 | 43.5 / 55.1 |
| `log --since <date> --limit 50` | 18.9 / 22.7 | 135 / 145 | 136.7 / 157.9 |
| `log --kind evidence --current --limit 50` | | | 202.3 / 410.5 |
| `log --author <a> --current --limit 50` | | | 61.8 / 88.2 |
| `show <id>` | 15.2 / 19.5 | 142 / 152 | 19.9 / 23.0 |
| `show <id> --json` | 14.2 / 15.9 | 145 / 341 | 22.8 / 33.7 |

At 1M the full path takes 14–20 s for a read (`accepted` 16.0 s, `conflicts`
13.9 s in the same run). Three forms miss 50 ms at 1M, each on the count of rows
`--limit` leaves out, which has no index to use:

- `--since <date>` scans `ts_key` (no index on it);
- `--kind` with `--current` subtracts the hidden rows of that kind, a join of 126k
  `hidden` rows to `obj`;
- `--author` with `--current` does the same.

An index on `obj(ts_key)`, and the kind and author carried in `hidden`, would
take them under 50 ms. That is a schema version 3, proposed as a follow-up and
not made here. Equality on every gate run is PR 3c's check.

## 10. Review findings

| Finding | Handled in |
|---|---|
| `45cb95cc39a7` order: `seq` isn't `topo_order` | section 4, Order: `pos` equals `topo_order()` exactly, maintained by suffix recompute; `seq` never orders output |
| `baeb35cd5483`, `de4b1cb363b6` racy margin, clock skew, non-POSIX filesystems | section 5 steps 1 and 6: *T* from the filesystem, taken before the stats; a clock step back clears the rows; stamps only on allow-listed local filesystems |
| `41f111d3222e` stray entries, non-regular or misnamed files, absent shards | section 5 steps 2–4: `objects/` and dirty shards listed with the store's own checks on every open; all 256 shards decided, absent ones included |
| `155f7566cac1`, `2538f1286416` rebuild protocol, newer schema | section 6, Rebuilds and Schema versions: in place in one transaction, never unlinking an open file; per-version files; BUSY isn't damage |
| `1128ae98db65`, `23579eecd2a7` power loss | section 6, Order: the index transaction fsyncs the object, its shard directory and a new shard's `objects/` before it commits, and deletes the shard's row |
| `21fedaad26ab` integer widths | section 4, Integer widths: `ts_key` order-preserving, stat fields whole |
| `3f3b3d278d99` quick_check, value corruption | section 6, Integrity checks: when quick_check runs; SQLITE_CORRUPT means a new generation; per-row checksums checked on every row used (decision `c489f7f9dea9`); dropped rows caught by the full check, the gate and verify |
| `5947f43b4b64` read-only opens, serve | section 6, Read-only opens and `bracken serve` |
| `6e6530271736` tests | section 8's table |

The reviews' notes are taken too. Section 3's LMDB and SQLite sentence is
corrected. Section 4 covers `cache/.gitignore`, `INSERT OR IGNORE` for tags,
referrer authors through the `obj` join, and causal order across shards. Section 6
says the write path records no stamp. Section 8 covers object reads for printed
rows. Section 7 canonicalises the path and binds the file's inode. Section 5
covers found objects that fail their check. Section 6 says when quick_check
runs. PR 2's body lists the Cargo.lock diff (answer `d3363867edca`).

Round 2, handled in round 3:

| Finding | Handled in |
|---|---|
| `1007a1bf46b4` freshness indexes an object whose directory entry isn't durable | section 5 step 5: added files, their shard directories and a new shard's `objects/` are fsynced before the commit |
| `1701912e08db` in PR 2 the store lists before *T* and the stamps | section 5, the rule for every open: *T* and the stats come before any listing, `Store::open`'s included; rebuilds too (step 6) |
| `64a69d0334dc` the clock step-back check runs too late | section 5 step 3: checked before any stamp is compared, so every shard is dirty on that same open |
| `3674e5ee100b` read-only opens still write | section 5, Opens that can't write: view and read-only replicas never touch the index files |
| `5e280b92e7c0` `Store::open` doesn't check shard names | section 5 step 4 states `Store::open`'s real checks; non-hex directories are listed on every open, so empty ones pass and files in them refuse, as `Store::open` does |

Round 2's notes are taken as well:

- section 6's accepted-risk line is replaced by the row checksums (decision `c489f7f9dea9`);
- the two-step `pos` rewrite and a new root's full recompute (section 4);
- inserting an indexed id is a no-op (sections 4 and 5);
- `meta` binds the device as well as the inode (section 7);
- a rebuild's stamps come before its own listing (section 5 step 6);
- no stamps if `cache/clock` fails (section 5 step 1).

Round 3's finding (`14f9e4b1a786`) is handled by giving every table, `meta`
included, its own checksum (section 6). Round 3's notes are taken in PR 2:

- one hash per row used, not only per row returned (section 6);
- an unwritable `cache/clock` turns stamps off but keeps the index, while an
  unwritable `cache/` means no index at all (section 5 step 1);
- `cache/clock` is opened relative to `cache/` with `O_NOFOLLOW` (section 5 step 1);
- the clock step-back comparison is rechecked under the lock (section 5 step 3);
- `fsync` with one `F_FULLFSYNC` stands for `sync_all` (section 5 step 5);
- a rebuild fsyncs the shard directories whose stamps it records, and no stats
  taken after the listing are ever recorded (section 5 step 6);
- `meta`'s checksums come before its schema version, and returned rows are
  checked against their query (section 6);
- the full check skips the replica's own comparison when there is no index
  (section 7);
- each `meta` value is named in the corruption test (section 8);
- `fwd` is keyed by `src_end` while `others` also asks by `to_end`, so PR 3 adds
  an index for it (section 4).
