//! A dataset is what a view shows: the records of one source, or of several sources merged
//! chronologically. It defines the columns and fetches record text on demand.

use std::sync::Arc;

use crate::Notifier;
use crate::merge::{MergeIndex, unpack};
use crate::records::RecordIndex;
use crate::source::{DISPLAY_LINE_LIMIT, SCAN_LINE_LIMIT, Source};

/// Name of the virtual line number column.
pub const LINE_COLUMN: &str = "line";
/// Name of the virtual source file column (merged views only).
pub const SOURCE_COLUMN: &str = "source";

/// Kind of a dataset column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnKind {
    /// 1-based line number of the record's first line.
    Line,
    /// Source file name.
    Source,
    /// A profile capture group.
    Field,
}

/// A dataset column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    /// Column name.
    pub name: String,
    /// Kind.
    pub kind: ColumnKind,
}

/// Reference to one record of a dataset member.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RowRef {
    /// Member index.
    pub member: usize,
    /// Record number within the member.
    pub record: u64,
}

/// A fetched record.
#[derive(Debug, Clone)]
pub struct Record {
    /// Where it came from.
    pub row: RowRef,
    /// 0-based first line in the source file.
    pub first_line: u64,
    /// Number of lines of the record.
    pub line_count: u64,
    /// One value per dataset column.
    pub cells: Vec<String>,
    /// Full text (lines joined with `\n`, possibly cut, see [`FetchLimits`]).
    pub raw: String,
}

/// Limits applied when fetching records.
#[derive(Debug, Clone, Copy)]
pub struct FetchLimits {
    /// Maximum bytes per line.
    pub line_bytes: usize,
    /// Maximum lines per record.
    pub record_lines: u64,
}

impl FetchLimits {
    /// Limits for display.
    pub const DISPLAY: FetchLimits = FetchLimits {
        line_bytes: DISPLAY_LINE_LIMIT,
        record_lines: 1000,
    };
    /// Limits for background scans (filter, search, sort).
    pub const SCAN: FetchLimits = FetchLimits {
        line_bytes: SCAN_LINE_LIMIT,
        record_lines: 10_000,
    };
}

/// A member of a dataset: one source with its records.
#[derive(Debug)]
pub struct Member {
    /// Records (holds the source and profile).
    pub records: Arc<RecordIndex>,
    /// For each dataset column: index into the profile columns (fields only).
    col_map: Vec<Option<usize>>,
}

impl Member {
    /// The source.
    pub fn source(&self) -> &Arc<Source> {
        self.records.source()
    }
}

/// One or more sources as rows and columns.
#[derive(Debug)]
pub struct Dataset {
    members: Vec<Member>,
    columns: Vec<Column>,
    names: Vec<String>,
    merge: Option<Arc<MergeIndex>>,
}

impl Dataset {
    /// Dataset over a single source.
    pub fn single(records: Arc<RecordIndex>) -> Self {
        Self::build(vec![records], None)
    }

    /// Dataset merging several sources by timestamp.
    pub fn merged(records: Vec<Arc<RecordIndex>>, notifier: Notifier) -> Self {
        let merge = MergeIndex::new(records.clone(), notifier);
        Self::build(records, Some(merge))
    }

    fn build(records: Vec<Arc<RecordIndex>>, merge: Option<Arc<MergeIndex>>) -> Self {
        let mut columns = vec![Column {
            name: LINE_COLUMN.into(),
            kind: ColumnKind::Line,
        }];
        if merge.is_some() {
            columns.push(Column {
                name: SOURCE_COLUMN.into(),
                kind: ColumnKind::Source,
            });
        }
        for r in &records {
            for c in r.profile().columns() {
                if !columns.iter().any(|x| x.name == *c) {
                    columns.push(Column {
                        name: c.clone(),
                        kind: ColumnKind::Field,
                    });
                }
            }
        }
        let members = records
            .into_iter()
            .map(|r| {
                let col_map = columns
                    .iter()
                    .map(|c| match c.kind {
                        ColumnKind::Field => {
                            r.profile().columns().iter().position(|p| *p == c.name)
                        }
                        _ => None,
                    })
                    .collect();
                Member {
                    records: r,
                    col_map,
                }
            })
            .collect();
        let names = columns.iter().map(|c| c.name.clone()).collect();
        Self {
            members,
            columns,
            names,
            merge,
        }
    }

    /// Columns.
    pub fn columns(&self) -> &[Column] {
        &self.columns
    }

