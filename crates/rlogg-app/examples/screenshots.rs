//! Render screenshots of the real app headlessly (wgpu, works with a software Vulkan driver).
//!
//! `cargo run -p rlogg-app --example screenshots -- <output dir>`
//!
//! Generates sample logs in a temp dir, drives the UI through a few scenarios and writes PNGs.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui;
use egui_kittest::Harness;
use rlogg_app::app::RloggApp;
use rlogg_core::config::{ConfigPaths, Theme};
use rlogg_core::filter::{ColumnFilter, FilterOp};

fn main() {
    let out = PathBuf::from(
        std::env::args()
            .nth(1)
            .unwrap_or_else(|| "screenshots".into()),
    );
    std::fs::create_dir_all(&out).expect("create output dir");
    let tmp = tempfile::tempdir().expect("temp dir");
    let logs = tmp.path().join("logs");
    std::fs::create_dir_all(&logs).unwrap();
    let app_log = logs.join("app.log");
    let worker_log = logs.join("worker.log");
    write_log4j(&app_log, "com.example.api", 0, 4000);
    write_log4j(&worker_log, "com.example.worker", 7, 3000);
    write_syslog(&logs.join("syslog"));
    write_access(&logs.join("access.log"));
    let config = ConfigPaths {
        root: tmp.path().join("config"),
    };

    // 1: single file with detail pane
    let mut h = harness(
        vec![logs.clone(), app_log.clone()],
        config.clone(),
        Theme::Dark,
    );
    settle(&mut h, |app| {
        app.tabs_mut()
            .first()
            .is_some_and(|t| t.dataset().is_some_and(|d| d.is_ready()))
    });
    {
        let tab = &mut h.state_mut().tabs_mut()[0];
        tab.set_tail(false);
        tab.select(21, false);
        tab.show_detail = true;
        tab.toggle_bookmarks();
        tab.select(40, false);
        tab.toggle_bookmarks();
        tab.select(27, false);
    }
    shot(&mut h, &out, "01-single-file");

    // 2: merged view
    h.state_mut()
        .open_together(vec![app_log.clone(), worker_log.clone()]);
    settle(&mut h, |app| {
        let i = app.active_tab();
        app.tabs_mut()[i]
            .dataset()
            .is_some_and(|d| d.is_ready() && !d.is_empty())
    });
    {
        let i = h.state_mut().active_tab();
        let tab = &mut h.state_mut().tabs_mut()[i];
        tab.set_tail(false);
        tab.select(12, false);
    }
    shot(&mut h, &out, "02-merged-view");

    // 3: search + filter
    {
        let i = h.state_mut().active_tab();
        let tab = &mut h.state_mut().tabs_mut()[i];
        tab.search_input = "timeout".into();
        tab.search.text = "timeout".into();
        tab.filters.push(ColumnFilter {
            column: "level".into(),
            op: FilterOp::AtLeast,
            value: "WARN".into(),
            enabled: true,
            ..ColumnFilter::default()
        });
        tab.sort = Some(("level".into(), true));
    }
    settle(&mut h, |app| {
        let i = app.active_tab();
        let t = &app.tabs_mut()[i];
        t.result.complete && t.result.rows.is_some()
    });
    {
        let i = h.state_mut().active_tab();
        let tab = &mut h.state_mut().tabs_mut()[i];
        tab.jump_hit(true);
    }
    shot(&mut h, &out, "03-search-filter-sort");

    // 4: rule editor
    h.state_mut().show_rules_editor(true);
    shot(&mut h, &out, "04-highlighter-editor");
    h.state_mut().show_rules_editor(false);

    // 5: profile editor
    h.state_mut().tabs_mut().swap(0, 1);
    h.state_mut().show_profiles_editor(true);
    shot(&mut h, &out, "05-profile-editor");
    drop(h);

    // 6: light theme with syslog
    let mut h = harness(vec![logs.join("syslog")], config.clone(), Theme::Light);
    settle(&mut h, |app| {
        app.tabs_mut()
            .last()
            .is_some_and(|t| t.dataset().is_some_and(|d| d.is_ready()))
    });
    shot(&mut h, &out, "06-light-theme");
    drop(h);

    // 8: a live stream (the command prints syslog-like lines, then keeps running)
    let streams = config.streams_dir();
    std::fs::create_dir_all(&streams).unwrap();
    #[cfg(windows)]
    let (command, args) = (
        "cmd",
        vec![
            "/C".to_string(),
            "echo streams need sh for this demo".to_string(),
        ],
    );
    #[cfg(not(windows))]
    let (command, args) = {
        let script = "for i in $(seq 1 60); do echo \"2026-12-16T10:$((i/60+10)):$((i%50+10)).123456+01:00 edge-01 sensor-bridge[4711]: reading $i ok, temperature 2$((i%9)).$((i%7)) C\"; done; echo '2026-12-16T10:11:01.000000+01:00 edge-01 sensor-bridge[4711]: ERROR connection to device 3 lost'; sleep 60";
        ("sh", vec!["-c".to_string(), script.to_string()])
    };
    let def = rlogg_core::stream::StreamDef {
        name: "Sensor bridge".into(),
        description: "gRPC → stdout bridge".into(),
        command: command.into(),
        args,
        profile: Some("Syslog ISO".into()),
        ..Default::default()
    };
    let def_path = streams.join("sensor-bridge.toml");
    rlogg_core::config::save_toml(&def_path, &def).unwrap();
    let mut h = harness(vec![logs.clone()], config.clone(), Theme::Dark);
    h.state_mut().library_mut().spool_dir = tmp.path().join("spool");
    h.state_mut().open_file(def_path);
    settle(&mut h, |app| {
        let i = app.active_tab();
        app.tabs_mut()[i].row_count() >= 61
    });
    shot(&mut h, &out, "08-stream");
    drop(h);

    // 7: welcome screen (fresh config)
    let fresh = ConfigPaths {
        root: tmp.path().join("fresh"),
    };
    let mut h = harness(Vec::new(), fresh, Theme::Dark);
    shot(&mut h, &out, "07-welcome");
    println!("screenshots written to {}", out.display());
}

