//! Background computation of the visible rows of a view: filtering, search hits and sorting.
//!
//! Every member's records are evaluated once (sequential reads), the per-record results are
//! kept, and the dataset order is then walked to build the row list. Appends (tail) only
//! evaluate the new records. Sorting re-sorts at most once per second while tailing.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use regex::Regex;

use crate::Notifier;
use crate::dataset::{ColumnKind, Dataset, FetchLimits, RowRef};
use crate::filter::{CompiledFilter, SortKey};
use crate::highlight::{Highlighter, RecordText};
use crate::merge::{pack, unpack};
use crate::records::NO_TS;

const BATCH: u64 = 64 * 1024;
const PASS: u8 = 1;
const HIT: u8 = 2;

/// Sort order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SortSpec {
    /// Dataset column index.
    pub column: usize,
    /// Descending order.
    pub descending: bool,
}

/// What rows a view wants.
#[derive(Debug, Clone, Default)]
pub struct Query {
    /// Filter rules of the active rule sets.
    pub highlighter: Arc<Highlighter>,
    /// Column filters (all must pass).
    pub filters: Vec<CompiledFilter>,
    /// Search regex.
    pub search: Option<Regex>,
    /// Show only search hits.
    pub search_filters: bool,
    /// Sort order (`None` = dataset order).
    pub sort: Option<SortSpec>,
}

impl Query {
    fn filters(&self) -> bool {
        self.highlighter.has_filters()
            || !self.filters.is_empty()
            || (self.search_filters && self.search.is_some())
    }

    /// `true` if the query shows all rows in dataset order without search.
    pub fn is_trivial(&self) -> bool {
        !self.filters() && self.search.is_none() && self.sort.is_none()
    }

    fn evaluate(&self, rec: RecordText<'_>) -> u8 {
        let hit = self.search.as_ref().is_some_and(|re| re.is_match(rec.raw));
        let pass = (!self.search_filters || self.search.is_none() || hit)
            && self.filters.iter().all(|f| f.passes(rec))
            && self.highlighter.is_visible(rec);
        (u8::from(pass) * PASS) | (u8::from(hit) * HIT)
    }
}

/// Result of a query.
#[derive(Debug, Clone, Default)]
pub struct RowsResult {
    /// Id of the query this result belongs to.
    pub query_id: u64,
    /// Dataset generation it was computed for.
    pub dataset_generation: u64,
    /// Packed rows ([`crate::merge::pack`]); `None` = all dataset rows in order.
    pub rows: Option<Arc<Vec<u64>>>,
    /// View positions of search hits (ascending).
    pub hits: Arc<Vec<u64>>,
    /// Records evaluated / total.
    pub progress: f32,
    /// `true` when the result covers all records known at computation time.
    pub complete: bool,
}

impl RowsResult {
    /// Number of rows given the dataset length (for identity results).
    pub fn len(&self, dataset: &Dataset) -> u64 {
        self.rows
            .as_ref()
            .map_or_else(|| dataset.len(), |r| r.len() as u64)
    }

    /// `true` if there are no rows.
    pub fn is_empty(&self, dataset: &Dataset) -> bool {
        self.len(dataset) == 0
    }

    /// Row references for view positions `first..first+count`.
    pub fn row_refs(&self, dataset: &Dataset, first: u64, count: u64) -> Vec<RowRef> {
        match &self.rows {
            None => dataset.rows(first, count),
            Some(rows) => {
                let a = (first as usize).min(rows.len());
                let b = (first.saturating_add(count) as usize).min(rows.len());
                rows[a..b]
                    .iter()
                    .map(|&v| {
                        let (member, record) = unpack(v);
                        RowRef { member, record }
                    })
                    .collect()
            }
        }
    }

    /// View position of a row, if visible (linear search for filtered or merged views).
    pub fn position_of(&self, dataset: &Dataset, row: RowRef) -> Option<u64> {
        self.positions_of(dataset, &[row])[0]
    }

