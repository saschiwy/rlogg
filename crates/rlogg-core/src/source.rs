//! A log file on disk: line-offset index, background indexing and tailing.
//!
//! Files are never loaded into memory. A background thread scans the file in large chunks for
//! newlines and records the byte offset of every line start (`LineIndex`). Lines are read on
//! demand with positioned reads. The same thread polls the open handle for growth (tail),
//! truncation and rotation.

use std::fs::File;
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock, Weak};
use std::time::{Duration, Instant};

use crate::Notifier;
use crate::encoding::{Encoding, trim_line_end};
use crate::stream::{Feed, StreamDef, StreamStatus};

/// Maximum bytes of a single line returned for display; longer lines are cut.
pub const DISPLAY_LINE_LIMIT: usize = 32 * 1024;
/// Maximum bytes of a single line used for parsing/filtering in background scans.
pub const SCAN_LINE_LIMIT: usize = 1024 * 1024;

const CHUNK: usize = 16 * 1024 * 1024;

/// Byte offsets of all line starts of a file.
#[derive(Debug, Clone)]
pub struct LineIndex {
    /// `starts[0]` is the content start (after a BOM); one more entry per newline.
    starts: Vec<u64>,
    /// Number of bytes indexed so far (absolute file offset).
    end: u64,
}

impl LineIndex {
    /// Empty index for content starting at `content_start`.
    pub fn new(content_start: u64) -> Self {
        Self {
            starts: vec![content_start],
            end: content_start,
        }
    }

    /// Number of lines, including an unterminated last line.
    pub fn len(&self) -> u64 {
        let n = self.starts.len() as u64;
        if self.starts.last() == Some(&self.end) {
            n - 1
        } else {
            n
        }
    }

    /// `true` if there are no lines.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Number of lines terminated by a newline.
    pub fn complete_len(&self) -> u64 {
        self.starts.len() as u64 - 1
    }

    /// Indexed byte length (absolute offset).
    pub fn end(&self) -> u64 {
        self.end
    }

    /// Byte range of line `i` including its line terminator.
    pub fn line_range(&self, i: u64) -> Range<u64> {
        let i = i as usize;
        let start = self.starts[i];
        let end = self.starts.get(i + 1).copied().unwrap_or(self.end);
        start..end
    }

    /// Append a scanned chunk that starts exactly at `self.end()`.
    pub fn push_chunk(&mut self, encoding: Encoding, buf: &[u8]) {
        let base = self.end;
        encoding.for_each_line_end(buf, |e| self.starts.push(base + e as u64));
        self.end = base + buf.len() as u64;
    }

    /// Append already computed line starts.
    fn extend(&mut self, starts: &[u64], new_end: u64) {
        self.starts.extend_from_slice(starts);
        self.end = new_end;
    }

    /// Approximate heap usage in bytes.
    pub fn memory_bytes(&self) -> usize {
        self.starts.capacity() * std::mem::size_of::<u64>()
    }
}

/// Options for opening a [`Source`].
#[derive(Debug, Clone)]
pub struct SourceOptions {
    /// How often the file is checked for changes.
    pub poll_interval: Duration,
    /// Force an encoding instead of detecting it.
    pub encoding: Option<Encoding>,
}

impl Default for SourceOptions {
    fn default() -> Self {
        Self {
            poll_interval: Duration::from_millis(250),
            encoding: None,
        }
    }
}

/// Snapshot of a source's state, cheap to obtain every frame.
#[derive(Debug, Clone, Default)]
pub struct SourceInfo {
    /// Incremented whenever the content was reset (truncation, rotation, encoding change).
    pub generation: u64,
    /// Number of lines (including an unterminated last line).
    pub lines: u64,
    /// Number of newline-terminated lines.
    pub complete_lines: u64,
    /// Bytes indexed so far.
    pub indexed_bytes: u64,
    /// File size at the last check.
    pub total_bytes: u64,
    /// Encoding in use.
    pub encoding: Encoding,
    /// `true` once the initial indexing pass has caught up with the file size.
    pub initial_done: bool,
    /// Last error (e.g. file not found, stream process exited), if any.
    pub error: Option<String>,
    /// Process status if this source is a stream.
    pub stream: Option<StreamStatus>,
    /// Approximate memory used by the line index.
    pub index_memory: usize,
}

