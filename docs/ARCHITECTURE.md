# rlogg Architecture

Status: **design only – nothing implemented yet.** This document describes the intended design;
update it when reality diverges.

## Goals

| Requirement | Design answer |
|---|---|
| Windows + Linux (X11 & Wayland) | egui/eframe (winit + wgpu/glow), both `x11` and `wayland` features enabled |
| Multi-GB files | mmap + line-offset index, lazy parsing, virtualized rendering |
| Switchable tail | file watcher (`notify`) + polling fallback, per-View toggle |
| Configurable highlighters | named RuleSets of regex/text Rules with styles, in-app editor |
| Table view | regex format Profiles with named capture groups → Columns |
| Sorting & column config | per-View column layout (order, width, visibility) + sort key |
| Multiple files, file explorer | Workspace sidebar: watched folders + individually opened files |
| Single or combined view | View over one Source or a MergedView over several, interleaved by timestamp |

## Domain terms

- **Source** – one log file on disk: path, mmap, encoding, `LineIndex`, tail state.
- **LineIndex** – vector of byte offsets of line starts; built in background chunks, extended on
  append, rebuilt on truncation/rotation.
- **Profile** – a log format: name, file match (glob and/or first-line regex), a line regex with
  named capture groups, timestamp column + format, multi-line continuation rule
  (e.g. lines not matching the regex belong to the previous record, for stack traces).
- **Record** – one logical log entry (one or more physical lines) parsed into column values.
- **Column** – a named capture group; `ColumnLayout` = order, width, visibility, per View.
- **Rule** – match (text or regex, case-sensitivity, optional column restriction) + action
  (style: fg/bg/bold/italic, scope: row or match) or filter action (hide / show-only).
- **RuleSet** – named, toggleable list of Rules; can be bound to Profiles.
- **View** – what a tab shows: one Source or a MergedView, with Profile, ColumnLayout, sort,
  active RuleSets, filters, search, bookmarks and tail on/off.
- **MergedView** – k-way merge of several Sources by parsed timestamp, with a virtual
  `source` column and per-source color tag.
- **Workspace** – the file explorer content: watched folders (with glob filter, e.g. `*.log`)
  and individually opened files.

## Crates

```
rlogg-core  (no GUI deps)
  source     mmap, encoding detection (BOM → UTF-16, else UTF-8 lossy; manual override Latin-1/
             Windows-1252), LineIndex, record boundaries
  tail       watcher + polling, append / truncate / rotate detection, events to subscribers
  profile    Profile definitions, compiled regexes, auto-selection, timestamp parsing
  merge      MergedView index: sorted (source, record) references, incremental on append
  highlight  Rule / RuleSet evaluation for a record → styled spans
  filter     search (text/regex, next/prev) and filter evaluation → filtered row index
  sort       sorted row index by column (background, cancellable)
  config     TOML config, hot reload, session state
rlogg-app   (egui/eframe)
  explorer   Workspace sidebar, checkboxes to select files for a merged view
  tabs       one tab per View
  table      virtualized table, column drag/resize/hide, header sort
  raw        raw text mode (no profile) with highlighting
  editors    Profile and RuleSet editors with live preview
  search     search / filter bar, bookmarks panel
  theme      modern dark/light theme
```

## Data flow

```
disk ──mmap──▶ Source ──▶ LineIndex ──▶ (Profile) Records ──▶ Filter/Sort/Merge row index
                 ▲                                                 │
              tail events                                          ▼
                                       UI asks for rows [a..b] ◀── View
                                       → parse + highlight only those rows (LRU cache)
```

- Every View owns a **row index** (`Vec<RowRef>`) that maps visible row numbers to
  `(source_id, record_no)`. Filtering, sorting and merging just produce a new row index;
  the underlying data is never copied.
- Expensive operations (indexing, filtering, sorting, merging) run in **background workers**
  with progress reporting and cancellation (a new request cancels the stale one).
- The UI renders only visible rows and requests them from core; parsed/highlighted rows are cached
  in a bounded LRU cache per View.
- **Tail**: on append, the LineIndex is extended, new records are appended to row indexes
  (merged/sorted views insert incrementally), and if "follow" is on, the view scrolls to the end.
  Truncation or rotation (inode/size change) triggers a re-index.

## Configuration

TOML files in the OS config dir (`directories` crate):
Linux `~/.config/rlogg/`, Windows `%APPDATA%\rlogg\`.

```
config.toml        general settings, theme, defaults
profiles/*.toml    format profiles
rules/*.toml       highlighter rule sets
session.toml       last workspace, open tabs, column layouts (written by the app)
```

Files are hot-reloaded on change. An optional project-local `.rlogg.toml` in a watched folder can
add profiles/rule sets for that folder.

## Decisions

| # | Decision | Reason |
|---|---|---|
| D1 | egui/eframe | immediate mode suits huge virtualized tables; pure Rust; native on all targets; easy to iterate |
| D2 | Regex Profiles with named groups | flexible enough for nearly every text log; JSON/CSV can come later as additional Profile kinds |
| D3 | Merge by timestamp | the main use case for viewing several files together; records without a timestamp inherit the previous one |
| D4 | mmap + offset index, lazy parsing | multi-GB files without RAM explosion |
| D5 | Core/app workspace split | testable core, clear boundaries for agents |
| D6 | TOML config in OS config dir | human-editable, shareable, diffable |
| D7 | Encoding: UTF-8 lossy, BOM-based UTF-16, manual Latin-1/1252 override | covers Linux and typical Windows logs |

## Planned dependencies (verify latest versions when adding)

`eframe`/`egui`, `egui_extras` (or `egui_table`) – UI · `memmap2` – mmap · `notify` – file watching ·
`regex` – matching · `serde` + `toml` – config · `directories` – config paths ·
`encoding_rs` – encodings · `jiff` or `chrono` – timestamps · `rfd` – native file dialogs ·
`crossbeam-channel` – worker communication · `thiserror`, `anyhow` – errors · `tracing` – logging ·
`globset` – folder filters.

## Out of scope for v1

Remote sources (SSH, journald, Docker), compressed files (.gz/.zst), JSON/CSV profiles, plugins,
editing log files.
