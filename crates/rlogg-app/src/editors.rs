//! Editor windows for highlighter rule sets and format profiles.

use std::path::PathBuf;

use eframe::egui::{self, Color32, RichText, Ui, color_picker::Alpha};
use rlogg_core::highlight::{Rgba, RuleAction, RuleDef, RuleSetDef, Scope, compile_pattern};
use rlogg_core::profile::{Profile, ProfileDef, TimestampDef};
use rlogg_core::time::format_nanos;

use crate::library::{Library, RuleSetEntry};
use crate::theme::{Palette, rule_bg, rule_fg, to_rgba};

/// State of the rule set editor.
#[derive(Default)]
pub struct RulesEditor {
    pub open: bool,
    selected: usize,
    message: Option<String>,
    save: bool,
    revert: bool,
}

impl RulesEditor {
    /// Show the window. `columns` are offered for column restrictions.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        lib: &mut Library,
        columns: &[String],
        pal: &Palette,
    ) {
        if !self.open {
            return;
        }
        let mut open = self.open;
        egui::Window::new("Highlighters")
            .open(&mut open)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .default_size([980.0, 520.0])
            .resizable(true)
            .show(ctx, |ui| self.ui(ui, lib, columns, pal));
        self.open = open;
    }

    fn ui(&mut self, ui: &mut Ui, lib: &mut Library, columns: &[String], pal: &Palette) {
        let mut changed = false;
        egui::Panel::left("rule-sets-list")
            .resizable(false)
            .exact_size(190.0)
            .show(ui, |ui| {
                ui.label(RichText::new("Rule sets").strong());
                ui.add_space(4.0);
                for (i, set) in lib.rule_sets.iter().enumerate() {
                    let label = if set.dirty {
                        format!("● {}", set.def.name)
                    } else {
                        set.def.name.clone()
                    };
                    if ui.selectable_label(self.selected == i, label).clicked() {
                        self.selected = i;
                    }
                }
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    if ui.button("New").clicked() {
                        lib.rule_sets.push(RuleSetEntry {
                            def: RuleSetDef {
                                name: unique_name(lib, "New rule set"),
                                rules: vec![RuleDef {
                                    pattern: "example".into(),
                                    ..RuleDef::default()
                                }],
                                ..RuleSetDef::default()
                            },
                            path: None,
                            dirty: true,
                        });
                        self.selected = lib.rule_sets.len() - 1;
                        changed = true;
                    }
                    if let Some(cur) = lib.rule_sets.get(self.selected).cloned() {
                        if ui.button("Duplicate").clicked() {
                            let mut def = cur.def.clone();
                            def.name = unique_name(lib, &format!("{} copy", def.name));
                            lib.rule_sets.push(RuleSetEntry {
                                def,
                                path: None,
                                dirty: true,
                            });
                            self.selected = lib.rule_sets.len() - 1;
                            changed = true;
                        }
                        if ui.button("Delete").clicked() {
                            if let Err(e) = lib.delete_rule_set(self.selected) {
                                self.message = Some(e);
                            }
                            self.selected = self.selected.saturating_sub(1);
                            changed = true;
                        }
                    }
                });
                ui.add_space(8.0);
                ui.label(
                    RichText::new(format!("Stored in\n{}", lib.paths.rules_dir().display()))
                        .size(11.0)
                        .color(pal.weak),
                );
                for e in &lib.rule_errors {
                    ui.label(
                        RichText::new(format!("⚠ {e}"))
                            .size(11.0)
                            .color(Color32::from_rgb(0xe5, 0x53, 0x4b)),
                    );
                }
            });

        egui::CentralPanel::default_margins().show(ui, |ui| {
            let Some(entry) = lib.rule_sets.get_mut(self.selected) else {
                ui.label("No rule set selected");
                return;
            };
            let set = &mut entry.def;
            egui::Grid::new("set-props")
                .num_columns(2)
                .spacing([10.0, 6.0])
                .show(ui, |ui| {
                    ui.label("Name");
                    changed |= ui.text_edit_singleline(&mut set.name).changed();
                    ui.end_row();
                    ui.label("Default");
                    changed |= ui
                        .checkbox(&mut set.enabled, "Active by default in new views")
                        .changed();
                    ui.end_row();
                    ui.label("Profiles");
                    let mut profiles = set.profiles.join(", ");
                    if ui
                        .add(egui::TextEdit::singleline(&mut profiles).hint_text("all profiles"))
                        .on_hover_text(
                            "Only active by default for these profiles (comma-separated)",
                        )
                        .changed()
                    {
                        set.profiles = profiles
                            .split(',')
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty())
                            .collect();
                        changed = true;
                    }
                    ui.end_row();
                });
            ui.add_space(6.0);
            ui.label(
                RichText::new(
                    "Rules are checked top to bottom: the first matching row rule colors the row; \
                     match rules color only the matched text. Changes are previewed live.",
                )
                .size(12.0)
                .color(pal.weak),
            );
            ui.separator();
            let mut action: Option<(usize, i32)> = None; // (rule, -1 up / 1 down / 0 delete)
            egui::ScrollArea::vertical()
                .max_height(ui.available_height() - 40.0)
                .show(ui, |ui| {
                    egui::Grid::new("rules-grid")
                        .striped(true)
                        .spacing([8.0, 6.0])
                        .show(ui, |ui| {
                            for h in [
                                "On",
                                "Pattern",
                                "Regex",
                                "Aa",
                                "Column",
                                "Action",
                                "Scope",
                                "Text",
                                "Background",
                                "Style",
                                "Preview",
                                "",
                            ] {
                                ui.label(RichText::new(h).size(12.0).color(pal.weak));
                            }
                            ui.end_row();
                            let n = set.rules.len();
                            for (i, r) in set.rules.iter_mut().enumerate() {
                                changed |= rule_row(ui, i, r, columns, pal, n, &mut action);
                                ui.end_row();
                            }
                        });
                });
            if let Some((i, op)) = action {
                match op {
                    0 => {
                        set.rules.remove(i);
                    }
                    -1 if i > 0 => set.rules.swap(i, i - 1),
                    1 if i + 1 < set.rules.len() => set.rules.swap(i, i + 1),
                    _ => {}
                }
                changed = true;
            }
            ui.horizontal(|ui| {
                if ui.button("+ Add rule").clicked() {
                    set.rules.push(RuleDef::default());
                    changed = true;
                }
                ui.separator();
                let dirty = entry.dirty;
                if ui
                    .add_enabled(dirty || changed, egui::Button::new("💾 Save"))
                    .clicked()
                {
                    self.message = None;
                    changed = true;
                    self.save = true;
                }
                if ui
                    .add_enabled(dirty && entry.path.is_some(), egui::Button::new("Revert"))
                    .clicked()
                {
                    entry.dirty = false;
                    self.revert = true;
                }
                if let Some(m) = &self.message {
                    ui.label(RichText::new(m).color(pal.weak));
                }
            });
            if changed {
                entry.dirty = true;
            }
        });
        if self.save {
            self.save = false;
            if let Err(e) = lib.save_rule_set(self.selected) {
                self.message = Some(format!("Save failed: {e}"));
            } else {
                self.message = Some("Saved".into());
            }
        }
        if self.revert {
            self.revert = false;
            lib.reload_rules();
        }
        if changed {
            lib.rules_generation += 1;
        }
    }
}

