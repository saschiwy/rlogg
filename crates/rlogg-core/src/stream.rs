//! Streams: live logs produced by an external process.
//!
//! A stream definition (`streams/*.toml`) names a command. rlogg starts it, appends its standard
//! output to a *spool file* and shows that file as an ordinary [`Source`](crate::source::Source),
//! so indexing, tail, profiles, highlighting, filtering and merging work unchanged
//! (ARCHITECTURE D11). Standard error is kept as status. The process is stopped when the last
//! view of the stream is closed, and the spool file is removed.
//!
//! Spool files are bounded: above `max_size_mb` the oldest three quarters are dropped (the
//! source sees this as a reset and re-indexes).

use std::collections::{BTreeMap, VecDeque};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};

use crate::Notifier;

/// Number of stderr lines kept for display.
const STDERR_LINES: usize = 20;
/// Spool files not touched for this long are left over from crashed instances.
const STALE_SPOOL_AGE: Duration = Duration::from_secs(7 * 24 * 3600);

/// A stream definition (`streams/*.toml`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StreamDef {
    /// Display name.
    pub name: String,
    /// Free text shown in the explorer tooltip.
    pub description: String,
    /// Program to run. Looked up in `PATH`; a relative path with a directory part is relative to
    /// the working directory.
    pub command: String,
    /// Arguments, passed as they are (no shell).
    pub args: Vec<String>,
    /// Working directory, relative to the directory of the definition file (default: that
    /// directory).
    pub cwd: Option<PathBuf>,
    /// Extra environment variables.
    pub env: BTreeMap<String, String>,
    /// Profile used to parse the output (`None` = auto-detect).
    pub profile: Option<String>,
    /// Start the process again when it exits.
    pub restart: bool,
    /// Delay before a restart (milliseconds).
    pub restart_delay_ms: u64,
    /// Maximum spool file size in MiB before old output is dropped.
    pub max_size_mb: u64,
}

impl Default for StreamDef {
    fn default() -> Self {
        Self {
            name: String::new(),
            description: String::new(),
            command: String::new(),
            args: Vec::new(),
            cwd: None,
            env: BTreeMap::new(),
            profile: None,
            restart: false,
            restart_delay_ms: 2000,
            max_size_mb: 512,
        }
    }
}

impl StreamDef {
    /// Working directory of the process; `base` is the directory of the definition file.
    pub fn resolved_cwd(&self, base: Option<&Path>) -> Option<PathBuf> {
        match (&self.cwd, base) {
            (Some(c), Some(b)) if c.is_relative() => Some(b.join(c)),
            (Some(c), _) => Some(c.clone()),
            (None, b) => b.map(Path::to_path_buf),
        }
    }

    /// Program to run. Bare names are looked up in `PATH`; relative paths with a directory
    /// part are resolved against the working directory (std leaves that case unspecified).
    pub fn resolved_command(&self, base: Option<&Path>) -> PathBuf {
        let cmd = Path::new(self.command.trim());
        let has_dir = cmd.components().count() > 1;
        match self.resolved_cwd(base) {
            Some(cwd) if has_dir && cmd.is_relative() => cwd.join(cmd),
            _ => cmd.to_path_buf(),
        }
    }

    /// The command line for display.
    pub fn command_line(&self) -> String {
        let mut s = self.command.clone();
        for a in &self.args {
            s.push(' ');
            if a.is_empty() || a.contains(char::is_whitespace) {
                s.push('"');
                s.push_str(a);
                s.push('"');
            } else {
                s.push_str(a);
            }
        }
        s
    }

    fn max_bytes(&self) -> u64 {
        self.max_size_mb.max(1).saturating_mul(1024 * 1024)
    }
}

/// Example stream written to the streams folder on first start (Linux).
pub const JOURNALD_EXAMPLE: &str = r#"# A stream runs a command and shows its standard output live, like a growing log file.
# See the README ("Streams") for all options.
name = "System journal"
description = "journalctl: the last 1000 entries, then live"
command = "journalctl"
args = ["--follow", "--lines=1000", "--output=short-iso-precise"]
profile = "Syslog ISO"
"#;

