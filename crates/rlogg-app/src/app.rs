//! The application: menu, tabs, explorer, editors and session handling.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Id, Key, KeyboardShortcut, Modifiers, RichText, Ui};
use rlogg_core::config::{self, ConfigPaths, Session, Theme};

use crate::editors::{ProfileChange, ProfilesEditor, RulesEditor};
use crate::explorer::{Explorer, ExplorerAction, StreamItem, StreamList};
use crate::library::Library;
use crate::tab::Tab;
use crate::theme::{self, Palette};
use crate::view::{self, ViewRequest};

pub struct RloggApp {
    lib: Library,
    explorer: Explorer,
    tabs: Vec<Tab>,
    active: usize,
    rules_editor: RulesEditor,
    profiles_editor: ProfilesEditor,
    show_explorer: bool,
    applied_theme: Option<(Theme, f32)>,
    last_session: Option<Session>,
    last_save: Instant,
    last_gc: Instant,
    toast: Option<(String, Instant)>,
    about: bool,
    shortcuts: bool,
}

impl RloggApp {
    pub fn new(cc: &eframe::CreationContext<'_>, args: Vec<PathBuf>) -> Self {
        Self::with_config(cc, args, ConfigPaths::default_location())
    }

    /// Create the app with a specific config directory.
    pub fn with_config(
        cc: &eframe::CreationContext<'_>,
        args: Vec<PathBuf>,
        paths: ConfigPaths,
    ) -> Self {
        let ctx = cc.egui_ctx.clone();
        theme::install_fonts(&ctx);
        let notifier: rlogg_core::Notifier = Arc::new(move || ctx.request_repaint());
        let mut lib = Library::load(paths, Arc::clone(&notifier));
        let session: Session = config::load_toml(&lib.paths.session_file()).unwrap_or_default();
        let mut explorer = Explorer::new(session.folders.clone(), session.files.clone(), notifier);
        let mut tabs: Vec<Tab> = session
            .tabs
            .iter()
            .filter(|t| !t.files.is_empty())
            .map(|t| Tab::from_state(t, &mut lib))
            .collect();
        let mut active = session.active_tab.min(tabs.len().saturating_sub(1));
        // command line: files open in tabs, folders are watched
        for p in args {
            let p = std::path::absolute(&p).unwrap_or(p);
            if p.is_dir() {
                explorer.add_folder(p, &lib.settings.default_folder_glob);
            } else {
                explorer.add_file(p.clone());
                if let Some(i) = tabs.iter().position(|t| t.files == [p.clone()]) {
                    active = i;
                } else {
                    tabs.push(Tab::new(vec![p], &mut lib));
                    active = tabs.len() - 1;
                }
            }
        }
        Self {
            lib,
            explorer,
            tabs,
            active,
            rules_editor: RulesEditor::default(),
            profiles_editor: ProfilesEditor::default(),
            show_explorer: true,
            applied_theme: None,
            last_session: Some(session),
            last_save: Instant::now(),
            last_gc: Instant::now(),
            toast: None,
            about: false,
            shortcuts: false,
        }
    }

    /// The open tabs (for scripted use, e.g. screenshots).
    pub fn tabs_mut(&mut self) -> &mut Vec<Tab> {
        &mut self.tabs
    }

    /// Index of the active tab.
    pub fn active_tab(&self) -> usize {
        self.active
    }

    /// The shared library.
    pub fn library_mut(&mut self) -> &mut Library {
        &mut self.lib
    }

    /// Open or close the rule set editor.
    pub fn show_rules_editor(&mut self, open: bool) {
        self.rules_editor.open = open;
    }

    /// Open or close the profile editor.
    pub fn show_profiles_editor(&mut self, open: bool) {
        if open {
            self.open_profiles_editor();
        } else {
            self.profiles_editor.open = false;
        }
    }

    fn session(&self) -> Session {
        Session {
            folders: self.explorer.folders.clone(),
            files: self.explorer.files.clone(),
            tabs: self.tabs.iter().map(Tab::to_state).collect(),
            active_tab: self.active,
        }
    }

    fn save_session(&mut self, force: bool) {
        let s = self.session();
        if force || self.last_session.as_ref() != Some(&s) {
            if let Err(e) = config::save_toml(&self.lib.paths.session_file(), &s) {
                tracing::warn!("cannot save session: {e}");
            }
            self.last_session = Some(s);
        }
    }

