//! Record index: groups lines into records (multi-line entries) and extracts timestamps.
//!
//! For profiles without multi-line grouping and without timestamps every line is a record and
//! no index is built ("identity" mode). Otherwise a background thread parses every complete
//! line once and stores record start lines and timestamps.

use std::ops::Range;
use std::sync::{Arc, RwLock, Weak};
use std::time::{Duration, Instant};

use crate::Notifier;
use crate::profile::Profile;
use crate::source::{SCAN_LINE_LIMIT, Source};

/// Timestamp value for "no timestamp".
pub const NO_TS: i64 = i64::MIN;

const BATCH_LINES: usize = 256 * 1024;

#[derive(Debug, Default)]
struct State {
    /// Generation of the source this state was built from.
    source_generation: u64,
    /// Own generation; changes whenever records were reset.
    generation: u64,
    /// Start line of each record; `None` when every line is a record.
    starts: Option<Vec<u64>>,
    /// Timestamp per record (inherited from the previous record when missing).
    ts: Vec<i64>,
    /// Number of lines processed.
    lines_done: u64,
    /// Whether processing caught up with the source at least once.
    caught_up: bool,
}

/// Records of one source under one profile.
#[derive(Debug)]
pub struct RecordIndex {
    source: Arc<Source>,
    profile: Arc<Profile>,
    /// `None` in identity mode.
    state: Option<RwLock<State>>,
}

impl RecordIndex {
    /// Create the index and start the background thread if needed.
    pub fn new(source: Arc<Source>, profile: Arc<Profile>, notifier: Notifier) -> Arc<Self> {
        let needs_index = profile.needs_record_index();
        let idx = Arc::new(RecordIndex {
            source,
            profile,
            state: needs_index.then(|| {
                RwLock::new(State {
                    starts: None,
                    ..State::default()
                })
            }),
        });
        if needs_index {
            let weak = Arc::downgrade(&idx);
            std::thread::Builder::new()
                .name("rlogg-records".into())
                .spawn(move || worker(&weak, &notifier))
                .expect("spawn record thread");
        }
        idx
    }

    /// The source.
    pub fn source(&self) -> &Arc<Source> {
        &self.source
    }

    /// The profile.
    pub fn profile(&self) -> &Arc<Profile> {
        &self.profile
    }

