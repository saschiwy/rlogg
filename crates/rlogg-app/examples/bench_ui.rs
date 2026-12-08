//! Measure UI frame times with a large file while background work runs.
//!
//! `cargo run --release -p rlogg-app --example bench_ui -- <big.log>`
//! (generate one with `cargo run --release -p rlogg-core --example bench_index -- big.log 2048`)

use std::path::PathBuf;
use std::time::{Duration, Instant};

use eframe::egui;
use egui_kittest::Harness;
use rlogg_app::app::RloggApp;
use rlogg_core::config::ConfigPaths;

/// Per-frame action of a benchmark phase.
type Step = Box<dyn FnMut(&mut RloggApp, u32)>;

fn main() {
    let file = PathBuf::from(std::env::args().nth(1).expect("usage: bench_ui <file>"));
    let tmp = tempfile::tempdir().unwrap();
    let config = ConfigPaths {
        root: tmp.path().to_path_buf(),
    };
    let mut h: Harness<'static, RloggApp> = Harness::builder()
        .with_size(egui::vec2(1400.0, 860.0))
        .with_accessibility_check(false)
        .build_eframe(move |cc| RloggApp::with_config(cc, vec![file], config));

    let phase = |h: &mut Harness<'static, RloggApp>, name: &str, secs: u64, mut each: Step| {
        let start = Instant::now();
        let mut times = Vec::new();
        let mut i = 0;
        while start.elapsed() < Duration::from_secs(secs) {
            each(h.state_mut(), i);
            let t = Instant::now();
            h.step();
            times.push(t.elapsed());
            i += 1;
            std::thread::sleep(Duration::from_millis(5));
        }
        times.sort();
        let tab = &mut h.state_mut().tabs_mut()[0];
        println!(
            "{name:<28} frames {:>4}  median {:>8.2?}  p99 {:>8.2?}  max {:>8.2?}  rows {}",
            times.len(),
            times[times.len() / 2],
            times[times.len() * 99 / 100],
            times[times.len() - 1],
            tab.row_count()
        );
    };
    phase(&mut h, "indexing", 8, Box::new(|_, _| {}));
    phase(
        &mut h,
        "scrolling",
        3,
        Box::new(|app, i| {
            let t = &mut app.tabs_mut()[0];
            t.table.follow = false;
            t.table.top = f64::from(i) * 9973.0;
        }),
    );
    phase(
        &mut h,
        "search filter running",
        8,
        Box::new(|app, i| {
            let t = &mut app.tabs_mut()[0];
            if i == 0 {
                t.search.text = "IllegalState".into();
                t.search_filters = true;
            }
        }),
    );
    phase(
        &mut h,
        "sort by level running",
        8,
        Box::new(|app, i| {
            let t = &mut app.tabs_mut()[0];
            if i == 0 {
                t.search.text.clear();
                t.search_filters = false;
                t.sort = Some(("level".into(), true));
            }
            t.table.top = f64::from(i) * 101.0;
        }),
    );
}