fn rule_row(
    ui: &mut Ui,
    i: usize,
    r: &mut RuleDef,
    columns: &[String],
    pal: &Palette,
    n: usize,
    action: &mut Option<(usize, i32)>,
) -> bool {
    let mut changed = false;
    changed |= ui.checkbox(&mut r.enabled, "").changed();
    let err = (!r.pattern.is_empty())
        .then(|| compile_pattern(&r.pattern, r.regex, r.case_sensitive).err())
        .flatten();
    let mut edit = egui::TextEdit::singleline(&mut r.pattern)
        .desired_width(200.0)
        .font(egui::TextStyle::Monospace)
        .hint_text("text or regex");
    if err.is_some() {
        edit = edit.text_color(Color32::from_rgb(0xe5, 0x53, 0x4b));
    }
    let resp = ui.add_sized([220.0, 20.0], edit);
    changed |= resp.changed();
    if let Some(e) = err {
        resp.on_hover_text(format!("invalid regex: {e}"));
    }
    changed |= ui
        .checkbox(&mut r.regex, "")
        .on_hover_text("Regular expression")
        .changed();
    changed |= ui
        .checkbox(&mut r.case_sensitive, "")
        .on_hover_text("Case sensitive")
        .changed();
    let col_label = if r.column.is_empty() {
        "any".to_string()
    } else {
        r.column.clone()
    };
    egui::ComboBox::from_id_salt(("rule-col", i))
        .selected_text(col_label)
        .width(90.0)
        .show_ui(ui, |ui| {
            changed |= ui
                .selectable_value(&mut r.column, String::new(), "any")
                .changed();
            let mut cols: Vec<String> = columns.to_vec();
            if !r.column.is_empty() && !cols.contains(&r.column) {
                cols.push(r.column.clone());
            }
            for c in cols {
                changed |= ui.selectable_value(&mut r.column, c.clone(), c).changed();
            }
        });
    egui::ComboBox::from_id_salt(("rule-action", i))
        .selected_text(r.action.label())
        .width(90.0)
        .show_ui(ui, |ui| {
            for a in RuleAction::ALL {
                changed |= ui.selectable_value(&mut r.action, a, a.label()).changed();
            }
        });
    let is_hl = r.action == RuleAction::Highlight;
    ui.add_enabled_ui(is_hl, |ui| {
        egui::ComboBox::from_id_salt(("rule-scope", i))
            .selected_text(match r.scope {
                Scope::Row => "Row",
                Scope::Match => "Match",
            })
            .width(70.0)
            .show_ui(ui, |ui| {
                changed |= ui
                    .selectable_value(&mut r.scope, Scope::Row, "Row")
                    .changed();
                changed |= ui
                    .selectable_value(&mut r.scope, Scope::Match, "Match")
                    .changed();
            });
    });
    ui.add_enabled_ui(is_hl, |ui| {
        changed |= color_opt(ui, &mut r.style.fg, Color32::from_rgb(0xff, 0x6b, 0x6b));
    });
    ui.add_enabled_ui(is_hl, |ui| {
        changed |= color_opt(
            ui,
            &mut r.style.bg,
            Color32::from_rgba_unmultiplied(0xc0, 0x39, 0x2b, 0x66),
        );
    });
    ui.add_enabled_ui(is_hl, |ui| {
        ui.horizontal(|ui| {
            changed |= ui
                .toggle_value(&mut r.style.bold, RichText::new("B").strong())
                .changed();
            changed |= ui
                .toggle_value(&mut r.style.italic, RichText::new("I").italics())
                .changed();
            changed |= ui
                .toggle_value(&mut r.style.underline, RichText::new("U").underline())
                .changed();
        });
    });
    // preview
    let sample = if r.pattern.is_empty() {
        "sample"
    } else {
        r.pattern.as_str()
    };
    let sample: String = sample.chars().take(18).collect();
    let mut text = RichText::new(sample).monospace();
    if let Some(fg) = r.style.fg {
        text = text.color(rule_fg(fg, pal.dark));
    }
    if let Some(bg) = r.style.bg {
        text = text.background_color(rule_bg(bg));
    }
    if r.style.bold {
        text = text.strong();
    }
    if r.style.italic {
        text = text.italics();
    }
    if r.style.underline {
        text = text.underline();
    }
    if is_hl {
        ui.label(text);
    } else {
        ui.label(RichText::new(r.action.label()).italics().color(pal.weak));
    }
    ui.horizontal(|ui| {
        if ui.add_enabled(i > 0, egui::Button::new("↑")).clicked() {
            *action = Some((i, -1));
        }
        if ui.add_enabled(i + 1 < n, egui::Button::new("↓")).clicked() {
            *action = Some((i, 1));
        }
        if ui.button("🗑").on_hover_text("Delete rule").clicked() {
            *action = Some((i, 0));
        }
    });
    changed
}