    fn read(&self) -> Option<std::sync::RwLockReadGuard<'_, State>> {
        self.state
            .as_ref()
            .map(|s| s.read().unwrap_or_else(std::sync::PoisonError::into_inner))
    }

    /// Number of records.
    pub fn len(&self) -> u64 {
        match self.read() {
            None => self.source.line_count(),
            Some(s) => match &s.starts {
                Some(st) => st.len() as u64,
                None => s.lines_done,
            },
        }
    }

    /// `true` if there are no records.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Generation that changes whenever existing records may have changed.
    pub fn generation(&self) -> u64 {
        match self.read() {
            None => self.source.generation(),
            Some(s) => s.generation,
        }
    }

    /// `true` once the initial pass has finished.
    pub fn is_caught_up(&self) -> bool {
        match self.read() {
            None => self.source.info().initial_done,
            Some(s) => s.caught_up && s.source_generation == self.source.generation(),
        }
    }

    /// Progress of building the index (0.0..=1.0), including source indexing.
    pub fn progress(&self) -> f32 {
        let info = self.source.info();
        match self.read() {
            None => info.progress(),
            Some(s) => {
                if info.complete_lines == 0 {
                    info.progress()
                } else {
                    let p = s.lines_done as f32 / info.complete_lines as f32;
                    f32::midpoint(info.progress(), p.min(1.0))
                }
            }
        }
    }

    /// Line range of record `r` (end exclusive).
    pub fn record_lines(&self, r: u64) -> Range<u64> {
        match self.read() {
            None => r..r + 1,
            Some(s) => match &s.starts {
                None => r..r + 1,
                Some(st) => {
                    let start = st.get(r as usize).copied().unwrap_or(s.lines_done);
                    let end = st.get(r as usize + 1).copied().unwrap_or(s.lines_done);
                    start..end.max(start + 1)
                }
            },
        }
    }

    /// Line ranges of records `first..first+count` (clamped).
    pub fn records_lines(&self, first: u64, count: u64) -> Vec<Range<u64>> {
        let len = self.len();
        let last = (first + count).min(len);
        match self.read() {
            Some(s) if s.starts.is_some() => {
                let st = s.starts.as_ref().expect("checked");
                (first..last)
                    .map(|r| {
                        let start = st[r as usize];
                        let end = st.get(r as usize + 1).copied().unwrap_or(s.lines_done);
                        start..end.max(start + 1)
                    })
                    .collect()
            }
            _ => (first..last).map(|r| r..r + 1).collect(),
        }
    }

    /// Record containing line `line` (0-based), clamped to the last record.
    pub fn record_of_line(&self, line: u64) -> u64 {
        match self.read() {
            Some(s) if s.starts.is_some() => {
                let st = s.starts.as_ref().expect("checked");
                match st.binary_search(&line) {
                    Ok(i) => i as u64,
                    Err(0) => 0,
                    Err(i) => i as u64 - 1,
                }
            }
            _ => line,
        }
    }

    /// Timestamp of record `r`, or [`NO_TS`].
    pub fn timestamp(&self, r: u64) -> i64 {
        self.read()
            .and_then(|s| s.ts.get(r as usize).copied())
            .unwrap_or(NO_TS)
    }

    /// Copy timestamps of records `from..` (or [`NO_TS`] for identity mode).
    pub fn timestamps_from(&self, from: u64) -> Vec<i64> {
        match self.read() {
            None => {
                let len = self.source.line_count();
                vec![NO_TS; len.saturating_sub(from) as usize]
            }
            Some(s) => {
                s.ts.get(from as usize..)
                    .map(<[i64]>::to_vec)
                    .unwrap_or_default()
            }
        }
    }

    /// Whether records carry timestamps.
    pub fn has_timestamps(&self) -> bool {
        self.profile.timestamp_column().is_some()
    }
}

