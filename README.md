# rlogg

**A modern, fast log viewer for Windows and Linux, written in Rust.**

![Two log files merged by timestamp](docs/screenshots/merged-view.png)

rlogg is built with [egui](https://github.com/emilk/egui) and runs natively on **Windows** and
**Linux (Wayland and X11)**. It stays smooth with multi-gigabyte log files: files are indexed in
the background at several GB/s and only the visible rows are ever parsed.

> **Status: early, but usable.** All core features below are implemented and tested. It is
> vibe coded (see below) – please report anything odd. Progress: [`docs/ROADMAP.md`](docs/ROADMAP.md).

## Features

- **Live tail** – follow growing files, switchable per tab (**● Live / ⏸ Paused**). Truncated and
  rotated files are detected and re-read. Scrolling up stops following, `End` resumes.
- **Table view** – lines are split into columns by regex **format profiles** with named capture
  groups. Built-in profiles for Log4j/Logback, spdlog, generic `timestamp level message`, syslog, web
  access logs and more are **auto-detected**. Multi-line records (stack traces) stay together.
- **Column control** – click a header to sort (asc → desc → off; levels sort by severity, numbers
  numerically), drag headers to reorder, drag edges to resize (double-click to auto-fit),
  hide/show columns via right-click or the *Columns* menu.
- **Highlighters** – named, toggleable rule sets: match text or regex, color the whole row or just
  the match, restrict to a column, bold/italic/underline – or use a rule to **hide** or
  **show only** matching records. Edited in the app with live preview.
- **File explorer** – add whole folders (watched, with glob filters like `*.log;*.txt`, optionally
  recursive) or single files; drag & drop works too.
- **Streams** – show the live output of any command as a log: `journalctl -f`, a small bridge
  app that receives log messages via gRPC/MQTT/serial, `docker logs -f` … Defined in a TOML file,
  started on demand, mergeable with files, same profiles and highlighters.
- **Single or merged view** – open one file, or tick several and open them **interleaved by
  timestamp**, with a `source` column and a color tag per file.
- **Search & filter** – text/regex search with match navigation and markers in the scrollbar,
  “Filter” mode to show only matches, column filters such as `level ≥ WARN`, and quick actions
  from the row context menu (“Show only …”, “Hide …”, “Highlight …”).
- **Bookmarks** – mark lines (`M`, `Ctrl+B` or click the left gutter), jump between them (`F2`),
  copy or export them.
- **Details pane** – the complete selected record (e.g. a full stack trace), selectable text.
- **Session restore** – workspace, tabs, column layouts, filters and bookmarks come back on start.
- **Encodings** – UTF-8, UTF-16 LE/BE (BOM or heuristic), Windows-1252/Latin-1, switchable per tab.
- **Themes** – modern dark and light theme, adjustable font size.

| Search, filter & sort | Highlighter editor |
|---|---|
| ![Search and filter](docs/screenshots/search-filter.png) | ![Highlighter editor](docs/screenshots/highlighters.png) |

## Installation

Download the files of the latest [release](https://github.com/saschiwy/rlogg/releases)
(builds of every push to `main` are on the [Build runs](https://github.com/saschiwy/rlogg/actions/workflows/build.yml), section *Artifacts*):

| System | File | Install |
|---|---|---|
| Windows | `rlogg-setup-<version>-x86_64.exe` | run it – per-user install without admin rights, Start menu + optional desktop icon, optional “Open with” / `.log` association, uninstall via *Apps & Features* |
| Windows (portable) | `rlogg-windows-x86_64.zip` | unzip and start `rlogg.exe` |
| Debian / Ubuntu | `rlogg_<version>-1_amd64.deb` | `sudo apt install ./rlogg_<version>-1_amd64.deb` – menu entry and icon |
| other Linux | `rlogg-linux-x86_64.tar.gz` | unpack, then `./install.sh` (menu entry, no root) or `./install.sh --desktop` (also a desktop icon); `./install.sh --uninstall` removes it |

The installers are not code-signed yet, so Windows SmartScreen may ask once (*More info → Run anyway*).

**From source:** requires a recent stable Rust toolchain ([rustup](https://rustup.rs)).

```sh
git clone https://github.com/saschiwy/rlogg
cd rlogg
cargo run --release -p rlogg-app -- /var/log/syslog ~/logs/
```

On Linux you need the usual GUI development packages, e.g. on Debian/Ubuntu:

```sh
sudo apt install libxkbcommon-dev libwayland-dev libxcb-render0-dev \
  libxcb-shape0-dev libxcb-xfixes0-dev libgtk-3-dev
```

Packages can be built locally with `cargo deb -p rlogg-app` (Debian) and
`iscc installer/windows/rlogg.iss` (Windows, [Inno Setup](https://jrsoftware.org/isinfo.php)).

## Usage

```
rlogg [FILE|FOLDER]...
```

Files open in tabs, folders are added to the explorer. Without arguments the last session is
restored. Rendering uses wgpu and falls back to OpenGL; `RLOGG_RENDERER=glow` forces OpenGL.
`RLOGG_LOG=debug` enables diagnostic output.

### Keyboard shortcuts

| Keys | Action |
|---|---|
| `Ctrl+O` / `Ctrl+W` | Open files / close tab |
| `Ctrl+Tab`, `Ctrl+Shift+Tab` | Next / previous tab |
| `Ctrl+F` | Search; `Enter` / `Shift+Enter` next / previous match |
| `F3` / `Shift+F3` | Next / previous match |
| `Ctrl+T` | Toggle tail (live / paused) |
| `↑ ↓ PgUp PgDn Home End` | Move selection (`Shift` extends), `End` follows the tail |
| `Ctrl+C`, `Ctrl+A` | Copy selected lines, select all |
| `M` or `Ctrl+B` | Toggle bookmark |
| `F2` / `Shift+F2` | Next / previous bookmark |
| `Enter` / `Esc` | Toggle / close the details pane |
| `Ctrl+Plus` / `Ctrl+Minus` | Font size |

## Configuration

Configuration is plain TOML in the OS config directory – `~/.config/rlogg/` on Linux,
`%APPDATA%\rlogg\config\` on Windows (override with `RLOGG_CONFIG_DIR`). Files are reloaded
automatically when they change; *Tools → Open config folder* opens the directory.

```
config.toml        settings (theme, font size, poll interval, default folder glob)
profiles/*.toml    your format profiles (override built-ins with the same name)
rules/*.toml       highlighter rule sets
streams/*.toml     streams: commands whose output is shown live
session.toml       last workspace and tabs (written by rlogg)
```

A **format profile** (*Tools → Format profiles…* has an editor with live preview):

```toml
name = "My App"
globs = ["myapp*.log"]          # optional: prefer this profile for matching file names
# every named group becomes a column
regex = '^(?<time>\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}\.\d{3}) \[(?<level>\w+)\] (?<logger>\S+) - (?<message>.*)$'
multiline = true                # lines not matching the regex belong to the previous record
column_order = ["time", "level", "message"]   # optional default order of new views
hidden = ["logger"]             # optional: hidden by default (Columns menu shows them)

[timestamp]                     # needed for merging files and time sorting
column = "time"
format = "auto"                 # ISO-like auto-detection, "epoch_ms", or a chrono format
                                # such as "%d/%b/%Y:%H:%M:%S %z"
```

A **highlighter rule set** (*Tools → Highlighters…*):

```toml
name = "Log levels"
enabled = true                  # active by default in new tabs
profiles = []                   # optionally only for these profiles

[[rule]]
pattern = '^(?:ERROR|FATAL)$'
regex = true
column = "level"                # omit to match anywhere in the record
scope = "row"                   # "row" or "match"
style = { fg = "#ff6b6b", bold = true }

[[rule]]
pattern = "timeout"
scope = "match"
style = { bg = "#b9770e66" }    # #rrggbbaa

[[rule]]
pattern = "healthcheck"
action = "hide"                 # "highlight" (default), "hide" or "show-only"
```

Rules are evaluated top to bottom: the first matching *row* rule colors the row, *match* rules
color the matched text.

### Streams

A **stream** runs a command and shows its standard output live, like a growing log file. Each
`streams/*.toml` file defines one; they appear in the explorer under *Streams* (*Tools → Open
streams folder*). Click one to start it – the process stops when its last tab is closed. Streams
can be ticked together with files for a merged view, and use profiles, highlighters, filters and
search like any file. On Linux a *System journal* example is created on first start.

```toml
name = "Sensor bridge"
description = "gRPC log receiver"   # optional, shown as tooltip
command = "./sensor-bridge"         # a program in PATH, or a path (relative: to `cwd`)
args = ["--port", "50051"]          # passed as they are, no shell
cwd = "bridges"                     # optional, relative to the streams folder (default)
env = { RUST_LOG = "info" }         # optional extra environment variables
profile = "Syslog ISO"              # optional: profile for the output (default: auto-detect)
restart = true                      # start again when the process exits (default false)
restart_delay_ms = 2000
max_size_mb = 512                   # output kept on disk; older output is dropped above this
```

To connect rlogg to a custom source, write a small program that receives the messages and prints
**one line per message** to stdout, ideally starting with an ISO timestamp so streams merge with
files (e.g. `2026-12-16T10:15:30.123+01:00 host app[42]: message`). Flush stdout after each line
(Python: `print(..., flush=True)`). stderr is not shown in the log but in the status bar, and
*File → Reload file* restarts the command with empty output. Output is spooled to the OS cache
directory and deleted when the stream is closed.

## Performance

Measured on a generated 2 GB Log4j file (21.7 M lines) on a 32-thread desktop
(`cargo run --release -p rlogg-core --example bench_index -- big.log 2048`):

| Step | Time |
|---|---|
| Line index (file usable) | 0.4 s (≈ 5 GB/s), 168 MB index |
| Read 60 lines anywhere | < 0.1 ms |
| Record index (multi-line + timestamps) | 6.7 s, in the background |
| Search filter over all records | 17 s, partial results appear immediately |
| Sort 20 M records by level | 15 s |
| UI frame time during all of the above | median < 1 ms, max 33 ms |

The UI frame times come from `cargo run --release -p rlogg-app --example bench_ui -- big.log`.

## Project layout

```
crates/rlogg-core   GUI-independent logic (indexing, tail, profiles, merge, rules, filters)
crates/rlogg-app    egui/eframe desktop app, binary `rlogg`
docs/               architecture, roadmap, screenshots
```

Run the checks with `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`
and `cargo test --workspace`. `cargo run -p rlogg-app --example screenshots -- <dir>` renders the
real UI headlessly into PNGs (works with a software Vulkan driver such as lavapipe);
`cargo run -p rlogg-app --example preview -- out.png my.log --rules my-rules.toml` renders one
of your own files with extra rule sets.

## Vibe coded

This project is openly **vibe coded**: most of the code is written by AI coding agents, guided and
reviewed by a human. Agent instructions live in [`AGENTS.md`](AGENTS.md); the design is in
[`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md).

Contributions – human or agent-assisted – are welcome. Please follow `AGENTS.md`
(fmt, clippy without warnings, tests green).

## License

[MIT](LICENSE)
