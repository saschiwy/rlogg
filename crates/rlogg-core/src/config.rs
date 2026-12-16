//! Configuration files (TOML) and session state.
//!
//! Layout of the config directory:
//!
//! ```text
//! config.toml        settings
//! profiles/*.toml    user format profiles
//! rules/*.toml       highlighter rule sets
//! streams/*.toml     streams: commands whose output is shown live
//! session.toml       last workspace, tabs and layouts (written by the app)
//! ```
//!
//! The directory can be overridden with the `RLOGG_CONFIG_DIR` environment variable.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::encoding::Encoding;
use crate::filter::{ColumnFilter, SearchSpec};
use crate::highlight::{RuleSetDef, default_rule_sets};
use crate::profile::ProfileDef;
use crate::stream::StreamDef;
use crate::workspace::FolderDef;

/// Locations of the configuration files.
#[derive(Debug, Clone)]
pub struct ConfigPaths {
    /// Root directory.
    pub root: PathBuf,
}

impl ConfigPaths {
    /// Default location: `$RLOGG_CONFIG_DIR`, else the OS config dir
    /// (`~/.config/rlogg`, `%APPDATA%\rlogg\config`).
    pub fn default_location() -> Self {
        let root = std::env::var_os("RLOGG_CONFIG_DIR")
            .map(PathBuf::from)
            .or_else(|| {
                directories::ProjectDirs::from("", "", "rlogg")
                    .map(|d| d.config_dir().to_path_buf())
            })
            .unwrap_or_else(|| PathBuf::from(".rlogg"));
        Self { root }
    }

    /// Settings file.
    pub fn settings_file(&self) -> PathBuf {
        self.root.join("config.toml")
    }

    /// Profiles directory.
    pub fn profiles_dir(&self) -> PathBuf {
        self.root.join("profiles")
    }

    /// Rule sets directory.
    pub fn rules_dir(&self) -> PathBuf {
        self.root.join("rules")
    }

    /// Streams directory.
    pub fn streams_dir(&self) -> PathBuf {
        self.root.join("streams")
    }

    /// `true` if `path` is a stream definition in the streams directory. Tabs and sessions
    /// refer to streams by this path.
    pub fn is_stream_path(&self, path: &Path) -> bool {
        path.extension().is_some_and(|e| e == "toml")
            && path.parent() == Some(self.streams_dir().as_path())
    }

    /// Session file.
    pub fn session_file(&self) -> PathBuf {
        self.root.join("session.toml")
    }

    /// Create the directories and write default rule sets on first start.
    pub fn ensure_defaults(&self) -> io::Result<()> {
        std::fs::create_dir_all(self.profiles_dir())?;
        let rules = self.rules_dir();
        if !rules.exists() {
            std::fs::create_dir_all(&rules)?;
            for set in default_rule_sets() {
                save_toml(&rules.join(file_name_for(&set.name)), &set)?;
            }
        }
        let streams = self.streams_dir();
        if !streams.exists() {
            std::fs::create_dir_all(&streams)?;
            #[cfg(target_os = "linux")]
            std::fs::write(
                streams.join("system-journal.toml"),
                crate::stream::JOURNALD_EXAMPLE,
            )?;
        }
        Ok(())
    }
}

/// Color theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Theme {
    /// Dark theme.
    #[default]
    Dark,
    /// Light theme.
    Light,
}

/// General settings (`config.toml`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Color theme.
    pub theme: Theme,
    /// Font size of the log table.
    pub font_size: f32,
    /// How often files are checked for changes (milliseconds).
    pub poll_interval_ms: u64,
    /// Default glob for added folders.
    pub default_folder_glob: String,
    /// Tail newly opened files by default.
    pub tail_by_default: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: Theme::Dark,
            font_size: 13.0,
            poll_interval_ms: 250,
            default_folder_glob: crate::workspace::DEFAULT_GLOB.into(),
            tail_by_default: true,
        }
    }
}