fn harness(args: Vec<PathBuf>, config: ConfigPaths, theme: Theme) -> Harness<'static, RloggApp> {
    let _ = std::fs::remove_file(config.session_file());
    std::fs::create_dir_all(&config.root).unwrap();
    let settings = rlogg_core::config::Settings {
        theme,
        ..Default::default()
    };
    rlogg_core::config::save_toml(&config.settings_file(), &settings).unwrap();
    Harness::builder()
        .with_size(egui::vec2(1400.0, 820.0))
        .with_pixels_per_point(1.0)
        .with_accessibility_check(false)
        .wgpu()
        .build_eframe(move |cc| RloggApp::with_config(cc, args, config))
}

fn settle(h: &mut Harness<'static, RloggApp>, done: impl Fn(&mut RloggApp) -> bool) {
    let start = Instant::now();
    loop {
        h.step();
        if done(h.state_mut()) || start.elapsed() > Duration::from_secs(20) {
            break;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
}

fn shot(h: &mut Harness<'static, RloggApp>, out: &Path, name: &str) {
    for _ in 0..8 {
        h.step();
        std::thread::sleep(Duration::from_millis(40));
    }
    let img = h.render().expect("render");
    let path = out.join(format!("{name}.png"));
    img.save(&path).expect("save png");
    println!("{}", path.display());
}

fn write_log4j(path: &Path, logger: &str, offset_ms: u64, n: u64) {
    let mut f = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    let levels = [
        "INFO", "DEBUG", "INFO", "WARN", "INFO", "ERROR", "INFO", "DEBUG", "INFO", "INFO",
    ];
    let msgs = [
        "Request handled in {} ms",
        "Cache lookup key=user:{} hit=true",
        "Connected to db-primary:5432 pool={}",
        "Slow response from payment-service ({} ms), timeout approaching",
        "User {} logged in from 10.0.3.17",
        "Upstream call failed: timeout after {} ms",
        "Scheduled job cleanup finished, removed {} entries",
        "Parsed config section [server] keys={}",
        "Health check OK ({} services)",
        "Processed batch of {} events",
    ];
    for i in 0..n {
        let ms = 1_000 * 3600 * 9 + i * 1500 + offset_ms * 100;
        let (h, m, s, milli) = (
            ms / 3_600_000,
            (ms / 60_000) % 60,
            (ms / 1000) % 60,
            ms % 1000,
        );
        let k = (i * 7 + offset_ms) as usize % levels.len();
        let thread = format!("http-nio-{}", i % 4 + 1);
        let class = format!(
            "{logger}.{}",
            ["UserController", "OrderService", "Repository", "Gateway"][(i % 4) as usize]
        );
        let msg = msgs[k].replace("{}", &((i * 37) % 900 + 12).to_string());
        writeln!(
            f,
            "2026-12-08 {h:02}:{m:02}:{s:02}.{milli:03} [{thread}] {:<5} {class} - {msg}",
            levels[k]
        )
        .unwrap();
        if levels[k] == "ERROR" && i % 3 == 0 {
            writeln!(
                f,
                "java.util.concurrent.TimeoutException: upstream did not answer"
            )
            .unwrap();
            writeln!(f, "\tat {logger}.Gateway.call(Gateway.java:88)").unwrap();
            writeln!(f, "\tat {logger}.OrderService.place(OrderService.java:142)").unwrap();
        }
    }
}

fn write_syslog(path: &Path) {
    let mut f = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    let entries = [
        (
            "sshd",
            Some(812),
            "Accepted publickey for deploy from 10.0.0.5 port 50122 ssh2",
        ),
        ("systemd", Some(1), "Started Daily apt download activities."),
        (
            "kernel",
            None,
            "[ 1234.5678] usb 1-2: new high-speed USB device number 7",
        ),
        (
            "CRON",
            Some(2231),
            "(root) CMD (run-parts /etc/cron.hourly)",
        ),
        ("nginx", Some(944), "worker process 951 exited with code 0"),
        (
            "sshd",
            Some(812),
            "error: maximum authentication attempts exceeded for invalid user admin",
        ),
        (
            "dockerd",
            Some(733),
            "level=warning msg=\"failed to retrieve runc version\"",
        ),
    ];
    for i in 0..600u32 {
        let (p, pid, m) = entries[i as usize % entries.len()];
        let s = i * 7;
        let pid = pid.map(|p| format!("[{p}]")).unwrap_or_default();
        writeln!(
            f,
            "Dec  8 {:02}:{:02}:{:02} buildhost {p}{pid}: {m}",
            8 + s / 3600,
            (s / 60) % 60,
            s % 60
        )
        .unwrap();
    }
}

fn write_access(path: &Path) {
    let mut f = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    for i in 0..500u32 {
        let status = [200, 200, 304, 404, 200, 500, 201][i as usize % 7];
        writeln!(
            f,
            "10.0.{}.{} - - [08/Dec/2026:10:{:02}:{:02} +0000] \"GET /api/items/{i} HTTP/1.1\" {status} {} \"-\" \"Mozilla/5.0\"",
            i % 4, i % 250, (i / 60) % 60, i % 60, 200 + i * 3
        )
        .unwrap();
    }
}
