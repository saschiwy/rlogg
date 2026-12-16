//! A tab: one view over one or several log files.

use std::collections::{BTreeSet, HashMap};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use regex::Regex;
use rlogg_core::config::{BookmarkState, ColumnState, TabState};
use rlogg_core::dataset::{ColumnKind, Dataset, Record, RowRef};
use rlogg_core::encoding::Encoding;
use rlogg_core::filter::{ColumnFilter, CompiledFilter, SearchSpec};
use rlogg_core::highlight::{Highlighter, RecordText, RuleAction, RuleDef, RuleSetDef, Style};
use rlogg_core::profile::{Profile, detect_profile};
use rlogg_core::rows::{Query, RowsResult, RowsWorker, SortSpec};
use rlogg_core::source::Source;

use crate::library::Library;

/// A record prepared for display.
pub struct CachedRow {
    pub record: Record,
    pub row_style: Option<Style>,
    /// Rule highlight spans per column.
    pub spans: Vec<Vec<(Range<usize>, Style)>>,
    /// Search match spans per column.
    pub search: Vec<Vec<Range<usize>>>,
}

/// Scroll and selection state of the table.
#[derive(Debug, Clone, Default)]
pub struct TableState {
    /// First visible row (fractional for smooth scrolling).
    pub top: f64,
    pub h_offset: f32,
    /// Selection anchor and cursor (view positions).
    pub anchor: Option<u64>,
    pub cursor: Option<u64>,
    /// Selected row, to restore the selection after the rows changed.
    pub selected_ref: Option<RowRef>,
    /// Keep the view scrolled to the end.
    pub follow: bool,
    /// Bring this view position into view on the next frame.
    pub scroll_to: Option<u64>,
    /// Column being dragged (index into visible columns).
    pub drag_col: Option<usize>,
    pub v_grab: Option<f32>,
    pub h_grab: Option<f32>,
    pub focus: bool,
}

/// Loaded data of a tab.
pub struct Ready {
    pub dataset: Arc<Dataset>,
    pub worker: RowsWorker,
    pub profiles: Vec<Arc<Profile>>,
}

#[derive(Debug, Clone, PartialEq)]
struct QueryKey {
    /// Only filter rules affect the rows; style changes must not re-scan files.
    filter_rules: Vec<RuleDef>,
    filters: Vec<ColumnFilter>,
    search: SearchSpec,
    search_filters: bool,
    sort: Option<(String, bool)>,
    dataset: usize,
}

/// Identifies a state of rows + bookmarks for caching bookmark positions.
type BookmarkKey = (usize, u64, u64, u64);

static NEXT_TAB: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// One tab.
pub struct Tab {
    pub id: u64,
    pub files: Vec<PathBuf>,
    pub sources: Vec<Arc<Source>>,
    /// `None` = auto-detect per file.
    pub profile_choice: Option<String>,
    pub encoding: Option<Encoding>,
    pub data: Option<Ready>,
    pub columns: Vec<ColumnState>,
    pub sort: Option<(String, bool)>,
    /// Active rule sets (`None` = defaults of the profile).
    pub rule_sets: Option<Vec<String>>,
    pub filters: Vec<ColumnFilter>,
    pub search: SearchSpec,
    /// Search text as typed (applied after a short delay).
    pub search_input: String,
    pub search_input_changed: Option<Instant>,
    pub search_filters: bool,
    pub search_error: Option<String>,
    pub search_re: Option<Regex>,
    /// Current search hit index into `result.hits`.
    pub hit_index: Option<usize>,
    pub bookmarks: BTreeSet<(usize, u64)>,
    pending_bookmarks: Vec<BookmarkState>,
    pub tail: bool,
    pub frozen_len: Option<u64>,
    pub table: TableState,
    pub show_detail: bool,
    pub highlighter: Arc<Highlighter>,
    highlighter_key: Option<(u64, Vec<String>, usize)>,
    bookmark_cache: std::cell::RefCell<Option<(BookmarkKey, Vec<u64>)>>,
    query_key: Option<QueryKey>,
    query_id: u64,
    cache: HashMap<RowRef, Arc<CachedRow>>,
    cache_key: (u64, usize, Option<String>),
    pub result: Arc<RowsResult>,
    last_result_id: (u64, u64),
    pub new_filter: ColumnFilter,
    created: Instant,
}