impl SourceInfo {
    /// Indexing progress 0.0..=1.0.
    pub fn progress(&self) -> f32 {
        if self.total_bytes == 0 {
            1.0
        } else {
            (self.indexed_bytes as f64 / self.total_bytes as f64).min(1.0) as f32
        }
    }
}

struct State {
    file: Option<same_file::Handle>,
    encoding: Encoding,
    index: LineIndex,
    generation: u64,
    total_bytes: u64,
    initial_done: bool,
    error: Option<String>,
}

/// A log file being indexed and tailed in the background.
///
/// A *stream* source shows the spool file that a [`Feed`] fills with a process's output.
pub struct Source {
    id: u64,
    path: PathBuf,
    state: RwLock<State>,
    reset_requested: Arc<AtomicBool>,
    encoding_override: Mutex<Option<Encoding>>,
    stream: Option<Feed>,
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

impl Source {
    /// Open `path` and start indexing/tailing it in a background thread.
    ///
    /// The thread ends shortly after the last `Arc<Source>` is dropped.
    pub fn open(path: impl Into<PathBuf>, options: SourceOptions, notifier: Notifier) -> Arc<Self> {
        Self::start(path.into(), options, notifier, None, Arc::default())
    }

    /// Run the stream `def` and show its output. The spool file is created in `spool_dir`;
    /// `base_dir` (the directory of the definition file) resolves relative paths.
    ///
    /// The process is stopped and the spool file removed after the last `Arc<Source>` is
    /// dropped.
    pub fn open_stream(
        def: StreamDef,
        base_dir: Option<PathBuf>,
        spool_dir: &Path,
        options: SourceOptions,
        notifier: Notifier,
    ) -> Arc<Self> {
        let reset = Arc::new(AtomicBool::new(false));
        let (feed, spool) = Feed::start(
            def,
            base_dir,
            spool_dir,
            Arc::clone(&reset),
            Arc::clone(&notifier),
        );
        Self::start(spool, options, notifier, Some(feed), reset)
    }

    fn start(
        path: PathBuf,
        options: SourceOptions,
        notifier: Notifier,
        stream: Option<Feed>,
        reset_requested: Arc<AtomicBool>,
    ) -> Arc<Self> {
        let source = Arc::new(Source {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            path,
            state: RwLock::new(State {
                file: None,
                encoding: options.encoding.unwrap_or_default(),
                index: LineIndex::new(0),
                generation: 0,
                total_bytes: 0,
                initial_done: false,
                error: None,
            }),
            reset_requested,
            encoding_override: Mutex::new(options.encoding),
            stream,
        });
        let weak = Arc::downgrade(&source);
        let poll = options.poll_interval;
        std::thread::Builder::new()
            .name("rlogg-source".into())
            .spawn(move || worker(&weak, poll, &notifier))
            .expect("spawn source thread");
        source
    }

    /// Unique id of this source instance.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Path of the file (the spool file for a stream).
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// File name (or stream name) for display.
    pub fn name(&self) -> String {
        if let Some(f) = &self.stream {
            return f.def().name;
        }
        self.path.file_name().map_or_else(
            || self.path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        )
    }

    /// The stream definition, if this source is a stream.
    pub fn stream_def(&self) -> Option<StreamDef> {
        self.stream.as_ref().map(Feed::def)
    }

    /// Use a changed stream definition (restarts the process if it differs).
    pub fn update_stream(&self, def: StreamDef) {
        if let Some(f) = &self.stream {
            f.update(def);
        }
    }

    /// Current state snapshot.
    pub fn info(&self) -> SourceInfo {
        let stream = self.stream.as_ref().map(Feed::status);
        let s = self.read_state();
        let error = s
            .error
            .clone()
            .or_else(|| stream.as_ref().and_then(StreamStatus::problem));
        SourceInfo {
            generation: s.generation,
            lines: s.index.len(),
            complete_lines: s.index.complete_len(),
            indexed_bytes: s.index.end(),
            total_bytes: s.total_bytes,
            encoding: s.encoding,
            initial_done: s.initial_done,
            error,
            stream,
            index_memory: s.index.memory_bytes(),
        }
    }

    /// Current generation (see [`SourceInfo::generation`]).
    pub fn generation(&self) -> u64 {
        self.read_state().generation
    }

    /// Number of lines (including an unterminated last line).
    pub fn line_count(&self) -> u64 {
        self.read_state().index.len()
    }

