# Roadmap

Agents: tick boxes when a task is done (see Definition of done in `AGENTS.md`).
Work roughly top to bottom; each milestone should end with a usable app.

## M0 – Project setup ✅
- [x] Cargo workspace (`rlogg-core`, `rlogg-app`), lints, rustfmt, toolchain
- [x] AGENTS.md / CLAUDE.md, Claude settings
- [x] CI (fmt, clippy, test on Linux + Windows)
- [x] README, architecture, roadmap

## M1 – Open and view a big file
- [ ] `source`: mmap, background LineIndex building with progress
- [ ] encoding detection (UTF-8 lossy, UTF-16 BOM), CRLF handling
- [ ] eframe window, modern dark/light theme, Wayland + X11 verified
- [ ] open file via dialog / drag & drop / CLI argument
- [ ] virtualized raw text view (line numbers, smooth scrolling, multi-GB test)

## M2 – Tail
- [ ] `tail`: watcher + polling fallback, append detection
- [ ] truncate / rotate handling
- [ ] tail toggle per view, "follow end" auto-scroll

## M3 – Profiles and table view
- [ ] Profile format (TOML), regex with named groups, multi-line records
- [ ] built-in default profile(s), auto-selection by glob / first line
- [ ] virtualized table view
- [ ] columns: reorder (drag), resize, hide/show
- [ ] sort by column (background, cancellable)

## M4 – Highlighting
- [ ] Rules + RuleSets (TOML), row / match scope, column restriction
- [ ] toggle RuleSets per view, bind to Profiles
- [ ] filter rules (hide / show-only)
- [ ] in-app RuleSet editor with live preview

## M5 – Workspace and merged view
- [ ] file explorer: watched folders with glob filter, individual files
- [ ] tabs: one View per tab
- [ ] select multiple files → MergedView by timestamp, `source` column, color tags
- [ ] tail in merged view

## M6 – Search, filter, bookmarks, session
- [ ] search bar (text/regex, next/prev, match count)
- [ ] column filters (e.g. level ≥ WARN)
- [ ] bookmarks: mark, jump, export marked lines
- [ ] session restore (workspace, tabs, column layouts)
- [ ] in-app Profile editor with live preview

## Later
- release builds (Windows installer, Linux AppImage/tarball)
- compressed logs, JSON Lines / CSV profiles, remote sources