impl Tab {
    /// New tab for `files`.
    pub fn new(files: Vec<PathBuf>, lib: &mut Library) -> Self {
        let sources = files.iter().map(|f| lib.source(f)).collect();
        Self {
            id: NEXT_TAB.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            files,
            sources,
            profile_choice: None,
            encoding: None,
            data: None,
            columns: Vec::new(),
            sort: None,
            rule_sets: None,
            filters: Vec::new(),
            search: SearchSpec::default(),
            search_input: String::new(),
            search_input_changed: None,
            search_filters: false,
            search_error: None,
            search_re: None,
            hit_index: None,
            bookmarks: BTreeSet::new(),
            pending_bookmarks: Vec::new(),
            tail: lib.settings.tail_by_default,
            frozen_len: None,
            table: TableState {
                follow: lib.settings.tail_by_default,
                ..TableState::default()
            },
            show_detail: false,
            highlighter: Arc::new(Highlighter::default()),
            highlighter_key: None,
            bookmark_cache: std::cell::RefCell::new(None),
            query_key: None,
            query_id: 0,
            cache: HashMap::new(),
            cache_key: (0, 0, None),
            result: Arc::new(RowsResult::default()),
            last_result_id: (u64::MAX, u64::MAX),
            new_filter: ColumnFilter {
                enabled: true,
                ..ColumnFilter::default()
            },
            created: Instant::now(),
        }
    }

    /// Restore a tab from the session.
    pub fn from_state(state: &TabState, lib: &mut Library) -> Self {
        let mut t = Tab::new(state.files.clone(), lib);
        t.profile_choice.clone_from(&state.profile);
        t.tail = state.tail;
        t.table.follow = state.tail;
        t.columns.clone_from(&state.columns);
        t.sort.clone_from(&state.sort);
        t.rule_sets.clone_from(&state.rule_sets);
        t.filters.clone_from(&state.filters);
        t.search.clone_from(&state.search);
        t.search_input.clone_from(&state.search.text);
        t.search_filters = state.search_filters;
        t.pending_bookmarks.clone_from(&state.bookmarks);
        t.encoding = state.encoding;
        if t.encoding.is_some() {
            for s in &t.sources {
                if s.encoding_override() != t.encoding {
                    s.set_encoding(t.encoding);
                }
            }
        }
        t
    }

    /// State for the session file.
    pub fn to_state(&self) -> TabState {
        let mut bookmarks: Vec<BookmarkState> = self
            .bookmarks
            .iter()
            .filter_map(|(m, line)| {
                Some(BookmarkState {
                    file: self.files.get(*m)?.clone(),
                    line: *line,
                })
            })
            .collect();
        bookmarks.extend(self.pending_bookmarks.iter().cloned());
        TabState {
            files: self.files.clone(),
            profile: self.profile_choice.clone(),
            tail: self.tail,
            columns: self.columns.clone(),
            sort: self.sort.clone(),
            rule_sets: self.rule_sets.clone(),
            filters: self.filters.clone(),
            search: self.search.clone(),
            search_filters: self.search_filters,
            bookmarks,
            encoding: self.encoding,
        }
    }

    pub fn title(&self) -> String {
        let first = self.sources.first().map(|s| s.name()).unwrap_or_default();
        if self.sources.len() > 1 {
            format!("{first} +{}", self.sources.len() - 1)
        } else {
            first
        }
    }

    pub fn is_merged(&self) -> bool {
        self.files.len() > 1
    }

    /// Drop loaded data so it is rebuilt (e.g. after a profile change).
    pub fn reset_data(&mut self) {
        // keep bookmarks across the rebuild
        let states = self.to_state().bookmarks;
        self.bookmarks.clear();
        self.pending_bookmarks = states;
        self.data = None;
        self.cache.clear();
        self.query_key = None;
        self.result = Arc::new(RowsResult::default());
    }

    pub fn dataset(&self) -> Option<&Arc<Dataset>> {
        self.data.as_ref().map(|d| &d.dataset)
    }

