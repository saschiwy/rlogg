//! The content of a tab: toolbar, search & filter bar, table, detail pane and status bar.

use std::time::Instant;

use eframe::egui::{
    self, Color32, CornerRadius, Id, Key, KeyboardShortcut, Modifiers, RichText, Ui,
};
use rlogg_core::dataset::{LINE_COLUMN, SOURCE_COLUMN};
use rlogg_core::encoding::Encoding;
use rlogg_core::filter::FilterOp;
use rlogg_core::highlight::{Rgba, RuleDef, RuleSetDef, Scope, Style};
use rlogg_core::workspace::format_size;

use crate::library::{Library, RuleSetEntry};
use crate::tab::Tab;
use crate::table::{self, Action};
use crate::theme::Palette;

/// Requests from a tab view to the app.
pub enum ViewRequest {
    OpenRulesEditor,
    OpenProfilesEditor,
    Notify(String),
}

pub const QUICK_SET: &str = "Quick highlights";
const QUICK_COLORS: [&str; 6] = [
    "#2e86de88",
    "#10ac8488",
    "#ee5a2488",
    "#8e44ad88",
    "#f368e088",
    "#0abde388",
];

fn chip(ui: &mut Ui, text: &str, pal: &Palette) -> (egui::Response, bool) {
    let mut removed = false;
    let r = egui::Frame::new()
        .fill(pal.accent.gamma_multiply(0.18))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(egui::Margin::symmetric(8, 2))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.label(RichText::new(text).size(12.0));
                if ui
                    .add(egui::Button::new(RichText::new("×").size(11.0)).frame(false))
                    .on_hover_text("Remove")
                    .clicked()
                {
                    removed = true;
                }
            });
        });
    (r.response, removed)
}

/// Show a tab.
pub fn show(ui: &mut Ui, tab: &mut Tab, lib: &mut Library, pal: &Palette) -> Vec<ViewRequest> {
    let mut requests = Vec::new();
    let search_id = Id::unique(("search", tab.id));
    let filter_open_id = Id::unique(("open-filter", tab.id));

    // ---- toolbar ---------------------------------------------------------------------------
    egui::Frame::new()
        .fill(ui.visuals().panel_fill)
        .inner_margin(egui::Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                toolbar(ui, tab, lib, pal, &mut requests);
            });
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                search_bar(ui, tab, pal, search_id, filter_open_id);
            });
        });

    // ---- status bar --------------------------------------------------------------------------
    egui::Panel::bottom(("status", tab.id))
        .exact_size(24.0)
        .show(ui, |ui| status_bar(ui, tab, pal));

    // ---- detail pane ---------------------------------------------------------------------------
    if tab.show_detail {
        egui::Panel::bottom(("detail", tab.id))
            .resizable(true)
            .default_size(180.0)
            .min_size(60.0)
            .show(ui, |ui| detail_pane(ui, tab, lib, pal));
    }

    // ---- table ---------------------------------------------------------------------------------
    let actions = egui::CentralPanel::no_frame()
        .show(ui, |ui| table::show(ui, tab, pal, lib.settings.font_size))
        .inner;
    for a in actions {
        match a {
            Action::Filter(f) => tab.filters.push(f),
            Action::QuickHighlight(text) => quick_highlight(tab, lib, &text),
            Action::Search(text) => {
                tab.search_input.clone_from(&text);
                tab.search.text = text;
                tab.search.regex = false;
                tab.search_input_changed = None;
            }
            Action::ShowDetail => tab.show_detail = true,
            Action::Copy => copy_selection(ui, tab, &mut requests),
        }
    }

    keyboard(ui, tab, search_id, &mut requests);
    requests
}

fn copy_selection(ui: &Ui, tab: &mut Tab, requests: &mut Vec<ViewRequest>) {
    if let Some(text) = tab.selected_text() {
        let lines = text.lines().count();
        ui.ctx().copy_text(text);
        requests.push(ViewRequest::Notify(format!("Copied {lines} line(s)")));
    }
}