    /// View positions of several rows in one pass over the rows.
    pub fn positions_of(&self, dataset: &Dataset, wanted: &[RowRef]) -> Vec<Option<u64>> {
        let mut out = vec![None; wanted.len()];
        if wanted.is_empty() {
            return out;
        }
        if self.rows.is_none() && !dataset.is_merged() {
            let len = dataset.len();
            for (o, r) in out.iter_mut().zip(wanted) {
                *o = (r.record < len).then_some(r.record);
            }
            return out;
        }
        let index: std::collections::HashMap<u64, usize> = wanted
            .iter()
            .enumerate()
            .map(|(i, r)| (pack(r.member, r.record), i))
            .collect();
        let mut found = 0;
        let mut visit = |pos: u64, packed: u64| {
            if let Some(&i) = index.get(&packed)
                && out[i].is_none()
            {
                out[i] = Some(pos);
                found += 1;
            }
        };
        match &self.rows {
            Some(rows) => {
                for (pos, &v) in rows.iter().enumerate() {
                    visit(pos as u64, v);
                }
            }
            None => {
                let mut pos = 0u64;
                dataset.for_each_row_from(0, |r| {
                    visit(pos, pack(r.member, r.record));
                    pos += 1;
                });
            }
        }
        out
    }
}

struct Shared {
    dataset: Arc<Dataset>,
    request: Mutex<(u64, Arc<Query>)>,
    request_id: AtomicU64,
    result: Mutex<Arc<RowsResult>>,
    wake: Condvar,
    wake_lock: Mutex<bool>,
    stop: AtomicBool,
    notifier: Notifier,
}

/// Computes rows for a view in a background thread.
pub struct RowsWorker {
    shared: Arc<Shared>,
}

impl std::fmt::Debug for RowsWorker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RowsWorker").finish_non_exhaustive()
    }
}

impl RowsWorker {
    /// Start a worker for `dataset`.
    pub fn new(dataset: Arc<Dataset>, notifier: Notifier) -> Self {
        let shared = Arc::new(Shared {
            dataset,
            request: Mutex::new((0, Arc::new(Query::default()))),
            request_id: AtomicU64::new(0),
            result: Mutex::new(Arc::new(RowsResult {
                complete: true,
                ..RowsResult::default()
            })),
            wake: Condvar::new(),
            wake_lock: Mutex::new(false),
            stop: AtomicBool::new(false),
            notifier,
        });
        let s = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("rlogg-rows".into())
            .spawn(move || worker(&s))
            .expect("spawn rows thread");
        Self { shared }
    }

    /// Replace the query. `id` must change whenever the query changes.
    pub fn set_query(&self, id: u64, query: Arc<Query>) {
        *self.shared.request.lock().expect("lock") = (id, query);
        self.shared.request_id.store(id, Ordering::Release);
        *self.shared.wake_lock.lock().expect("lock") = true;
        self.shared.wake.notify_one();
    }

    /// Latest result.
    pub fn result(&self) -> Arc<RowsResult> {
        Arc::clone(&self.shared.result.lock().expect("lock"))
    }
}

impl Drop for RowsWorker {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        self.shared.wake.notify_one();
    }
}

#[derive(Default)]
struct Eval {
    query_id: u64,
    member_generations: Vec<u64>,
    dataset_generation: u64,
    flags: Vec<Vec<u8>>,
    keys: Vec<Vec<SortKey>>,
    base_done: u64,
    rows: Vec<u64>,
    last_publish_len: Option<(u64, usize)>,
    last_sort: Option<Instant>,
}

fn sleep(shared: &Shared, d: Duration) {
    let guard = shared.wake_lock.lock().expect("lock");
    let (mut g, _) = shared
        .wake
        .wait_timeout_while(guard, d, |woken| {
            !*woken && !shared.stop.load(Ordering::Acquire)
        })
        .expect("lock");
    *g = false;
}

fn publish(shared: &Shared, r: RowsResult) {
    *shared.result.lock().expect("lock") = Arc::new(r);
    (shared.notifier)();
}