    /// Per-frame update: build data when sources are ready, update the query.
    pub fn update(&mut self, lib: &mut Library) {
        if self.data.is_none() {
            self.try_build(lib);
        }
        let Some(data) = &self.data else { return };
        let dataset = Arc::clone(&data.dataset);

        // apply typed search after a short pause
        if let Some(t) = self.search_input_changed
            && t.elapsed() > Duration::from_millis(250)
        {
            self.search_input_changed = None;
            self.search.text.clone_from(&self.search_input);
        }

        let active = self.active_rule_sets(lib);
        let active_sets: Vec<&RuleSetDef> = lib
            .rule_sets
            .iter()
            .filter(|r| active.contains(&r.def.name))
            .map(|r| &r.def)
            .collect();
        let hl_key = (
            lib.rules_generation,
            active.clone(),
            Arc::as_ptr(&dataset) as usize,
        );
        if self.highlighter_key.as_ref() != Some(&hl_key) {
            self.highlighter = Arc::new(Highlighter::new(
                active_sets.iter().copied(),
                dataset.column_names(),
            ));
            self.highlighter_key = Some(hl_key);
        }
        let filter_rules: Vec<RuleDef> = active_sets
            .iter()
            .flat_map(|s| s.rules.iter())
            .filter(|r| r.enabled && r.action != RuleAction::Highlight)
            .cloned()
            .collect();
        let key = QueryKey {
            filter_rules: filter_rules.clone(),
            filters: self.filters.clone(),
            search: self.search.clone(),
            search_filters: self.search_filters,
            sort: self.sort.clone(),
            dataset: Arc::as_ptr(&dataset) as usize,
        };
        if self.query_key.as_ref() != Some(&key) {
            let cols = dataset.column_names();
            let filter_set = RuleSetDef {
                rules: filter_rules,
                ..RuleSetDef::default()
            };
            let filter_highlighter = Arc::new(Highlighter::new([&filter_set], cols));
            self.search_error = None;
            self.search_re = match self.search.compile() {
                Ok(r) => r,
                Err(e) => {
                    self.search_error = Some(e.to_string());
                    None
                }
            };
            let filters = self
                .filters
                .iter()
                .filter(|f| f.enabled)
                .filter_map(|f| CompiledFilter::new(f, cols).ok())
                .collect();
            let sort = self.sort.as_ref().and_then(|(name, desc)| {
                cols.iter().position(|c| c == name).map(|column| SortSpec {
                    column,
                    descending: *desc,
                })
            });
            let query = Query {
                highlighter: filter_highlighter,
                filters,
                search: self.search_re.clone(),
                search_filters: self.search_filters,
                sort,
            };
            self.query_id += 1;
            data.worker.set_query(self.query_id, Arc::new(query));
            self.query_key = Some(key);
            self.hit_index = None;
        }

        let result = data.worker.result();
        let result_id = (result.query_id, result.dataset_generation);
        if result_id != self.last_result_id && result.query_id == self.query_id {
            // rows changed: keep the selection on the same record
            self.last_result_id = result_id;
            self.result = Arc::clone(&result);
            if let Some(sel) = self.table.selected_ref {
                let pos = self.result.position_of(&dataset, sel);
                self.table.anchor = pos;
                self.table.cursor = pos;
                if let Some(p) = pos
                    && !self.table.follow
                {
                    self.table.scroll_to = Some(p);
                }
            }
            if !self.tail {
                self.frozen_len = Some(self.result.len(&dataset));
            }
        } else if result.query_id == self.query_id {
            if !self.tail && !self.result.complete {
                // still computing the rows of a new query: the paused count follows it
                self.frozen_len = Some(result.len(&dataset));
            }
            self.result = result;
        }

        // invalidate display cache
        let ck = (
            dataset.generation(),
            Arc::as_ptr(&self.highlighter) as usize,
            self.search_re.as_ref().map(|r| r.as_str().to_string()),
        );
        if ck != self.cache_key || self.cache.len() > 20_000 {
            self.cache.clear();
            self.cache_key = ck;
        }

        if !self.pending_bookmarks.is_empty() && dataset.is_ready() {
            for b in std::mem::take(&mut self.pending_bookmarks) {
                if let Some(m) = self.files.iter().position(|f| *f == b.file) {
                    self.bookmarks.insert((m, b.line));
                }
            }
        }
    }