fn color_opt(ui: &mut Ui, c: &mut Option<Rgba>, default: Color32) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        let mut on = c.is_some();
        if ui.checkbox(&mut on, "").changed() {
            *c = on.then(|| to_rgba(default));
            changed = true;
        }
        if let Some(v) = c {
            let [r, g, b, a] = v.0;
            let mut col = Color32::from_rgba_unmultiplied(r, g, b, a);
            if egui::color_picker::color_edit_button_srgba(ui, &mut col, Alpha::OnlyBlend).changed()
            {
                *v = to_rgba(col);
                changed = true;
            }
        }
    });
    changed
}

fn unique_name(lib: &Library, base: &str) -> String {
    let mut name = base.to_string();
    let mut i = 2;
    while lib.rule_sets.iter().any(|r| r.def.name == name) {
        name = format!("{base} {i}");
        i += 1;
    }
    name
}

/// State of the profile editor.
#[derive(Default)]
pub struct ProfilesEditor {
    pub open: bool,
    selected: Option<String>,
    draft: Option<(ProfileDef, Option<PathBuf>)>,
    sample: String,
    message: Option<String>,
}

/// What the profile editor changed.
pub enum ProfileChange {
    None,
    /// Profiles were saved or deleted; tabs should rebuild.
    Reload,
}