/// State of a stream's process.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum StreamState {
    /// Not started yet.
    #[default]
    Starting,
    /// Running with this process id.
    Running {
        /// Process id.
        pid: u32,
    },
    /// The process exited (`code` is `None` when killed by a signal).
    Exited {
        /// Exit code.
        code: Option<i32>,
    },
    /// The process could not be started.
    Failed(String),
}

/// Status of a stream, cheap to clone every frame.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StreamStatus {
    /// Process state.
    pub state: StreamState,
    /// How often the process was started.
    pub starts: u32,
    /// `true` while waiting to restart the process.
    pub restart_pending: bool,
    /// The last lines written to stderr.
    pub stderr: VecDeque<String>,
}

impl StreamStatus {
    /// `true` while the process runs.
    pub fn is_running(&self) -> bool {
        matches!(self.state, StreamState::Running { .. })
    }

    /// A short description of why the stream is not live, if it is not.
    pub fn problem(&self) -> Option<String> {
        let mut msg = match &self.state {
            StreamState::Starting | StreamState::Running { .. } => return None,
            StreamState::Failed(e) => return Some(e.clone()),
            StreamState::Exited { code: Some(c) } => format!("process exited with code {c}"),
            StreamState::Exited { code: None } => "process was terminated".to_string(),
        };
        if let Some(last) = self.stderr.back() {
            msg.push_str(": ");
            msg.push_str(last);
        }
        if self.restart_pending {
            msg.push_str(" (restarting)");
        }
        Some(msg)
    }
}

/// Shared between the [`Feed`] (owned by the source) and its thread.
struct Shared {
    def: Mutex<StreamDef>,
    base_dir: Option<PathBuf>,
    status: Mutex<StreamStatus>,
    child: Mutex<Option<Child>>,
    /// Process group of the current process (Unix; 0 = none), so helpers it started (e.g. by
    /// a wrapper script) are stopped too.
    group: AtomicU32,
    stop: AtomicBool,
    restart: AtomicBool,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The process side of a stream source. Dropping it stops the process.
pub(crate) struct Feed {
    shared: Arc<Shared>,
}

static NEXT_SPOOL: AtomicU64 = AtomicU64::new(1);
static CLEANED: AtomicBool = AtomicBool::new(false);

impl Feed {
    /// Create the spool file and start the process in a background thread.
    ///
    /// `reset` is the source's reset flag: the feed raises it whenever it rewrites the spool
    /// file (restart, size limit), so the source re-indexes.
    pub(crate) fn start(
        def: StreamDef,
        base_dir: Option<PathBuf>,
        spool_dir: &Path,
        reset: Arc<AtomicBool>,
        notifier: Notifier,
    ) -> (Self, PathBuf) {
        let stem = crate::config::file_name_for(&def.name);
        let stem = stem.trim_end_matches(".toml");
        let spool = spool_dir.join(format!(
            "{stem}-{}-{}.log",
            std::process::id(),
            NEXT_SPOOL.fetch_add(1, Ordering::Relaxed)
        ));
        let shared = Arc::new(Shared {
            def: Mutex::new(def),
            base_dir,
            status: Mutex::new(StreamStatus::default()),
            child: Mutex::new(None),
            group: AtomicU32::new(0),
            stop: AtomicBool::new(false),
            restart: AtomicBool::new(false),
        });
        // Created here (cheap) so the source finds the file on its first look.
        let file = std::fs::create_dir_all(spool_dir).and_then(|()| {
            File::options()
                .read(true)
                .write(true)
                .create(true)
                .truncate(true)
                .open(&spool)
        });
        match file {
            Ok(file) => {
                let sh = Arc::clone(&shared);
                let path = spool.clone();
                let dir = spool_dir.to_path_buf();
                std::thread::Builder::new()
                    .name("rlogg-stream".into())
                    .spawn(move || {
                        if !CLEANED.swap(true, Ordering::Relaxed) {
                            remove_stale_spools(&dir, &path);
                        }
                        run(&sh, file, &reset, &notifier);
                        if let Err(e) = std::fs::remove_file(&path) {
                            tracing::debug!("cannot remove spool {}: {e}", path.display());
                        }
                    })
                    .expect("spawn stream thread");
            }
            Err(e) => {
                lock(&shared.status).state =
                    StreamState::Failed(format!("cannot create {}: {e}", spool.display()));
            }
        }
        (Self { shared }, spool)
    }

