//! File explorer side panel: watched folders, individually opened files and streams.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eframe::egui::{self, RichText, Ui};
use rlogg_core::Notifier;
use rlogg_core::workspace::{FileEntry, FolderDef, format_size, scan_folder};

use crate::theme::Palette;

type ScanResults = HashMap<PathBuf, Result<Vec<FileEntry>, String>>;

/// Rescans watched folders every two seconds in a background thread.
struct Scanner {
    folders: Arc<Mutex<Vec<FolderDef>>>,
    results: Arc<Mutex<ScanResults>>,
}

impl Scanner {
    fn new(notifier: Notifier) -> Self {
        let folders: Arc<Mutex<Vec<FolderDef>>> = Arc::default();
        let results: Arc<Mutex<ScanResults>> = Arc::default();
        let f = Arc::downgrade(&folders);
        let r = Arc::clone(&results);
        std::thread::Builder::new()
            .name("rlogg-scanner".into())
            .spawn(move || {
                loop {
                    let Some(folders) = f.upgrade() else { return };
                    let defs = folders.lock().expect("lock").clone();
                    drop(folders);
                    let mut fresh = ScanResults::new();
                    for d in &defs {
                        fresh.insert(d.path.clone(), scan_folder(d));
                    }
                    let changed = {
                        let mut cur = r.lock().expect("lock");
                        let changed = *cur != fresh;
                        *cur = fresh;
                        changed
                    };
                    if changed {
                        notifier();
                    }
                    std::thread::sleep(Duration::from_secs(2));
                }
            })
            .expect("spawn scanner");
        Self { folders, results }
    }

    fn set_folders(&self, defs: &[FolderDef]) {
        let mut f = self.folders.lock().expect("lock");
        if *f != defs {
            *f = defs.to_vec();
            // show something right away for new folders
            let mut r = self.results.lock().expect("lock");
            for d in defs {
                r.entry(d.path.clone()).or_insert_with(|| scan_folder(d));
            }
        }
    }
}

/// What the explorer wants the app to do.
pub enum ExplorerAction {
    /// Open each file in its own tab (or focus it).
    Open(PathBuf),
    /// Open the files merged in one tab (single file = normal tab).
    OpenTogether(Vec<PathBuf>),
    OpenFilesDialog,
    AddFolderDialog,
    /// Restart the process of an open stream.
    RestartStream(PathBuf),
    /// Open a file or folder with the OS (e.g. to edit a stream definition).
    OpenInOs(PathBuf),
}

/// A stream as listed in the explorer.
pub struct StreamItem {
    /// Definition file (identifies the stream).
    pub path: PathBuf,
    pub name: String,
    pub description: String,
    pub command_line: String,
    /// `None` = not open; else the problem text if it is not live.
    pub status: Option<Option<String>>,
}

/// Streams shown in the explorer.
pub struct StreamList<'a> {
    pub items: &'a [StreamItem],
    pub errors: &'a [String],
    pub dir: &'a Path,
}

/// Explorer state.
pub struct Explorer {
    pub folders: Vec<FolderDef>,
    pub files: Vec<PathBuf>,
    pub checked: BTreeSet<PathBuf>,
    filter: String,
    editing: Option<(usize, FolderDef)>,
    scanner: Scanner,
}

impl Explorer {
    pub fn new(folders: Vec<FolderDef>, files: Vec<PathBuf>, notifier: Notifier) -> Self {
        let scanner = Scanner::new(notifier);
        scanner.set_folders(&folders);
        Self {
            folders,
            files,
            checked: BTreeSet::new(),
            filter: String::new(),
            editing: None,
            scanner,
        }
    }

    pub fn add_file(&mut self, path: PathBuf) {
        let in_folder = self.folder_contains(&path);
        if !in_folder && !self.files.contains(&path) {
            self.files.push(path);
        }
    }

    pub fn add_folder(&mut self, path: PathBuf, glob: &str) {
        if !self.folders.iter().any(|f| f.path == path) {
            self.folders.push(FolderDef {
                path,
                glob: glob.to_string(),
                recursive: false,
            });
            self.scanner.set_folders(&self.folders);
        }
    }