impl ProfilesEditor {
    /// Show the window. `sample` provides preview lines from the active tab.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        lib: &mut Library,
        sample: &[String],
        pal: &Palette,
    ) -> ProfileChange {
        if !self.open {
            return ProfileChange::None;
        }
        let mut change = ProfileChange::None;
        let mut open = self.open;
        egui::Window::new("Format profiles")
            .open(&mut open)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .default_size([960.0, 600.0])
            .resizable(true)
            .show(ctx, |ui| change = self.ui(ui, lib, sample, pal));
        self.open = open;
        change
    }

    fn ui(
        &mut self,
        ui: &mut Ui,
        lib: &mut Library,
        sample: &[String],
        pal: &Palette,
    ) -> ProfileChange {
        let mut change = ProfileChange::None;
        if self.sample.is_empty() && !sample.is_empty() {
            self.sample = sample
                .iter()
                .take(40)
                .cloned()
                .collect::<Vec<_>>()
                .join("\n");
        }
        egui::Panel::left("profiles-list")
            .resizable(false)
            .exact_size(210.0)
            .show(ui, |ui| {
                ui.label(RichText::new("Profiles").strong());
                ui.add_space(4.0);
                egui::ScrollArea::vertical()
                    .max_height(ui.available_height() - 110.0)
                    .show(ui, |ui| {
                        for p in &lib.profiles {
                            let name = p.name().to_string();
                            let label = if p.is_builtin() {
                                RichText::new(&name).italics()
                            } else {
                                RichText::new(&name)
                            };
                            if ui
                                .selectable_label(self.selected.as_deref() == Some(&name), label)
                                .on_hover_text(if p.is_builtin() {
                                    "built-in (read-only)"
                                } else {
                                    "custom"
                                })
                                .clicked()
                            {
                                self.select(lib, &name);
                            }
                        }
                    });
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    if ui.button("New").clicked() {
                        let def = ProfileDef {
                            name: "My format".into(),
                            regex: r"^(?<time>\S+ \S+) (?<level>\w+) (?<message>.*)$".into(),
                            timestamp: Some(TimestampDef::default()),
                            ..ProfileDef::default()
                        };
                        self.selected = Some(def.name.clone());
                        self.draft = Some((def, None));
                    }
                    if let Some((def, _)) = self.current(lib) {
                        if ui.button("Duplicate").clicked() {
                            let mut d = def.clone();
                            d.name = format!("{} (custom)", d.name);
                            self.selected = Some(d.name.clone());
                            self.draft = Some((d, None));
                        }
                    }
                    let user_path = self.draft.as_ref().and_then(|(_, p)| p.clone());
                    if let Some(path) = user_path
                        && ui.button("Delete").clicked()
                    {
                        match lib.delete_profile(&path) {
                            Ok(()) => {
                                self.draft = None;
                                self.selected = None;
                                change = ProfileChange::Reload;
                            }
                            Err(e) => self.message = Some(e),
                        }
                    }
                });
                ui.label(
                    RichText::new(format!("Stored in\n{}", lib.paths.profiles_dir().display()))
                        .size(11.0)
                        .color(pal.weak),
                );
                for e in &lib.profile_errors {
                    ui.label(
                        RichText::new(format!("⚠ {e}"))
                            .size(11.0)
                            .color(Color32::from_rgb(0xe5, 0x53, 0x4b)),
                    );
                }
            });

        egui::CentralPanel::default_margins().show(ui, |ui| {
            let builtin = self
                .selected
                .as_ref()
                .and_then(|n| lib.profile(n))
                .is_some_and(|p| p.is_builtin())
                && self.draft.as_ref().is_none_or(|(_, p)| p.is_none() && self.draft_is_builtin(lib));
            let Some((def, path)) = &mut self.draft else {
                ui.label(RichText::new("Select a profile on the left, or create a new one.").color(pal.weak));
                return;
            };
            if builtin {
                ui.label(
                    RichText::new("Built-in profile (read-only). Use “Duplicate” to customize it.")
                        .color(pal.weak),
                );
            }
            ui.add_enabled_ui(!builtin, |ui| {
                egui::Grid::new("profile-props").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                    ui.label("Name");
                    ui.text_edit_singleline(&mut def.name);
                    ui.end_row();
                    ui.label("Description");
                    ui.add(egui::TextEdit::singleline(&mut def.description).desired_width(420.0));
                    ui.end_row();
                    ui.label("File globs");
                    let mut globs = def.globs.join(";");
                    if ui
                        .add(egui::TextEdit::singleline(&mut globs).hint_text("e.g. *.log;app-*.txt (optional)"))
                        .changed()
                    {
                        def.globs = globs
                            .split(';')
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty())
                            .collect();
                    }
                    ui.end_row();
                    ui.label("Line regex");
                    ui.add(
                        egui::TextEdit::multiline(&mut def.regex)
                            .font(egui::TextStyle::Monospace)
                            .desired_rows(2)
                            .desired_width(f32::INFINITY)
                            .hint_text("named groups become columns: (?<time>…) (?<level>…) (?<message>.*)"),
                    );
                    ui.end_row();
                    ui.label("Timestamp");
                    ui.horizontal(|ui| {
                        let mut has = def.timestamp.is_some();
                        if ui.checkbox(&mut has, "").changed() {
                            def.timestamp = has.then(TimestampDef::default);
                        }
                        if let Some(ts) = &mut def.timestamp {
                            ui.label("column");
                            ui.add(egui::TextEdit::singleline(&mut ts.column).desired_width(90.0));
                            ui.label("format");
                            ui.add(
                                egui::TextEdit::singleline(&mut ts.format)
                                    .desired_width(200.0)
                                    .hint_text("auto | epoch_ms | %d/%b/%Y:%H:%M:%S %z"),
                            );
                        } else {
                            ui.label(RichText::new("needed for merging files by time").color(pal.weak));
                        }
                    });
                    ui.end_row();
                    ui.label("Multi-line");
                    ui.checkbox(&mut def.multiline, "Lines not matching the regex belong to the previous record");
                    ui.end_row();
                    let list = |ui: &mut Ui, v: &mut Vec<String>, hint: &str| {
                        let mut s = v.join(", ");
                        if ui
                            .add(egui::TextEdit::singleline(&mut s).desired_width(420.0).hint_text(hint))
                            .changed()
                        {
                            *v = s.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect();
                        }
                    };
                    ui.label("Column order");
                    list(ui, &mut def.column_order, "e.g. time, level, message (default: regex order)");
                    ui.end_row();
                    ui.label("Hidden columns");
                    list(ui, &mut def.hidden, "e.g. host, pid (can be shown via Columns)");
                    ui.end_row();
                });
            });

            let compiled = Profile::compile(def.clone());
            ui.horizontal(|ui| {
                match &compiled {
                    Ok(p) => ui.label(
                        RichText::new(format!("✔ valid · columns: {}", p.columns().join(", ")))
                            .color(pal.bookmark),
                    ),
                    Err(e) => ui.label(RichText::new(format!("✖ {e}")).color(Color32::from_rgb(0xe5, 0x53, 0x4b))),
                };
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if !builtin
                        && ui
                            .add_enabled(compiled.is_ok(), egui::Button::new("💾 Save"))
                            .clicked()
                    {
                        match lib.save_profile(def, path.as_deref()) {
                            Ok(p) => {
                                *path = Some(p);
                                self.selected = Some(def.name.clone());
                                self.message = Some("Saved – open tabs were reloaded".into());
                                change = ProfileChange::Reload;
                            }
                            Err(e) => self.message = Some(e),
                        }
                    }
                    if let Some(m) = &self.message {
                        ui.label(RichText::new(m).color(pal.weak));
                    }
                });
            });
            ui.separator();
            ui.label(RichText::new("Preview – sample lines (editable)").strong());
            egui::ScrollArea::vertical()
                .id_salt("profile-sample")
                .max_height(110.0)
                .show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(&mut self.sample)
                            .font(egui::TextStyle::Monospace)
                            .desired_rows(6)
                            .desired_width(f32::INFINITY)
                            .hint_text("paste sample lines here"),
                    );
                });
            ui.add_space(6.0);
            if let Ok(p) = compiled {
                preview(ui, &p, &self.sample, pal);
            }
        });
        change
    }

    fn draft_is_builtin(&self, lib: &Library) -> bool {
        self.draft
            .as_ref()
            .and_then(|(d, _)| lib.profile(&d.name))
            .is_some_and(|p| p.is_builtin())
    }

    fn current(&self, lib: &Library) -> Option<(ProfileDef, Option<PathBuf>)> {
        if let Some(d) = &self.draft {
            return Some(d.clone());
        }
        let name = self.selected.as_ref()?;
        lib.profile(name).map(|p| (p.def().clone(), None))
    }

    /// Open the editor with a profile selected.
    pub fn select(&mut self, lib: &Library, name: &str) {
        self.selected = Some(name.to_string());
        self.message = None;
        self.draft = lib.profile(name).map(|p| {
            let path = lib
                .user_profiles
                .iter()
                .find(|u| u.def.name == name)
                .map(|u| u.path.clone());
            (p.def().clone(), path)
        });
    }
}