/// Persisted layout of one column.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ColumnState {
    /// Column name.
    pub name: String,
    /// Width in points.
    pub width: f32,
    /// Visible.
    pub visible: bool,
}

impl Default for ColumnState {
    fn default() -> Self {
        Self {
            name: String::new(),
            width: 120.0,
            visible: true,
        }
    }
}

/// A bookmark: file and 0-based first line of the record.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct BookmarkState {
    /// File path.
    pub file: PathBuf,
    /// Line number (0-based).
    pub line: u64,
}

/// Persisted state of one tab.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TabState {
    /// Files shown (one = single view, several = merged view).
    pub files: Vec<PathBuf>,
    /// Profile per file (`None` = auto-detect).
    pub profile: Option<String>,
    /// Tail enabled.
    pub tail: bool,
    /// Column layout in display order.
    pub columns: Vec<ColumnState>,
    /// Sort column name and descending flag.
    pub sort: Option<(String, bool)>,
    /// Active rule set names (`None` = defaults).
    pub rule_sets: Option<Vec<String>>,
    /// Column filters.
    pub filters: Vec<ColumnFilter>,
    /// Search.
    pub search: SearchSpec,
    /// Show only search hits.
    pub search_filters: bool,
    /// Bookmarks.
    pub bookmarks: Vec<BookmarkState>,
    /// Forced encoding.
    pub encoding: Option<Encoding>,
}

impl Default for TabState {
    fn default() -> Self {
        Self {
            files: Vec::new(),
            profile: None,
            tail: true,
            columns: Vec::new(),
            sort: None,
            rule_sets: None,
            filters: Vec::new(),
            search: SearchSpec::default(),
            search_filters: false,
            bookmarks: Vec::new(),
            encoding: None,
        }
    }
}

/// Session state (`session.toml`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    /// Watched folders.
    pub folders: Vec<FolderDef>,
    /// Individually opened files.
    pub files: Vec<PathBuf>,
    /// Open tabs.
    pub tabs: Vec<TabState>,
    /// Index of the active tab.
    pub active_tab: usize,
}

/// A loaded config item and where it came from.
#[derive(Debug, Clone)]
pub struct Loaded<T> {
    /// The item.
    pub item: T,
    /// File it was loaded from.
    pub path: PathBuf,
}

/// Read and parse a TOML file.
pub fn load_toml<T: DeserializeOwned>(path: &Path) -> Result<T, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

/// Serialize and write a TOML file atomically (write to temp file, then rename).
pub fn save_toml<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    let text = toml::to_string_pretty(value).map_err(io::Error::other)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

/// Load all `*.toml` files of a directory, sorted by file name. Errors are collected.
pub fn load_dir<T: DeserializeOwned>(dir: &Path) -> (Vec<Loaded<T>>, Vec<String>) {
    let mut items = Vec::new();
    let mut errors = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return (items, errors);
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "toml"))
        .collect();
    paths.sort();
    for path in paths {
        match load_toml(&path) {
            Ok(item) => items.push(Loaded { item, path }),
            Err(e) => errors.push(e),
        }
    }
    (items, errors)
}

/// Load user profiles.
pub fn load_profiles(paths: &ConfigPaths) -> (Vec<Loaded<ProfileDef>>, Vec<String>) {
    load_dir(&paths.profiles_dir())
}

/// Load rule sets.
pub fn load_rule_sets(paths: &ConfigPaths) -> (Vec<Loaded<RuleSetDef>>, Vec<String>) {
    load_dir(&paths.rules_dir())
}

/// Load stream definitions. A stream without a name is named after its file.
pub fn load_streams(paths: &ConfigPaths) -> (Vec<Loaded<StreamDef>>, Vec<String>) {
    let (mut items, errors) = load_dir::<StreamDef>(&paths.streams_dir());
    for l in &mut items {
        if l.item.name.trim().is_empty() {
            l.item.name = stream_name_from_path(&l.path);
        }
    }
    (items, errors)
}

