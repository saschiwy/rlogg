//! Drive the real UI headlessly (no GPU needed) through common interactions.

use std::io::Write;
use std::time::{Duration, Instant};

use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use rlogg_app::app::RloggApp;
use rlogg_core::config::ConfigPaths;

fn settle(h: &mut Harness<'static, RloggApp>, done: impl Fn(&mut RloggApp) -> bool) {
    let start = Instant::now();
    loop {
        h.step();
        if done(h.state_mut()) {
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "UI did not settle"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn open_file_toggle_tail_details_and_tail_updates() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("app.log");
    let mut f = std::fs::File::create(&log).unwrap();
    for i in 0..200 {
        writeln!(
            f,
            "2026-12-08 10:00:{:02}.000 [main] INFO  com.example.App - line {i}",
            i % 60
        )
        .unwrap();
    }
    f.flush().unwrap();
    let config = ConfigPaths {
        root: dir.path().join("config"),
    };
    let args = vec![log.clone()];
    let mut h = Harness::builder()
        .with_size(egui::vec2(1200.0, 800.0))
        .with_accessibility_check(false)
        .build_eframe(move |cc| RloggApp::with_config(cc, args, config));

    settle(&mut h, |app| {
        app.tabs_mut()
            .first()
            .is_some_and(|t| t.dataset().is_some_and(|d| d.is_ready()) && t.row_count() == 200)
    });
    {
        let tab = &mut h.state_mut().tabs_mut()[0];
        let names = tab.dataset().unwrap().column_names().to_vec();
        assert_eq!(
            names,
            ["line", "time", "thread", "level", "logger", "message"]
        );
        assert!(tab.tail, "tail is on by default");
    }

    // tail button pauses
    h.get_by_label("●  Live").click();
    h.run_steps(2);
    assert!(!h.state_mut().tabs_mut()[0].tail);

    // appended lines stay hidden while paused …
    writeln!(
        f,
        "2026-12-08 10:01:00.000 [main] ERROR com.example.App - appended"
    )
    .unwrap();
    f.flush().unwrap();
    std::thread::sleep(Duration::from_millis(600));
    h.run_steps(3);
    assert_eq!(h.state_mut().tabs_mut()[0].row_count(), 200);

    // … and show up when tail is resumed
    h.get_by_label("⏸  Paused").click();
    settle(&mut h, |app| app.tabs_mut()[0].row_count() == 201);

    // detail pane
    h.state_mut().tabs_mut()[0].select(5, false);
    h.get_by_label("Details").click();
    h.run_steps(2);
    assert!(h.state_mut().tabs_mut()[0].show_detail);

    // bookmarks
    h.state_mut().tabs_mut()[0].toggle_bookmarks();
    h.run_steps(1);
    assert_eq!(h.state_mut().tabs_mut()[0].bookmark_positions(), vec![5]);

    // search via state, then hits are computed in the background
    {
        let tab = &mut h.state_mut().tabs_mut()[0];
        tab.search.text = "line 1".into();
    }
    settle(&mut h, |app| {
        let t = &app.tabs_mut()[0];
        t.result.complete && !t.result.hits.is_empty()
    });
    // "line 1", "line 10".."line 19", "line 100".."line 199"
    assert_eq!(h.state_mut().tabs_mut()[0].result.hits.len(), 111);
}