fn preview(ui: &mut Ui, p: &Profile, sample: &str, pal: &Palette) {
    egui::ScrollArea::both()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Grid::new("profile-preview")
                .striped(true)
                .spacing([12.0, 4.0])
                .show(ui, |ui| {
                    ui.label("");
                    for c in p.columns() {
                        ui.label(RichText::new(c).strong());
                    }
                    if p.timestamp_column().is_some() {
                        ui.label(RichText::new("parsed time").color(pal.weak));
                    }
                    ui.end_row();
                    let mut cells = Vec::new();
                    for line in sample.lines().take(40) {
                        let ok = p.split(line, &mut cells);
                        let mark = if ok {
                            RichText::new("✔").color(pal.bookmark)
                        } else if p.is_multiline() {
                            RichText::new("↵").color(pal.weak)
                        } else {
                            RichText::new("✖").color(Color32::from_rgb(0xe5, 0x53, 0x4b))
                        };
                        ui.label(mark).on_hover_text(if ok {
                            "matches"
                        } else if p.is_multiline() {
                            "continuation of the previous record"
                        } else {
                            "no match – shown in the message column"
                        });
                        for c in &cells {
                            let short: String = c.chars().take(80).collect();
                            ui.label(RichText::new(short).monospace().size(12.0));
                        }
                        if let Some(tc) = p.timestamp_column() {
                            let ts = ok.then(|| p.parse_timestamp(&cells[tc])).flatten();
                            ui.label(
                                RichText::new(ts.map_or_else(|| "–".to_string(), format_nanos))
                                    .monospace()
                                    .size(12.0)
                                    .color(pal.weak),
                            );
                        }
                        ui.end_row();
                    }
                });
        });
}