fn toolbar(
    ui: &mut Ui,
    tab: &mut Tab,
    lib: &mut Library,
    pal: &Palette,
    requests: &mut Vec<ViewRequest>,
) {
    // tail toggle
    let (label, color) = if tab.tail {
        ("●  Live", pal.bookmark)
    } else {
        ("⏸  Paused", pal.weak)
    };
    let tail_btn = egui::Button::new(RichText::new(label).color(color).strong())
        .selected(tab.tail)
        .min_size(egui::vec2(84.0, 0.0));
    if ui
        .add(tail_btn)
        .on_hover_text("Tail: follow new lines as the file grows (Ctrl+T)")
        .clicked()
    {
        tab.set_tail(!tab.tail);
    }
    ui.separator();

    // profile
    let auto_names: Vec<String> = tab
        .data
        .as_ref()
        .map(|d| d.profiles.iter().map(|p| p.name().to_string()).collect())
        .unwrap_or_default();
    let mut unique = auto_names.clone();
    unique.dedup();
    let current = match &tab.profile_choice {
        Some(p) => p.clone(),
        None => format!("Auto ({})", unique.join(", ")),
    };
    let mut choice = tab.profile_choice.clone();
    egui::ComboBox::from_id_salt(("profile", tab.id))
        .selected_text(format!("Format: {current}"))
        .width(220.0)
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut choice, None, "Auto-detect");
            ui.separator();
            for p in &lib.profiles {
                let name = p.name().to_string();
                let text = if p.is_builtin() {
                    name.clone()
                } else {
                    format!("{name}  (custom)")
                };
                ui.selectable_value(&mut choice, Some(name), text)
                    .on_hover_text(&p.def().description);
            }
            ui.separator();
            if ui.button("Edit profiles…").clicked() {
                requests.push(ViewRequest::OpenProfilesEditor);
            }
        });
    if choice != tab.profile_choice {
        tab.profile_choice = choice;
        tab.reset_data();
    }

    // highlighters
    let active = tab.active_rule_sets(lib);
    ui.menu_button(format!("Highlighters ({})", active.len()), |ui| {
        let mut active = active.clone();
        let mut changed = false;
        for set in &lib.rule_sets {
            let mut on = active.contains(&set.def.name);
            let text = format!("{}  ·  {} rules", set.def.name, set.def.rules.len());
            if ui.checkbox(&mut on, text).changed() {
                changed = true;
                if on {
                    active.push(set.def.name.clone());
                } else {
                    active.retain(|n| *n != set.def.name);
                }
            }
        }
        if changed {
            // keep library order
            let order: Vec<String> = lib
                .rule_sets
                .iter()
                .map(|r| r.def.name.clone())
                .filter(|n| active.contains(n))
                .collect();
            tab.rule_sets = Some(order);
        }
        ui.separator();
        if ui.button("Use defaults").clicked() {
            tab.rule_sets = None;
            ui.close();
        }
        if ui.button("Edit highlighters…").clicked() {
            requests.push(ViewRequest::OpenRulesEditor);
            ui.close();
        }
    });

    ui.menu_button("Columns", |ui| table::columns_menu(ui, tab));

    // encoding
    let enc_label = match tab.encoding {
        Some(e) => e.label().to_string(),
        None => format!(
            "Auto ({})",
            tab.sources
                .first()
                .map_or("UTF-8", |s| s.info().encoding.label())
        ),
    };
    let mut enc = tab.encoding;
    egui::ComboBox::from_id_salt(("enc", tab.id))
        .selected_text(enc_label)
        .width(150.0)
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut enc, None, "Auto-detect");
            for e in Encoding::ALL {
                ui.selectable_value(&mut enc, Some(e), e.label());
            }
        })
        .response
        .on_hover_text("Text encoding");
    if enc != tab.encoding {
        tab.set_encoding(enc);
    }
    ui.separator();

    // bookmarks
    let count = tab.bookmarks.len();
    if ui
        .add_enabled(count > 0, egui::Button::new("◀"))
        .on_hover_text("Previous bookmark (Shift+F2)")
        .clicked()
    {
        tab.jump_bookmark(false);
    }
    ui.menu_button(format!("🔖 {count}"), |ui| {
        ui.set_min_width(260.0);
        if ui.button("Toggle bookmark on selection (Ctrl+B)").clicked() {
            tab.toggle_bookmarks();
        }
        ui.add_enabled_ui(count > 0, |ui| {
            if ui.button("Copy bookmarked lines").clicked() {
                let text = tab.bookmarked_text();
                ui.ctx().copy_text(text);
                requests.push(ViewRequest::Notify(format!(
                    "Copied {count} bookmarked records"
                )));
                ui.close();
            }
            if ui.button("Export bookmarked lines…").clicked() {
                let text = tab.bookmarked_text();
                if let Some(path) = rfd::FileDialog::new()
                    .set_file_name("bookmarks.log")
                    .save_file()
                {
                    match std::fs::write(&path, text) {
                        Ok(()) => requests.push(ViewRequest::Notify(format!(
                            "Exported bookmarks to {}",
                            path.display()
                        ))),
                        Err(e) => requests.push(ViewRequest::Notify(format!("Export failed: {e}"))),
                    }
                }
                ui.close();
            }
            if ui.button("Clear all bookmarks").clicked() {
                tab.bookmarks.clear();
                ui.close();
            }
        });
        if count > 0 {
            ui.separator();
            let positions = tab.bookmark_positions();
            egui::ScrollArea::vertical()
                .max_height(300.0)
                .show(ui, |ui| {
                    for p in positions.into_iter().take(500) {
                        let rows = tab.rows(p, 1);
                        let Some(Some(r)) = rows.into_iter().next() else {
                            continue;
                        };
                        let preview: String = r
                            .record
                            .raw
                            .lines()
                            .next()
                            .unwrap_or("")
                            .chars()
                            .take(70)
                            .collect();
                        let label = format!("{:>7}  {preview}", r.record.first_line + 1);
                        if ui
                            .button(RichText::new(label).monospace().size(11.5))
                            .clicked()
                        {
                            tab.select(p, false);
                            ui.close();
                        }
                    }
                });
        }
    });
    if ui
        .add_enabled(count > 0, egui::Button::new("▶"))
        .on_hover_text("Next bookmark (F2)")
        .clicked()
    {
        tab.jump_bookmark(true);
    }
    ui.separator();
    ui.toggle_value(&mut tab.show_detail, "Details")
        .on_hover_text("Show the full selected record (Enter)");
}

