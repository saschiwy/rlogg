//! Shared application state: settings, profiles, rule sets and open sources.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use rlogg_core::Notifier;
use rlogg_core::config::{self, ConfigPaths, Settings};
use rlogg_core::highlight::RuleSetDef;
use rlogg_core::profile::{Profile, ProfileDef, compiled_builtins};
use rlogg_core::records::RecordIndex;
use rlogg_core::source::{Source, SourceOptions};
use rlogg_core::stream::{self, StreamDef};

/// A rule set with its file.
#[derive(Debug, Clone)]
pub struct RuleSetEntry {
    pub def: RuleSetDef,
    pub path: Option<PathBuf>,
    /// Edited in the app but not saved yet.
    pub dirty: bool,
}

/// A user profile with its file.
#[derive(Debug, Clone)]
pub struct ProfileEntry {
    pub def: ProfileDef,
    pub path: PathBuf,
}

/// A stream definition with its file. The file path identifies the stream in tabs and sessions.
#[derive(Debug, Clone)]
pub struct StreamEntry {
    pub def: StreamDef,
    pub path: PathBuf,
}

/// What [`Library::poll_changes`] reloaded.
#[derive(Debug, Default)]
pub struct Changes {
    /// Profiles changed: every tab must rebuild its data.
    pub profiles: bool,
    /// Stream definitions that changed (tabs showing them rebuild).
    pub streams: Vec<PathBuf>,
}

/// Settings, profiles, rule sets, streams and the source registry.
pub struct Library {
    pub paths: ConfigPaths,
    pub settings: Settings,
    /// Compiled profiles: user profiles first, then built-ins.
    pub profiles: Vec<Arc<Profile>>,
    pub user_profiles: Vec<ProfileEntry>,
    pub profile_errors: Vec<String>,
    pub rule_sets: Vec<RuleSetEntry>,
    pub rule_errors: Vec<String>,
    /// Incremented whenever rule sets change (live preview).
    pub rules_generation: u64,
    /// Incremented whenever profiles change.
    pub profiles_generation: u64,
    pub streams: Vec<StreamEntry>,
    pub stream_errors: Vec<String>,
    /// Where stream output is spooled.
    pub spool_dir: PathBuf,
    sources: HashMap<PathBuf, Weak<Source>>,
    records: HashMap<(u64, usize), Weak<RecordIndex>>,
    notifier: Notifier,
    fp_profiles: u64,
    fp_rules: u64,
    fp_streams: u64,
    last_check: Instant,
}

impl Library {
    pub fn load(paths: ConfigPaths, notifier: Notifier) -> Self {
        if let Err(e) = paths.ensure_defaults() {
            tracing::warn!("cannot create config dir {}: {e}", paths.root.display());
        }
        let settings = config::load_toml(&paths.settings_file()).unwrap_or_default();
        let mut lib = Self {
            paths,
            settings,
            profiles: Vec::new(),
            user_profiles: Vec::new(),
            profile_errors: Vec::new(),
            rule_sets: Vec::new(),
            rule_errors: Vec::new(),
            rules_generation: 1,
            profiles_generation: 1,
            streams: Vec::new(),
            stream_errors: Vec::new(),
            spool_dir: stream::default_spool_dir(),
            sources: HashMap::new(),
            records: HashMap::new(),
            notifier,
            fp_profiles: 0,
            fp_rules: 0,
            fp_streams: 0,
            last_check: Instant::now(),
        };
        lib.reload_profiles();
        lib.reload_rules();
        lib.reload_streams();
        lib
    }

    pub fn notifier(&self) -> Notifier {
        Arc::clone(&self.notifier)
    }

    /// Get or open a source for `path` (a log file or a stream definition file).
    pub fn source(&mut self, path: &Path) -> Arc<Source> {
        if let Some(s) = self.sources.get(path).and_then(Weak::upgrade) {
            return s;
        }
        let opts = SourceOptions {
            poll_interval: Duration::from_millis(self.settings.poll_interval_ms.max(20)),
            encoding: None,
        };
        let s = if self.is_stream(path) {
            Source::open_stream(
                self.stream_def(path),
                path.parent().map(Path::to_path_buf),
                &self.spool_dir,
                opts,
                self.notifier(),
            )
        } else {
            Source::open(path, opts, self.notifier())
        };
        self.sources.insert(path.to_path_buf(), Arc::downgrade(&s));
        s
    }

