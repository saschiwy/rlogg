//! Index a (generated) large log file and report timings.
//!
//! `cargo run --release -p rlogg-core --example bench_index -- <file> [size_mb]`
//! Generates the file if it does not exist.

use std::io::Write;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rlogg_core::dataset::Dataset;
use rlogg_core::filter::SearchSpec;
use rlogg_core::profile::{compiled_builtins, detect_profile};
use rlogg_core::records::RecordIndex;
use rlogg_core::rows::{Query, RowsResult, RowsWorker, SortSpec};
use rlogg_core::source::{Source, SourceOptions};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let path = std::path::PathBuf::from(args.get(1).expect("usage: bench_index <file> [size_mb]"));
    let size_mb: u64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(1024);
    if !path.exists() {
        generate(&path, size_mb * 1024 * 1024);
    }
    let t = Instant::now();
    let src = Source::open(&path, SourceOptions::default(), Arc::new(|| {}));
    while !src.info().initial_done {
        std::thread::sleep(Duration::from_millis(10));
    }
    let info = src.info();
    println!(
        "line index: {} lines, {} MB in {:.2?} ({:.0} MB/s), index memory {} MB",
        info.lines,
        info.total_bytes / 1_048_576,
        t.elapsed(),
        info.total_bytes as f64 / 1_048_576.0 / t.elapsed().as_secs_f64(),
        info.index_memory / 1_048_576
    );
    let t = Instant::now();
    let lines = src.read_lines(info.lines / 2, 60);
    println!("read 60 lines from the middle: {:.2?}", t.elapsed());
    let profile = detect_profile(&compiled_builtins(), "x.log", &src.read_lines(0, 50));
    println!("detected profile: {}", profile.name());
    let t = Instant::now();
    let rec = RecordIndex::new(Arc::clone(&src), profile, Arc::new(|| {}));
    while !rec.is_caught_up() {
        std::thread::sleep(Duration::from_millis(10));
    }
    println!("record index: {} records in {:.2?}", rec.len(), t.elapsed());
    drop(lines);

    let ds = Arc::new(Dataset::single(rec));
    let worker = RowsWorker::new(Arc::clone(&ds), Arc::new(|| {}));
    let search = SearchSpec {
        text: "IllegalState".into(),
        ..SearchSpec::default()
    };
    let query = Query {
        search: search.compile().unwrap(),
        search_filters: true,
        ..Query::default()
    };
    let t = Instant::now();
    worker.set_query(1, Arc::new(query));
    let r = wait(&worker, 1);
    println!(
        "search filter: {} of {} rows in {:.2?}",
        r.len(&ds),
        ds.len(),
        t.elapsed()
    );
    let level = ds
        .column_names()
        .iter()
        .position(|c| c == "level")
        .unwrap_or(0);
    let t = Instant::now();
    worker.set_query(
        2,
        Arc::new(Query {
            sort: Some(SortSpec {
                column: level,
                descending: true,
            }),
            ..Query::default()
        }),
    );
    let r = wait(&worker, 2);
    println!("sort by level: {} rows in {:.2?}", r.len(&ds), t.elapsed());
}

fn generate(path: &std::path::Path, bytes: u64) {
    let t = Instant::now();
    let mut w = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    let levels = ["INFO", "DEBUG", "WARN", "ERROR", "INFO", "INFO"];
    let mut written = 0u64;
    let mut i = 0u64;
    while written < bytes {
        let s = i / 1000;
        let line = format!(
            "2026-12-08 {:02}:{:02}:{:02}.{:03} [worker-{}] {} com.example.Service{} - processed request id={} in {} ms\n",
            (s / 3600) % 24,
            (s / 60) % 60,
            s % 60,
            i % 1000,
            i % 8,
            levels[(i % 6) as usize],
            i % 13,
            i,
            i % 997
        );
        w.write_all(line.as_bytes()).unwrap();
        written += line.len() as u64;
        if i % 50 == 7 {
            let trace = "java.lang.IllegalStateException: boom\n\tat com.example.A.b(A.java:10)\n\tat com.example.C.d(C.java:20)\n";
            w.write_all(trace.as_bytes()).unwrap();
            written += trace.len() as u64;
        }
        i += 1;
    }
    w.flush().unwrap();
    println!("generated {} MB in {:.2?}", bytes / 1_048_576, t.elapsed());
}

fn wait(worker: &RowsWorker, id: u64) -> Arc<RowsResult> {
    loop {
        let r = worker.result();
        if r.query_id == id && r.complete {
            return r;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