    fn folder_contains(&self, path: &Path) -> bool {
        let results = self.scanner.results.lock().expect("lock");
        results
            .values()
            .any(|r| r.as_ref().is_ok_and(|v| v.iter().any(|e| e.path == path)))
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        pal: &Palette,
        open_files: &HashSet<PathBuf>,
        streams: &StreamList<'_>,
    ) -> Vec<ExplorerAction> {
        let mut actions = Vec::new();
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("EXPLORER")
                    .size(11.0)
                    .strong()
                    .color(pal.weak),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .button("📁+")
                    .on_hover_text("Add folder (watched)")
                    .clicked()
                {
                    actions.push(ExplorerAction::AddFolderDialog);
                }
                if ui
                    .button("📄+")
                    .on_hover_text("Open files (Ctrl+O)")
                    .clicked()
                {
                    actions.push(ExplorerAction::OpenFilesDialog);
                }
            });
        });
        ui.add(
            egui::TextEdit::singleline(&mut self.filter)
                .hint_text("Filter files…")
                .desired_width(f32::INFINITY),
        );
        ui.add_space(4.0);

        let checked_count = self.checked.len();
        let bottom_h = if checked_count > 0 { 64.0 } else { 0.0 };
        let filter = self.filter.to_lowercase();
        let matches =
            |p: &Path| filter.is_empty() || p.to_string_lossy().to_lowercase().contains(&filter);

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .max_height(ui.available_height() - bottom_h)
            .show(ui, |ui| {
                if self.folders.is_empty() && self.files.is_empty() {
                    ui.add_space(20.0);
                    ui.vertical_centered(|ui| {
                        ui.label(RichText::new("No files yet").color(pal.weak));
                        ui.label(
                            RichText::new("Open files, add a folder\nor drop files on the window")
                                .size(12.0)
                                .color(pal.weak),
                        );
                    });
                }
                if !self.files.is_empty() {
                    let mut remove = None;
                    egui::CollapsingHeader::new(RichText::new("Opened files").strong())
                        .id_salt("opened-files")
                        .default_open(true)
                        .show(ui, |ui| {
                            for (i, f) in self.files.iter().enumerate() {
                                if !matches(f) {
                                    continue;
                                }
                                let size = std::fs::metadata(f).map(|m| m.len()).ok();
                                let name = f.file_name().map_or_else(
                                    || f.display().to_string(),
                                    |n| n.to_string_lossy().into_owned(),
                                );
                                let r = file_row(
                                    ui,
                                    &mut self.checked,
                                    f,
                                    &name,
                                    size,
                                    open_files.contains(f),
                                    None,
                                    pal,
                                    &mut actions,
                                );
                                r.context_menu(|ui| {
                                    if ui.button("Remove from list").clicked() {
                                        remove = Some(i);
                                        ui.close();
                                    }
                                });
                            }
                        });
                    if let Some(i) = remove {
                        let p = self.files.remove(i);
                        self.checked.remove(&p);
                    }
                }

                let results = self.scanner.results.lock().expect("lock").clone();
                let mut remove_folder = None;
                let mut edit_done: Option<bool> = None;
                for (fi, folder) in self.folders.iter().enumerate() {
                    let name = folder.path.file_name().map_or_else(
                        || folder.path.display().to_string(),
                        |n| n.to_string_lossy().into_owned(),
                    );
                    let header =
                        egui::CollapsingHeader::new(RichText::new(format!("📁 {name}")).strong())
                            .id_salt(("folder", &folder.path))
                            .default_open(true)
                            .show(ui, |ui| match results.get(&folder.path) {
                                None => {
                                    ui.label(RichText::new("scanning…").color(pal.weak));
                                }
                                Some(Err(e)) => {
                                    ui.label(RichText::new(format!("⚠ {e}")).color(pal.weak));
                                }
                                Some(Ok(entries)) if entries.is_empty() => {
                                    ui.label(
                                        RichText::new(format!("no files matching {}", folder.glob))
                                            .size(12.0)
                                            .color(pal.weak),
                                    );
                                }
                                Some(Ok(entries)) => {
                                    let all: Vec<PathBuf> =
                                        entries.iter().map(|e| e.path.clone()).collect();
                                    for e in entries.iter().filter(|e| matches(&e.path)) {
                                        let name = e.relative.to_string_lossy().into_owned();
                                        let r = file_row(
                                            ui,
                                            &mut self.checked,
                                            &e.path,
                                            &name,
                                            Some(e.size),
                                            open_files.contains(&e.path),
                                            None,
                                            pal,
                                            &mut actions,
                                        );
                                        r.context_menu(|ui| {
                                            if ui.button("Select all in folder").clicked() {
                                                self.checked.extend(all.iter().cloned());
                                                ui.close();
                                            }
                                        });
                                    }
                                }
                            });
                    header
                        .header_response
                        .on_hover_text(folder.path.display().to_string())
                        .context_menu(|ui| {
                            if ui.button("Edit filter…").clicked() {
                                self.editing = Some((fi, folder.clone()));
                                ui.close();
                            }
                            if ui.button("Select all files").clicked() {
                                if let Some(Ok(entries)) = results.get(&folder.path) {
                                    self.checked.extend(entries.iter().map(|e| e.path.clone()));
                                }
                                ui.close();
                            }
                            if ui.button("Open all merged").clicked() {
                                if let Some(Ok(entries)) = results.get(&folder.path) {
                                    actions.push(ExplorerAction::OpenTogether(
                                        entries.iter().map(|e| e.path.clone()).collect(),
                                    ));
                                }
                                ui.close();
                            }
                            if ui.button("Copy path").clicked() {
                                ui.ctx().copy_text(folder.path.display().to_string());
                                ui.close();
                            }
                            ui.separator();
                            if ui.button("Remove folder").clicked() {
                                remove_folder = Some(fi);
                                ui.close();
                            }
                        });
                    if let Some((ei, def)) = &mut self.editing
                        && *ei == fi
                    {
                        egui::Frame::group(ui.style()).show(ui, |ui| {
                            ui.label(RichText::new("Files (;-separated globs)").size(12.0));
                            ui.add(
                                egui::TextEdit::singleline(&mut def.glob)
                                    .desired_width(f32::INFINITY),
                            );
                            ui.checkbox(&mut def.recursive, "Include subfolders");
                            ui.horizontal(|ui| {
                                if ui.button("Apply").clicked() {
                                    edit_done = Some(true);
                                }
                                if ui.button("Cancel").clicked() {
                                    edit_done = Some(false);
                                }
                            });
                        });
                    }
                }
                match (edit_done, self.editing.take()) {
                    (Some(true), Some((i, d))) => {
                        self.folders[i] = d;
                        self.scanner.set_folders(&self.folders);
                    }
                    (Some(false), _) => {}
                    (None, e) => self.editing = e,
                    (Some(true), None) => {}
                }
                if let Some(i) = remove_folder {
                    self.folders.remove(i);
                    self.editing = None;
                    self.scanner.set_folders(&self.folders);
                }
                self.streams_section(ui, pal, open_files, streams, &matches, &mut actions);
            });

        if checked_count > 0 {
            ui.separator();
            ui.horizontal(|ui| {
                let label = if checked_count == 1 {
                    "Open selected".to_string()
                } else {
                    format!("Open {checked_count} merged")
                };
                if ui
                    .add(
                        egui::Button::new(RichText::new(label).strong())
                            .fill(pal.accent.gamma_multiply(0.35)),
                    )
                    .on_hover_text("Show the selected files together, interleaved by timestamp")
                    .clicked()
                {
                    actions.push(ExplorerAction::OpenTogether(
                        self.checked.iter().cloned().collect(),
                    ));
                }
                if ui.button("Clear").clicked() {
                    self.checked.clear();
                }
            });
        }
        actions
    }
}

