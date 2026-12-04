//! Reads answered from the index (PR 3b of task `7d140f132b1a`, decision `684eeb79d3fb`; design section 5,
//! Served reads): a [`Reader`] is the index's file, opened only if it already exists and only once
//! freshness, without a store, has found that it holds exactly what `objects/` holds; then checked
//! lookups, every row used checked against its `ck` and against the query that asked for it.
//!
//! **Freshness without a store.** *T* and every shard's stamp are taken first ([`Before::take`]; the full
//! check takes the stamps alone and writes nothing). A shard is clean if its recorded stamp still matches.
//! `objects/` is then listed with `Store::open`'s own checks ([`Store::list_objects_at`]), and each dirty
//! shard, each shard that appeared since, and each directory that isn't a shard's name, is listed too; a
//! dirty shard must hold exactly the ids the index holds for it, each a regular file named by its own id.
//! Anything else, a clock that stepped back, a stale derived table, an index of another Ground or file, is
//! not served: the caller reads through the full path, which refreshes the index.
//!
//! **What a served read records** (option B of decision `3cacdd00ad77`, taken up here): a dirty shard whose
//! listing matched the index has its stamp recorded, once it is more than [`RACY_NS`] older than *T* and
//! its directory synced, in a short transaction that first checks the index still holds what was read. So
//! after a write, the reads that follow stop listing its shard. Best effort, and never under the full check.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Result;
use manyroot::{AgentId, BodyKind, Contribution, ContributionId, RelationKind, Store};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

use super::{
    BUSY, Before, Damaged, F, OBJ_COLUMNS, ObjRow, RACY_NS, RETRACT_CODE, Row, SCHEMA_VERSION, Seen, check, checked,
    clock_bytes, clock_of, current_generation, durable, evidence_code, file_identity, file_name, has_schema,
    ids_in_shard, meta32, obj_row, open_db, put_meta, put_shard, read_meta, read_shards, relation_code, truncate_wal,
    usable,
};

/// How long a served read waits to record its stamps: it has its answer already, so it doesn't wait long.
const RECORD_BUSY: Duration = Duration::from_millis(50);

/// An `obj` row as a read uses it.
#[derive(Clone, Copy, Debug)]
pub struct Obj {
    pub seq: i64,
    pub pos: i64,
    pub id: ContributionId,
    pub kind: BodyKind,
    pub author: AgentId,
    pub timestamp_ms: u64,
}

/// What `log` asks for, every filter optional.
#[derive(Clone, Debug, Default)]
pub struct LogQuery {
    pub kind: Option<BodyKind>,
    pub author: Option<AgentId>,
    pub tag: Option<String>,
    pub current: bool,
    pub since_ms: Option<u64>,
    pub limit: Option<usize>,
}

/// The index, fresh, inside one read transaction.
pub struct Reader {
    conn: Connection,
    dir: PathBuf,
    path: PathBuf,
    /// Whether this is the full check's pass, which writes nothing.
    check: bool,
    before: Before,
    /// `meta`'s `ids` and `fs_clock` as read, for the stamps recorded after the answer.
    ids: [u8; 32],
    recorded_clock: Option<i128>,
    /// Dirty shards whose listing matched the index, and whether the listing found them present.
    matched: Vec<(u8, bool)>,
    memo: RefCell<Memo>,
}

#[derive(Default)]
struct Memo {
    by_id: HashMap<ContributionId, Option<Obj>>,
    by_seq: HashMap<i64, Obj>,
    agents: HashMap<i64, AgentId>,
    retracted: HashMap<i64, bool>,
}

/// `obj.kind` back to a kind.
fn kind_of_code(code: i64) -> Option<BodyKind> {
    Some(match code {
        0 => BodyKind::Claim,
        1 => BodyKind::Artifact,
        2 => BodyKind::Relation,
        3 => BodyKind::Evidence,
        4 => BodyKind::Retract,
        _ => return None,
    })
}

/// `ts_key` back to `timestamp_ms`.
fn ms_of(ts_key: i64) -> u64 {
    (ts_key as u64) ^ (1 << 63)
}

/// A shard's name, `00`..`ff`, as its number; `None` for any other name, an uppercase one included.
fn shard_number(name: &str) -> Option<u8> {
    let ok = name.len() == 2 && name.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    ok.then(|| u8::from_str_radix(name, 16).ok()).flatten()
}

