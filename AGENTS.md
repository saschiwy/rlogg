# AGENTS.md

Instructions for AI coding agents (Claude Code, Codex, Copilot, Cursor, …) working on **rlogg**.
This file is the single source of truth; `CLAUDE.md` only imports it.

## Project in one paragraph

rlogg is a modern, fast, cross-platform (Windows, Linux X11 + Wayland) desktop log viewer written
in Rust with **egui/eframe 0.38**. It opens many log files at once (file explorer with watched folders),
tails them live, parses lines into table columns via **regex format profiles**, highlights them with
configurable **rule sets**, and can show a selection of files **merged chronologically by timestamp**.
It must stay smooth with **multi-GB files**. The project is openly *vibe coded*: agents write most
of the code, humans steer, review and test.

Read before larger changes:
- `docs/ARCHITECTURE.md` – design, data flow, module boundaries, decisions
- `docs/ROADMAP.md` – milestones and current status (keep it updated)

## Commands

```sh
cargo build                                # build everything
cargo run -p rlogg-app                     # start the app (binary name: rlogg)
cargo test --workspace                     # all tests
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all                            # format (CI checks with --check)
```

Before declaring a task done, **all four** of fmt, clippy (no warnings), test and build must pass.

## Repository layout

```
crates/
  rlogg-core/   GUI-independent logic: file index, tail, parsing, merge, highlight, filter, config
  rlogg-app/    egui/eframe desktop app (binary `rlogg`): UI only, talks to core
docs/           architecture, roadmap, config reference
.github/        CI (fmt, clippy, test on Linux + Windows)
```

## Hard rules

1. **Core has no GUI dependencies.** `rlogg-core` must never depend on egui/eframe/winit.
   Anything testable without a window belongs in core.
2. **Never block the UI thread.** File I/O, indexing, regex over many lines, merging and sorting run
   on background workers; the UI receives results via channels and calls `ctx.request_repaint()`.
3. **Never load a whole file into memory.** Use the line-offset index and positioned reads
   (`Source::read_lines*`). Parse and highlight lazily – only the visible rows (plus a cache).
4. **Virtualized rendering only.** Tables/lists render only visible rows. Assume 50 million rows;
   don't use egui `ScrollArea` for the log table (f32 precision) – see `table.rs`.
5. **No `unsafe`** (workspace lint `unsafe_code = "deny"`). mmap was deliberately rejected
   (ARCHITECTURE D4). Note that `std::env::set_var` is `unsafe` in edition 2024 – pass config
   (e.g. `ConfigPaths`) explicitly instead.
6. **No panics on user data.** Malformed lines, invalid UTF-8, broken regexes, deleted or rotated
   files are normal – handle them gracefully. `unwrap`/`expect` only for true invariants.
7. **Cross-platform.** No OS-specific paths or APIs without a `cfg` alternative for the other
   platform. Use the `directories` crate for config paths. Remember Windows file locking and
   CRLF line endings.
8. **Dependencies are deliberate.** Prefer well-maintained, widely used crates. Add new ones to
   `[workspace.dependencies]` in the root `Cargo.toml`, check the latest version on crates.io,
   and mention new dependencies in the commit message.
9. **Do not implement features beyond the current task.** Keep changes small and focused.

## Conventions

- Rust edition 2024, stable toolchain, clippy `pedantic` (some lints allowed in root `Cargo.toml`).
- Errors: `thiserror` for typed errors in core, `anyhow` only in the app crate.
- Logging: `tracing`; never `println!` outside throwaway code.
- Naming: domain terms from `docs/ARCHITECTURE.md` (Source, LineIndex, Profile, Column, RuleSet,
  Rule, View, MergedView, Workspace). Don't invent synonyms.
- Configuration is TOML, (de)serialized with `serde`. Every config struct has sensible
  `Default`s and tolerates unknown/missing fields (forward-compatible).
- Comments explain *why*, not *what*. Public core items get doc comments.
- All code, comments, docs and commit messages in **English**.

## egui 0.38 notes

The egui API changes often; check the sources in `~/.cargo/registry/src/*/egui-0.38*/` instead of
relying on memory. In 0.38: `App::ui(&mut self, ui, frame)`, `egui::Panel::left/top/bottom(..)
.show(ui, ..)`, `CentralPanel::no_frame()`, `Id::unique(..)` (not `Id::new`), `ui.close()` in
menus, `ctx.global_style()`. Only bundled fonts are used – every non-ASCII character in UI strings
must be covered (test `crates/rlogg-app/tests/glyphs.rs`; `×` instead of `✕` etc.).

## Testing

- Core logic is covered by unit tests next to the code and integration tests in
  `crates/rlogg-core/tests/`. Small sample logs live in `crates/rlogg-core/tests/data/`.
- Test edge cases explicitly: empty file, no trailing newline, CRLF, UTF-16 with BOM, invalid UTF-8,
  very long lines, file truncated/rotated during tail, lines without timestamp in merged view.
- Large-file performance: generate test files at runtime (do not commit big files); benchmarks
  go in `crates/rlogg-core/benches/` when needed.
- UI behaviour is tested headlessly with `egui_kittest` in `crates/rlogg-app/tests/` (no GPU).
- **Look at UI changes**: `cargo run -p rlogg-app --example screenshots -- <dir>` drives the real
  app through several scenarios and writes PNGs (needs a Vulkan driver; lavapipe works:
  `VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.json`). Inspect them before declaring UI work
  done, and refresh `docs/screenshots/` when the look changes.
- Performance: `cargo run --release -p rlogg-core --example bench_index -- <file> [size_mb]`
  (generates the file if missing) and UI frame times with
  `cargo run --release -p rlogg-app --example bench_ui -- <file>`. Frames must stay well below
  16 ms while background work runs.

## Git workflow

- Conventional Commits: `feat(core): …`, `fix(app): …`, `docs: …`, `chore: …`, `test: …`.
- One logical change per commit. Never commit `target/` or `.claude/settings.local.json`.
- Do not push, force-push, or open PRs unless the human asks.

## Releasing

1. Bump `version` in the root `Cargo.toml`.
2. Add a `<release>` entry at the top of `assets/linux/io.github.saschiwy.rlogg.metainfo.xml`
   (a test checks that it matches the crate version); validate with
   `appstreamcli validate --no-net assets/linux/*.metainfo.xml`.
3. Commit, then tag `vX.Y.Z` and push the tag – the Build workflow publishes the release.

## Definition of done

- fmt, clippy, tests, build green
- new behaviour covered by tests (core) or manually verified (app)
- `docs/ROADMAP.md` checkbox updated; `docs/ARCHITECTURE.md` updated if the design changed
- README updated if user-visible behaviour or configuration changed
