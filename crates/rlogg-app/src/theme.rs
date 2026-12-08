//! Modern dark and light themes.

use eframe::egui::{self, Color32, CornerRadius, Stroke, Visuals};
use rlogg_core::config::Theme;
use rlogg_core::highlight::Rgba;

/// Colors used by the log table beyond egui's visuals.
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub table_bg: Color32,
    pub stripe: Color32,
    pub header_bg: Color32,
    pub grid: Color32,
    pub text: Color32,
    pub weak: Color32,
    pub accent: Color32,
    pub selection: Color32,
    pub bookmark: Color32,
    pub search_bg: Color32,
    pub dark: bool,
}

pub const ACCENT_DARK: Color32 = Color32::from_rgb(0x5b, 0x8d, 0xef);
pub const ACCENT_LIGHT: Color32 = Color32::from_rgb(0x2f, 0x6f, 0xeb);

/// Palette for a theme.
pub fn palette(theme: Theme) -> Palette {
    match theme {
        Theme::Dark => Palette {
            table_bg: Color32::from_rgb(0x17, 0x18, 0x1b),
            stripe: Color32::from_rgb(0x1b, 0x1c, 0x20),
            header_bg: Color32::from_rgb(0x22, 0x24, 0x28),
            grid: Color32::from_rgb(0x2c, 0x2e, 0x33),
            text: Color32::from_rgb(0xd4, 0xd7, 0xdd),
            weak: Color32::from_rgb(0x80, 0x86, 0x91),
            accent: ACCENT_DARK,
            selection: Color32::from_rgba_unmultiplied(0x5b, 0x8d, 0xef, 0x55),
            bookmark: Color32::from_rgb(0x3d, 0xd6, 0x8c),
            search_bg: Color32::from_rgba_unmultiplied(0xff, 0xd3, 0x3d, 0x70),
            dark: true,
        },
        Theme::Light => Palette {
            table_bg: Color32::from_rgb(0xff, 0xff, 0xff),
            stripe: Color32::from_rgb(0xf6, 0xf7, 0xf9),
            header_bg: Color32::from_rgb(0xee, 0xf0, 0xf3),
            grid: Color32::from_rgb(0xdd, 0xe0, 0xe5),
            text: Color32::from_rgb(0x1f, 0x23, 0x28),
            weak: Color32::from_rgb(0x6a, 0x73, 0x7d),
            accent: ACCENT_LIGHT,
            selection: Color32::from_rgba_unmultiplied(0x2f, 0x6f, 0xeb, 0x40),
            bookmark: Color32::from_rgb(0x1a, 0x9e, 0x5c),
            search_bg: Color32::from_rgba_unmultiplied(0xff, 0xc8, 0x00, 0x80),
            dark: false,
        },
    }
}

/// Install fonts: the bundled defaults plus Hack as fallback for the proportional font, which
/// adds arrows and geometric shapes (▲ ↵ ●) that Ubuntu-Light lacks.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    if let Some(prop) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
        let pos = prop
            .iter()
            .position(|f| f == "Ubuntu-Light")
            .map_or(0, |p| p + 1);
        prop.insert(pos, "Hack".to_owned());
    }
    ctx.set_fonts(fonts);
}

/// Apply the theme to the egui context.
pub fn apply(ctx: &egui::Context, theme: Theme) {
    let p = palette(theme);
    let mut v = match theme {
        Theme::Dark => Visuals::dark(),
        Theme::Light => Visuals::light(),
    };
    let r6 = CornerRadius::same(6);
    let r4 = CornerRadius::same(4);
    match theme {
        Theme::Dark => {
            v.panel_fill = Color32::from_rgb(0x1f, 0x20, 0x24);
            v.window_fill = Color32::from_rgb(0x25, 0x27, 0x2b);
            v.extreme_bg_color = Color32::from_rgb(0x15, 0x16, 0x19);
            v.faint_bg_color = Color32::from_rgb(0x26, 0x28, 0x2d);
            v.window_stroke = Stroke::new(1.0, Color32::from_rgb(0x35, 0x38, 0x3e));
            v.widgets.noninteractive.bg_stroke =
                Stroke::new(1.0, Color32::from_rgb(0x30, 0x33, 0x38));
            v.widgets.inactive.weak_bg_fill = Color32::from_rgb(0x2b, 0x2d, 0x32);
            v.widgets.inactive.bg_fill = Color32::from_rgb(0x2b, 0x2d, 0x32);
            v.widgets.hovered.weak_bg_fill = Color32::from_rgb(0x35, 0x38, 0x3e);
            v.widgets.hovered.bg_fill = Color32::from_rgb(0x35, 0x38, 0x3e);
            v.widgets.active.weak_bg_fill = Color32::from_rgb(0x3d, 0x41, 0x48);
            v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
            v.widgets.inactive.fg_stroke = Stroke::new(1.0, p.text);
        }
        Theme::Light => {
            v.panel_fill = Color32::from_rgb(0xf3, 0xf4, 0xf6);
            v.window_fill = Color32::from_rgb(0xfb, 0xfb, 0xfc);
            v.extreme_bg_color = Color32::WHITE;
            v.faint_bg_color = Color32::from_rgb(0xea, 0xec, 0xef);
            v.widgets.inactive.weak_bg_fill = Color32::from_rgb(0xe6, 0xe8, 0xeb);
            v.widgets.inactive.bg_fill = Color32::from_rgb(0xe6, 0xe8, 0xeb);
            v.widgets.hovered.weak_bg_fill = Color32::from_rgb(0xdc, 0xdf, 0xe3);
            v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
            v.widgets.inactive.fg_stroke = Stroke::new(1.0, p.text);
        }
    }
    v.selection.bg_fill = p.accent.gamma_multiply(0.55);
    v.selection.stroke = Stroke::new(1.0, p.accent);
    v.hyperlink_color = p.accent;
    v.window_corner_radius = CornerRadius::same(10);
    v.menu_corner_radius = r6;
    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.corner_radius = r4;
    }
    v.widgets.inactive.bg_stroke = Stroke::NONE;
    ctx.set_visuals(v);
    ctx.global_style_mut(|s| {
        s.spacing.item_spacing = egui::vec2(6.0, 4.0);
        s.spacing.button_padding = egui::vec2(8.0, 3.0);
        s.spacing.interact_size.y = 22.0;
        s.spacing.menu_margin = egui::Margin::same(6);
    });
}

/// Convert a rule color, darkening light colors in the light theme for contrast.
pub fn rule_fg(c: Rgba, dark: bool) -> Color32 {
    let [r, g, b, a] = c.0;
    if !dark {
        let lum = 0.2126 * f32::from(r) + 0.7152 * f32::from(g) + 0.0722 * f32::from(b);
        if lum > 140.0 {
            let k = 140.0 / lum;
            let s = |v: u8| (f32::from(v) * k) as u8;
            return Color32::from_rgba_unmultiplied(s(r), s(g), s(b), a);
        }
    }
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

/// Convert a rule background color.
pub fn rule_bg(c: Rgba) -> Color32 {
    let [r, g, b, a] = c.0;
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

/// Color32 → Rgba.
pub fn to_rgba(c: Color32) -> Rgba {
    Rgba(c.to_srgba_unmultiplied())
}