/// The hex digits two ids share at the start.
fn common_digits(a: &ContributionId, b: &ContributionId) -> usize {
    let (a, b) = (a.to_hex(), b.to_hex());
    a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count()
}

impl Reader {
    /// The index of the replica in `dir`, if it can answer reads: it exists, is this binary's, of this
    /// Ground and this file, its derived tables current, and fresh. `Ok(None)` for every reason the full
    /// path should answer instead; an error (a damaged row among them, [`Damaged`]) means the same.
    /// `check`: the full check's pass, which takes no clock and writes nothing, not even `cache/clock`.
    pub fn open(dir: &Path, check: bool) -> Result<Option<Reader>> {
        if !usable(dir) {
            return Ok(None);
        }
        // Only an index that's already there: making one is the full path's.
        if !std::fs::symlink_metadata(dir.join("cache")).is_ok_and(|m| m.file_type().is_dir()) {
            return Ok(None);
        }
        let cache = std::fs::canonicalize(dir.join("cache"))?;
        let Some(generation) = current_generation(&cache) else { return Ok(None) };
        let path = cache.join(file_name(generation));
        if !std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_file()) {
            return Ok(None);
        }
        // Step 1 and 2 of section 5, before the index or anything under objects/ is read.
        let before = if check { Before::stats(dir) } else { Before::take(dir) };
        let conn = open_db(&path, BUSY, false)?;
        conn.execute_batch("BEGIN")?;
        let mut reader = Reader {
            conn,
            dir: dir.to_owned(),
            path,
            check,
            before,
            ids: [0; 32],
            recorded_clock: None,
            matched: Vec::new(),
            memo: RefCell::default(),
        };
        if !reader.fresh()? {
            return Ok(None);
        }
        Ok(Some(reader))
    }

    /// Whether the index holds exactly what `objects/` holds (section 5, steps 3 and 4, without a store).
    fn fresh(&mut self) -> Result<bool> {
        let conn = &self.conn;
        if !has_schema(conn)? {
            return Ok(false);
        }
        let meta = read_meta(conn)?;
        if meta.get("schema_version").map(Vec::as_slice) != Some(&SCHEMA_VERSION.to_le_bytes()[..]) {
            return Ok(false);
        }
        // ground.json read and checked as every open reads it: a full open refuses what this refuses.
        let ground = match Store::ground_info_at(&self.dir) {
            Ok(info) => info.ground,
            Err(_) => return Ok(false),
        };
        if meta.get("ground").map(Vec::as_slice) != Some(&ground.as_bytes()[..])
            || meta.get("file").map(Vec::as_slice) != Some(&file_identity(&self.path)[..])
            || meta.get("derived_stale").map(Vec::as_slice) != Some(&[0][..])
            || meta32(&meta, "key").is_none()
        {
            return Ok(false);
        }
        let Some(ids) = meta32(&meta, "ids") else { return Ok(false) };
        self.ids = ids;
        self.recorded_clock = meta.get("fs_clock").and_then(|v| clock_of(v));
        // Step 3: a clock that stepped back is the full path's to handle.
        if let (Some(t), Some(f)) = (self.before.clock, self.recorded_clock)
            && t < f
        {
            return Ok(false);
        }
        // Without a trusted clock no stamp is judged, but the full check's pass, which takes none so as to
        // write nothing, judges the stamps a refresh with a clock recorded.
        let judge = self.check || self.before.clock.is_some();
        let rows = read_shards(conn)?;
        let mut dirty: HashSet<u8> = (0..=255u8)
            .filter(|n| {
                let clean = match (rows.get(n), self.before.shards[usize::from(*n)]) {
                    (Some(Row::Absent), Seen::Absent) => true,
                    (Some(Row::Present(r)), Seen::Present(Some(s))) => *r == s,
                    _ => false,
                };
                !(judge && clean)
            })
            .collect();
        // Step 4: objects/ listed with the open's own checks, and the files of every dirty shard, of every
        // shard absent when statted (it appeared since), and of every directory that isn't a shard's name.
        let shards = self.before.shards.clone();
        let list = |name: &str| match shard_number(name) {
            Some(n) => dirty.contains(&n) || shards[usize::from(n)] == Seen::Absent,
            None => true,
        };
        let listing = match Store::list_objects_at(&self.dir, list) {
            Ok(listing) => listing.unwrap_or_default(),
            // The full open refuses it, or it changed under the listing: the full path says which.
            Err(_) => return Ok(false),
        };
        let present: HashSet<u8> = listing.shards.iter().filter_map(|name| shard_number(name)).collect();
        // A shard listed that was absent when statted, or statted and now gone, is dirty too.
        for n in 0..=255u8 {
            let seen_present = matches!(self.before.shards[usize::from(n)], Seen::Present(_));
            if seen_present != present.contains(&n) {
                dirty.insert(n);
            }
        }
        let mut listed: HashMap<u8, HashSet<ContributionId>> = HashMap::new();
        for (shard, name, regular) in &listing.files {
            // A file where no object can be (a directory not named as a shard), a misnamed or non-regular
            // one: the full open refuses each.
            let Some(n) = shard_number(shard) else { return Ok(false) };
            let id = format!("{shard}{name}").parse::<ContributionId>().ok().filter(|id| id.to_hex()[2..] == **name);
            match id {
                Some(id) if *regular && id.as_bytes()[0] == n => {
                    listed.entry(n).or_default().insert(id);
                }
                _ => return Ok(false),
            }
        }
        let mut dirty: Vec<u8> = dirty.into_iter().collect();
        dirty.sort_unstable();
        let empty = HashSet::new();
        for n in dirty {
            let files = listed.get(&n).unwrap_or(&empty);
            if ids_in_shard(conn, n)? != *files {
                return Ok(false);
            }
            self.matched.push((n, present.contains(&n)));
        }
        Ok(true)
    }

    /// Ends the read. Not under the full check, and only with a trusted clock: records the stamps of the
    /// dirty shards whose listing matched the index, as a refresh would have (section 5 step 6), in a
    /// transaction that first checks the index holds what was read. Best effort: a failure leaves the
    /// shards dirty, to be listed again by the next read.
    pub fn finish(self) {
        let _ = self.conn.execute_batch("COMMIT");
        if self.check {
            return;
        }
        let Some(t) = self.before.clock else { return };
        let record: Vec<(u8, Row)> = self
            .matched
            .iter()
            .filter_map(|&(n, present)| match (self.before.shards[usize::from(n)], present) {
                (Seen::Absent, false) => Some((n, Row::Absent)),
                (Seen::Present(Some(s)), true) if s.mtime() < t - RACY_NS && s.ctime() < t - RACY_NS => {
                    Some((n, Row::Present(s)))
                }
                _ => None,
            })
            .collect();
        if record.is_empty() {
            return;
        }
        let _ = self.record(t, &record);
    }

    fn record(mut self, t: i128, record: &[(u8, Row)]) -> Result<()> {
        self.conn.busy_timeout(RECORD_BUSY)?;
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let meta = read_meta(&tx)?;
        // The index still holds exactly what the listings matched: the same set, by its keyed digest.
        if meta32(&meta, "ids") != Some(self.ids)
            || meta.get("file").map(Vec::as_slice) != Some(&file_identity(&self.path)[..])
        {
            return Ok(());
        }
        let recorded = meta.get("fs_clock").and_then(|v| clock_of(v));
        if recorded.is_some_and(|f| t < f) {
            return Ok(());
        }
        let mut sync = Vec::new();
        for (n, row) in record {
            put_shard(&tx, *n, *row)?;
            if let Row::Present(_) = row {
                sync.push(self.dir.join("objects").join(format!("{n:02x}")));
            }
        }
        put_meta(&tx, "fs_clock", &clock_bytes(recorded.filter(|f| *f > t).unwrap_or(t)))?;
        durable(&sync)?;
        tx.commit()?;
        truncate_wal(&self.conn, &self.path);
        Ok(())
    }

    // -----------------------------------------------------------------------------------------------
    // Rows

    fn obj(&self, row: ObjRow) -> Result<Obj> {
        let kind = kind_of_code(row.kind).ok_or(Damaged("obj"))?;
        let author = self.agent(row.author)?;
        let obj = Obj {
            seq: row.seq,
            pos: row.pos,
            id: ContributionId(row.id),
            kind,
            author,
            timestamp_ms: ms_of(row.ts_key),
        };
        let mut memo = self.memo.borrow_mut();
        memo.by_seq.insert(obj.seq, obj);
        memo.by_id.insert(obj.id, Some(obj));
        Ok(obj)
    }

    fn agent(&self, n: i64) -> Result<AgentId> {
        if let Some(a) = self.memo.borrow().agents.get(&n) {
            return Ok(*a);
        }
        let mut st = self.conn.prepare_cached("SELECT n, key, ck FROM agent WHERE n = ?1")?;
        let (got, key, c): (i64, Vec<u8>, Vec<u8>) =
            st.query_row([n], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?.ok_or(Damaged("agent"))?;
        check("agent", &[F::I(got), F::B(&key)], &c)?;
        if got != n {
            return Err(Damaged("agent").into());
        }
        let a = AgentId(key.try_into().map_err(|_| Damaged("agent"))?);
        self.memo.borrow_mut().agents.insert(n, a);
        Ok(a)
    }

    /// The agent's number in this index, if any of its contributions is indexed.
    fn agent_number(&self, a: &AgentId) -> Result<Option<i64>> {
        let mut st = self.conn.prepare_cached("SELECT n, key, ck FROM agent WHERE key = ?1")?;
        let found: Option<(i64, Vec<u8>, Vec<u8>)> =
            st.query_row([&a.as_bytes()[..]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?;
        let Some((n, key, c)) = found else { return Ok(None) };
        check("agent", &[F::I(n), F::B(&key)], &c)?;
        if key != a.as_bytes() {
            return Err(Damaged("agent").into());
        }
        Ok(Some(n))
    }

    /// The indexed contribution `id`, if there is one.
    pub fn find(&self, id: &ContributionId) -> Result<Option<Obj>> {
        if let Some(o) = self.memo.borrow().by_id.get(id) {
            return Ok(*o);
        }
        let mut st = self.conn.prepare_cached(&format!("SELECT {OBJ_COLUMNS} FROM obj WHERE id = ?1"))?;
        let found = match st.query_row([&id.as_bytes()[..]], obj_row).optional()? {
            Some(row) => {
                let row = checked(row)?;
                if row.id != *id.as_bytes() {
                    return Err(Damaged("obj").into());
                }
                Some(self.obj(row)?)
            }
            None => None,
        };
        self.memo.borrow_mut().by_id.insert(*id, found);
        Ok(found)
    }

    /// The indexed contribution `id`, which something indexed refers to: missing is damage.
    pub fn get(&self, id: &ContributionId) -> Result<Obj> {
        self.find(id)?.ok_or_else(|| Damaged("obj").into())
    }

    fn by_seq(&self, seq: i64) -> Result<Obj> {
        if let Some(o) = self.memo.borrow().by_seq.get(&seq) {
            return Ok(*o);
        }
        let mut st = self.conn.prepare_cached(&format!("SELECT {OBJ_COLUMNS} FROM obj WHERE seq = ?1"))?;
        let row = checked(st.query_row([seq], obj_row).optional()?.ok_or(Damaged("obj"))?)?;
        if row.seq != seq {
            return Err(Damaged("obj").into());
        }
        self.obj(row)
    }

    /// `id`'s object, read and decoded as an open reads it, and checked against its row: its kind, author
    /// and time. The index names only objects a full open checked; their bytes aren't checked again
    /// (section 7, as for the snapshot).
    pub fn contribution(&self, id: &ContributionId) -> Result<Contribution> {
        let o = self.get(id)?;
        let c = Store::read_object_at(&self.dir, id)?;
        if c.body().kind() != o.kind || c.author() != o.author || c.content().timestamp_ms != o.timestamp_ms {
            return Err(Damaged("obj").into());
        }
        Ok(c)
    }

    /// The one indexed id starting with `prefix`, as `Graph::resolve_prefix` finds it; `None` for every
    /// other answer (none, several, too short, not hex), which the full path words.
    pub fn resolve_prefix(&self, prefix: &str) -> Result<Option<ContributionId>> {
        let lower = prefix.to_ascii_lowercase();
        if lower.len() < manyroot::graph::MIN_PREFIX_LEN
            || lower.len() > 64
            || !lower.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Ok(None);
        }
        let bound = |fill: char| -> Result<[u8; 32]> {
            let mut hex = lower.clone();
            hex.extend(std::iter::repeat_n(fill, 64 - lower.len()));
            Ok(*hex.parse::<ContributionId>()?.as_bytes())
        };
        let (lo, hi) = (bound('0')?, bound('f')?);
        let mut st =
            self.conn.prepare_cached(&format!("SELECT {OBJ_COLUMNS} FROM obj WHERE id >= ?1 AND id <= ?2 LIMIT 2"))?;
        let rows: Vec<(ObjRow, Vec<u8>)> =
            st.query_map([&lo[..], &hi[..]], obj_row)?.collect::<rusqlite::Result<_>>()?;
        let mut rows = rows.into_iter();
        let (Some(row), None) = (rows.next(), rows.next()) else { return Ok(None) };
        let row = checked(row)?;
        let id = ContributionId(row.id);
        if !id.to_hex().starts_with(&lower) {
            return Err(Damaged("obj").into());
        }
        self.obj(row)?;
        Ok(Some(id))
    }

    /// The fewest hex digits of `id`, at least `min`, that no other indexed id starts with, as
    /// `listing::unique_prefixes` gives them: from its two neighbours in id order.
    pub fn unique_prefix(&self, id: &ContributionId, min: usize) -> Result<String> {
        let neighbour = |sql: &str| -> Result<Option<ContributionId>> {
            let mut st = self.conn.prepare_cached(sql)?;
            match st.query_row([&id.as_bytes()[..]], obj_row).optional()? {
                Some(row) => Ok(Some(ContributionId(checked(row)?.id))),
                None => Ok(None),
            }
        };
        let before = neighbour(&format!("SELECT {OBJ_COLUMNS} FROM obj WHERE id < ?1 ORDER BY id DESC LIMIT 1"))?;
        let after = neighbour(&format!("SELECT {OBJ_COLUMNS} FROM obj WHERE id > ?1 ORDER BY id ASC LIMIT 1"))?;
        if before.is_some_and(|b| b >= *id) || after.is_some_and(|a| a <= *id) {
            return Err(Damaged("obj").into());
        }
        let shared = before.map_or(0, |b| common_digits(&b, id)).max(after.map_or(0, |a| common_digits(&a, id)));
        let hex = id.to_hex();
        Ok(hex[..(shared + 1).max(min).min(hex.len())].to_owned())
    }

    /// Every causal head, in id order.
    pub fn heads(&self) -> Result<Vec<ContributionId>> {
        let mut st = self.conn.prepare_cached("SELECT seq, ck FROM head")?;
        let rows: Vec<(i64, Vec<u8>)> =
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
        let mut out = Vec::with_capacity(rows.len());
        for (seq, c) in rows {
            check("head", &[F::I(seq)], &c)?;
            out.push(self.by_seq(seq)?.id);
        }
        out.sort_unstable();
        Ok(out)
    }

    /// The `ref` rows naming `id` as their target, of `rkinds`: each referrer and its rkind.
    fn refs_to(&self, id: &ContributionId, rkinds: &[i64]) -> Result<Vec<(Obj, i64)>> {
        let target = self.get(id)?.seq;
        let mut st = self.conn.prepare_cached("SELECT target, rkind, src, ck FROM ref WHERE target = ?1")?;
        let rows: Vec<(i64, i64, i64, Vec<u8>)> = st
            .query_map([target], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut out = Vec::new();
        for (t, rkind, src, c) in rows {
            check("ref", &[F::I(t), F::I(rkind), F::I(src)], &c)?;
            if t != target {
                return Err(Damaged("ref").into());
            }
            if rkinds.is_empty() || rkinds.contains(&rkind) {
                out.push((self.by_seq(src)?, rkind));
            }
        }
        Ok(out)
    }

    /// What refers to `id`, in the graph's referrer order: the order contributions are inserted in, which
    /// is `topo_order()` on every read's open, so `pos`.
    pub fn referrers(&self, id: &ContributionId) -> Result<Vec<Obj>> {
        let mut out: Vec<Obj> = self.refs_to(id, &[])?.into_iter().map(|(o, _)| o).collect();
        out.sort_by_key(|o| o.pos);
        out.dedup_by_key(|o| o.seq);
        Ok(out)
    }

    /// The evidence about `id`, in referrer order, each with whether it's a pass.
    pub fn evidence(&self, id: &ContributionId) -> Result<Vec<(Obj, bool)>> {
        let (pass, fail) = (evidence_code(manyroot::Verdict::Pass), evidence_code(manyroot::Verdict::Fail));
        let mut out: Vec<(Obj, bool)> =
            self.refs_to(id, &[pass, fail])?.into_iter().map(|(o, rkind)| (o, rkind == pass)).collect();
        out.sort_by_key(|(o, _)| o.pos);
        Ok(out)
    }

    /// The relations of `kind` whose `to` is `id`, in referrer order: each relation and its `from`.
    pub fn relations_to(&self, id: &ContributionId, kind: RelationKind) -> Result<Vec<(Obj, ContributionId)>> {
        let to = self.get(id)?.seq;
        let k = relation_code(kind);
        let mut st = self
            .conn
            .prepare_cached("SELECT src_end, rkind, rel, to_end, ck FROM fwd WHERE to_end = ?1 AND rkind = ?2")?;
        let rows: Vec<(i64, i64, i64, i64, Vec<u8>)> = st
            .query_map(params![to, k], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut out = Vec::new();
        for (from, rkind, rel, got_to, c) in rows {
            check("fwd", &[F::I(from), F::I(rkind), F::I(rel), F::I(got_to)], &c)?;
            if got_to != to || rkind != k {
                return Err(Damaged("fwd").into());
            }
            let rel = self.by_seq(rel)?;
            if rel.kind != BodyKind::Relation {
                return Err(Damaged("fwd").into());
            }
            out.push((rel, self.by_seq(from)?.id));
        }
        out.sort_by_key(|(r, _)| r.pos);
        Ok(out)
    }

    /// Whether some relation of `kind` has `id` as its `from`.
    pub fn has_relation_from(&self, id: &ContributionId, kind: RelationKind) -> Result<bool> {
        let from = self.get(id)?.seq;
        let k = relation_code(kind);
        let mut st = self.conn.prepare_cached(
            "SELECT src_end, rkind, rel, to_end, ck FROM fwd WHERE src_end = ?1 AND rkind = ?2 LIMIT 1",
        )?;
        let row: Option<(i64, i64, i64, i64, Vec<u8>)> = st
            .query_row(params![from, k], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
            .optional()?;
        let Some((got_from, rkind, rel, to, c)) = row else { return Ok(false) };
        check("fwd", &[F::I(got_from), F::I(rkind), F::I(rel), F::I(to)], &c)?;
        if got_from != from || rkind != k {
            return Err(Damaged("fwd").into());
        }
        Ok(true)
    }

    /// `Graph::is_retracted`: some retraction of `id` isn't itself retracted. Decided depth first, each
    /// retraction before what it retracts, remembered as it goes.
    pub fn is_retracted(&self, id: &ContributionId) -> Result<bool> {
        let start = self.get(id)?.seq;
        let mut stack = vec![start];
        while let Some(&top) = stack.last() {
            if self.memo.borrow().retracted.contains_key(&top) {
                stack.pop();
                continue;
            }
            let top_id = self.by_seq(top)?.id;
            let retractions: Vec<i64> = self.refs_to(&top_id, &[RETRACT_CODE])?.iter().map(|(o, _)| o.seq).collect();
            let undecided = retractions.iter().find(|s| !self.memo.borrow().retracted.contains_key(s)).copied();
            if let Some(next) = undecided {
                if stack.contains(&next) {
                    return Err(Damaged("ref").into());
                }
                stack.push(next);
                continue;
            }
            let memo = &mut self.memo.borrow_mut().retracted;
            let retracted = retractions.iter().any(|s| !memo[s]);
            memo.insert(top, retracted);
            stack.pop();
        }
        Ok(self.memo.borrow().retracted[&start])
    }

    /// Whether `log --current` omits `id`: the `hidden` table, [`crate::CurrentView`]'s set.
    pub fn is_hidden(&self, id: &ContributionId) -> Result<bool> {
        let seq = self.get(id)?.seq;
        let mut st = self.conn.prepare_cached("SELECT seq, ck FROM hidden WHERE seq = ?1")?;
        let row: Option<(i64, Vec<u8>)> = st.query_row([seq], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
        let Some((got, c)) = row else { return Ok(false) };
        check("hidden", &[F::I(got)], &c)?;
        if got != seq {
            return Err(Damaged("hidden").into());
        }
        Ok(true)
    }

    /// Whether claim `id` carries `tag`, from the `tag` table.
    pub fn has_tag(&self, id: &ContributionId, tag: &str) -> Result<bool> {
        let seq = self.get(id)?.seq;
        let mut st = self.conn.prepare_cached("SELECT tag, seq, ck FROM tag WHERE tag = ?1 AND seq = ?2")?;
        let row: Option<(String, i64, Vec<u8>)> =
            st.query_row(params![tag, seq], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?;
        let Some((t, got, c)) = row else { return Ok(false) };
        check("tag", &[F::B(t.as_bytes()), F::I(got)], &c)?;
        if t != tag || got != seq {
            return Err(Damaged("tag").into());
        }
        Ok(true)
    }

    /// `Graph::is_ancestor`: whether `a` is a strict causal ancestor of `b`. Walks `b`'s parents, never
    /// below `a`'s position: every contribution on a path from `b` down to `a` comes after `a` in causal
    /// order.
    pub fn is_ancestor(&self, a: &ContributionId, b: &ContributionId) -> Result<bool> {
        let (a, b) = (self.get(a)?, self.get(b)?);
        let mut st = self.conn.prepare_cached("SELECT child, parent, ck FROM parent WHERE child = ?1")?;
        let mut stack = vec![b.seq];
        let mut seen = HashSet::new();
        while let Some(seq) = stack.pop() {
            let rows: Vec<(i64, i64, Vec<u8>)> =
                st.query_map([seq], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
            for (child, parent, c) in rows {
                check("parent", &[F::I(child), F::I(parent)], &c)?;
                if child != seq {
                    return Err(Damaged("parent").into());
                }
                if parent == a.seq {
                    return Ok(true);
                }
                let p = self.by_seq(parent)?;
                if p.pos >= a.pos && seen.insert(parent) {
                    stack.push(parent);
                }
            }
        }
        Ok(false)
    }

    /// `log`'s rows: those `q` admits, in causal order, the last `q.limit` of them, and how many it
    /// admits in all; `None` if more than `max_rows` would be printed, which reading one object per row
    /// makes slower than the full path. The count is SQLite's: rows that aren't printed aren't checked.
    pub fn log(&self, q: &LogQuery, max_rows: usize) -> Result<Option<(Vec<Obj>, usize)>> {
        let mut conds: Vec<String> = Vec::new();
        let mut args: Vec<rusqlite::types::Value> = Vec::new();
        let author = match &q.author {
            Some(a) => match self.agent_number(a)? {
                Some(n) => Some(n),
                None => return Ok(Some((Vec::new(), 0))),
            },
            None => None,
        };
        if let Some(k) = q.kind {
            args.push(super::kind_code(k).into());
            conds.push(format!("o.kind = ?{}", args.len()));
        }
        if let Some(n) = author {
            args.push(n.into());
            conds.push(format!("o.author = ?{}", args.len()));
        }
        if let Some(ms) = q.since_ms {
            args.push(super::ts_key(ms).into());
            conds.push(format!("o.ts_key >= ?{}", args.len()));
        }
        let tag = q.tag.as_ref().map(|t| {
            args.push(t.clone().into());
            format!("?{}", args.len())
        });
        let count = |from: &str, conds: &[String]| -> Result<i64> {
            let filter = if conds.is_empty() { String::new() } else { format!("WHERE {}", conds.join(" AND ")) };
            let sql = format!("SELECT count(*) FROM {from} {filter}");
            Ok(self.conn.query_row(&sql, rusqlite::params_from_iter(args.iter()), |r| r.get(0))?)
        };
        // The count, from the tag's own rows when it is the only filter, and with --current, the rows
        // admitted less those hidden: the hidden set is a fraction of the log, so counting it is cheaper
        // than asking of every row whether it's hidden.
        let mut total;
        let tag_rows;
        match &tag {
            Some(t) if conds.is_empty() => {
                let by_tag = [format!("t.tag = {t}")];
                tag_rows = count("tag t", &by_tag)?;
                total = tag_rows;
                if q.current {
                    total -= count("tag t JOIN hidden h ON h.seq = t.seq", &by_tag)?;
                }
            }
            _ => {
                let mut all = conds.clone();
                let from = match &tag {
                    Some(t) => {
                        all.push(format!("t.tag = {t}"));
                        "tag t JOIN obj o ON o.seq = t.seq"
                    }
                    None => "obj o",
                };
                total = count(from, &all)?;
                tag_rows = total;
                if q.current {
                    total -= if all.is_empty() {
                        count("hidden h", &all)?
                    } else {
                        count(&format!("{from} JOIN hidden h ON h.seq = o.seq"), &all)?
                    };
                }
            }
        }
        let total = usize::try_from(total).map_err(|_| Damaged("obj"))?;
        let shown = q.limit.map_or(total, |n| n.min(total));
        if shown > max_rows {
            return Ok(None);
        }
        // The rows: a tag on few rows drives the query from them; one on many is asked of each row, newest
        // first, until enough are found.
        if q.current {
            conds.push("NOT EXISTS (SELECT 1 FROM hidden h WHERE h.seq = o.seq)".into());
        }
        let from = match &tag {
            Some(t) if tag_rows > 1000 => {
                conds.push(format!("EXISTS (SELECT 1 FROM tag t WHERE t.tag = {t} AND t.seq = o.seq)"));
                "obj o"
            }
            Some(t) => {
                conds.push(format!("t.tag = {t}"));
                "tag t JOIN obj o ON o.seq = t.seq"
            }
            None => "obj o",
        };
        let filter = if conds.is_empty() { String::new() } else { format!("WHERE {}", conds.join(" AND ")) };
        let columns = OBJ_COLUMNS.split(", ").map(|c| format!("o.{c}")).collect::<Vec<_>>().join(", ");
        let sql = format!("SELECT {columns} FROM {from} {filter} ORDER BY o.pos DESC LIMIT {shown}");
        let mut st = self.conn.prepare(&sql)?;
        let raw: Vec<(ObjRow, Vec<u8>)> =
            st.query_map(rusqlite::params_from_iter(args.iter()), obj_row)?.collect::<rusqlite::Result<_>>()?;
        if raw.len() != shown {
            return Err(Damaged("obj").into());
        }
        let mut rows = Vec::with_capacity(raw.len());
        for row in raw {
            let o = self.obj(checked(row)?)?;
            // Each row is checked against the query too.
            let admitted = q.kind.is_none_or(|k| o.kind == k)
                && q.author.is_none_or(|a| o.author == a)
                && q.since_ms.is_none_or(|ms| o.timestamp_ms >= ms)
                && rows.last().is_none_or(|prev: &Obj| prev.pos > o.pos);
            if !admitted {
                return Err(Damaged("obj").into());
            }
            if let Some(t) = &q.tag
                && !self.has_tag(&o.id, t)?
            {
                return Err(Damaged("tag").into());
            }
            if q.current && self.is_hidden(&o.id)? {
                return Err(Damaged("hidden").into());
            }
            rows.push(o);
        }
        rows.reverse();
        Ok(Some((rows, total)))
    }
}

/// Sets the index aside after a read found it damaged, so the next refresh rebuilds it: a row whose
/// checksum doesn't match removes `meta`'s ground, which makes the next refresh rebuild in place; a file
/// SQLite calls corrupt gets the next generation beside it, as a refresh does. Best effort.
pub fn set_aside(dir: &Path, corrupt: bool) {
    let attempt = || -> Result<()> {
        let cache = std::fs::canonicalize(dir.join("cache"))?;
        let Some(generation) = current_generation(&cache) else { return Ok(()) };
        if corrupt {
            let next = cache.join(file_name(super::next_generation(generation)?));
            super::create_in_wal(&next)?;
            return Ok(());
        }
        let path = cache.join(file_name(generation));
        let mut conn = open_db(&path, BUSY, false)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute("DELETE FROM meta WHERE k = 'ground'", [])?;
        tx.commit()?;
        Ok(())
    };
    let _ = attempt();
}