fn search_bar(ui: &mut Ui, tab: &mut Tab, pal: &Palette, search_id: Id, filter_open_id: Id) {
    let edit = egui::TextEdit::singleline(&mut tab.search_input)
        .id(search_id)
        .hint_text("🔍  Search  (Ctrl+F)")
        .desired_width(280.0);
    let resp = ui.add(edit);
    if resp.changed() {
        tab.search_input_changed = Some(Instant::now());
    }
    if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
        // apply immediately and jump
        tab.search.text.clone_from(&tab.search_input);
        tab.search_input_changed = None;
        let back = ui.input(|i| i.modifiers.shift);
        tab.jump_hit(!back);
        resp.request_focus();
    }
    if resp.has_focus() && ui.input(|i| i.key_pressed(Key::Escape)) {
        tab.search_input.clear();
        tab.search.text.clear();
    }
    let mut regex = tab.search.regex;
    ui.toggle_value(&mut regex, RichText::new(".*").monospace())
        .on_hover_text("Regular expression");
    tab.search.regex = regex;
    let mut case = tab.search.case_sensitive;
    ui.toggle_value(&mut case, "Aa")
        .on_hover_text("Case sensitive");
    tab.search.case_sensitive = case;
    ui.toggle_value(&mut tab.search_filters, "Filter")
        .on_hover_text("Show only matching records");
    let has_search = !tab.search.text.is_empty();
    if ui
        .add_enabled(has_search, egui::Button::new("▲"))
        .on_hover_text("Previous match (Shift+F3)")
        .clicked()
    {
        tab.jump_hit(false);
    }
    if ui
        .add_enabled(has_search, egui::Button::new("▼"))
        .on_hover_text("Next match (F3)")
        .clicked()
    {
        tab.jump_hit(true);
    }
    if let Some(err) = &tab.search_error {
        ui.label(RichText::new("invalid regex").color(Color32::from_rgb(0xe5, 0x53, 0x4b)))
            .on_hover_text(err);
    } else if has_search {
        let hits = tab.result.hits.len();
        let text = match tab.hit_index {
            Some(i) if hits > 0 => format!("{} / {hits}", i + 1),
            _ => format!("{hits} matches"),
        };
        let text = if tab.result.complete {
            text
        } else {
            format!("{text}…")
        };
        ui.label(RichText::new(text).color(pal.weak));
    }
    ui.separator();

    // filter chips
    let mut remove = None;
    for (i, f) in tab.filters.iter_mut().enumerate() {
        let text = format!("{} {} {}", f.column, f.op.label(), f.value);
        let (r, removed) = chip(ui, &text, pal);
        if removed {
            remove = Some(i);
        }
        let r = r.on_hover_text(if f.enabled {
            "Click to disable"
        } else {
            "Disabled – click to enable"
        });
        if r.clicked() {
            f.enabled = !f.enabled;
        }
    }
    if let Some(i) = remove {
        tab.filters.remove(i);
    }

    let mut open = ui
        .data(|d| d.get_temp::<bool>(filter_open_id))
        .unwrap_or(false);
    if open {
        let columns: Vec<String> = tab
            .dataset()
            .map(|d| d.column_names().to_vec())
            .unwrap_or_default();
        if tab.new_filter.column.is_empty() {
            tab.new_filter.column = columns
                .iter()
                .find(|c| *c == "level")
                .or_else(|| {
                    columns
                        .iter()
                        .find(|c| *c != LINE_COLUMN && *c != SOURCE_COLUMN)
                })
                .cloned()
                .unwrap_or_default();
        }
        egui::ComboBox::from_id_salt(("nf-col", tab.id))
            .selected_text(&tab.new_filter.column)
            .width(100.0)
            .show_ui(ui, |ui| {
                for c in &columns {
                    ui.selectable_value(&mut tab.new_filter.column, c.clone(), c);
                }
            });
        egui::ComboBox::from_id_salt(("nf-op", tab.id))
            .selected_text(tab.new_filter.op.label())
            .width(90.0)
            .show_ui(ui, |ui| {
                for op in FilterOp::ALL {
                    ui.selectable_value(&mut tab.new_filter.op, op, op.label());
                }
            });
        let r = ui.add(
            egui::TextEdit::singleline(&mut tab.new_filter.value)
                .hint_text("value, e.g. WARN")
                .desired_width(140.0),
        );
        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        if ui.button("Add").clicked() || enter {
            let mut f = tab.new_filter.clone();
            f.enabled = true;
            tab.filters.push(f);
            tab.new_filter.value.clear();
            open = false;
        }
        if ui.button("Cancel").clicked() {
            open = false;
        }
    } else if ui
        .button("+ Filter")
        .on_hover_text("Add a column filter, e.g. level ≥ WARN")
        .clicked()
    {
        open = true;
    }
    ui.data_mut(|d| d.insert_temp(filter_open_id, open));
}

