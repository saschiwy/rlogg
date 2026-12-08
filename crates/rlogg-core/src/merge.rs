//! Chronological k-way merge of several record indexes.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::sync::{Arc, RwLock, Weak};
use std::time::Duration;

use crate::Notifier;
use crate::records::RecordIndex;

/// Pack a member index and record number into one `u64` (16 / 48 bits).
pub fn pack(member: usize, record: u64) -> u64 {
    ((member as u64) << 48) | (record & ((1 << 48) - 1))
}

/// Inverse of [`pack`].
pub fn unpack(v: u64) -> (usize, u64) {
    ((v >> 48) as usize, v & ((1 << 48) - 1))
}

#[derive(Debug, Default)]
struct State {
    rows: Vec<u64>,
    consumed: Vec<u64>,
    member_generations: Vec<u64>,
    last_ts: i64,
    generation: u64,
    ready: bool,
}

/// Interleaves the records of several sources by timestamp.
#[derive(Debug)]
pub struct MergeIndex {
    members: Vec<Arc<RecordIndex>>,
    state: RwLock<State>,
}

impl MergeIndex {
    /// Start merging `members` in the background.
    pub fn new(members: Vec<Arc<RecordIndex>>, notifier: Notifier) -> Arc<Self> {
        let n = members.len();
        let m = Arc::new(MergeIndex {
            members,
            state: RwLock::new(State {
                consumed: vec![0; n],
                member_generations: vec![u64::MAX; n],
                last_ts: i64::MIN,
                ..State::default()
            }),
        });
        let weak = Arc::downgrade(&m);
        std::thread::Builder::new()
            .name("rlogg-merge".into())
            .spawn(move || worker(&weak, &notifier))
            .expect("spawn merge thread");
        m
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, State> {
        self.state
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Number of merged rows.
    pub fn len(&self) -> u64 {
        self.read().rows.len() as u64
    }

    /// `true` if empty.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Changes whenever the order of existing rows changed.
    pub fn generation(&self) -> u64 {
        self.read().generation
    }

    /// `true` once all members were indexed and merged at least once.
    pub fn is_ready(&self) -> bool {
        self.read().ready
    }

    /// Packed row `i` (see [`unpack`]).
    pub fn row(&self, i: u64) -> Option<u64> {
        self.read().rows.get(i as usize).copied()
    }

    /// Packed rows `first..first+count`.
    pub fn rows(&self, first: u64, count: u64) -> Vec<u64> {
        let s = self.read();
        let a = (first as usize).min(s.rows.len());
        let b = (first.saturating_add(count) as usize).min(s.rows.len());
        s.rows[a..b].to_vec()
    }

    /// Call `f` with all rows from `from` on.
    pub fn with_rows<R>(&self, from: u64, f: impl FnOnce(&[u64]) -> R) -> R {
        let s = self.read();
        let a = (from as usize).min(s.rows.len());
        f(&s.rows[a..])
    }
}

/// Merge sorted runs of `(ts, member, record)`; ties keep member order.
fn kway(runs: &[(usize, u64, Vec<i64>)]) -> (Vec<u64>, i64) {
    let total: usize = runs.iter().map(|r| r.2.len()).sum();
    let mut out = Vec::with_capacity(total);
    let mut heap = BinaryHeap::new();
    for (k, (_, _, ts)) in runs.iter().enumerate() {
        if let Some(&t) = ts.first() {
            heap.push(Reverse((t, k, 0usize)));
        }
    }
    let mut last = i64::MIN;
    while let Some(Reverse((t, k, i))) = heap.pop() {
        let (member, first, ts) = &runs[k];
        out.push(pack(*member, first + i as u64));
        last = t;
        if let Some(&next) = ts.get(i + 1) {
            heap.push(Reverse((next, k, i + 1)));
        }
    }
    (out, last)
}

fn worker(weak: &Weak<MergeIndex>, notifier: &Notifier) {
    loop {
        let busy = {
            let Some(m) = weak.upgrade() else { return };
            step(&m, notifier)
        };
        if !busy {
            std::thread::sleep(Duration::from_millis(150));
        }
    }
}

fn step(m: &MergeIndex, notifier: &Notifier) -> bool {
    // Wait until every member finished its initial pass to avoid repeated rebuilds.
    if !m.members.iter().all(|r| r.is_caught_up()) {
        return false;
    }
    let generations: Vec<u64> = m.members.iter().map(|r| r.generation()).collect();
    let (rebuild, consumed, last_ts) = {
        let s = m.read();
        (
            s.member_generations != generations,
            s.consumed.clone(),
            s.last_ts,
        )
    };
    let counts: Vec<u64> = m.members.iter().map(|r| r.len()).collect();
    if !rebuild && counts.iter().zip(&consumed).all(|(c, d)| c <= d) {
        return false;
    }
    let from: Vec<u64> = if rebuild {
        vec![0; m.members.len()]
    } else {
        consumed
    };
    let runs: Vec<(usize, u64, Vec<i64>)> = m
        .members
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let mut ts = r.timestamps_from(from[i]);
            ts.truncate(counts[i].saturating_sub(from[i]) as usize);
            (i, from[i], ts)
        })
        .collect();
    let min_new = runs.iter().filter_map(|r| r.2.first()).min().copied();
    if !rebuild && min_new.is_some_and(|t| t < last_ts) {
        // Out-of-order append: rebuild everything.
        m.state
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .member_generations
            .clear();
        return true;
    }
    let (rows, new_last) = kway(&runs);
    let mut s = m
        .state
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if rebuild {
        s.rows = rows;
        s.generation += 1;
        s.last_ts = new_last;
    } else {
        s.rows.extend_from_slice(&rows);
        if !rows.is_empty() {
            s.last_ts = new_last;
        }
    }
    s.consumed = runs.iter().map(|r| r.1 + r.2.len() as u64).collect();
    s.member_generations = generations;
    s.ready = true;
    drop(s);
    notifier();
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::compiled_builtins;
    use crate::source::{Source, SourceOptions};
    use std::io::Write;
    use std::time::Instant;