fn worker(shared: &Shared) {
    let ds = &shared.dataset;
    let mut ev = Eval::default();
    let mut trivial_published: Option<u64> = None;
    loop {
        if shared.stop.load(Ordering::Acquire) {
            return;
        }
        let (qid, query) = shared.request.lock().expect("lock").clone();
        if query.is_trivial() {
            let generation = ds.generation();
            if trivial_published != Some(qid) || ev.dataset_generation != generation {
                trivial_published = Some(qid);
                ev = Eval {
                    dataset_generation: generation,
                    ..Eval::default()
                };
                publish(
                    shared,
                    RowsResult {
                        query_id: qid,
                        dataset_generation: generation,
                        rows: None,
                        hits: Arc::new(Vec::new()),
                        progress: 1.0,
                        complete: true,
                    },
                );
            }
            sleep(shared, Duration::from_millis(250));
            continue;
        }
        trivial_published = None;
        let worked = run_query(shared, &mut ev, qid, &query);
        if !worked {
            sleep(shared, Duration::from_millis(200));
        }
    }
}

/// Returns `true` if something was done (and the loop should continue right away).
fn run_query(shared: &Shared, ev: &mut Eval, qid: u64, query: &Query) -> bool {
    let ds = &shared.dataset;
    let members = ds.members();
    let generations: Vec<u64> = members.iter().map(|m| m.records.generation()).collect();
    let ds_generation = ds.generation();
    if ev.query_id != qid || ev.flags.len() != members.len() {
        *ev = Eval {
            query_id: qid,
            flags: vec![Vec::new(); members.len()],
            keys: vec![Vec::new(); members.len()],
            member_generations: generations.clone(),
            ..Eval::default()
        };
    }
    for (i, g) in generations.iter().enumerate() {
        if ev.member_generations[i] != *g {
            ev.flags[i].clear();
            ev.keys[i].clear();
            ev.member_generations[i] = *g;
        }
    }
    if ev.dataset_generation != ds_generation {
        ev.dataset_generation = ds_generation;
        ev.base_done = 0;
        ev.rows.clear();
        ev.last_publish_len = None;
    }

    let cancelled =
        || shared.stop.load(Ordering::Acquire) || shared.request_id.load(Ordering::Acquire) != qid;

    // Evaluate new records round-robin over members.
    let mut evaluated_any = false;
    loop {
        let mut progressed = false;
        for (m, member) in members.iter().enumerate() {
            let total = member.records.len();
            let done = ev.flags[m].len() as u64;
            if done >= total {
                continue;
            }
            let count = (total - done).min(BATCH);
            let source_gen = member.source().generation();
            let Some(recs) =
                ds.fetch_member_range(m, done, count, FetchLimits::SCAN, Some(source_gen))
            else {
                return true; // source changed; start over
            };
            if recs.is_empty() {
                continue;
            }
            let ts_col = member.records.profile().timestamp_column().and_then(|c| {
                let name = &member.records.profile().columns()[c];
                ds.column_names().iter().position(|n| n == name)
            });
            let sort = query.sort;
            let results = crate::par_map(&recs, |rec| {
                let text = RecordText {
                    cells: &rec.cells,
                    raw: &rec.raw,
                };
                let flags = query.evaluate(text);
                let key = sort.map(|sort| {
                    if Some(sort.column) == ts_col {
                        let ts = member.records.timestamp(rec.row.record);
                        if ts == NO_TS {
                            SortKey::Empty
                        } else {
                            SortKey::Num(ts as f64)
                        }
                    } else {
                        match ds.columns()[sort.column].kind {
                            ColumnKind::Line => SortKey::Num(rec.first_line as f64),
                            _ => SortKey::from_cell(&rec.cells[sort.column]),
                        }
                    }
                });
                (flags, key)
            });
            for (flags, key) in results {
                ev.flags[m].push(flags);
                if let Some(k) = key {
                    ev.keys[m].push(k);
                }
            }
            progressed = true;
            evaluated_any = true;
            if cancelled() {
                return true;
            }
        }
        if !progressed {
            break;
        }
        if query.sort.is_none() {
            // publish partial results while evaluating large files
            walk(ds, ev);
            maybe_publish(shared, ev, qid, query, false);
        }
    }

    let total: u64 = members.iter().map(|m| m.records.len()).sum();
    let evaluated: u64 = ev.flags.iter().map(|f| f.len() as u64).sum();
    let complete = evaluated >= total;

    if query.sort.is_some() {
        let throttled = ev
            .last_sort
            .is_some_and(|t| t.elapsed() < Duration::from_secs(1));
        let grown = ds.len() > ev.base_done;
        if (grown || ev.last_publish_len.is_none()) && complete && !throttled {
            ev.base_done = 0;
            ev.rows.clear();
            walk(ds, ev);
            sort_rows(ev, query);
            ev.last_sort = Some(Instant::now());
            ev.last_publish_len = None;
            maybe_publish(shared, ev, qid, query, true);
            return true;
        }
        return evaluated_any || (grown && !throttled);
    }
    let before = ev.base_done;
    walk(ds, ev);
    maybe_publish(shared, ev, qid, query, complete);
    evaluated_any || ev.base_done != before
}