    pub(crate) fn def(&self) -> StreamDef {
        lock(&self.shared.def).clone()
    }

    pub(crate) fn status(&self) -> StreamStatus {
        lock(&self.shared.status).clone()
    }

    /// Stop the process, clear the output and start again.
    pub(crate) fn restart(&self) {
        self.shared.restart.store(true, Ordering::Release);
        kill(&self.shared);
    }

    /// Use a changed definition; restarts the process if anything changed.
    pub(crate) fn update(&self, def: StreamDef) {
        let changed = {
            let mut cur = lock(&self.shared.def);
            let changed = *cur != def;
            *cur = def;
            changed
        };
        if changed {
            self.restart();
        }
    }
}

impl Drop for Feed {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        kill(&self.shared);
    }
}

fn kill(shared: &Shared) {
    #[cfg(unix)]
    {
        let group = shared.group.load(Ordering::Acquire);
        if group != 0 {
            use nix::sys::signal::{Signal, killpg};
            // the group may already be gone; nothing to do then
            let _ = killpg(nix::unistd::Pid::from_raw(group as i32), Signal::SIGTERM);
        }
    }
    if let Some(c) = lock(&shared.child).as_mut()
        && let Err(e) = c.kill()
    {
        tracing::debug!("cannot kill stream process: {e}");
    }
}

/// Default directory for spool files (OS cache dir, else the temp dir).
pub fn default_spool_dir() -> PathBuf {
    directories::ProjectDirs::from("", "", "rlogg").map_or_else(
        || std::env::temp_dir().join("rlogg-streams"),
        |d| d.cache_dir().join("streams"),
    )
}

/// Remove spool files left over by crashed instances.
fn remove_stale_spools(dir: &Path, own: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let now = SystemTime::now();
    for e in entries.filter_map(Result::ok) {
        let p = e.path();
        let stale = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| now.duration_since(t).ok())
            .is_some_and(|age| age > STALE_SPOOL_AGE);
        if stale && p != own && p.extension().is_some_and(|x| x == "log") {
            let _ = std::fs::remove_file(&p);
        }
    }
}