fn stderr_text(st: &rlogg_core::stream::StreamStatus) -> String {
    let lines: Vec<&str> = st.stderr.iter().map(String::as_str).collect();
    format!("stderr (last lines):\n{}", lines.join("\n"))
}

fn status_bar(ui: &mut Ui, tab: &mut Tab, pal: &Palette) {
    ui.horizontal_centered(|ui| {
        ui.spacing_mut().item_spacing.x = 14.0;
        let small = |s: String| RichText::new(s).size(12.0).color(pal.weak);
        let infos: Vec<_> = tab.sources.iter().map(|s| s.info()).collect();
        let bytes: u64 = infos.iter().map(|i| i.total_bytes).sum();
        let lines: u64 = infos.iter().map(|i| i.lines).sum();
        if tab.sources.len() == 1 {
            let s = &tab.sources[0];
            match s.stream_def() {
                Some(def) => {
                    ui.label(small(format!("stream: {}", def.command_line())))
                        .on_hover_text(format!("output spooled to {}", s.path().display()));
                }
                None => {
                    ui.label(small(s.path().display().to_string()));
                }
            }
        } else {
            ui.label(small(format!("{} files merged by time", tab.sources.len())));
        }
        ui.label(small(format_size(bytes)));
        ui.label(small(format!("{} lines", group(lines))));
        if let Some(ds) = tab.dataset().cloned() {
            let total = ds.len();
            let shown = tab.row_count();
            if tab.result.rows.is_some() {
                ui.label(small(format!(
                    "{} of {} records",
                    group(shown),
                    group(total)
                )));
            } else {
                ui.label(small(format!("{} records", group(total))));
            }
            if !ds.is_ready() {
                ui.add(
                    egui::ProgressBar::new(ds.progress())
                        .desired_width(120.0)
                        .text(RichText::new("indexing").size(11.0)),
                );
            } else if tab.is_busy() {
                let label = if tab.sort.is_some() {
                    "sorting"
                } else {
                    "filtering"
                };
                ui.add(
                    egui::ProgressBar::new(tab.result.progress)
                        .desired_width(120.0)
                        .animate(true)
                        .text(RichText::new(label).size(11.0)),
                );
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(200));
            }
        }
        for (s, i) in tab.sources.iter().zip(&infos) {
            if let Some(e) = &i.error {
                let r = ui.label(
                    RichText::new(format!("⚠ {}: {e}", s.name()))
                        .size(12.0)
                        .color(Color32::from_rgb(0xe5, 0x53, 0x4b)),
                );
                if let Some(st) = i.stream.as_ref().filter(|st| !st.stderr.is_empty()) {
                    r.on_hover_text(stderr_text(st));
                }
            } else if let Some(st) = i.stream.as_ref().filter(|st| !st.stderr.is_empty()) {
                // a running stream that writes to stderr: show it, but not as an error
                ui.label(small(format!("{} stderr lines", st.stderr.len())))
                    .on_hover_text(stderr_text(st));
            }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let enc = infos.first().map_or("", |i| i.encoding.label());
            ui.label(small(enc.to_string()));
            if let Some(d) = &tab.data {
                let mut names: Vec<&str> = d.profiles.iter().map(|p| p.name()).collect();
                names.dedup();
                ui.label(small(names.join(", ")));
            }
            if tab.tail {
                let text = if tab.table.follow {
                    "following"
                } else {
                    "live"
                };
                ui.label(RichText::new(text).size(12.0).color(pal.bookmark));
            } else {
                ui.label(small("paused".into()));
            }
            if let Some(sel) = tab.selection() {
                let n = sel.end - sel.start;
                let label = if n > 1 {
                    format!("{n} selected")
                } else {
                    format!("row {}", group(sel.start + 1))
                };
                ui.label(small(label));
            }
        });
    });
}