    /// Column names.
    pub fn column_names(&self) -> &[String] {
        &self.names
    }

    /// Members.
    pub fn members(&self) -> &[Member] {
        &self.members
    }

    /// Whether this dataset merges several sources.
    pub fn is_merged(&self) -> bool {
        self.merge.is_some()
    }

    /// Number of rows.
    pub fn len(&self) -> u64 {
        match &self.merge {
            Some(m) => m.len(),
            None => self.members[0].records.len(),
        }
    }

    /// `true` if empty.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Changes whenever existing rows may have changed (not on pure appends).
    pub fn generation(&self) -> u64 {
        let mut g = self.merge.as_ref().map_or(0, |m| m.generation());
        for m in &self.members {
            g = g
                .wrapping_mul(1_000_003)
                .wrapping_add(m.records.generation());
        }
        g
    }

    /// `true` once all indexes are built.
    pub fn is_ready(&self) -> bool {
        self.members.iter().all(|m| m.records.is_caught_up())
            && self.merge.as_ref().is_none_or(|m| m.is_ready())
    }

    /// Overall indexing progress.
    pub fn progress(&self) -> f32 {
        let n = self.members.len() as f32;
        self.members
            .iter()
            .map(|m| m.records.progress())
            .sum::<f32>()
            / n
    }

    /// Row `i`.
    pub fn row(&self, i: u64) -> Option<RowRef> {
        match &self.merge {
            Some(m) => m.row(i).map(|v| {
                let (member, record) = unpack(v);
                RowRef { member, record }
            }),
            None => (i < self.len()).then_some(RowRef {
                member: 0,
                record: i,
            }),
        }
    }

    /// Rows `first..first+count` (clamped).
    pub fn rows(&self, first: u64, count: u64) -> Vec<RowRef> {
        match &self.merge {
            Some(m) => m
                .rows(first, count)
                .into_iter()
                .map(|v| {
                    let (member, record) = unpack(v);
                    RowRef { member, record }
                })
                .collect(),
            None => {
                let last = first.saturating_add(count).min(self.len());
                (first..last)
                    .map(|record| RowRef { member: 0, record })
                    .collect()
            }
        }
    }

    /// Visit the member/record of every row from `from` on (fast, without copying).
    pub fn for_each_row_from(&self, from: u64, mut f: impl FnMut(RowRef)) {
        match &self.merge {
            Some(m) => m.with_rows(from, |rows| {
                for &v in rows {
                    let (member, record) = unpack(v);
                    f(RowRef { member, record });
                }
            }),
            None => {
                for record in from..self.len() {
                    f(RowRef { member: 0, record });
                }
            }
        }
    }

    /// Fetch records for display. Missing records are skipped.
    pub fn fetch(&self, refs: &[RowRef]) -> Vec<Record> {
        let mut out = Vec::with_capacity(refs.len());
        let mut i = 0;
        while i < refs.len() {
            let start = refs[i];
            let mut j = i + 1;
            while j < refs.len()
                && refs[j].member == start.member
                && refs[j].record == start.record + (j - i) as u64
            {
                j += 1;
            }
            if let Some(recs) = self.fetch_member_range(
                start.member,
                start.record,
                (j - i) as u64,
                FetchLimits::DISPLAY,
                None,
            ) {
                out.extend(recs);
            }
            i = j;
        }
        out
    }