    /// Open one file or stream (focus an existing tab showing exactly this one).
    pub fn open_file(&mut self, path: PathBuf) {
        if !self.lib.is_stream(&path) {
            self.explorer.add_file(path.clone());
        }
        if let Some(i) = self.tabs.iter().position(|t| t.files == [path.clone()]) {
            self.active = i;
            return;
        }
        self.tabs.push(Tab::new(vec![path], &mut self.lib));
        self.active = self.tabs.len() - 1;
    }

    pub fn open_together(&mut self, files: Vec<PathBuf>) {
        if files.len() == 1 {
            self.open_file(files.into_iter().next().expect("one"));
            return;
        }
        let mut sorted = files.clone();
        sorted.sort();
        if let Some(i) = self.tabs.iter().position(|t| {
            let mut f = t.files.clone();
            f.sort();
            f == sorted
        }) {
            self.active = i;
            return;
        }
        self.tabs.push(Tab::new(files, &mut self.lib));
        self.active = self.tabs.len() - 1;
    }

    fn open_files_dialog(&mut self) {
        if let Some(files) = rfd::FileDialog::new()
            .add_filter("Log files", &["log", "txt", "out", "err", "json", "csv"])
            .add_filter("All files", &["*"])
            .pick_files()
        {
            for f in files {
                self.open_file(f);
            }
        }
    }

    fn add_folder_dialog(&mut self) {
        if let Some(dir) = rfd::FileDialog::new().pick_folder() {
            let glob = self.lib.settings.default_folder_glob.clone();
            self.explorer.add_folder(dir, &glob);
        }
    }

    fn close_tab(&mut self, i: usize) {
        if i < self.tabs.len() {
            self.tabs.remove(i);
            if self.active >= self.tabs.len() {
                self.active = self.tabs.len().saturating_sub(1);
            } else if i < self.active {
                self.active -= 1;
            }
        }
    }

    fn notify(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
    }