fn spawn(def: &StreamDef, base: Option<&Path>) -> io::Result<Child> {
    if def.command.trim().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "no `command` configured",
        ));
    }
    let mut cmd = Command::new(def.resolved_command(base));
    cmd.args(&def.args)
        .envs(&def.env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(cwd) = def.resolved_cwd(base) {
        cmd.current_dir(cwd);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.spawn()
}

/// The stream thread: start the process, copy its output, restart as configured.
fn run(shared: &Arc<Shared>, mut out: File, reset: &AtomicBool, notifier: &Notifier) {
    let mut len = 0u64;
    loop {
        if shared.stop.load(Ordering::Acquire) {
            return;
        }
        let def = lock(&shared.def).clone();
        match spawn(&def, shared.base_dir.as_deref()) {
            Ok(mut child) => {
                let stdout = child.stdout.take();
                let stderr = child.stderr.take();
                {
                    let mut st = lock(&shared.status);
                    st.state = StreamState::Running { pid: child.id() };
                    st.starts += 1;
                    st.restart_pending = false;
                    st.stderr.clear();
                }
                shared.group.store(child.id(), Ordering::Release);
                *lock(&shared.child) = Some(child);
                if shared.stop.load(Ordering::Acquire) || shared.restart.load(Ordering::Acquire) {
                    kill(shared); // requested while starting
                }
                notifier();
                if let Some(err) = stderr {
                    let sh = Arc::clone(shared);
                    let n = Arc::clone(notifier);
                    let _ = std::thread::Builder::new()
                        .name("rlogg-stream-err".into())
                        .spawn(move || read_stderr(&sh, err, &n));
                }
                if let Some(stdout) = stdout {
                    copy_output(shared, stdout, &mut out, &mut len, &def, reset);
                }
                let code = wait_exit(shared);
                lock(&shared.status).state = StreamState::Exited { code };
                tracing::info!(stream = %def.name, ?code, "stream process ended");
            }
            Err(e) => {
                let msg = format!("cannot start `{}`: {e}", def.command);
                tracing::warn!(stream = %def.name, "{msg}");
                lock(&shared.status).state = StreamState::Failed(msg);
            }
        }
        notifier();

        // what next: stop, restart on request (fresh output), automatic restart or idle
        let auto = def.restart && !shared.restart.load(Ordering::Acquire);
        lock(&shared.status).restart_pending = auto;
        let deadline = Instant::now() + Duration::from_millis(def.restart_delay_ms);
        loop {
            if shared.stop.load(Ordering::Acquire) {
                return;
            }
            if shared.restart.swap(false, Ordering::AcqRel) {
                if let Err(e) = clear(&mut out) {
                    tracing::warn!("cannot clear spool file: {e}");
                }
                len = 0;
                reset.store(true, Ordering::Release);
                break;
            }
            if auto && Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// Copy stdout to the spool file until EOF (or stop/restart), keeping the file below the
/// size limit.
///
/// Reading happens in a helper thread: a process started by the child can keep the pipe open
/// after the child was killed, and the stream must not hang on it.
fn copy_output(
    shared: &Shared,
    stdout: impl Read + Send + 'static,
    out: &mut File,
    len: &mut u64,
    def: &StreamDef,
    reset: &AtomicBool,
) {
    let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(16);
    let spawned = std::thread::Builder::new()
        .name("rlogg-stream-out".into())
        .spawn(move || read_chunks(stdout, &tx));
    if let Err(e) = spawned {
        tracing::warn!("cannot start stream reader: {e}");
        return;
    }
    let max = def.max_bytes();
    loop {
        let chunk = match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(c) => c,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if shared.stop.load(Ordering::Acquire) || shared.restart.load(Ordering::Acquire) {
                    return;
                }
                continue;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        };
        if let Err(e) = out.write_all(&chunk) {
            // keep draining stdout so the process does not block on a full pipe
            tracing::warn!("cannot write spool file: {e}");
            continue;
        }
        *len += chunk.len() as u64;
        if *len > max {
            match compact(out, *len, max / 4) {
                Ok(new_len) => *len = new_len,
                Err(e) => {
                    tracing::warn!("cannot shrink spool file: {e}");
                    if clear(out).is_ok() {
                        *len = 0;
                    }
                }
            }
            reset.store(true, Ordering::Release);
        }
    }
}

fn read_chunks(mut stdout: impl Read, tx: &mpsc::SyncSender<Vec<u8>>) {
    let mut buf = vec![0; 64 * 1024];
    loop {
        match stdout.read(&mut buf) {
            Ok(0) => return,
            Ok(n) => {
                if tx.send(buf[..n].to_vec()).is_err() {
                    return; // the stream moved on
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => {
                tracing::debug!("stream read error: {e}");
                return;
            }
        }
    }
}

/// Wait for the current child to exit (killing it on stop/restart) and take it.
fn wait_exit(shared: &Shared) -> Option<i32> {
    loop {
        {
            let mut guard = lock(&shared.child);
            let child = guard.as_mut()?;
            match child.try_wait() {
                Ok(Some(status)) => {
                    *guard = None;
                    return status.code();
                }
                Ok(None) => {
                    if shared.stop.load(Ordering::Acquire) || shared.restart.load(Ordering::Acquire)
                    {
                        let _ = child.kill();
                    }
                }
                Err(e) => {
                    tracing::debug!("cannot wait for stream process: {e}");
                    *guard = None;
                    return None;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn read_stderr(shared: &Shared, err: impl Read, notifier: &Notifier) {
    let mut reader = BufReader::new(err);
    let mut line = Vec::new();
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => {
                let text = String::from_utf8_lossy(&line).trim_end().to_string();
                if text.is_empty() {
                    continue;
                }
                tracing::debug!("stream stderr: {text}");
                let mut st = lock(&shared.status);
                if st.stderr.len() >= STDERR_LINES {
                    st.stderr.pop_front();
                }
                st.stderr.push_back(text);
                drop(st);
                notifier();
            }
        }
    }
}

fn clear(out: &mut File) -> io::Result<()> {
    out.set_len(0)?;
    out.seek(SeekFrom::Start(0))?;
    Ok(())
}

/// Keep only the last `keep` bytes of the file (starting at a line start), in place.
/// Returns the new length; the write position is at its end.
fn compact(out: &mut File, len: u64, keep: u64) -> io::Result<u64> {
    let mut from = len.saturating_sub(keep);
    // cut at the next line start so the first kept line is complete
    let mut buf = vec![0; 1024 * 1024];
    out.seek(SeekFrom::Start(from))?;
    let n = read_full(out, &mut buf)?;
    if let Some(i) = memchr::memchr(b'\n', &buf[..n]) {
        from += i as u64 + 1;
    }
    let mut read_pos = from;
    let mut write_pos = 0u64;
    while read_pos < len {
        out.seek(SeekFrom::Start(read_pos))?;
        let want = ((len - read_pos) as usize).min(buf.len());
        let n = read_full(out, &mut buf[..want])?;
        if n == 0 {
            break;
        }
        out.seek(SeekFrom::Start(write_pos))?;
        out.write_all(&buf[..n])?;
        read_pos += n as u64;
        write_pos += n as u64;
    }
    out.set_len(write_pos)?;
    out.seek(SeekFrom::Start(write_pos))?;
    Ok(write_pos)
}

fn read_full(f: &mut File, buf: &mut [u8]) -> io::Result<usize> {
    let mut done = 0;
    while done < buf.len() {
        match f.read(&mut buf[done..]) {
            Ok(0) => break,
            Ok(n) => done += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn def_defaults_and_paths() {
        let def: StreamDef =
            toml::from_str("name = \"x\"\ncommand = \"./bridge\"\nunknown = 1\n").expect("parses");
        assert_eq!(def.max_size_mb, 512);
        assert!(!def.restart);
        let base = Path::new("/cfg/streams");
        assert_eq!(def.resolved_cwd(Some(base)), Some(base.to_path_buf()));
        assert_eq!(
            def.resolved_command(Some(base)),
            Path::new("/cfg/streams").join("bridge")
        );
        let bare = StreamDef {
            command: "journalctl".into(),
            args: vec!["-f".into(), "a b".into()],
            cwd: Some("sub".into()),
            ..StreamDef::default()
        };
        assert_eq!(bare.resolved_command(Some(base)), Path::new("journalctl"));
        assert_eq!(bare.resolved_cwd(Some(base)), Some(base.join("sub")));
        assert_eq!(bare.command_line(), "journalctl -f \"a b\"");
    }

    #[test]
    fn journald_example_parses() {
        let def: StreamDef = toml::from_str(JOURNALD_EXAMPLE).expect("parses");
        assert_eq!(def.command, "journalctl");
        assert_eq!(def.profile.as_deref(), Some("Syslog ISO"));
        let p = crate::profile::compiled_builtins();
        assert!(p.iter().any(|p| Some(p.name()) == def.profile.as_deref()));
    }

    #[test]
    fn compact_keeps_complete_tail() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.log");
        let mut f = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&path)
            .unwrap();
        let text: String = (0..100)
            .map(|i| format!("line {i:03}\n"))
            .collect::<Vec<_>>()
            .concat();
        f.write_all(text.as_bytes()).unwrap();
        let len = compact(&mut f, text.len() as u64, 25).unwrap();
        f.write_all(b"next\n").unwrap();
        drop(f);
        let back = std::fs::read_to_string(&path).unwrap();
        assert_eq!(len as usize, back.len() - 5);
        assert!(back.starts_with("line 0"), "{back}");
        assert!(back.ends_with("line 099\nnext\n"));
        assert!(back.len() <= 30 + 5);
    }

    #[test]
    fn problem_text() {
        let mut st = StreamStatus::default();
        assert_eq!(st.problem(), None);
        st.state = StreamState::Exited { code: Some(2) };
        st.stderr.push_back("connection refused".into());
        assert_eq!(
            st.problem().as_deref(),
            Some("process exited with code 2: connection refused")
        );
        st.restart_pending = true;
        assert!(st.problem().unwrap().ends_with("(restarting)"));
    }
}