    /// Force an encoding (or `None` to detect) and re-index the file.
    pub fn set_encoding(&self, encoding: Option<Encoding>) {
        *self.encoding_override.lock().expect("lock") = encoding;
        self.reset_requested.store(true, Ordering::Release);
    }

    /// The forced encoding, if any.
    pub fn encoding_override(&self) -> Option<Encoding> {
        *self.encoding_override.lock().expect("lock")
    }

    /// Re-read the file from scratch; a stream restarts its process with empty output.
    pub fn reload(&self) {
        match &self.stream {
            Some(f) => f.restart(),
            None => self.reset_requested.store(true, Ordering::Release),
        }
    }

    fn read_state(&self) -> std::sync::RwLockReadGuard<'_, State> {
        self.state
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn write_state(&self) -> std::sync::RwLockWriteGuard<'_, State> {
        self.state
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Read `count` lines starting at line `first` for display (long lines are cut).
    ///
    /// Lines beyond the end are omitted. Read errors yield empty lines.
    pub fn read_lines(&self, first: u64, count: usize) -> Vec<String> {
        self.read_lines_limited(first, count, DISPLAY_LINE_LIMIT, None)
            .unwrap_or_default()
    }

    /// Like [`read_lines`](Self::read_lines) with a custom per-line byte limit. Returns `None`
    /// if `generation` is given and does not match the current one.
    pub fn read_lines_limited(
        &self,
        first: u64,
        count: usize,
        line_limit: usize,
        generation: Option<u64>,
    ) -> Option<Vec<String>> {
        let s = self.read_state();
        if generation.is_some_and(|g| g != s.generation) {
            return None;
        }
        let total = s.index.len();
        if first >= total || count == 0 {
            return Some(Vec::new());
        }
        let last = (first + count as u64).min(total);
        let Some(handle) = s.file.as_ref() else {
            return Some(vec![String::new(); (last - first) as usize]);
        };
        let file = handle.as_file();
        let enc = s.encoding;
        let unit = enc.unit();
        let limit = line_limit / unit * unit;
        let mut out = Vec::with_capacity((last - first) as usize);

        let span = s.index.line_range(first).start..s.index.line_range(last - 1).end;
        let span_len = (span.end - span.start) as usize;
        let any_long = span_len > limit
            && (first..last).any(|i| {
                let r = s.index.line_range(i);
                (r.end - r.start) as usize > limit
            });
        if any_long || span_len > 64 * 1024 * 1024 {
            for i in first..last {
                let r = s.index.line_range(i);
                let len = ((r.end - r.start) as usize).min(limit);
                let mut buf = vec![0; len];
                let n = read_full_at(file, &mut buf, r.start).unwrap_or(0);
                buf.truncate(n);
                let mut line = enc.decode(&buf);
                trim_line_end(&mut line);
                if ((r.end - r.start) as usize) > limit {
                    line.push_str(" …");
                }
                out.push(line);
            }
        } else {
            let mut buf = vec![0; span_len];
            let n = read_full_at(file, &mut buf, span.start).unwrap_or(0);
            buf.truncate(n);
            for i in first..last {
                let r = s.index.line_range(i);
                let a = ((r.start - span.start) as usize).min(buf.len());
                let b = ((r.end - span.start) as usize).min(buf.len());
                let mut line = enc.decode(&buf[a..b]);
                trim_line_end(&mut line);
                out.push(line);
            }
        }
        Some(out)
    }

