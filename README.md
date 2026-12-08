# rlogg

**A modern, fast log viewer for Windows and Linux, written in Rust.**

> ⚠️ **Status: early planning.** Nothing is implemented yet – this README describes the target.
> See [`docs/ROADMAP.md`](docs/ROADMAP.md) for progress.

rlogg is built with [egui](https://github.com/emilk/egui) and runs natively on **Windows** and
**Linux (Wayland and X11)**. It is designed to stay smooth with multi-gigabyte log files.

## Features (planned)

- **Live tail** – follow growing files, switchable per view; handles truncation and log rotation.
- **Table view** – split lines into columns using regex format profiles with named capture groups.
  Multi-line records (e.g. stack traces) stay together.
- **Column control** – sort by any column; reorder, resize and hide columns.
- **Highlighters** – named, toggleable rule sets: match text or regex, color the whole row or just
  the match, restrict to a column, or use rules to hide / show only matching lines.
  Edit them in the app with live preview.
- **File explorer** – add whole folders (watched, with glob filters like `*.log`) or single files.
- **Single or merged view** – open one file, or select several and see them **interleaved by
  timestamp** with a source column and per-file color tags.
- **Search & filter** – text/regex search, column filters (e.g. level ≥ WARN).
- **Bookmarks** – mark lines, jump between them, export them.
- **Session restore** – reopens your workspace, tabs and column layouts.
- **Encodings** – UTF-8, UTF-16 (BOM detected), Latin-1 / Windows-1252.
- **Big files** – memory-mapped, indexed in the background, only visible rows are parsed.

## Configuration

Configuration is plain TOML, stored in the OS config directory
(`~/.config/rlogg/` on Linux, `%APPDATA%\rlogg\` on Windows) and reloaded on change.

A format profile might look like this (draft):

```toml
# profiles/app.toml
name = "My App"
match_glob = ["*.log"]
regex = '^(?<time>\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}\.\d{3}) \[(?<level>\w+)\] (?<logger>\S+) - (?<message>.*)$'
timestamp = { column = "time", format = "%Y-%m-%d %H:%M:%S%.3f" }
multiline = "continuation"   # lines not matching the regex belong to the previous record
```

And a highlighter rule set (draft):

```toml
# rules/levels.toml
name = "Log levels"

[[rule]]
match = "ERROR"
column = "level"
scope = "row"
style = { fg = "#ff6b6b", bold = true }

[[rule]]
regex = 'timeout|refused'
scope = "match"
style = { bg = "#5c4a00" }
```

## Building

Requires a recent stable Rust toolchain ([rustup](https://rustup.rs)).

```sh
cargo run -p rlogg-app --release
```

On Linux you need the usual GUI development packages, e.g. on Debian/Ubuntu:

```sh
sudo apt install libxkbcommon-dev libwayland-dev libxcb-render0-dev \
  libxcb-shape0-dev libxcb-xfixes0-dev libgtk-3-dev
```

## Project layout

```
crates/rlogg-core   GUI-independent logic (indexing, tail, parsing, merging, highlighting)
crates/rlogg-app    egui/eframe desktop app, binary `rlogg`
docs/               architecture and roadmap
```

## Vibe coded

This project is openly **vibe coded**: most of the code is written by AI coding agents, guided and
reviewed by a human. Agent instructions live in [`AGENTS.md`](AGENTS.md); the design is in
[`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md).

Contributions – human or agent-assisted – are welcome. Please follow `AGENTS.md`
(fmt, clippy without warnings, tests green).

## License

[MIT](LICENSE)
