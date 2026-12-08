//! Render one screenshot of log files with optional extra rule sets – handy for trying out
//! profiles and highlighters without a display.
//!
//! `cargo run -p rlogg-app --example preview -- out.png app.log [more.log…] [--rules my.toml]…
//!  [--profile my-format.toml]… [--select N] [--light]`

use std::path::PathBuf;
use std::time::{Duration, Instant};

use eframe::egui;
use egui_kittest::Harness;
use rlogg_app::app::RloggApp;
use rlogg_core::config::{ConfigPaths, Settings, Theme, save_toml};

fn main() {
    let mut args = std::env::args().skip(1);
    let out = PathBuf::from(
        args.next()
            .expect("usage: preview <out.png> <file>… [--rules x.toml]"),
    );
    let mut files = Vec::new();
    let mut rules = Vec::new();
    let mut profiles = Vec::new();
    let mut select = None;
    let mut theme = Theme::Dark;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--rules" => rules.push(PathBuf::from(args.next().expect("--rules <file>"))),
            "--profile" => profiles.push(PathBuf::from(args.next().expect("--profile <file>"))),
            "--select" => select = args.next().and_then(|s| s.parse::<u64>().ok()),
            "--light" => theme = Theme::Light,
            _ => files.push(PathBuf::from(a)),
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let config = ConfigPaths {
        root: tmp.path().to_path_buf(),
    };
    config.ensure_defaults().unwrap();
    for r in &rules {
        std::fs::copy(r, config.rules_dir().join(r.file_name().unwrap())).unwrap();
    }
    for p in &profiles {
        std::fs::copy(p, config.profiles_dir().join(p.file_name().unwrap())).unwrap();
    }
    save_toml(
        &config.settings_file(),
        &Settings {
            theme,
            ..Settings::default()
        },
    )
    .unwrap();
    let merged = files.len() > 1;
    let open = if merged { Vec::new() } else { files.clone() };
    let mut h: Harness<'static, RloggApp> = Harness::builder()
        .with_size(egui::vec2(1500.0, 880.0))
        .with_accessibility_check(false)
        .wgpu()
        .build_eframe(move |cc| RloggApp::with_config(cc, open, config));
    if merged {
        h.state_mut().open_together(files);
    }
    let start = Instant::now();
    loop {
        h.step();
        let app = h.state_mut();
        let i = app.active_tab();
        let ready = app
            .tabs_mut()
            .get(i)
            .is_some_and(|t| t.dataset().is_some_and(|d| d.is_ready()));
        if ready || start.elapsed() > Duration::from_secs(30) {
            break;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    {
        let app = h.state_mut();
        let i = app.active_tab();
        let tab = &mut app.tabs_mut()[i];
        tab.set_tail(false);
        tab.table.top = 0.0;
        if let Some(s) = select {
            tab.select(s, false);
            tab.show_detail = true;
        }
    }
    for _ in 0..10 {
        h.step();
        std::thread::sleep(Duration::from_millis(40));
    }
    h.render().expect("render").save(&out).expect("save");
    let app = h.state_mut();
    let i = app.active_tab();
    if let Some(d) = app.tabs_mut()[i].data.as_ref() {
        let names: Vec<&str> = d.profiles.iter().map(|p| p.name()).collect();
        println!("profiles: {names:?}");
    }
    println!("{}", out.display());
}
