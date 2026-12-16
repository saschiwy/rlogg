# rlogg Architecture

This document describes the design as implemented. Update it when the design changes.

## Goals

| Requirement | Design answer |
|---|---|
| Windows + Linux (X11 & Wayland) | egui/eframe (winit; wgpu renderer with OpenGL fallback), `x11` + `wayland` features |
| Multi-GB files | line-offset index built in the background, positioned reads, lazy parsing, own virtualized table |
| Switchable tail | polling of the open file handle; per-tab live/paused |
| Configurable highlighters | named rule sets of text/regex rules with styles or filter actions, in-app editor |
| Table view | regex format profiles with named capture groups → columns |
| Sorting & column config | per-tab column layout (order, width, visibility) and sort key |
| Multiple files, file explorer | explorer side panel: watched folders + individually opened files |
| Single or combined view | a tab shows one source or several merged by timestamp |
| Live sources (journald, custom receivers) | streams: an external command's stdout is spooled to a file and shown as a source |

## Domain terms

- **Source** – one log file: path, open handle, encoding, `LineIndex`, tail state.
- **Stream** – a command (`streams/*.toml`) whose stdout is appended to a spool file; the
  `Source` of a stream reads that file. Identified by the path of its definition file.
- **LineIndex** – byte offsets of all line starts (8 bytes per line); extended on append,
  rebuilt on truncation, rotation or encoding change (the source *generation* increments).
- **Profile** – a log format: name, optional file globs, a line regex with named groups,
  optional timestamp column + format, multi-line flag.
- **RecordIndex** – records of a source under a profile: start line and timestamp per record.
  Profiles without multi-line and timestamps use an *identity* index (record = line, no work).
- **Record** – one logical entry (one or more lines) with cell values per column.
- **Dataset** – what a tab shows: one source, or several merged; defines the columns
  (`line`, `source` for merged views, then the union of profile columns).
- **MergeIndex** – k-way merge of several record indexes by timestamp.
- **Rule / RuleSet** – match (text or regex, case, optional column) plus a style
  (row or match scope) or a filter action (hide / show only).
- **Query / RowsWorker** – filters, search and sort of a tab, computed in the background.
- **Tab** – UI state of one view: dataset, query, column layout, selection, bookmarks, tail.
- **Workspace / Explorer** – watched folders and opened files.

## Crates and modules

```
rlogg-core  (no GUI dependencies, fully unit tested)
  encoding   encoding detection/decoding, encoding-aware newline scanner
  source     Source + LineIndex, background indexing thread, tail (append/truncate/rotate)
  stream     StreamDef, process feed (spawn, stdout → spool file, stderr status, restart, size limit)
  time       timestamp parsing (auto ISO-like, strftime via chrono, epoch)
  profile    ProfileDef/Profile, built-in profiles, auto-detection
  records    RecordIndex (multi-line grouping, timestamps; parallel regex scan)
  merge      MergeIndex (k-way merge, incremental on in-order appends)
  dataset    Dataset, columns, fetching records for display or scans
  highlight  rules, rule sets, Highlighter (row style, match spans, filter rules)
  filter     column filters (level-aware ≥/≤), search spec, sort keys
  rows       RowsWorker: background filter/search/sort, incremental while tailing
  config     TOML config, settings, session state, hot-reload fingerprints
  workspace  folder scanning with globs

rlogg-app   (egui/eframe; lib + `rlogg` binary)
  app        menu, tab bar, explorer panel, editors, session save/restore, drag & drop
  library    settings, profiles, rule sets, registry of shared sources/record indexes
  tab        Tab model: dataset building, query updates, row cache, selection, bookmarks
  table      the virtualized table widget (header, rows, scrollbars, interactions)
  view       toolbar, search/filter bar, details pane, status bar, keyboard handling
  explorer   explorer panel + background folder scanner
  editors    highlighter and profile editor windows
  theme      dark/light visuals, palette, fonts
```

## Threads and data flow

```
           ┌──────── per Source ────────┐   ┌──── per (Source, Profile) ────┐
 disk ───▶ │ indexer/tail thread        │──▶│ record thread (parallel scan) │──┐
           │ LineIndex, generation      │   │ record starts, timestamps     │  │
           └────────────────────────────┘   └───────────────────────────────┘  │
                                                                               ▼
                                 ┌──── per merged tab ────┐     ┌──── per tab ────┐
                                 │ merge thread (k-way)   │ ──▶ │ RowsWorker      │
                                 └────────────────────────┘     │ filter/search/  │
                                                                │ sort → row list │
                                                                └────────┬────────┘
 UI thread: each frame asks for the visible rows [a..b] ─────────────────┘
            → fetch + split + highlight only those (cached per tab)
```