    fn try_build(&mut self, lib: &mut Library) {
        // wait for some lines so the profile can be detected (or the file to be fully indexed)
        let waited = self.created.elapsed() > Duration::from_secs(3);
        let ready = self.sources.iter().all(|s| {
            let i = s.info();
            match s.stream_def() {
                // a stream is never "done"; wait for some output unless the profile is given
                Some(def) => def.profile.is_some() || i.lines >= 50 || i.error.is_some() || waited,
                None => i.initial_done || i.lines >= 200 || i.error.is_some() || waited,
            }
        });
        if !ready {
            return;
        }
        let mut records = Vec::new();
        let mut profiles = Vec::new();
        for s in &self.sources {
            let profile = self
                .profile_choice
                .as_deref()
                .and_then(|n| lib.profile(n))
                .or_else(|| {
                    let name = s.stream_def()?.profile?;
                    let p = lib.profile(&name);
                    if p.is_none() {
                        tracing::warn!("stream {}: unknown profile {name:?}", s.name());
                    }
                    p
                })
                .unwrap_or_else(|| {
                    let sample = s.read_lines(0, 100);
                    detect_profile(&lib.profiles, &s.name(), &sample)
                });
            records.push(lib.records(s, &profile));
            profiles.push(profile);
        }
        let dataset = if records.len() == 1 {
            Dataset::single(records.remove(0))
        } else {
            Dataset::merged(records, lib.notifier())
        };
        let dataset = Arc::new(dataset);
        self.sync_columns(&dataset);
        if let Some((name, _)) = &self.sort
            && !dataset.column_names().contains(name)
        {
            self.sort = None;
        }
        let worker = RowsWorker::new(Arc::clone(&dataset), lib.notifier());
        self.data = Some(Ready {
            dataset,
            worker,
            profiles,
        });
        self.query_key = None;
        self.last_result_id = (u64::MAX, u64::MAX);
        if self.table.follow {
            self.table.top = f64::MAX;
        }
    }

    /// Make the column layout match the dataset columns.
    fn sync_columns(&mut self, ds: &Dataset) {
        let mut out: Vec<ColumnState> = self
            .columns
            .iter()
            .filter(|c| ds.column_names().contains(&c.name))
            .cloned()
            .collect();
        // defaults for new columns come from the (first) profile
        let def = ds
            .members()
            .first()
            .map(|m| m.records.profile().def().clone());
        let order = def
            .as_ref()
            .map(|d| d.column_order.clone())
            .unwrap_or_default();
        let hidden = def.as_ref().map(|d| d.hidden.clone()).unwrap_or_default();
        let mut new: Vec<(usize, ColumnState)> = ds
            .columns()
            .iter()
            .enumerate()
            .filter(|(_, c)| !out.iter().any(|o| o.name == c.name))
            .map(|(i, c)| {
                let rank = match c.kind {
                    ColumnKind::Line | ColumnKind::Source => i,
                    ColumnKind::Field => order
                        .iter()
                        .position(|o| *o == c.name)
                        .map_or(1000 + i, |p| 100 + p),
                };
                let state = ColumnState {
                    name: c.name.clone(),
                    width: default_width(&c.name, c.kind),
                    visible: !hidden.contains(&c.name),
                };
                (rank, state)
            })
            .collect();
        new.sort_by_key(|(rank, _)| *rank);
        out.extend(new.into_iter().map(|(_, s)| s));
        if !out.iter().any(|c| c.visible)
            && let Some(c) = out.last_mut()
        {
            c.visible = true;
        }
        self.columns = out;
    }

    /// Reset the column layout to defaults.
    pub fn reset_columns(&mut self) {
        self.columns.clear();
        if let Some(ds) = self.dataset().cloned() {
            self.sync_columns(&ds);
        }
    }

    /// Names of the active rule sets.
    pub fn active_rule_sets(&self, lib: &Library) -> Vec<String> {
        if let Some(a) = &self.rule_sets {
            return a.clone();
        }
        let profiles: Vec<String> = self
            .data
            .as_ref()
            .map(|d| d.profiles.iter().map(|p| p.name().to_string()).collect())
            .unwrap_or_default();
        lib.default_rule_sets(&profiles)
    }

