# Roadmap

Agents: tick boxes when a task is done (see Definition of done in `AGENTS.md`).

## M0 – Project setup ✅
- [x] Cargo workspace (`rlogg-core`, `rlogg-app`), lints, rustfmt, toolchain
- [x] AGENTS.md / CLAUDE.md, Claude settings
- [x] CI (fmt, clippy, test on Linux + Windows)
- [x] README, architecture, roadmap

## M1 – Open and view a big file ✅
- [x] background line index with progress (positioned reads, see D4)
- [x] encoding detection (UTF-8 lossy, UTF-16 BOM/heuristic, Windows-1252), CRLF handling
- [x] eframe window, modern dark/light theme
- [x] open file via dialog / drag & drop / CLI argument
- [x] virtualized table (f64 scrolling, multi-GB benchmark)
- [ ] verified by a human on a real Wayland, X11 and Windows desktop

## M2 – Tail ✅
- [x] polling tail with append detection
- [x] truncate / rotate handling
- [x] tail toggle per tab, follow-end auto-scroll, paused tabs freeze their row count

## M3 – Profiles and table view ✅
- [x] profile format (TOML), regex with named groups, multi-line records
- [x] built-in profiles, auto-detection by sample lines (+ globs)
- [x] columns: reorder (drag), resize, auto-fit, hide/show, reset
- [x] sort by column (background; levels by severity, numbers numerically)

## M4 – Highlighting ✅
- [x] rules + rule sets (TOML), row / match scope, column restriction, styles
- [x] toggle rule sets per tab, default activation per profile
- [x] filter rules (hide / show only)
- [x] in-app rule set editor with live preview
- [x] quick highlight from the row context menu

## M5 – Workspace and merged view ✅
- [x] explorer: watched folders with glob filter (recursive option), individual files
- [x] tabs: one view per tab
- [x] select several files → merged view by timestamp, `source` column, color tags
- [x] tail in merged view (incremental, re-merge on out-of-order appends)

## M6 – Search, filter, bookmarks, session ✅
- [x] search bar (text/regex, case, next/prev, match count, scrollbar markers, filter mode)
- [x] column filters (e.g. level ≥ WARN) as chips, quick filters from the context menu
- [x] bookmarks: mark, jump, list, copy, export
- [x] session restore (workspace, tabs, column layouts, filters, bookmarks)
- [x] in-app profile editor with live preview
- [x] details pane for the full record

## M7 – Streams ✅
- [x] stream definitions (`streams/*.toml`): command, args, cwd, env, profile, restart, size limit
- [x] process feed: stdout → spool file shown as a source, stderr as status, restart, process group stop
- [x] explorer section, restart / edit, merge with files, session restore, hot reload
- [x] journald example (Linux), README docs
- [ ] verified by a human with journald and a real bridge app (Linux, Windows)

## Next
- [ ] human review on real desktops (Wayland, X11, Windows 10/11), HiDPI
- [ ] accessibility labels for all widgets (enable kittest's accessibility check)
- [ ] faster search/filter for multi-GB files (parallel reading, byte-level prefilter)
- [ ] compact line index (e.g. u32 deltas) to halve memory
- [ ] release builds (Windows installer, Linux AppImage/tarball), app icon

## Later
- compressed logs (.gz/.zst), JSON Lines / CSV profiles (structured stream output), native remote sources