    fn menu_bar(&mut self, ui: &mut Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                if ui.button("Open files…            Ctrl+O").clicked() {
                    self.open_files_dialog();
                    ui.close();
                }
                if ui.button("Add folder…").clicked() {
                    self.add_folder_dialog();
                    ui.close();
                }
                ui.separator();
                if ui
                    .add_enabled(
                        !self.tabs.is_empty(),
                        egui::Button::new("Close tab            Ctrl+W"),
                    )
                    .clicked()
                {
                    self.close_tab(self.active);
                    ui.close();
                }
                if ui
                    .button("Reload file")
                    .on_hover_text("Streams restart their command")
                    .clicked()
                {
                    if let Some(t) = self.tabs.get(self.active) {
                        for s in &t.sources {
                            s.reload();
                        }
                    }
                    ui.close();
                }
                ui.separator();
                if ui.button("Quit").clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
            ui.menu_button("View", |ui| {
                ui.checkbox(&mut self.show_explorer, "Explorer");
                ui.separator();
                let mut theme = self.lib.settings.theme;
                ui.radio_value(&mut theme, Theme::Dark, "Dark theme");
                ui.radio_value(&mut theme, Theme::Light, "Light theme");
                if theme != self.lib.settings.theme {
                    self.lib.settings.theme = theme;
                    self.lib.save_settings();
                }
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label("Font size");
                    if ui.button("−").clicked() {
                        self.change_font(-1.0);
                    }
                    ui.label(format!("{:.0}", self.lib.settings.font_size));
                    if ui.button("+").clicked() {
                        self.change_font(1.0);
                    }
                });
            });
            ui.menu_button("Tools", |ui| {
                if ui.button("Highlighters…").clicked() {
                    self.rules_editor.open = true;
                    ui.close();
                }
                if ui.button("Format profiles…").clicked() {
                    self.open_profiles_editor();
                    ui.close();
                }
                ui.separator();
                if ui.button("Open config folder").clicked() {
                    let path = self.lib.paths.root.clone();
                    if let Err(e) = open_in_os(&path) {
                        self.notify(format!("Cannot open {}: {e}", path.display()));
                    }
                    ui.close();
                }
                if ui.button("Open streams folder").clicked() {
                    let path = self.lib.paths.streams_dir();
                    if let Err(e) = std::fs::create_dir_all(&path).and_then(|()| open_in_os(&path))
                    {
                        self.notify(format!("Cannot open {}: {e}", path.display()));
                    }
                    ui.close();
                }
            });
            ui.menu_button("Help", |ui| {
                if ui.button("Keyboard shortcuts").clicked() {
                    self.shortcuts = true;
                    ui.close();
                }
                if ui.button("About rlogg").clicked() {
                    self.about = true;
                    ui.close();
                }
            });
        });
    }

    fn change_font(&mut self, delta: f32) {
        self.lib.settings.font_size = (self.lib.settings.font_size + delta).clamp(8.0, 28.0);
        self.lib.save_settings();
    }

    fn open_profiles_editor(&mut self) {
        self.profiles_editor.open = true;
        if let Some(t) = self.tabs.get(self.active)
            && let Some(d) = &t.data
            && let Some(p) = d.profiles.first()
        {
            let name = p.name().to_string();
            self.profiles_editor.select(&self.lib, &name);
        }
    }

    fn tab_bar(&mut self, ui: &mut Ui, pal: &Palette) {
        let mut close = None;
        egui::ScrollArea::horizontal()
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    for (i, t) in self.tabs.iter().enumerate() {
                        let active = i == self.active;
                        let fill = if active {
                            pal.table_bg
                        } else {
                            egui::Color32::TRANSPARENT
                        };
                        let r = egui::Frame::new()
                            .fill(fill)
                            .corner_radius(egui::CornerRadius {
                                nw: 6,
                                ne: 6,
                                sw: 0,
                                se: 0,
                            })
                            .inner_margin(egui::Margin {
                                left: 10,
                                right: 4,
                                top: 5,
                                bottom: 5,
                            })
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    let icon = if t.is_merged() { "⊞ " } else { "" };
                                    let mut text = RichText::new(format!("{icon}{}", t.title()));
                                    if active {
                                        text = text.strong();
                                    } else {
                                        text = text.color(pal.weak);
                                    }
                                    let lr =
                                        ui.add(egui::Label::new(text).sense(egui::Sense::click()));
                                    let x = ui.add(
                                        egui::Button::new(RichText::new("×").size(11.0))
                                            .frame(false),
                                    );
                                    if x.clicked() {
                                        close = Some(i);
                                    }
                                    lr
                                })
                                .inner
                            });
                        let lr = r.inner;
                        let tip = t
                            .files
                            .iter()
                            .map(|f| f.display().to_string())
                            .collect::<Vec<_>>()
                            .join("\n");
                        let lr = lr.on_hover_text(tip);
                        if lr.clicked() || r.response.clicked() {
                            self.active = i;
                        }
                        if lr.middle_clicked() {
                            close = Some(i);
                        }
                        if active {
                            let rect = r.response.rect;
                            ui.painter().line_segment(
                                [
                                    rect.left_top() + egui::vec2(6.0, 0.0),
                                    rect.right_top() - egui::vec2(6.0, 0.0),
                                ],
                                egui::Stroke::new(2.0, pal.accent),
                            );
                        }
                    }
                });
            });
        if let Some(i) = close {
            self.close_tab(i);
        }
    }

    fn welcome(&mut self, ui: &mut Ui, pal: &Palette) {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.25);
            ui.label(RichText::new("rlogg").size(42.0).strong().color(pal.accent));
            ui.label(
                RichText::new("A modern, fast log viewer")
                    .size(16.0)
                    .color(pal.weak),
            );
            ui.add_space(24.0);
            ui.horizontal(|ui| {
                let w = 340.0;
                ui.add_space((ui.available_width() - w).max(0.0) / 2.0);
                if ui
                    .add(
                        egui::Button::new(RichText::new("📄  Open files…").size(15.0))
                            .min_size(egui::vec2(160.0, 36.0)),
                    )
                    .clicked()
                {
                    self.open_files_dialog();
                }
                if ui
                    .add(
                        egui::Button::new(RichText::new("📁  Add folder…").size(15.0))
                            .min_size(egui::vec2(160.0, 36.0)),
                    )
                    .clicked()
                {
                    self.add_folder_dialog();
                }
            });
            ui.add_space(16.0);
            ui.label(
                RichText::new("or drop log files and folders onto this window").color(pal.weak),
            );
            ui.add_space(8.0);
            ui.label(
                RichText::new(
                    "Tip: tick several files in the explorer to see them merged by timestamp",
                )
                .size(12.0)
                .color(pal.weak),
            );
        });
    }

    fn global_shortcuts(&mut self, ctx: &egui::Context) {
        let sc = |m: Modifiers, k: Key| KeyboardShortcut::new(m, k);
        let pressed = |s: KeyboardShortcut| ctx.input_mut(|i| i.consume_shortcut(&s));
        if pressed(sc(Modifiers::COMMAND, Key::O)) {
            self.open_files_dialog();
        }
        if pressed(sc(Modifiers::COMMAND, Key::W)) {
            self.close_tab(self.active);
        }
        if !self.tabs.is_empty() {
            if pressed(sc(Modifiers::COMMAND | Modifiers::SHIFT, Key::Tab)) {
                self.active = (self.active + self.tabs.len() - 1) % self.tabs.len();
            }
            if pressed(sc(Modifiers::COMMAND, Key::Tab)) {
                self.active = (self.active + 1) % self.tabs.len();
            }
        }
        if pressed(sc(Modifiers::COMMAND, Key::Plus))
            || pressed(sc(Modifiers::COMMAND, Key::Equals))
        {
            self.change_font(1.0);
        }
        if pressed(sc(Modifiers::COMMAND, Key::Minus)) {
            self.change_font(-1.0);
        }
    }

    fn dialogs(&mut self, ctx: &egui::Context, pal: &Palette) {
        if self.about {
            egui::Window::new("About rlogg")
                .open(&mut self.about)
                .resizable(false)
                .collapsible(false)
                .show(ctx, |ui| {
                    ui.label(
                        RichText::new(format!("rlogg {}", env!("CARGO_PKG_VERSION"))).strong(),
                    );
                    ui.label("A modern, fast log viewer written in Rust with egui.");
                    ui.label(
                        RichText::new(
                            "Vibe coded – built mostly by AI agents, steered by a human.",
                        )
                        .color(pal.weak),
                    );
                    ui.label(format!("Config: {}", self.lib.paths.root.display()));
                    ui.hyperlink("https://github.com/saschiwy/rlogg");
                });
        }
        if self.shortcuts {
            egui::Window::new("Keyboard shortcuts")
                .open(&mut self.shortcuts)
                .resizable(false)
                .show(ctx, |ui| {
                    egui::Grid::new("shortcuts")
                        .striped(true)
                        .spacing([24.0, 4.0])
                        .show(ui, |ui| {
                            for (k, d) in [
                                ("Ctrl+O", "Open files"),
                                ("Ctrl+W", "Close tab"),
                                ("Ctrl+Tab / Ctrl+Shift+Tab", "Next / previous tab"),
                                ("Ctrl+F", "Search"),
                                ("Enter / Shift+Enter (in search)", "Next / previous match"),
                                ("F3 / Shift+F3", "Next / previous match"),
                                ("Ctrl+T", "Toggle tail (live / paused)"),
                                ("↑ ↓ PgUp PgDn Home End", "Move selection (Shift extends)"),
                                ("End", "Jump to the end and follow"),
                                ("Ctrl+C", "Copy selected lines"),
                                ("Ctrl+A", "Select all"),
                                ("M / Ctrl+B", "Toggle bookmark"),
                                ("F2 / Shift+F2", "Next / previous bookmark"),
                                ("Enter", "Toggle detail pane"),
                                ("Ctrl+Plus / Ctrl+Minus", "Font size"),
                                ("Click column header", "Sort (asc → desc → off)"),
                                ("Drag column header", "Reorder columns"),
                                (
                                    "Drag / double-click header edge",
                                    "Resize / auto-fit column",
                                ),
                                ("Right-click", "Context menus (rows, headers, files)"),
                            ] {
                                ui.label(RichText::new(k).monospace());
                                ui.label(d);
                                ui.end_row();
                            }
                        });
                });
        }
    }
}