fn worker(weak: &Weak<RecordIndex>, notifier: &Notifier) {
    let mut last_notify = Instant::now();
    loop {
        let busy = {
            let Some(idx) = weak.upgrade() else { return };
            step(&idx, notifier, &mut last_notify)
        };
        if !busy {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

fn step(idx: &RecordIndex, notifier: &Notifier, last_notify: &mut Instant) -> bool {
    let lock = idx.state.as_ref().expect("worker only runs with state");
    let info = idx.source.info();
    let (generation_ok, lines_done) = {
        let s = lock
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        (s.source_generation == info.generation, s.lines_done)
    };
    if !generation_ok {
        let mut s = lock
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let generation = s.generation + 1;
        *s = State {
            source_generation: info.generation,
            generation,
            starts: idx.profile.is_multiline().then(Vec::new),
            ..State::default()
        };
        drop(s);
        notifier();
        return true;
    }
    if lines_done >= info.complete_lines {
        let mut s = lock
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !s.caught_up && info.initial_done {
            s.caught_up = true;
            drop(s);
            notifier();
        }
        return false;
    }
    let count = ((info.complete_lines - lines_done) as usize).min(BATCH_LINES);
    let Some(lines) =
        idx.source
            .read_lines_limited(lines_done, count, SCAN_LINE_LIMIT, Some(info.generation))
    else {
        return true; // generation changed; reset next step
    };
    let multiline = idx.profile.is_multiline();
    let mut new_starts = Vec::new();
    let mut new_ts = Vec::new();
    {
        let s = lock
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut last_ts = s.ts.last().copied().unwrap_or(NO_TS);
        let have_record = s.starts.as_ref().is_none_or(|st| !st.is_empty());
        let mut have_record = have_record;
        let scans = crate::par_map(&lines, |line| idx.profile.scan(line));
        for (i, scan) in scans.into_iter().enumerate() {
            let line_no = lines_done + i as u64;
            match scan {
                Some(ts) => {
                    if let Some(t) = ts {
                        last_ts = t;
                    }
                    new_starts.push(line_no);
                    new_ts.push(last_ts);
                    have_record = true;
                }
                None if multiline && have_record => {} // continuation line
                None => {
                    new_starts.push(line_no);
                    new_ts.push(last_ts);
                    have_record = true;
                }
            }
        }
    }
    let caught_up = lines_done + count as u64 >= info.complete_lines;
    {
        let mut s = lock
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if s.source_generation != info.generation || s.lines_done != lines_done {
            return true;
        }
        if let Some(st) = s.starts.as_mut() {
            st.extend_from_slice(&new_starts);
        }
        s.ts.extend_from_slice(&new_ts);
        s.lines_done = lines_done + count as u64;
        if caught_up && info.initial_done {
            s.caught_up = true;
        }
    }
    if caught_up || last_notify.elapsed() > Duration::from_millis(100) {
        *last_notify = Instant::now();
        notifier();
    }
    !caught_up
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::compiled_builtins;
    use crate::source::SourceOptions;
    use std::io::Write;

    fn wait(cond: impl Fn() -> bool) {
        let start = Instant::now();
        while !cond() {
            assert!(start.elapsed() < Duration::from_secs(10), "timeout");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn profile(name: &str) -> Arc<Profile> {
        compiled_builtins()
            .into_iter()
            .find(|p| p.name() == name)
            .unwrap()
    }

    fn open(path: &std::path::Path) -> Arc<Source> {
        Source::open(
            path,
            SourceOptions {
                poll_interval: Duration::from_millis(10),
                encoding: None,
            },
            Arc::new(|| {}),
        )
    }

    #[test]
    fn groups_multiline_records() {
        let mut f = tempfile::NamedTempFile::new().unwrap();
        write!(
            f,
            "junk before\n\
             2026-12-08 10:00:00 INFO start\n\
             2026-12-08 10:00:01 ERROR boom\n\
             \tat a.b(C.java:1)\n\
             \tat d.e(F.java:2)\n\
             2026-12-08 10:00:02 INFO done\n"
        )
        .unwrap();
        f.flush().unwrap();
        let src = open(f.path());
        let idx = RecordIndex::new(src, profile("Timestamp Level Message"), Arc::new(|| {}));
        wait(|| idx.is_caught_up());
        assert_eq!(idx.len(), 4);
        assert_eq!(idx.record_lines(0), 0..1);
        assert_eq!(idx.record_lines(2), 2..5);
        assert_eq!(idx.records_lines(1, 10), vec![1..2, 2..5, 5..6]);
        assert_eq!(idx.record_of_line(3), 2);
        assert_eq!(idx.record_of_line(5), 3);
        assert_eq!(idx.timestamp(0), NO_TS);
        assert!(idx.timestamp(3) > idx.timestamp(2));

        // appending a continuation line extends the last record
        write!(f, "  continued\n2026-12-08 10:00:03 WARN late\n").unwrap();
        f.flush().unwrap();
        wait(|| idx.len() == 5);
        assert_eq!(idx.record_lines(3), 5..7);
    }

    #[test]
    fn identity_mode_for_plain_profile() {
        let f = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(f.path(), "a\nb\nc").unwrap();
        let src = open(f.path());
        let idx = RecordIndex::new(src, profile(crate::profile::PLAIN_PROFILE), Arc::new(|| {}));
        wait(|| idx.is_caught_up());
        assert_eq!(idx.len(), 3);
        assert_eq!(idx.timestamps_from(1), vec![NO_TS, NO_TS]);
    }

    #[test]
    fn resets_on_truncation() {
        let f = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(
            f.path(),
            "Dec  8 10:00:00 h p: one\nDec  8 10:00:01 h p: two\n",
        )
        .unwrap();
        let src = open(f.path());
        let idx = RecordIndex::new(src, profile("Syslog"), Arc::new(|| {}));
        wait(|| idx.len() == 2);
        let g = idx.generation();
        std::fs::write(f.path(), "Dec  8 11:00:00 h p: x\n").unwrap();
        wait(|| idx.generation() != g && idx.len() == 1);
    }
}
