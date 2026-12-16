//! Every non-ASCII character used in the UI must be drawable by the bundled fonts,
//! otherwise users see "tofu" boxes (system fonts differ between platforms).

use eframe::egui::{self, FontFamily, FontId};

const SOURCES: &[(&str, &str)] = &[
    ("app.rs", include_str!("../src/app.rs")),
    ("editors.rs", include_str!("../src/editors.rs")),
    ("explorer.rs", include_str!("../src/explorer.rs")),
    ("tab.rs", include_str!("../src/tab.rs")),
    ("table.rs", include_str!("../src/table.rs")),
    ("view.rs", include_str!("../src/view.rs")),
    ("filter.rs", include_str!("../../rlogg-core/src/filter.rs")),
    ("source.rs", include_str!("../../rlogg-core/src/source.rs")),
    ("stream.rs", include_str!("../../rlogg-core/src/stream.rs")),
    (
        "dataset.rs",
        include_str!("../../rlogg-core/src/dataset.rs"),
    ),
];

#[test]
fn all_ui_glyphs_exist() {
    let ctx = egui::Context::default();
    rlogg_app::theme::install_fonts(&ctx);
    let mut out = ctx.run_ui(egui::RawInput::default(), |_| {});
    out.textures_delta.clear();
    let mut missing = Vec::new();
    for (file, src) in SOURCES {
        // only look inside string literals, not comments
        for (i, line) in src.lines().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            for c in code.chars().filter(|c| !c.is_ascii()) {
                for family in [FontFamily::Proportional, FontFamily::Monospace] {
                    let font = FontId::new(13.0, family.clone());
                    if !ctx.fonts_mut(|f| f.has_glyph(&font, c)) {
                        missing.push(format!(
                            "{file}:{} {c:?} (U+{:04X}) in {family:?}",
                            i + 1,
                            c as u32
                        ));
                    }
                }
            }
        }
    }
    missing.sort();
    missing.dedup();
    assert!(
        missing.is_empty(),
        "missing glyphs:\n{}",
        missing.join("\n")
    );
}