    /// `true` while the rows for the current filter/search/sort are still being computed.
    pub fn is_busy(&self) -> bool {
        self.data
            .as_ref()
            .is_some_and(|d| d.worker.result().query_id != self.query_id || !self.result.complete)
    }

    /// Number of rows shown (respects a paused tail).
    pub fn row_count(&self) -> u64 {
        let Some(ds) = self.dataset() else { return 0 };
        let n = self.result.len(ds);
        match (self.tail, self.frozen_len) {
            // sorted views insert new rows anywhere, so a frozen count makes no sense there
            (false, Some(f)) if self.sort.is_none() => n.min(f),
            _ => n,
        }
    }

    pub fn set_tail(&mut self, on: bool) {
        self.tail = on;
        if on {
            self.frozen_len = None;
            self.table.follow = true;
        } else {
            self.frozen_len = Some(self.dataset().map_or(0, |ds| self.result.len(ds)));
            self.table.follow = false;
        }
    }

    /// Rows for view positions `first..first+count`, cached and highlighted.
    pub fn rows(&mut self, first: u64, count: u64) -> Vec<Option<Arc<CachedRow>>> {
        let Some(ds) = self.dataset().cloned() else {
            return Vec::new();
        };
        let count = count.min(self.row_count().saturating_sub(first));
        let refs = self.result.row_refs(&ds, first, count);
        let missing: Vec<RowRef> = refs
            .iter()
            .filter(|r| !self.cache.contains_key(r))
            .copied()
            .collect();
        if !missing.is_empty() {
            let mut sorted = missing.clone();
            sorted.sort();
            for rec in ds.fetch(&sorted) {
                let row = self.prepare(rec, &ds);
                self.cache.insert(row.record.row, Arc::new(row));
            }
        }
        refs.iter().map(|r| self.cache.get(r).cloned()).collect()
    }

    fn prepare(&self, record: Record, ds: &Dataset) -> CachedRow {
        let text = RecordText {
            cells: &record.cells,
            raw: &record.raw,
        };
        let row_style = self.highlighter.row_style(text);
        let spans = (0..record.cells.len())
            .map(|c| {
                if ds.columns()[c].kind == ColumnKind::Field {
                    self.highlighter.cell_spans(c, &record.cells[c])
                } else {
                    Vec::new()
                }
            })
            .collect();
        let search = record
            .cells
            .iter()
            .map(|cell| {
                self.search_re
                    .as_ref()
                    .map(|re| {
                        re.find_iter(cell)
                            .filter(|m| m.start() < m.end())
                            .map(|m| m.range())
                            .collect()
                    })
                    .unwrap_or_default()
            })
            .collect();
        CachedRow {
            record,
            row_style,
            spans,
            search,
        }
    }

    /// Selected view positions (sorted range).
    pub fn selection(&self) -> Option<Range<u64>> {
        let a = self.table.anchor?;
        let c = self.table.cursor.unwrap_or(a);
        Some(a.min(c)..a.max(c) + 1)
    }

    /// Select a single row and scroll to it.
    pub fn select(&mut self, pos: u64, extend: bool) {
        let n = self.row_count();
        if n == 0 {
            return;
        }
        let pos = pos.min(n - 1);
        if !extend || self.table.anchor.is_none() {
            self.table.anchor = Some(pos);
        }
        self.table.cursor = Some(pos);
        self.table.scroll_to = Some(pos);
        self.table.selected_ref = self
            .dataset()
            .and_then(|ds| self.result.row_refs(ds, pos, 1).first().copied());
        if pos + 1 < n {
            self.table.follow = false;
        }
    }

    /// Text of the selected records (raw lines).
    pub fn selected_text(&mut self) -> Option<String> {
        let sel = self.selection()?;
        let count = (sel.end - sel.start).min(100_000);
        let rows = self.rows(sel.start, count);
        Some(
            rows.into_iter()
                .flatten()
                .map(|r| r.record.raw.clone())
                .collect::<Vec<_>>()
                .join("\n"),
        )
    }