    /// `true` if `path` refers to a stream definition.
    pub fn is_stream(&self, path: &Path) -> bool {
        self.paths.is_stream_path(path)
    }

    /// The definition of the stream at `path`. A missing or broken file yields a stream
    /// without a command, which reports the problem when started.
    fn stream_def(&self, path: &Path) -> StreamDef {
        if let Some(e) = self.streams.iter().find(|e| e.path == path) {
            return e.def.clone();
        }
        let mut def: StreamDef = config::load_toml(path).unwrap_or_default();
        if def.name.trim().is_empty() {
            def.name = config::stream_name_from_path(path);
        }
        def
    }

    /// The open source of a stream, if any.
    pub fn open_stream(&self, path: &Path) -> Option<Arc<Source>> {
        self.sources.get(path).and_then(Weak::upgrade)
    }

    /// Reload stream definitions; open streams pick up changes (and restart).
    /// Returns the paths of changed definitions.
    pub fn reload_streams(&mut self) -> Vec<PathBuf> {
        let (loaded, errors) = config::load_streams(&self.paths);
        let fresh: Vec<StreamEntry> = loaded
            .into_iter()
            .map(|l| StreamEntry {
                def: l.item,
                path: l.path,
            })
            .collect();
        let mut changed = Vec::new();
        for e in &fresh {
            let old = self.streams.iter().find(|o| o.path == e.path);
            if old.is_some_and(|o| o.def != e.def) {
                changed.push(e.path.clone());
                if let Some(s) = self.open_stream(&e.path) {
                    s.update_stream(e.def.clone());
                }
            }
        }
        self.streams = fresh;
        self.stream_errors = errors;
        self.fp_streams = config::dir_fingerprint(&self.paths.streams_dir());
        changed
    }

    /// Get or create the record index of `source` under `profile`.
    pub fn records(&mut self, source: &Arc<Source>, profile: &Arc<Profile>) -> Arc<RecordIndex> {
        let key = (source.id(), Arc::as_ptr(profile) as usize);
        if let Some(r) = self.records.get(&key).and_then(Weak::upgrade) {
            return r;
        }
        let r = RecordIndex::new(Arc::clone(source), Arc::clone(profile), self.notifier());
        self.records.insert(key, Arc::downgrade(&r));
        r
    }

    /// Drop registry entries whose objects are gone.
    pub fn gc(&mut self) {
        self.sources.retain(|_, w| w.strong_count() > 0);
        self.records.retain(|_, w| w.strong_count() > 0);
    }

    pub fn profile(&self, name: &str) -> Option<Arc<Profile>> {
        self.profiles.iter().find(|p| p.name() == name).cloned()
    }

    pub fn reload_profiles(&mut self) {
        let (loaded, mut errors) = config::load_profiles(&self.paths);
        let mut compiled = Vec::new();
        self.user_profiles.clear();
        for l in loaded {
            match Profile::compile(l.item.clone()) {
                Ok(p) => compiled.push(Arc::new(p)),
                Err(e) => errors.push(format!("{}: {e}", l.path.display())),
            }
            self.user_profiles.push(ProfileEntry {
                def: l.item,
                path: l.path,
            });
        }
        let builtins = compiled_builtins();
        for b in builtins {
            if !compiled.iter().any(|p: &Arc<Profile>| p.name() == b.name()) {
                compiled.push(b);
            }
        }
        self.profiles = compiled;
        self.profile_errors = errors;
        self.profiles_generation += 1;
        self.fp_profiles = config::dir_fingerprint(&self.paths.profiles_dir());
    }

