//! Workspace folders: scanning watched folders for log files.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use globset::{Glob, GlobSet, GlobSetBuilder};
use serde::{Deserialize, Serialize};

/// Default file filter for watched folders.
pub const DEFAULT_GLOB: &str = "*.log;*.log.*;*.txt;*.out;*.err;*log";

/// Maximum number of files listed per folder.
pub const MAX_FILES: usize = 5000;

/// A watched folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FolderDef {
    /// Folder path.
    pub path: PathBuf,
    /// `;`-separated file name globs, e.g. `*.log;*.txt`.
    pub glob: String,
    /// Include subfolders.
    pub recursive: bool,
}

impl Default for FolderDef {
    fn default() -> Self {
        Self {
            path: PathBuf::new(),
            glob: DEFAULT_GLOB.into(),
            recursive: false,
        }
    }
}

/// A file found in a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    /// Full path.
    pub path: PathBuf,
    /// Path relative to the folder (for display).
    pub relative: PathBuf,
    /// Size in bytes.
    pub size: u64,
    /// Last modification.
    pub modified: Option<SystemTime>,
}

/// Build a glob set from a `;`-separated list.
pub fn glob_set(spec: &str) -> Result<GlobSet, globset::Error> {
    let mut b = GlobSetBuilder::new();
    for g in spec.split(';').map(str::trim).filter(|g| !g.is_empty()) {
        b.add(Glob::new(g)?);
    }
    b.build()
}

/// List matching files of a folder, sorted by relative path.
pub fn scan_folder(def: &FolderDef) -> Result<Vec<FileEntry>, String> {
    let globs = glob_set(&def.glob).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    let max_depth = if def.recursive { 8 } else { 1 };
    visit(&def.path, &def.path, &globs, 1, max_depth, &mut out)
        .map_err(|e| format!("{}: {e}", def.path.display()))?;
    out.sort_by(|a, b| a.relative.cmp(&b.relative));
    Ok(out)
}

fn visit(
    root: &Path,
    dir: &Path,
    globs: &GlobSet,
    depth: usize,
    max_depth: usize,
    out: &mut Vec<FileEntry>,
) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        if out.len() >= MAX_FILES {
            return Ok(());
        }
        let Ok(entry) = entry else { continue };
        let Ok(ft) = entry.file_type() else { continue };
        let path = entry.path();
        if ft.is_dir() {
            let hidden = entry.file_name().to_string_lossy().starts_with('.');
            if depth < max_depth && !hidden {
                // unreadable subfolders are skipped
                let _ = visit(root, &path, globs, depth + 1, max_depth, out);
            }
            continue;
        }
        let name = entry.file_name();
        if !globs.is_match(Path::new(&name)) {
            continue;
        }
        let meta = entry.metadata().ok();
        out.push(FileEntry {
            relative: path.strip_prefix(root).unwrap_or(&path).to_path_buf(),
            path,
            size: meta.as_ref().map_or(0, std::fs::Metadata::len),
            modified: meta.and_then(|m| m.modified().ok()),
        });
    }
    Ok(())
}

/// Human-readable byte size.
pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{bytes} B")
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_with_glob_and_recursion() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        std::fs::write(p.join("a.log"), "x").unwrap();
        std::fs::write(p.join("b.txt"), "x").unwrap();
        std::fs::write(p.join("c.bin"), "x").unwrap();
        std::fs::write(p.join("app.log.1"), "x").unwrap();
        std::fs::create_dir(p.join("sub")).unwrap();
        std::fs::write(p.join("sub/d.log"), "x").unwrap();
        let mut def = FolderDef {
            path: p.to_path_buf(),
            ..FolderDef::default()
        };
        let names = |def: &FolderDef| -> Vec<String> {
            scan_folder(def)
                .unwrap()
                .into_iter()
                .map(|e| e.relative.to_string_lossy().replace('\\', "/"))
                .collect()
        };
        assert_eq!(names(&def), vec!["a.log", "app.log.1", "b.txt"]);
        def.recursive = true;
        assert_eq!(
            names(&def),
            vec!["a.log", "app.log.1", "b.txt", "sub/d.log"]
        );
        def.glob = "*.bin".into();
        assert_eq!(names(&def), vec!["c.bin"]);
        assert!(
            scan_folder(&FolderDef {
                path: p.join("missing"),
                ..FolderDef::default()
            })
            .is_err()
        );
    }

    #[test]
    fn sizes() {
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(2048), "2.0 KB");
        assert_eq!(format_size(5 * 1024 * 1024 * 1024), "5.0 GB");
    }
}