fn detail_pane(ui: &mut Ui, tab: &mut Tab, lib: &Library, pal: &Palette) {
    let Some(sel) = tab.selection() else {
        ui.centered_and_justified(|ui| {
            ui.label(RichText::new("Select a row to see the full record").color(pal.weak))
        });
        return;
    };
    let rows = tab.rows(sel.start, 1);
    let Some(Some(row)) = rows.into_iter().next() else {
        return;
    };
    let source = tab
        .sources
        .get(row.record.row.member)
        .map(|s| s.name())
        .unwrap_or_default();
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!(
                "{source} : line {}  ·  {} line(s)",
                row.record.first_line + 1,
                row.record.line_count
            ))
            .strong(),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("×").on_hover_text("Close (Esc)").clicked() {
                tab.show_detail = false;
            }
            if ui.button("Copy").clicked() {
                ui.ctx().copy_text(row.record.raw.clone());
            }
        });
    });
    ui.separator();
    egui::ScrollArea::both()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let mut text = row.record.raw.as_str();
            ui.add(
                egui::TextEdit::multiline(&mut text)
                    .font(egui::FontId::monospace(lib.settings.font_size))
                    .desired_width(f32::INFINITY)
                    .frame(egui::Frame::NONE),
            );
        });
}

fn keyboard(ui: &Ui, tab: &mut Tab, search_id: Id, requests: &mut Vec<ViewRequest>) {
    let ctx = ui.ctx().clone();
    let typing = ctx.egui_wants_keyboard_input();
    let sc = |m: Modifiers, k: Key| KeyboardShortcut::new(m, k);
    let pressed = |s: KeyboardShortcut| ctx.input_mut(|i| i.consume_shortcut(&s));
    if pressed(sc(Modifiers::COMMAND, Key::F)) {
        ctx.memory_mut(|m| m.request_focus(search_id));
    }
    if pressed(sc(Modifiers::NONE, Key::F3)) {
        tab.jump_hit(true);
    }
    if pressed(sc(Modifiers::SHIFT, Key::F3)) {
        tab.jump_hit(false);
    }
    if pressed(sc(Modifiers::NONE, Key::F2)) {
        tab.jump_bookmark(true);
    }
    if pressed(sc(Modifiers::SHIFT, Key::F2)) {
        tab.jump_bookmark(false);
    }
    if pressed(sc(Modifiers::COMMAND, Key::T)) {
        tab.set_tail(!tab.tail);
    }
    if typing {
        return;
    }
    if pressed(sc(Modifiers::COMMAND, Key::B)) {
        tab.toggle_bookmarks();
    }
    if !tab.table.focus {
        return;
    }
    let page = 30;
    let cur = tab.table.cursor.unwrap_or(0);
    let n = tab.row_count();
    let moves: [(KeyboardShortcut, i64, bool); 8] = [
        (sc(Modifiers::NONE, Key::ArrowDown), 1, false),
        (sc(Modifiers::NONE, Key::ArrowUp), -1, false),
        (sc(Modifiers::SHIFT, Key::ArrowDown), 1, true),
        (sc(Modifiers::SHIFT, Key::ArrowUp), -1, true),
        (sc(Modifiers::NONE, Key::PageDown), page, false),
        (sc(Modifiers::NONE, Key::PageUp), -page, false),
        (sc(Modifiers::SHIFT, Key::PageDown), page, true),
        (sc(Modifiers::SHIFT, Key::PageUp), -page, true),
    ];
    for (s, d, extend) in moves {
        if pressed(s) {
            let target = (cur as i64 + d).clamp(0, n.saturating_sub(1) as i64) as u64;
            tab.select(target, extend);
        }
    }
    if pressed(sc(Modifiers::NONE, Key::Home)) || pressed(sc(Modifiers::COMMAND, Key::Home)) {
        tab.table.follow = false;
        tab.select(0, false);
    }
    if pressed(sc(Modifiers::NONE, Key::End)) || pressed(sc(Modifiers::COMMAND, Key::End)) {
        tab.select(n.saturating_sub(1), false);
        if tab.tail {
            tab.table.follow = true;
        }
    }
    if pressed(sc(Modifiers::COMMAND, Key::C)) {
        copy_selection(ui, tab, requests);
    }
    if pressed(sc(Modifiers::NONE, Key::M)) {
        tab.toggle_bookmarks();
    }
    if pressed(sc(Modifiers::NONE, Key::Enter)) {
        tab.show_detail = !tab.show_detail;
    }
    if pressed(sc(Modifiers::NONE, Key::Escape)) {
        tab.show_detail = false;
    }
    if pressed(sc(Modifiers::COMMAND, Key::A)) && n > 0 {
        tab.table.anchor = Some(0);
        tab.table.cursor = Some(n - 1);
    }
}