impl Explorer {
    fn streams_section(
        &mut self,
        ui: &mut Ui,
        pal: &Palette,
        open_files: &HashSet<PathBuf>,
        streams: &StreamList<'_>,
        matches: &dyn Fn(&Path) -> bool,
        actions: &mut Vec<ExplorerAction>,
    ) {
        if streams.items.is_empty() && streams.errors.is_empty() {
            return;
        }
        let header = egui::CollapsingHeader::new(RichText::new("⚡ Streams").strong())
            .id_salt("streams")
            .default_open(true)
            .show(ui, |ui| {
                for item in streams.items {
                    if !matches(Path::new(&item.name)) && !matches(&item.path) {
                        continue;
                    }
                    let name = match &item.status {
                        Some(Some(_)) => format!("{} (stopped)", item.name),
                        _ => item.name.clone(),
                    };
                    let mut hover = Vec::new();
                    if !item.description.is_empty() {
                        hover.push(item.description.clone());
                    }
                    hover.push(item.command_line.clone());
                    if let Some(Some(problem)) = &item.status {
                        hover.push(format!("⚠ {problem}"));
                    }
                    hover.push(item.path.display().to_string());
                    let hover = hover.join("\n");
                    let r = file_row(
                        ui,
                        &mut self.checked,
                        &item.path,
                        &name,
                        None,
                        open_files.contains(&item.path),
                        Some(&hover),
                        pal,
                        actions,
                    );
                    r.context_menu(|ui| {
                        if ui
                            .add_enabled(item.status.is_some(), egui::Button::new("Restart"))
                            .clicked()
                        {
                            actions.push(ExplorerAction::RestartStream(item.path.clone()));
                            ui.close();
                        }
                        if ui.button("Edit definition").clicked() {
                            actions.push(ExplorerAction::OpenInOs(item.path.clone()));
                            ui.close();
                        }
                        if ui.button("Copy command line").clicked() {
                            ui.ctx().copy_text(item.command_line.clone());
                            ui.close();
                        }
                    });
                }
                for e in streams.errors {
                    ui.label(RichText::new(format!("⚠ {e}")).size(12.0).color(pal.weak));
                }
            });
        header
            .header_response
            .on_hover_text("Commands whose output is shown live")
            .context_menu(|ui| {
                if ui.button("Open streams folder").clicked() {
                    actions.push(ExplorerAction::OpenInOs(streams.dir.to_path_buf()));
                    ui.close();
                }
            });
    }
}

