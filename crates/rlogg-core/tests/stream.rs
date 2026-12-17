//! Streams: real child processes feeding a source.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rlogg_core::Notifier;
use rlogg_core::source::{Source, SourceInfo, SourceOptions};
use rlogg_core::stream::{StreamDef, StreamState, StreamStatus};

fn notifier() -> Notifier {
    Arc::new(|| {})
}

fn fast() -> SourceOptions {
    SourceOptions {
        poll_interval: Duration::from_millis(10),
        encoding: None,
    }
}

/// A stream running `script` in the platform shell.
fn shell(name: &str, script: &str) -> StreamDef {
    #[cfg(windows)]
    let (command, args) = ("cmd", vec!["/C".to_string(), script.to_string()]);
    #[cfg(not(windows))]
    let (command, args) = ("sh", vec!["-c".to_string(), script.to_string()]);
    StreamDef {
        name: name.into(),
        command: command.into(),
        args,
        restart_delay_ms: 50,
        ..StreamDef::default()
    }
}

/// Print `a`, `b`, `c` on separate lines.
fn abc() -> &'static str {
    if cfg!(windows) {
        "echo a& echo b& echo c"
    } else {
        "printf 'a\\nb\\nc\\n'"
    }
}

/// Print `start`, then wait for a long time.
fn start_then_wait() -> &'static str {
    if cfg!(windows) {
        "echo start& ping -n 60 127.0.0.1 >nul"
    } else {
        "echo start; sleep 60"
    }
}

fn wait_for(src: &Source, what: &str, cond: impl Fn(&SourceInfo) -> bool) -> SourceInfo {
    let start = Instant::now();
    loop {
        let info = src.info();
        if cond(&info) {
            return info;
        }
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "timeout waiting for {what}: {info:?}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn open(def: StreamDef, spool: &Path) -> Arc<Source> {
    Source::open_stream(def, None, spool, fast(), notifier())
}

fn trimmed(lines: Vec<String>) -> Vec<String> {
    lines
        .into_iter()
        .map(|l| l.trim_end().to_string())
        .collect()
}

#[test]
fn output_becomes_lines_and_exit_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let src = open(shell("abc", abc()), dir.path());
    assert_eq!(src.name(), "abc");
    assert!(src.stream_def().is_some());
    let info = wait_for(&src, "exit", |i| {
        i.lines == 3
            && matches!(
                i.stream.as_ref().map(|s| &s.state),
                Some(StreamState::Exited { .. })
            )
    });
    assert_eq!(trimmed(src.read_lines(0, 10)), vec!["a", "b", "c"]);
    let status = info.stream.unwrap();
    assert_eq!(status.state, StreamState::Exited { code: Some(0) });
    assert_eq!(status.starts, 1);
    assert!(info.error.is_some(), "an ended stream is reported");
}

#[test]
fn missing_program_fails_gracefully() {
    let dir = tempfile::tempdir().unwrap();
    let def = StreamDef {
        name: "missing".into(),
        command: "rlogg-definitely-not-a-program".into(),
        ..StreamDef::default()
    };
    let src = open(def, dir.path());
    let info = wait_for(&src, "failure", |i| {
        matches!(
            i.stream.as_ref().map(|s| &s.state),
            Some(StreamState::Failed(_))
        )
    });
    assert!(info.error.unwrap().contains("cannot start"));
    assert_eq!(info.lines, 0);

    let empty = open(StreamDef::default(), dir.path());
    let info = wait_for(&empty, "failure", |i| i.error.is_some());
    assert!(info.error.unwrap().contains("command"));
}