    pub fn reload_rules(&mut self) {
        let (loaded, errors) = config::load_rule_sets(&self.paths);
        // keep sets with unsaved edits
        let dirty: Vec<RuleSetEntry> = self.rule_sets.iter().filter(|r| r.dirty).cloned().collect();
        self.rule_sets = loaded
            .into_iter()
            .map(|l| RuleSetEntry {
                def: l.item,
                path: Some(l.path),
                dirty: false,
            })
            .collect();
        for d in dirty {
            if let Some(e) = self
                .rule_sets
                .iter_mut()
                .find(|e| e.path == d.path && d.path.is_some())
            {
                *e = d;
            } else {
                self.rule_sets.push(d);
            }
        }
        self.rule_errors = errors;
        self.rules_generation += 1;
        self.fp_rules = config::dir_fingerprint(&self.paths.rules_dir());
    }

    /// Hot reload: check the config directories every two seconds.
    pub fn poll_changes(&mut self) -> Changes {
        let mut changes = Changes::default();
        if self.last_check.elapsed() < Duration::from_secs(2) {
            return changes;
        }
        self.last_check = Instant::now();
        if config::dir_fingerprint(&self.paths.profiles_dir()) != self.fp_profiles {
            tracing::info!("profiles changed on disk, reloading");
            self.reload_profiles();
            changes.profiles = true;
        }
        if config::dir_fingerprint(&self.paths.rules_dir()) != self.fp_rules {
            tracing::info!("rule sets changed on disk, reloading");
            self.reload_rules();
        }
        if config::dir_fingerprint(&self.paths.streams_dir()) != self.fp_streams {
            tracing::info!("streams changed on disk, reloading");
            changes.streams = self.reload_streams();
        }
        changes
    }

    /// Save rule set `i` to its file (creating one if needed).
    pub fn save_rule_set(&mut self, i: usize) -> Result<(), String> {
        let dir = self.paths.rules_dir();
        let entry = &mut self.rule_sets[i];
        let path = entry
            .path
            .clone()
            .unwrap_or_else(|| dir.join(config::file_name_for(&entry.def.name)));
        config::save_toml(&path, &entry.def).map_err(|e| e.to_string())?;
        entry.path = Some(path);
        entry.dirty = false;
        self.fp_rules = config::dir_fingerprint(&dir);
        Ok(())
    }

    /// Delete rule set `i` (and its file).
    pub fn delete_rule_set(&mut self, i: usize) -> Result<(), String> {
        let entry = self.rule_sets.remove(i);
        if let Some(p) = entry.path {
            std::fs::remove_file(&p).map_err(|e| e.to_string())?;
        }
        self.fp_rules = config::dir_fingerprint(&self.paths.rules_dir());
        self.rules_generation += 1;
        Ok(())
    }

    /// Save a user profile (validated) and reload profiles.
    pub fn save_profile(
        &mut self,
        def: &ProfileDef,
        old_path: Option<&Path>,
    ) -> Result<PathBuf, String> {
        Profile::compile(def.clone()).map_err(|e| e.to_string())?;
        let path = self
            .paths
            .profiles_dir()
            .join(config::file_name_for(&def.name));
        config::save_toml(&path, def).map_err(|e| e.to_string())?;
        if let Some(old) = old_path.filter(|o| *o != path) {
            let _ = std::fs::remove_file(old);
        }
        self.reload_profiles();
        Ok(path)
    }

    pub fn delete_profile(&mut self, path: &Path) -> Result<(), String> {
        std::fs::remove_file(path).map_err(|e| e.to_string())?;
        self.reload_profiles();
        Ok(())
    }

    pub fn save_settings(&self) {
        if let Err(e) = config::save_toml(&self.paths.settings_file(), &self.settings) {
            tracing::warn!("cannot save settings: {e}");
        }
    }

    /// Rule sets active by default for a view with these profiles.
    pub fn default_rule_sets(&self, profiles: &[String]) -> Vec<String> {
        self.rule_sets
            .iter()
            .filter(|r| profiles.iter().any(|p| r.def.default_active_for(p)))
            .map(|r| r.def.name.clone())
            .collect()
    }
}