#[allow(clippy::too_many_arguments)]
fn file_row(
    ui: &mut Ui,
    checked: &mut BTreeSet<PathBuf>,
    path: &Path,
    name: &str,
    size: Option<u64>,
    is_open: bool,
    hover: Option<&str>,
    pal: &Palette,
    actions: &mut Vec<ExplorerAction>,
) -> egui::Response {
    ui.horizontal(|ui| {
        let mut on = checked.contains(path);
        if ui
            .checkbox(&mut on, "")
            .on_hover_text("Select for a merged view")
            .changed()
        {
            if on {
                checked.insert(path.to_path_buf());
            } else {
                checked.remove(path);
            }
        }
        let text = if is_open {
            RichText::new(format!("● {name}")).color(pal.accent)
        } else {
            RichText::new(name)
        };
        // size first (right-aligned), the name gets the remaining width and is truncated
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if let Some(s) = size {
                ui.label(RichText::new(format_size(s)).size(11.0).color(pal.weak));
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let r = ui.add(egui::Button::new(text).frame(false).truncate());
                let r = r.on_hover_text(hover.map_or_else(
                    || {
                        format!(
                            "{}\n{}",
                            path.display(),
                            size.map(format_size).unwrap_or_default()
                        )
                    },
                    str::to_string,
                ));
                if r.clicked() {
                    actions.push(ExplorerAction::Open(path.to_path_buf()));
                }
                r
            })
            .inner
        })
        .inner
    })
    .inner
}