/// Fallback display name of a stream definition file.
pub fn stream_name_from_path(path: &Path) -> String {
    path.file_stem()
        .map_or_else(|| "stream".into(), |s| s.to_string_lossy().into_owned())
}

/// Fingerprint of a directory's `*.toml` files (names, sizes, mtimes) for change detection.
pub fn dir_fingerprint(dir: &Path) -> u64 {
    let mut h = DefaultHasher::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        let mut v: Vec<_> = entries
            .filter_map(Result::ok)
            .filter_map(|e| {
                let m = e.metadata().ok()?;
                Some((e.file_name(), m.len(), m.modified().ok()))
            })
            .collect();
        v.sort();
        v.hash(&mut h);
    }
    h.finish()
}

/// A safe file name for a profile or rule set name.
pub fn file_name_for(name: &str) -> String {
    let mut s: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    while s.contains("--") {
        s = s.replace("--", "-");
    }
    let s = s.trim_matches('-');
    format!("{}.toml", if s.is_empty() { "unnamed" } else { s })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths {
            root: dir.path().to_path_buf(),
        };
        paths.ensure_defaults().unwrap();
        let (sets, errors) = load_rule_sets(&paths);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(sets.len(), default_rule_sets().len());
        let (streams, errors) = load_streams(&paths);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(streams.len(), usize::from(cfg!(target_os = "linux")));
        for s in &streams {
            assert!(paths.is_stream_path(&s.path));
        }
        assert!(!paths.is_stream_path(&paths.rules_dir().join("x.toml")));

        let session = Session {
            files: vec!["/var/log/syslog".into()],
            tabs: vec![TabState {
                files: vec!["/var/log/syslog".into()],
                sort: Some(("time".into(), true)),
                ..TabState::default()
            }],
            ..Session::default()
        };
        save_toml(&paths.session_file(), &session).unwrap();
        let back: Session = load_toml(&paths.session_file()).unwrap();
        assert_eq!(back, session);

        // tolerant to unknown and missing fields
        let s: Settings = toml::from_str("theme = \"light\"\nunknown = 1\n").unwrap();
        assert_eq!(s.theme, Theme::Light);
        assert!((s.font_size - 13.0).abs() < f32::EPSILON);
    }

    #[test]
    fn broken_files_are_reported() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("bad.toml"), "name = ").unwrap();
        std::fs::write(dir.path().join("good.toml"), "name = \"ok\"").unwrap();
        let (items, errors) = load_dir::<RuleSetDef>(dir.path());
        assert_eq!(items.len(), 1);
        assert_eq!(errors.len(), 1);
    }

    #[test]
    fn readme_examples_parse() {
        let readme = include_str!("../../../README.md");
        let blocks: Vec<&str> = readme
            .split("```toml")
            .skip(1)
            .map(|b| b.split("```").next().unwrap_or(""))
            .collect();
        assert!(blocks.len() >= 2, "README has TOML examples");
        for block in blocks {
            if block.contains("command =") {
                let def: crate::stream::StreamDef =
                    toml::from_str(block).expect("stream example parses");
                assert!(!def.command.is_empty(), "stream example has a command");
                assert!(def.restart);
            } else if block.contains("[[rule]]") {
                let set: RuleSetDef = toml::from_str(block).expect("rule set example parses");
                assert!(!set.rules.is_empty(), "rule set example has rules");
                let h =
                    crate::highlight::Highlighter::new([&set], &["level".into(), "message".into()]);
                assert!(h.errors.is_empty(), "{:?}", h.errors);
            } else {
                let def: ProfileDef = toml::from_str(block).expect("profile example parses");
                let p = crate::profile::Profile::compile(def).expect("profile example compiles");
                assert!(p.timestamp_column().is_some());
            }
        }
    }

    #[test]
    fn file_names() {
        assert_eq!(file_name_for("Log levels"), "log-levels.toml");
        assert_eq!(file_name_for("a/b\\c"), "a-b-c.toml");
        assert_eq!(file_name_for("///"), "unnamed.toml");
    }
}