/// Add `text` to the "Quick highlights" rule set and make sure it is active in the tab.
fn quick_highlight(tab: &mut Tab, lib: &mut Library, text: &str) {
    let idx = if let Some(i) = lib.rule_sets.iter().position(|r| r.def.name == QUICK_SET) {
        i
    } else {
        lib.rule_sets.push(RuleSetEntry {
            def: RuleSetDef {
                name: QUICK_SET.into(),
                ..RuleSetDef::default()
            },
            path: None,
            dirty: true,
        });
        lib.rule_sets.len() - 1
    };
    let set = &mut lib.rule_sets[idx].def;
    let color = QUICK_COLORS[set.rules.len() % QUICK_COLORS.len()];
    set.rules.push(RuleDef {
        pattern: text.to_string(),
        case_sensitive: true,
        scope: Scope::Match,
        style: Style {
            bg: Rgba::parse(color),
            ..Style::default()
        },
        ..RuleDef::default()
    });
    if let Err(e) = lib.save_rule_set(idx) {
        tracing::warn!("cannot save quick highlights: {e}");
    }
    lib.rules_generation += 1;
    if let Some(active) = &mut tab.rule_sets
        && !active.iter().any(|n| n == QUICK_SET)
    {
        active.push(QUICK_SET.into());
    }
}

/// Format a number with thousands separators.
pub fn group(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}