    fn wait(cond: impl Fn() -> bool) {
        let start = Instant::now();
        while !cond() {
            assert!(start.elapsed() < Duration::from_secs(10), "timeout");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn pack_roundtrip() {
        assert_eq!(unpack(pack(3, 123_456)), (3, 123_456));
    }

    #[test]
    fn kway_merge_is_stable() {
        let (rows, last) = kway(&[(0, 0, vec![1, 3, 3]), (1, 10, vec![2, 3])]);
        let un: Vec<_> = rows.into_iter().map(unpack).collect();
        assert_eq!(un, vec![(0, 0), (1, 10), (0, 1), (0, 2), (1, 11)]);
        assert_eq!(last, 3);
    }

    #[test]
    fn merges_files_and_tails() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.log");
        let b = dir.path().join("b.log");
        std::fs::write(
            &a,
            "2026-01-01 00:00:01 INFO a1\n2026-01-01 00:00:03 INFO a2\n",
        )
        .unwrap();
        std::fs::write(
            &b,
            "2026-01-01 00:00:02 INFO b1\n2026-01-01 00:00:04 INFO b2\n",
        )
        .unwrap();
        let profile = compiled_builtins()
            .into_iter()
            .find(|p| p.name() == "Timestamp Level Message")
            .unwrap();
        let opts = SourceOptions {
            poll_interval: Duration::from_millis(10),
            encoding: None,
        };
        let n: Notifier = Arc::new(|| {});
        let ra = RecordIndex::new(
            Source::open(&a, opts.clone(), n.clone()),
            profile.clone(),
            n.clone(),
        );
        let rb = RecordIndex::new(Source::open(&b, opts, n.clone()), profile, n.clone());
        let m = MergeIndex::new(vec![ra, rb], n);
        wait(|| m.len() == 4);
        let order: Vec<_> = m.rows(0, 10).into_iter().map(unpack).collect();
        assert_eq!(order, vec![(0, 0), (1, 0), (0, 1), (1, 1)]);
        let g = m.generation();

        // in-order append
        let mut fa = std::fs::OpenOptions::new().append(true).open(&a).unwrap();
        writeln!(fa, "2026-01-01 00:00:05 INFO a3").unwrap();
        wait(|| m.len() == 5);
        assert_eq!(m.generation(), g);
        assert_eq!(unpack(m.row(4).unwrap()), (0, 2));

        // out-of-order append triggers a rebuild
        let mut fb = std::fs::OpenOptions::new().append(true).open(&b).unwrap();
        writeln!(fb, "2026-01-01 00:00:04 INFO b3").unwrap();
        wait(|| m.len() == 6 && m.generation() != g);
        let order: Vec<_> = m.rows(0, 10).into_iter().map(unpack).collect();
        assert_eq!(order, vec![(0, 0), (1, 0), (0, 1), (1, 1), (1, 2), (0, 2)]);
    }
}