/// Append rows from `ev.base_done` until the first record that is not evaluated yet.
fn walk(ds: &Dataset, ev: &mut Eval) {
    let mut stopped = false;
    let mut advanced = 0u64;
    let flags = &ev.flags;
    let rows = &mut ev.rows;
    ds.for_each_row_from(ev.base_done, |r| {
        if stopped {
            return;
        }
        match flags.get(r.member).and_then(|f| f.get(r.record as usize)) {
            Some(f) => {
                if f & PASS != 0 {
                    rows.push(pack(r.member, r.record));
                }
                advanced += 1;
            }
            None => stopped = true,
        }
    });
    ev.base_done += advanced;
}

fn sort_rows(ev: &mut Eval, query: &Query) {
    let Some(sort) = query.sort else { return };
    let keys = &ev.keys;
    let key = |v: u64| {
        let (m, r) = unpack(v);
        keys.get(m).and_then(|k| k.get(r as usize))
    };
    ev.rows.sort_by(|a, b| {
        let o = match (key(*a), key(*b)) {
            (Some(x), Some(y)) => x.compare(y),
            _ => std::cmp::Ordering::Equal,
        };
        if sort.descending { o.reverse() } else { o }
    });
}

fn maybe_publish(shared: &Shared, ev: &mut Eval, qid: u64, query: &Query, complete: bool) {
    let evaluated: usize = ev.flags.iter().map(Vec::len).sum();
    let state = (ev.base_done, ev.rows.len());
    if ev.last_publish_len == Some(state) && !complete {
        return;
    }
    if ev.last_publish_len == Some(state) && complete {
        // nothing new; still publish once to mark completion
        let cur = shared.result.lock().expect("lock").clone();
        if cur.complete && cur.query_id == qid && cur.dataset_generation == ev.dataset_generation {
            return;
        }
    }
    ev.last_publish_len = Some(state);
    let hits: Vec<u64> = if query.search.is_some() {
        ev.rows
            .iter()
            .enumerate()
            .filter(|(_, v)| {
                let (m, r) = unpack(**v);
                ev.flags[m].get(r as usize).is_some_and(|f| f & HIT != 0)
            })
            .map(|(i, _)| i as u64)
            .collect()
    } else {
        Vec::new()
    };
    let total: u64 = shared
        .dataset
        .members()
        .iter()
        .map(|m| m.records.len())
        .sum();
    let progress = if total == 0 {
        1.0
    } else {
        (evaluated as f64 / total as f64).min(1.0) as f32
    };
    publish(
        shared,
        RowsResult {
            query_id: qid,
            dataset_generation: ev.dataset_generation,
            rows: Some(Arc::new(ev.rows.clone())),
            hits: Arc::new(hits),
            progress,
            complete,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filter::{ColumnFilter, FilterOp, SearchSpec};
    use crate::profile::compiled_builtins;
    use crate::records::RecordIndex;
    use crate::source::{Source, SourceOptions};
    use std::io::Write;

    fn wait(cond: impl Fn() -> bool) {
        let start = Instant::now();
        while !cond() {
            assert!(start.elapsed() < Duration::from_secs(10), "timeout");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn dataset(path: &std::path::Path) -> Arc<Dataset> {
        let n: Notifier = Arc::new(|| {});
        let p = compiled_builtins()
            .into_iter()
            .find(|p| p.name() == "Timestamp Level Message")
            .unwrap();
        let s = Source::open(
            path,
            SourceOptions {
                poll_interval: Duration::from_millis(10),
                encoding: None,
            },
            n.clone(),
        );
        Arc::new(Dataset::single(RecordIndex::new(s, p, n)))
    }

    fn messages(ds: &Dataset, r: &RowsResult) -> Vec<String> {
        let refs = r.row_refs(ds, 0, 100);
        ds.fetch(&refs)
            .into_iter()
            .map(|r| r.cells[3].clone())
            .collect()
    }

    #[test]
    fn filters_sorts_and_searches() {
        let mut f = tempfile::NamedTempFile::new().unwrap();
        write!(
            f,
            "2026-01-01 00:00:03 INFO c\n\
             2026-01-01 00:00:01 ERROR a\n\
             2026-01-01 00:00:02 WARN b\n\
             2026-01-01 00:00:04 DEBUG d\n"
        )
        .unwrap();
        f.flush().unwrap();
        let ds = dataset(f.path());
        wait(|| ds.is_ready() && ds.len() == 4);
        let w = RowsWorker::new(Arc::clone(&ds), Arc::new(|| {}));
        let cols = ds.column_names().to_vec();

        // level >= WARN
        let q = Query {
            filters: vec![
                CompiledFilter::new(
                    &ColumnFilter {
                        column: "level".into(),
                        op: FilterOp::AtLeast,
                        value: "WARN".into(),
                        enabled: true,
                        ..ColumnFilter::default()
                    },
                    &cols,
                )
                .unwrap(),
            ],
            ..Query::default()
        };
        w.set_query(1, Arc::new(q));
        wait(|| w.result().query_id == 1 && w.result().complete);
        assert_eq!(messages(&ds, &w.result()), vec!["a", "b"]);
        // "a" is record 1, "b" record 2, "c" (record 0) is filtered out
        let r = |record| RowRef { member: 0, record };
        assert_eq!(
            w.result().positions_of(&ds, &[r(2), r(0), r(1)]),
            vec![Some(1), None, Some(0)]
        );

        // sort by time descending + search
        let q = Query {
            sort: Some(SortSpec {
                column: 1,
                descending: true,
            }),
            search: SearchSpec {
                text: "warn B".into(),
                ..SearchSpec::default()
            }
            .compile()
            .unwrap(),
            ..Query::default()
        };
        w.set_query(2, Arc::new(q));
        wait(|| w.result().query_id == 2 && w.result().complete);
        let r = w.result();
        assert_eq!(messages(&ds, &r), vec!["d", "c", "b", "a"]);
        assert_eq!(*r.hits, vec![2]);

        // trivial query: identity
        w.set_query(3, Arc::new(Query::default()));
        wait(|| w.result().query_id == 3);
        assert!(w.result().rows.is_none());
    }

    #[test]
    fn filter_updates_on_append() {
        let mut f = tempfile::NamedTempFile::new().unwrap();
        writeln!(f, "2026-01-01 00:00:01 ERROR one").unwrap();
        writeln!(f, "2026-01-01 00:00:02 INFO two").unwrap();
        f.flush().unwrap();
        let ds = dataset(f.path());
        wait(|| ds.is_ready() && ds.len() == 2);
        let w = RowsWorker::new(Arc::clone(&ds), Arc::new(|| {}));
        let q = Query {
            search: SearchSpec {
                text: "error".into(),
                ..SearchSpec::default()
            }
            .compile()
            .unwrap(),
            search_filters: true,
            ..Query::default()
        };
        w.set_query(1, Arc::new(q));
        wait(|| w.result().query_id == 1 && w.result().complete);
        assert_eq!(messages(&ds, &w.result()), vec!["one"]);
        writeln!(f, "2026-01-01 00:00:03 ERROR three").unwrap();
        f.flush().unwrap();
        wait(|| w.result().rows.as_ref().is_some_and(|r| r.len() == 2));
        assert_eq!(messages(&ds, &w.result()), vec!["one", "three"]);
    }
}
