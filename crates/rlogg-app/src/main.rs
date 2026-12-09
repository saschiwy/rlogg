//! rlogg – a modern, fast log viewer.
//!
//! Usage: `rlogg [FILE|FOLDER]...`
//!
//! Set `RLOGG_RENDERER=glow` to force the OpenGL renderer (default: wgpu with OpenGL fallback).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;

/// Window and taskbar icon.
fn icon() -> std::sync::Arc<eframe::egui::IconData> {
    let png = include_bytes!("../../../assets/icons/rlogg-256.png");
    std::sync::Arc::new(eframe::icon_data::from_png_bytes(png).unwrap_or_default())
}

fn options(renderer: eframe::Renderer) -> eframe::NativeOptions {
    eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("rlogg")
            .with_app_id("rlogg")
            .with_inner_size([1400.0, 860.0])
            .with_min_inner_size([640.0, 400.0])
            .with_drag_and_drop(true)
            .with_icon(icon()),
        renderer,
        ..Default::default()
    }
}

fn run(renderer: eframe::Renderer, args: Vec<PathBuf>) -> eframe::Result {
    eframe::run_native(
        "rlogg",
        options(renderer),
        Box::new(move |cc| Ok(Box::new(rlogg_app::app::RloggApp::new(cc, args)))),
    )
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("RLOGG_LOG")
                .unwrap_or_else(|_| "warn,rlogg=info".into()),
        )
        .init();
    let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!(
            "rlogg {} – a modern, fast log viewer\n\nUsage: rlogg [FILE|FOLDER]...",
            rlogg_core::VERSION
        );
        return Ok(());
    }
    let force_glow = std::env::var("RLOGG_RENDERER").is_ok_and(|v| v.eq_ignore_ascii_case("glow"));
    if force_glow {
        return run(eframe::Renderer::Glow, args).map_err(|e| anyhow::anyhow!("{e}"));
    }
    match run(eframe::Renderer::Wgpu, args.clone()) {
        Ok(()) => Ok(()),
        // no display at all: a second attempt cannot help
        Err(e @ eframe::Error::WinitEventLoop(_)) => {
            Err(anyhow::anyhow!("cannot open a window: {e}"))
        }
        Err(e) => {
            tracing::warn!("wgpu renderer failed ({e}), falling back to OpenGL");
            run(eframe::Renderer::Glow, args).map_err(|e| anyhow::anyhow!("{e}"))
        }
    }
}