    /// Toggle bookmarks on the selected rows.
    pub fn toggle_bookmarks(&mut self) {
        let Some(sel) = self.selection() else { return };
        let rows = self.rows(sel.start, (sel.end - sel.start).min(10_000));
        let keys: Vec<(usize, u64)> = rows
            .into_iter()
            .flatten()
            .map(|r| (r.record.row.member, r.record.first_line))
            .collect();
        let all_set = keys.iter().all(|k| self.bookmarks.contains(k));
        for k in keys {
            if all_set {
                self.bookmarks.remove(&k);
            } else {
                self.bookmarks.insert(k);
            }
        }
    }

    /// View positions of all bookmarks that are visible, sorted (cached).
    pub fn bookmark_positions(&self) -> Vec<u64> {
        let Some(ds) = self.dataset() else {
            return Vec::new();
        };
        if self.bookmarks.is_empty() {
            return Vec::new();
        }
        let key: BookmarkKey = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            self.bookmarks.hash(&mut h);
            (
                Arc::as_ptr(&self.result) as usize,
                ds.len(),
                ds.generation(),
                h.finish(),
            )
        };
        if let Some((k, v)) = &*self.bookmark_cache.borrow()
            && *k == key
        {
            return v.clone();
        }
        let refs: Vec<RowRef> = self
            .bookmarks
            .iter()
            .filter_map(|(m, line)| {
                let member = ds.members().get(*m)?;
                Some(RowRef {
                    member: *m,
                    record: member.records.record_of_line(*line),
                })
            })
            .collect();
        let mut v: Vec<u64> = self
            .result
            .positions_of(ds, &refs)
            .into_iter()
            .flatten()
            .collect();
        v.sort_unstable();
        *self.bookmark_cache.borrow_mut() = Some((key, v.clone()));
        v
    }

    /// Jump to the next/previous bookmark.
    pub fn jump_bookmark(&mut self, forward: bool) {
        let pos = self.bookmark_positions();
        let cur = self.table.cursor;
        let target = if forward {
            pos.iter()
                .find(|p| cur.is_none_or(|c| **p > c))
                .or(pos.first())
        } else {
            pos.iter()
                .rev()
                .find(|p| cur.is_none_or(|c| **p < c))
                .or(pos.last())
        };
        if let Some(&t) = target {
            self.select(t, false);
        }
    }

    /// Jump to the next/previous search hit.
    pub fn jump_hit(&mut self, forward: bool) {
        let hits = Arc::clone(&self.result.hits);
        if hits.is_empty() {
            return;
        }
        let cur = self.table.cursor;
        let idx = if forward {
            match cur {
                None => 0,
                Some(c) => hits.partition_point(|h| *h <= c) % hits.len(),
            }
        } else {
            match cur {
                None => hits.len() - 1,
                Some(c) => {
                    let i = hits.partition_point(|h| *h < c);
                    if i == 0 { hits.len() - 1 } else { i - 1 }
                }
            }
        };
        self.hit_index = Some(idx);
        self.select(hits[idx], false);
    }

    /// Text of all bookmarked records in view order.
    pub fn bookmarked_text(&mut self) -> String {
        let positions = self.bookmark_positions();
        let mut out = Vec::new();
        for p in positions {
            if let Some(Some(r)) = self.rows(p, 1).into_iter().next() {
                out.push(r.record.raw.clone());
            }
        }
        out.join("\n")
    }

    /// Change the forced encoding of all sources.
    pub fn set_encoding(&mut self, enc: Option<Encoding>) {
        self.encoding = enc;
        for s in &self.sources {
            s.set_encoding(enc);
        }
        self.reset_data();
    }
}

/// Default width for a column.
pub fn default_width(name: &str, kind: ColumnKind) -> f32 {
    match kind {
        ColumnKind::Line => 64.0,
        ColumnKind::Source => 120.0,
        ColumnKind::Field => match name {
            "time" | "timestamp" | "date" => 236.0,
            "level" | "severity" => 80.0,
            "status" | "pid" | "size" => 64.0,
            "thread" | "host" | "process" | "client" | "user" => 110.0,
            "function" => 180.0,
            "logger" | "category" | "class" | "request" | "referer" | "agent" => 200.0,
            "message" | "msg" => 600.0,
            _ => 140.0,
        },
    }
}