    /// Fetch consecutive records of one member. Returns `None` if the source generation
    /// differs from `generation` (when given).
    pub fn fetch_member_range(
        &self,
        member: usize,
        first: u64,
        count: u64,
        limits: FetchLimits,
        generation: Option<u64>,
    ) -> Option<Vec<Record>> {
        let m = self.members.get(member)?;
        let ranges = m.records.records_lines(first, count);
        if ranges.is_empty() {
            return Some(Vec::new());
        }
        let source = m.source();
        let profile = m.records.profile();
        let span_start = ranges[0].start;
        let span_end = ranges.last().map_or(span_start, |r| r.end);
        let capped = ranges.iter().any(|r| r.end - r.start > limits.record_lines);
        let lines = if capped || span_end - span_start > 200_000 {
            None
        } else {
            Some(source.read_lines_limited(
                span_start,
                (span_end - span_start) as usize,
                limits.line_bytes,
                generation,
            )?)
        };
        let source_name = source.name();
        let build = |k: usize, r: &std::ops::Range<u64>, rec_lines: &[String]| {
            let n = (r.end - r.start).min(limits.record_lines);
            let mut cells_buf = Vec::new();
            let first_line = rec_lines.first().map_or("", String::as_str);
            profile.split(first_line, &mut cells_buf);
            let cells = self
                .columns
                .iter()
                .zip(&m.col_map)
                .map(|(c, map)| match c.kind {
                    ColumnKind::Line => (r.start + 1).to_string(),
                    ColumnKind::Source => source_name.clone(),
                    ColumnKind::Field => map
                        .and_then(|p| cells_buf.get_mut(p))
                        .map(std::mem::take)
                        .unwrap_or_default(),
                })
                .collect();
            let mut raw = rec_lines.join("\n");
            let total = r.end - r.start;
            if total > n {
                use std::fmt::Write;
                let _ = write!(raw, "\n… {} more lines", total - n);
            }
            Record {
                row: RowRef {
                    member,
                    record: first + k as u64,
                },
                first_line: r.start,
                line_count: total,
                cells,
                raw,
            }
        };
        let out = if let Some(all) = &lines {
            let items: Vec<(usize, &std::ops::Range<u64>)> = ranges.iter().enumerate().collect();
            crate::par_map(&items, |&(k, r)| {
                let n = (r.end - r.start).min(limits.record_lines);
                let a = ((r.start - span_start) as usize).min(all.len());
                let b = ((r.start - span_start + n) as usize).min(all.len());
                build(k, r, &all[a..b])
            })
        } else {
            let mut out = Vec::with_capacity(ranges.len());
            for (k, r) in ranges.iter().enumerate() {
                let n = (r.end - r.start).min(limits.record_lines);
                let own = source.read_lines_limited(
                    r.start,
                    n as usize,
                    limits.line_bytes,
                    generation,
                )?;
                out.push(build(k, r, &own));
            }
            out
        };
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::compiled_builtins;
    use crate::source::SourceOptions;
    use std::time::{Duration, Instant};

    fn wait(cond: impl Fn() -> bool) {
        let start = Instant::now();
        while !cond() {
            assert!(start.elapsed() < Duration::from_secs(10), "timeout");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn records(path: &std::path::Path, profile: &str) -> Arc<RecordIndex> {
        let n: Notifier = Arc::new(|| {});
        let p = compiled_builtins()
            .into_iter()
            .find(|p| p.name() == profile)
            .unwrap();
        let s = Source::open(
            path,
            SourceOptions {
                poll_interval: Duration::from_millis(10),
                encoding: None,
            },
            n.clone(),
        );
        RecordIndex::new(s, p, n)
    }

    #[test]
    fn single_dataset_fetches_cells() {
        let f = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(
            f.path(),
            "2026-01-01 00:00:01 INFO hello\n2026-01-01 00:00:02 ERROR bad\n  detail\n",
        )
        .unwrap();
        let ds = Dataset::single(records(f.path(), "Timestamp Level Message"));
        wait(|| ds.is_ready() && ds.len() == 2);
        assert_eq!(ds.column_names(), ["line", "time", "level", "message"]);
        let recs = ds.fetch(&ds.rows(0, 10));
        assert_eq!(recs.len(), 2);
        assert_eq!(recs[1].cells, ["2", "2026-01-01 00:00:02", "ERROR", "bad"]);
        assert_eq!(recs[1].raw, "2026-01-01 00:00:02 ERROR bad\n  detail");
        assert_eq!(recs[1].line_count, 2);
    }

    #[test]
    fn merged_dataset_has_source_column_and_union_of_columns() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.log");
        let b = dir.path().join("b.log");
        std::fs::write(&a, "2026-01-01 00:00:02 INFO a\n").unwrap();
        std::fs::write(&b, "2026-01-01 00:00:01 b only message\n").unwrap();
        let ds = Dataset::merged(
            vec![
                records(&a, "Timestamp Level Message"),
                records(&b, "Timestamp Message"),
            ],
            Arc::new(|| {}),
        );
        wait(|| ds.is_ready() && ds.len() == 2);
        assert_eq!(
            ds.column_names(),
            ["line", "source", "time", "level", "message"]
        );
        let recs = ds.fetch(&ds.rows(0, 10));
        assert_eq!(recs[0].cells[1], "b.log");
        assert_eq!(recs[0].cells[3], "");
        assert_eq!(recs[0].cells[4], "b only message");
        assert_eq!(recs[1].cells[1], "a.log");
    }
}