- Workers communicate through `RwLock`/`Mutex` snapshots and wake the UI with a `Notifier`
  (`ctx.request_repaint()`); the UI never blocks on long work.
- Workers hold only weak references (or a stop flag) and end when their owner is dropped.
- Sources and record indexes are shared between tabs through the `Library` registry.
- A tab's row list holds packed `(member, record)` references (8 bytes each); filtering,
  sorting and merging never copy text. Search hits are view positions.
- **Streams**: a feed thread starts the process and appends its stdout to a spool file in the OS
  cache dir; a helper thread reads the pipe so a stop never hangs on it. The stream's `Source`
  tails the spool like any file. Rewrites of the spool (restart with fresh output, dropping old
  output above `max_size_mb`) raise the source's reset flag, which re-indexes and increments the
  generation. Dropping the last `Arc<Source>` kills the process (on Unix its whole process group)
  and removes the spool. Tabs, sessions and bookmarks refer to a stream by the path of its
  definition file, so they need no special cases (`Library::source` decides file vs. stream).
- **Tail**: the source thread polls the handle's size (default every 250 ms) and the path's
  identity (every second). Appends extend the index; workers pick up new records incrementally.
  A paused tab freezes its visible row count.

## The table widget

egui's `ScrollArea` uses `f32` offsets, which loses precision beyond a few million rows. The table
therefore keeps its scroll position as a fractional row index (`f64`), paints only the visible
rows with its own painter calls and draws its own scrollbars, which also show search-hit and
bookmark markers. Column headers handle sort clicks, drag-to-reorder, resize and auto-fit.

## Configuration

TOML files in the OS config dir (`directories` crate), overridable with `RLOGG_CONFIG_DIR`:
`config.toml`, `profiles/*.toml`, `rules/*.toml`, `streams/*.toml`, `session.toml`. The app polls directory
fingerprints every two seconds and reloads changed profiles and rule sets. All config structs use
`#[serde(default)]` so missing or unknown fields never break loading. The README's TOML
examples are parsed by a unit test.

## Decisions

| # | Decision | Reason |
|---|---|---|
| D1 | egui/eframe | immediate mode suits huge virtualized tables; pure Rust; native on all targets |
| D2 | Regex profiles with named groups, auto-detected | flexible for nearly every text log; JSON/CSV can be added as profile kinds |
| D3 | Merge by timestamp; records without one inherit the previous | main use case for multiple files |
| D4 | Positioned reads (`pread`/`seek_read`) instead of mmap | as fast for visible rows, no `unsafe`, no SIGBUS when a mapped file is truncated, works with growing files |
| D5 | Core/app workspace split, app as lib + bin | testable core; headless UI tests and screenshots |
| D6 | TOML config in the OS config dir | human-editable, shareable, diffable |
| D7 | Encoding: UTF-8 lossy, UTF-16 by BOM or zero-byte heuristic, Windows-1252 fallback | covers Linux and typical Windows logs |
| D8 | Tail by polling instead of file-system events | reliable for appends on Windows and network shares, simple; cost is negligible |
| D9 | Own table widget instead of `egui_extras` | f64 scrolling for 50 M+ rows, column drag & drop, scrollbar markers |
| D10 | Bundled fonts only (+ Hack as proportional fallback), glyph coverage test | identical look on all platforms, no "tofu" boxes |
| D11 | Live sources as external commands (stdout spooled to a file), no plugin API | any source (journald, gRPC/MQTT receivers, docker) without new dependencies, a stable ABI or `unsafe`; the spool reuses index, tail and bounded memory; a bridge can be written in any language |

## Known limitations

- The line index uses 8 bytes per line (≈ 170 MB for 20 M lines).
- Sorting keeps one key per record in memory; very large sorts are slow (15 s / 20 M records).
- Search/filter of multi-GB files takes seconds (≈ 120 MB/s); results stream in while scanning.
- Merging waits until all files are indexed; out-of-order appends trigger a full re-merge.
- Some widgets lack accessibility labels (the headless screenshot harness disables that check).

## Out of scope for v1

Native remote sources (SSH, structured journald fields), compressed files (.gz/.zst), JSON/CSV
profiles, plugins, editing log files. Streams (D11) cover journald, Docker and custom receivers
via their command-line output.
