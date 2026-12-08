# AGENTS.md

Instructions for AI coding agents (Claude Code, Codex, Copilot, Cursor, …) working on **rlogg**.
This file is the single source of truth; `CLAUDE.md` only imports it.

## Project in one paragraph

rlogg is a modern, fast, cross-platform (Windows, Linux X11 + Wayland) desktop log viewer written
in Rust with **egui/eframe**. It opens many log files at once (file explorer with watched folders),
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
3. **Never load a whole file into memory.** Use memory-mapped files + line-offset index. Parse and
   highlight lazily – only the rows that are visible (plus a small cache).
4. **Virtualized rendering only.** Tables/lists render only visible rows (`show_rows`-style APIs).
   Assume 50 million rows.
5. **No `unsafe`** (workspace lint `unsafe_code = "deny"`). The one expected exception is the mmap
   call in `rlogg-core::source`; it needs an explicit `#[allow]`, a `// SAFETY:` comment and must
   handle files that shrink/truncate while mapped.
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

## Testing

- Core logic is covered by unit tests next to the code and integration tests in
  `crates/rlogg-core/tests/`. Small sample logs live in `crates/rlogg-core/tests/data/`.
- Test edge cases explicitly: empty file, no trailing newline, CRLF, UTF-16 with BOM, invalid UTF-8,
  very long lines, file truncated/rotated during tail, lines without timestamp in merged view.
- Large-file performance: generate test files at runtime (do not commit big files); benchmarks
  go in `crates/rlogg-core/benches/` when needed.
- UI code is kept thin so it barely needs tests; verify UI changes by running the app.

## Git workflow

- Conventional Commits: `feat(core): …`, `fix(app): …`, `docs: …`, `chore: …`, `test: …`.
- One logical change per commit. Never commit `target/` or `.claude/settings.local.json`.
- Do not push, force-push, or open PRs unless the human asks.

## Definition of done

- fmt, clippy, tests, build green
- new behaviour covered by tests (core) or manually verified (app)
- `docs/ROADMAP.md` checkbox updated; `docs/ARCHITECTURE.md` updated if the design changed
- README updated if user-visible behaviour or configuration changed