    /// Open (or re-open) the file and reset the index. Returns `false` on error.
    fn reopen(&self) -> bool {
        let forced = self.encoding_override();
        let opened = same_file::Handle::from_path(&self.path).and_then(|h| {
            let len = h.as_file().metadata()?.len();
            let mut prefix = vec![0; (64 * 1024).min(len as usize)];
            let n = read_full_at(h.as_file(), &mut prefix, 0)?;
            prefix.truncate(n);
            Ok((h, len, prefix))
        });
        let mut s = self.write_state();
        match opened {
            Ok((handle, len, prefix)) => {
                let enc = forced.unwrap_or_else(|| Encoding::detect(&prefix));
                let bom = enc.bom_len(&prefix) as u64;
                s.file = Some(handle);
                s.encoding = enc;
                s.index = LineIndex::new(bom);
                s.generation += 1;
                s.total_bytes = len;
                s.initial_done = false;
                s.error = None;
                true
            }
            Err(e) => {
                if s.file.is_none() || s.error.is_none() {
                    s.error = Some(e.to_string());
                }
                false
            }
        }
    }
}

impl std::fmt::Debug for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Source")
            .field("id", &self.id)
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

#[cfg(unix)]
fn read_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<usize> {
    use std::os::unix::fs::FileExt;
    file.read_at(buf, offset)
}

#[cfg(windows)]
fn read_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<usize> {
    use std::os::windows::fs::FileExt;
    file.seek_read(buf, offset)
}

/// Read until `buf` is full or EOF; returns bytes read.
fn read_full_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<usize> {
    let mut done = 0;
    while done < buf.len() {
        match read_at(file, &mut buf[done..], offset + done as u64) {
            Ok(0) => break,
            Ok(n) => done += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(done)
}

struct WorkerCtx {
    buf: Vec<u8>,
    last_identity_check: Instant,
    last_notify: Instant,
}

fn worker(weak: &Weak<Source>, poll: Duration, notifier: &Notifier) {
    let mut ctx = WorkerCtx {
        buf: vec![0; CHUNK],
        last_identity_check: Instant::now(),
        last_notify: Instant::now(),
    };
    loop {
        let busy = {
            let Some(source) = weak.upgrade() else { return };
            step(&source, &mut ctx, poll, notifier)
        };
        if !busy {
            std::thread::sleep(poll);
        }
    }
}

/// One unit of background work. Returns `true` if more work is pending right away.
fn step(source: &Source, ctx: &mut WorkerCtx, poll: Duration, notifier: &Notifier) -> bool {
    let needs_open = source.read_state().file.is_none();
    if needs_open || source.reset_requested.swap(false, Ordering::AcqRel) {
        let ok = source.reopen();
        notifier();
        return ok;
    }

    // Detect rotation (path now points to a different file) about once per second.
    if ctx.last_identity_check.elapsed() >= poll.max(Duration::from_secs(1)) {
        ctx.last_identity_check = Instant::now();
        if let Ok(current) = same_file::Handle::from_path(&source.path) {
            let rotated = source
                .read_state()
                .file
                .as_ref()
                .is_some_and(|h| *h != current);
            if rotated {
                tracing::info!(path = %source.path.display(), "file rotated, reopening");
                source.reopen();
                notifier();
                return true;
            }
        }
    }

    let (len, end, enc) = {
        let s = source.read_state();
        let Some(h) = s.file.as_ref() else {
            return false;
        };
        let len = match h.as_file().metadata() {
            Ok(m) => m.len(),
            Err(_) => return false,
        };
        (len, s.index.end(), s.encoding)
    };

    if len < end {
        tracing::info!(path = %source.path.display(), "file truncated, re-indexing");
        source.reopen();
        notifier();
        return true;
    }

    if len > end {
        let want = ((len - end) as usize).min(ctx.buf.len());
        let n = {
            let s = source.read_state();
            let Some(h) = s.file.as_ref() else {
                return false;
            };
            read_full_at(h.as_file(), &mut ctx.buf[..want], end).unwrap_or(0)
        };
        let n = n / enc.unit() * enc.unit();
        if n == 0 {
            return false;
        }
        let mut starts = Vec::new();
        enc.for_each_line_end(&ctx.buf[..n], |e| starts.push(end + e as u64));
        let caught_up;
        {
            let mut s = source.write_state();
            if s.index.end() != end {
                return true; // reset happened meanwhile
            }
            s.index.extend(&starts, end + n as u64);
            s.total_bytes = len;
            caught_up = end + n as u64 >= len;
            if caught_up {
                s.initial_done = true;
            }
        }
        if caught_up || ctx.last_notify.elapsed() > Duration::from_millis(100) {
            ctx.last_notify = Instant::now();
            notifier();
        }
        return !caught_up;
    }

    let mut s = source.write_state();
    s.total_bytes = len;
    if !s.initial_done {
        s.initial_done = true;
        drop(s);
        notifier();
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn notifier() -> Notifier {
        Arc::new(|| {})
    }

    fn fast() -> SourceOptions {
        SourceOptions {
            poll_interval: Duration::from_millis(10),
            encoding: None,
        }
    }

    fn wait_for(src: &Source, cond: impl Fn(&SourceInfo) -> bool) -> SourceInfo {
        let start = Instant::now();
        loop {
            let info = src.info();
            if cond(&info) {
                return info;
            }
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "timeout: {info:?}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn line_index_counts() {
        let mut idx = LineIndex::new(0);
        assert_eq!(idx.len(), 0);
        idx.push_chunk(Encoding::Utf8, b"a\nb");
        assert_eq!(idx.len(), 2);
        assert_eq!(idx.complete_len(), 1);
        assert_eq!(idx.line_range(1), 2..3);
        idx.push_chunk(Encoding::Utf8, b"c\n");
        assert_eq!(idx.len(), 2);
        assert_eq!(idx.complete_len(), 2);
        assert_eq!(idx.line_range(1), 2..5);
    }

    #[test]
    fn reads_and_tails_file() {
        let mut f = tempfile::NamedTempFile::new().unwrap();
        write!(f, "one\r\ntwo\nthree").unwrap();
        f.flush().unwrap();
        let src = Source::open(f.path(), fast(), notifier());
        let info = wait_for(&src, |i| i.initial_done);
        assert_eq!(info.lines, 3);
        assert_eq!(src.read_lines(0, 10), vec!["one", "two", "three"]);

        write!(f, " more\nfour\n").unwrap();
        f.flush().unwrap();
        wait_for(&src, |i| i.lines == 4);
        assert_eq!(src.read_lines(2, 5), vec!["three more", "four"]);
        assert_eq!(src.info().complete_lines, 4);
    }

    #[test]
    fn detects_truncation() {
        let mut f = tempfile::NamedTempFile::new().unwrap();
        writeln!(f, "aaaaaaaaaa\nbbbbbbbbbb").unwrap();
        f.flush().unwrap();
        let src = Source::open(f.path(), fast(), notifier());
        let info = wait_for(&src, |i| i.lines == 2);
        let generation = info.generation;
        f.as_file().set_len(0).unwrap();
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .open(f.path())
            .unwrap();
        writeln!(file, "new").unwrap();
        wait_for(&src, |i| i.generation > generation && i.lines == 1);
        assert_eq!(src.read_lines(0, 1), vec!["new"]);
    }

    #[test]
    fn detects_rotation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.log");
        std::fs::write(&path, "old 1\nold 2\n").unwrap();
        let src = Source::open(&path, fast(), notifier());
        let generation = wait_for(&src, |i| i.lines == 2).generation;
        std::fs::rename(&path, dir.path().join("app.log.1")).unwrap();
        std::fs::write(&path, "fresh\n").unwrap();
        wait_for(&src, |i| i.generation > generation && i.lines == 1);
        assert_eq!(src.read_lines(0, 1), vec!["fresh"]);
    }

    #[test]
    fn reads_utf16_with_bom() {
        let mut bytes = vec![0xFF, 0xFE];
        bytes.extend("grüß\r\nzwei\n".encode_utf16().flat_map(u16::to_le_bytes));
        let f = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(f.path(), bytes).unwrap();
        let src = Source::open(f.path(), fast(), notifier());
        let info = wait_for(&src, |i| i.initial_done);
        assert_eq!(info.encoding, Encoding::Utf16Le);
        assert_eq!(src.read_lines(0, 5), vec!["grüß", "zwei"]);
    }

    #[test]
    fn cuts_long_lines_and_handles_missing_file() {
        let f = tempfile::NamedTempFile::new().unwrap();
        let long = "x".repeat(DISPLAY_LINE_LIMIT * 2);
        std::fs::write(f.path(), format!("short\n{long}\n")).unwrap();
        let src = Source::open(f.path(), fast(), notifier());
        wait_for(&src, |i| i.initial_done);
        let lines = src.read_lines(0, 2);
        assert_eq!(lines[0], "short");
        assert!(lines[1].len() < DISPLAY_LINE_LIMIT + 10);
        assert!(lines[1].ends_with('…'));

        let missing = Source::open("/definitely/not/here.log", fast(), notifier());
        let info = wait_for(&missing, |i| i.error.is_some());
        assert_eq!(info.lines, 0);
    }

    #[test]
    fn encoding_override_reindexes() {
        let f = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(f.path(), b"gr\xc3\xbc\xc3\x9f\n").unwrap();
        let src = Source::open(f.path(), fast(), notifier());
        let g = wait_for(&src, |i| i.initial_done).generation;
        assert_eq!(src.read_lines(0, 1), vec!["grüß"]);
        src.set_encoding(Some(Encoding::Windows1252));
        wait_for(&src, |i| i.generation > g && i.initial_done);
        assert_eq!(src.read_lines(0, 1), vec!["grÃ¼ÃŸ"]);
    }
}