#[test]
fn stderr_is_kept_as_status() {
    let dir = tempfile::tempdir().unwrap();
    let script = if cfg!(windows) {
        "echo out& echo broken pipe 1>&2& exit /b 3"
    } else {
        "echo out; echo 'broken pipe' >&2; exit 3"
    };
    let src = open(shell("err", script), dir.path());
    let info = wait_for(&src, "exit with stderr", |i| {
        i.lines == 1
            && i.stream
                .as_ref()
                .is_some_and(|s| !s.is_running() && s.starts == 1 && !s.stderr.is_empty())
    });
    assert_eq!(
        trimmed(src.read_lines(0, 10)),
        vec!["out"],
        "stderr is not in the log"
    );
    let status = info.stream.unwrap();
    assert_eq!(status.state, StreamState::Exited { code: Some(3) });
    assert!(info.error.unwrap().contains("broken pipe"));
}

#[test]
fn automatic_restart_appends() {
    let dir = tempfile::tempdir().unwrap();
    let def = StreamDef {
        restart: true,
        ..shell("again", abc())
    };
    let src = open(def, dir.path());
    let info = wait_for(&src, "two runs", |i| {
        i.lines >= 6 && i.stream.as_ref().is_some_and(|s| s.starts >= 2)
    });
    assert!(info.lines >= 6);
    assert_eq!(
        trimmed(src.read_lines(0, 6)),
        vec!["a", "b", "c", "a", "b", "c"]
    );
}

#[test]
fn reload_restarts_with_fresh_output() {
    let dir = tempfile::tempdir().unwrap();
    let src = open(shell("long", start_then_wait()), dir.path());
    let first = wait_for(&src, "start", |i| {
        i.lines == 1 && i.stream.as_ref().is_some_and(StreamStatus::is_running)
    });
    src.reload();
    let info = wait_for(&src, "restart", |i| {
        i.generation > first.generation
            && i.lines == 1
            && i.stream
                .as_ref()
                .is_some_and(|s| s.starts == 2 && s.is_running())
    });
    assert_eq!(trimmed(src.read_lines(0, 5)), vec!["start"]);
    assert!(info.error.is_none(), "{info:?}");
}

#[test]
fn dropping_the_source_stops_the_process_and_removes_the_spool() {
    let dir = tempfile::tempdir().unwrap();
    let src = open(shell("long", start_then_wait()), dir.path());
    wait_for(&src, "start", |i| i.lines == 1);
    let spool = src.path().to_path_buf();
    assert!(spool.starts_with(dir.path()));
    assert!(spool.exists());
    drop(src);
    let start = Instant::now();
    while spool.exists() {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "spool file not removed"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn size_limit_drops_old_output() {
    let dir = tempfile::tempdir().unwrap();
    // ~3 MiB of numbered lines with a 1 MiB limit
    let script = if cfg!(windows) {
        "for /L %i in (0,1,59999) do @echo line %i ................................"
    } else {
        "i=0; while [ $i -lt 60000 ]; do echo \"line $i ................................\"; i=$((i+1)); done"
    };
    let def = StreamDef {
        max_size_mb: 1,
        ..shell("big", script)
    };
    let src = open(def, dir.path());
    let info = wait_for(&src, "end of output", |i| {
        i.stream
            .as_ref()
            .is_some_and(|s| !s.is_running() && s.starts == 1)
            && i.initial_done
            && i.lines > 0
            && src
                .read_lines(i.lines - 1, 1)
                .first()
                .is_some_and(|l| l.starts_with("line 59999"))
    });
    assert!(info.total_bytes <= 1024 * 1024, "{info:?}");
    assert!(info.lines < 60_000);
    let first = src.read_lines(0, 1);
    assert!(
        first[0].starts_with("line "),
        "first kept line is complete: {first:?}"
    );
}

#[test]
fn changed_definition_restarts() {
    let dir = tempfile::tempdir().unwrap();
    let src = open(shell("long", start_then_wait()), dir.path());
    wait_for(&src, "start", |i| i.lines == 1);
    let mut def = src.stream_def().unwrap();
    def.name = "renamed".into();
    src.update_stream(def);
    wait_for(&src, "restart", |i| {
        i.stream
            .as_ref()
            .is_some_and(|s| s.starts == 2 && s.is_running())
    });
    assert_eq!(src.name(), "renamed");
}