impl eframe::App for RloggApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let key = (self.lib.settings.theme, self.lib.settings.font_size);
        if self.applied_theme != Some(key) {
            theme::apply(&ctx, self.lib.settings.theme);
            self.applied_theme = Some(key);
        }
        let pal = theme::palette(self.lib.settings.theme);

        let changes = self.lib.poll_changes();
        for t in &mut self.tabs {
            if changes.profiles || t.files.iter().any(|f| changes.streams.contains(f)) {
                t.reset_data();
            }
        }
        if self.last_gc.elapsed() > Duration::from_secs(5) {
            self.lib.gc();
            self.last_gc = Instant::now();
        }

        // drag & drop
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .filter(|p| !p.as_os_str().is_empty())
                .collect()
        });
        for p in dropped {
            if p.is_dir() {
                let glob = self.lib.settings.default_folder_glob.clone();
                self.explorer.add_folder(p, &glob);
            } else {
                self.open_file(p);
            }
        }

        self.global_shortcuts(&ctx);

        for t in &mut self.tabs {
            t.update(&mut self.lib);
        }

        egui::Panel::top("menu")
            .frame(
                egui::Frame::new()
                    .fill(ctx.global_style().visuals.panel_fill)
                    .inner_margin(egui::Margin::symmetric(8, 4)),
            )
            .show(ui, |ui| self.menu_bar(ui));

        if self.show_explorer {
            let open: HashSet<PathBuf> = self
                .tabs
                .iter()
                .flat_map(|t| t.files.iter().cloned())
                .collect();
            let items: Vec<StreamItem> = self
                .lib
                .streams
                .iter()
                .map(|e| StreamItem {
                    path: e.path.clone(),
                    name: e.def.name.clone(),
                    description: e.def.description.clone(),
                    command_line: e.def.command_line(),
                    status: self.lib.open_stream(&e.path).map(|s| s.info().error),
                })
                .collect();
            let streams_dir = self.lib.paths.streams_dir();
            let streams = StreamList {
                items: &items,
                errors: &self.lib.stream_errors,
                dir: &streams_dir,
            };
            let actions = egui::Panel::left("explorer")
                .resizable(true)
                .default_size(270.0)
                .min_size(160.0)
                .show(ui, |ui| self.explorer.show(ui, &pal, &open, &streams))
                .inner;
            for a in actions {
                match a {
                    ExplorerAction::Open(p) => self.open_file(p),
                    ExplorerAction::OpenTogether(files) => self.open_together(files),
                    ExplorerAction::OpenFilesDialog => self.open_files_dialog(),
                    ExplorerAction::AddFolderDialog => self.add_folder_dialog(),
                    ExplorerAction::RestartStream(p) => {
                        if let Some(s) = self.lib.open_stream(&p) {
                            s.reload();
                        }
                    }
                    ExplorerAction::OpenInOs(p) => {
                        if let Err(e) = open_in_os(&p) {
                            self.notify(format!("Cannot open {}: {e}", p.display()));
                        }
                    }
                }
            }
        }

        if !self.tabs.is_empty() {
            egui::Panel::top("tabs")
                .frame(
                    egui::Frame::new()
                        .fill(ctx.global_style().visuals.panel_fill)
                        .inner_margin(egui::Margin {
                            left: 6,
                            right: 6,
                            top: 4,
                            bottom: 0,
                        }),
                )
                .show(ui, |ui| self.tab_bar(ui, &pal));
        }

        let mut requests = Vec::new();
        egui::CentralPanel::no_frame()
            .frame(egui::Frame::new().fill(pal.table_bg))
            .show(ui, |ui| {
                if let Some(tab) = self.tabs.get_mut(self.active) {
                    requests = view::show(ui, tab, &mut self.lib, &pal);
                } else {
                    self.welcome(ui, &pal);
                }
            });
        for r in requests {
            match r {
                ViewRequest::OpenRulesEditor => self.rules_editor.open = true,
                ViewRequest::OpenProfilesEditor => self.open_profiles_editor(),
                ViewRequest::Notify(m) => self.notify(m),
            }
        }

        // editors
        let columns: Vec<String> = self
            .tabs
            .get(self.active)
            .and_then(|t| t.dataset().map(|d| d.column_names().to_vec()))
            .unwrap_or_else(|| vec!["level".into(), "message".into()]);
        self.rules_editor.show(&ctx, &mut self.lib, &columns, &pal);
        let sample = self
            .tabs
            .get(self.active)
            .and_then(|t| t.sources.first())
            .map(|s| s.read_lines(0, 40))
            .unwrap_or_default();
        if let ProfileChange::Reload = self
            .profiles_editor
            .show(&ctx, &mut self.lib, &sample, &pal)
        {
            for t in &mut self.tabs {
                t.reset_data();
            }
        }
        self.dialogs(&ctx, &pal);

        // toast
        if let Some((msg, at)) = &self.toast {
            if at.elapsed() > Duration::from_secs(3) {
                self.toast = None;
            } else {
                egui::Area::new(Id::unique("toast"))
                    .anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(0.0, -40.0))
                    .show(&ctx, |ui| {
                        egui::Frame::popup(ui.style()).show(ui, |ui| ui.label(msg.as_str()));
                    });
                ctx.request_repaint_after(Duration::from_millis(500));
            }
        }

        if self.last_save.elapsed() > Duration::from_secs(5) {
            self.save_session(false);
            self.last_save = Instant::now();
        }
        // keep searches with a pending debounce alive
        if self.tabs.iter().any(|t| t.search_input_changed.is_some()) {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_session(true);
        // drop the sources now so stream processes are stopped before the app exits
        self.tabs.clear();
    }
}

fn open_in_os(path: &std::path::Path) -> std::io::Result<()> {
    #[cfg(target_os = "windows")]
    let cmd = "explorer";
    #[cfg(target_os = "macos")]
    let cmd = "open";
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let cmd = "xdg-open";
    std::process::Command::new(cmd)
        .arg(path)
        .spawn()
        .map(|_| ())
}
