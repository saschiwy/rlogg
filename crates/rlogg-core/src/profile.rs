//! Format profiles: how lines are split into columns.

use std::sync::Arc;

use globset::{Glob, GlobSet, GlobSetBuilder};
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::time::TsFormat;

/// Name of the built-in fallback profile.
pub const PLAIN_PROFILE: &str = "Plain text";

/// Timestamp configuration of a profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TimestampDef {
    /// Capture group holding the timestamp.
    pub column: String,
    /// `auto`, `epoch`, `epoch_ms`, … or a chrono format string.
    pub format: String,
}

impl Default for TimestampDef {
    fn default() -> Self {
        Self {
            column: "time".into(),
            format: "auto".into(),
        }
    }
}

/// A format profile as stored in TOML.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProfileDef {
    /// Unique name.
    pub name: String,
    /// Optional description shown in the UI.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// File name globs (e.g. `*.log`) that prefer this profile.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub globs: Vec<String>,
    /// Line regex with named capture groups; each group becomes a column. Empty = plain text.
    pub regex: String,
    /// Timestamp column and format; needed for merging and time sorting.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<TimestampDef>,
    /// Lines not matching `regex` belong to the previous record (stack traces etc.).
    pub multiline: bool,
    /// Preferred column order for new views; columns not listed follow in regex order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub column_order: Vec<String>,
    /// Columns hidden by default in new views (can be shown via the Columns menu).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hidden: Vec<String>,
}

impl Default for ProfileDef {
    fn default() -> Self {
        Self {
            name: "New profile".into(),
            description: String::new(),
            globs: Vec::new(),
            regex: String::new(),
            timestamp: None,
            multiline: false,
            column_order: Vec::new(),
            hidden: Vec::new(),
        }
    }
}

/// Errors when compiling a profile.
#[derive(Debug, thiserror::Error)]
pub enum ProfileError {
    /// The line regex is invalid.
    #[error("invalid regex: {0}")]
    Regex(#[from] regex::Error),
    /// A glob is invalid.
    #[error("invalid glob: {0}")]
    Glob(#[from] globset::Error),
    /// The regex has no named capture groups.
    #[error("the regex needs at least one named capture group like (?<message>.*)")]
    NoColumns,
    /// The timestamp column does not exist.
    #[error("timestamp column `{0}` is not a capture group of the regex")]
    MissingTimestampColumn(String),
}

/// A compiled profile.
#[derive(Debug)]
pub struct Profile {
    def: ProfileDef,
    regex: Option<Regex>,
    columns: Vec<String>,
    /// Index of each column in the regex capture groups.
    group_index: Vec<usize>,
    ts_column: Option<usize>,
    ts_format: TsFormat,
    fallback_column: usize,
    globs: GlobSet,
    builtin: bool,
}

impl Profile {
    /// Compile a profile definition.
    pub fn compile(def: ProfileDef) -> Result<Self, ProfileError> {
        let mut gb = GlobSetBuilder::new();
        for g in &def.globs {
            gb.add(Glob::new(g)?);
        }
        let globs = gb.build()?;
        let (regex, columns, group_index) = if def.regex.trim().is_empty() {
            (None, vec!["message".to_string()], vec![0])
        } else {
            let re = Regex::new(&def.regex)?;
            let mut cols = Vec::new();
            let mut idx = Vec::new();
            for (i, name) in re.capture_names().enumerate() {
                if let Some(n) = name {
                    cols.push(n.to_string());
                    idx.push(i);
                }
            }
            if cols.is_empty() {
                return Err(ProfileError::NoColumns);
            }
            (Some(re), cols, idx)
        };
        let (ts_column, ts_format) = match &def.timestamp {
            Some(ts) => {
                let i = columns
                    .iter()
                    .position(|c| *c == ts.column)
                    .ok_or_else(|| ProfileError::MissingTimestampColumn(ts.column.clone()))?;
                (Some(i), TsFormat::new(&ts.format))
            }
            None => (None, TsFormat::Auto),
        };
        let fallback_column = columns
            .iter()
            .position(|c| c == "message" || c == "msg")
            .unwrap_or(columns.len() - 1);
        Ok(Self {
            def,
            regex,
            columns,
            group_index,
            ts_column,
            ts_format,
            fallback_column,
            globs,
            builtin: false,
        })
    }

    /// The source definition.
    pub fn def(&self) -> &ProfileDef {
        &self.def
    }

    /// Profile name.
    pub fn name(&self) -> &str {
        &self.def.name
    }

    /// `true` for profiles shipped with rlogg.
    pub fn is_builtin(&self) -> bool {
        self.builtin
    }

    /// `true` if this is the plain-text profile (no regex).
    pub fn is_plain(&self) -> bool {
        self.regex.is_none()
    }

    /// Column names.
    pub fn columns(&self) -> &[String] {
        &self.columns
    }

    /// Index of the timestamp column.
    pub fn timestamp_column(&self) -> Option<usize> {
        self.ts_column
    }

    /// Whether continuation lines are grouped into records.
    pub fn is_multiline(&self) -> bool {
        self.def.multiline && self.regex.is_some()
    }

    /// Column that receives the whole line when the regex does not match.
    pub fn fallback_column(&self) -> usize {
        self.fallback_column
    }

    /// Whether a record index (record boundaries/timestamps) must be built for this profile.
    pub fn needs_record_index(&self) -> bool {
        self.is_multiline() || self.ts_column.is_some()
    }

    /// Whether the file name matches one of the profile's globs.
    pub fn matches_file_name(&self, name: &str) -> bool {
        self.globs.is_match(name)
    }

    /// Whether `line` matches the profile regex (plain text matches everything).
    pub fn matches(&self, line: &str) -> bool {
        self.regex.as_ref().is_none_or(|r| r.is_match(line))
    }

    /// Split a line into cells. If the line does not match, the whole line goes into the
    /// fallback column. Returns whether the line matched.
    pub fn split(&self, line: &str, out: &mut Vec<String>) -> bool {
        out.clear();
        let Some(re) = &self.regex else {
            out.push(line.to_string());
            return true;
        };
        if let Some(caps) = re.captures(line) {
            out.extend(
                self.group_index
                    .iter()
                    .map(|&g| caps.get(g).map_or("", |m| m.as_str()).to_string()),
            );
            true
        } else {
            out.resize(self.columns.len(), String::new());
            out[self.fallback_column] = line.to_string();
            false
        }
    }

    /// Parse a line for record indexing: `None` if the regex does not match, otherwise
    /// `Some(timestamp)` (the timestamp itself may be unparseable).
    pub fn scan(&self, line: &str) -> Option<Option<i64>> {
        let Some(re) = &self.regex else {
            return Some(None);
        };
        match self.ts_column {
            None => re.is_match(line).then_some(None),
            Some(col) => {
                let caps = re.captures(line)?;
                let ts = caps
                    .get(self.group_index[col])
                    .and_then(|m| self.ts_format.parse(m.as_str()));
                Some(ts)
            }
        }
    }

    /// Parse a timestamp cell value with this profile's format.
    pub fn parse_timestamp(&self, value: &str) -> Option<i64> {
        self.ts_format.parse(value)
    }
}

const ISO_TS: &str =
    r"\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}:\d{2}(?:[.,]\d+)?(?: ?(?:Z|[+-]\d{2}:?\d{2}))?";
const LEVELS: &str =
    r"(?i:TRACE|DEBUG|DBG|INFO|INF|NOTICE|WARN|WARNING|WRN|ERROR|ERR|FATAL|CRITICAL|CRIT|SEVERE)";

/// Profiles shipped with rlogg.
pub fn builtin_profiles() -> Vec<ProfileDef> {
    vec![
        ProfileDef {
            name: "Log4j / Logback".into(),
            description: "yyyy-MM-dd HH:mm:ss.SSS [thread] LEVEL logger - message".into(),
            regex: format!(
                r"^(?<time>{ISO_TS})\s+\[(?<thread>[^\]]*)\]\s+(?<level>{LEVELS})\s+(?<logger>\S+)\s+-\s(?<message>.*)$"
            ),
            timestamp: Some(TimestampDef::default()),
            multiline: true,
            ..ProfileDef::default()
        },
        ProfileDef {
            name: "spdlog".into(),
            description: "[timestamp] [logger] [level] [Class::method], message (spdlog default)"
                .into(),
            regex: format!(
                r"^\[(?<time>{ISO_TS})\]\s+\[(?<logger>[^\]]+)\]\s+\[(?<level>{LEVELS})\]\s+(?:\[(?<function>[^\]]+)\],?\s+)?(?<message>.*)$"
            ),
            timestamp: Some(TimestampDef::default()),
            multiline: true,
            ..ProfileDef::default()
        },
        ProfileDef {
            name: "Timestamp Level Message".into(),
            description: "Generic: ISO timestamp, level, message (optionally [level], logger:)"
                .into(),
            regex: format!(
                r"^\[?(?<time>{ISO_TS})\]?\s+\[?(?<level>{LEVELS})\]?\s*[:|-]?\s*(?<message>.*)$"
            ),
            timestamp: Some(TimestampDef::default()),
            multiline: true,
            ..ProfileDef::default()
        },
        ProfileDef {
            name: "Syslog".into(),
            description: "Mmm dd HH:MM:SS host process[pid]: message".into(),
            regex: r"^(?<time>[A-Z][a-z]{2} [ \d]\d \d{2}:\d{2}:\d{2}) (?<host>\S+) (?<process>[^:\[\s]+)(?:\[(?<pid>\d+)\])?: (?<message>.*)$".into(),
            timestamp: Some(TimestampDef {
                column: "time".into(),
                format: "%b %e %H:%M:%S".into(),
            }),
            ..ProfileDef::default()
        },
        ProfileDef {
            name: "Syslog ISO".into(),
            description: "ISO timestamp host process[pid]: message (rsyslog, journalctl -o short-iso)".into(),
            regex: format!(
                r"^(?<time>{ISO_TS}) (?<host>\S+) (?<process>[^:\[\s]+)(?:\[(?<pid>\d+)\])?: (?<message>.*)$"
            ),
            timestamp: Some(TimestampDef::default()),
            ..ProfileDef::default()
        },
        ProfileDef {
            name: "Web access log".into(),
            description: "Apache / nginx common and combined log format".into(),
            regex: r#"^(?<client>\S+) \S+ (?<user>\S+) \[(?<time>[^\]]+)\] "(?<request>[^"]*)" (?<status>\d{3}) (?<size>\S+)(?: "(?<referer>[^"]*)" "(?<agent>[^"]*)")?.*$"#.into(),
            timestamp: Some(TimestampDef {
                column: "time".into(),
                format: "%d/%b/%Y:%H:%M:%S %z".into(),
            }),
            globs: vec!["*access*".into()],
            ..ProfileDef::default()
        },
        ProfileDef {
            name: "Timestamp Message".into(),
            description: "Generic: ISO timestamp followed by anything".into(),
            regex: format!(r"^\[?(?<time>{ISO_TS})\]?\s*(?<message>.*)$"),
            timestamp: Some(TimestampDef::default()),
            multiline: true,
            ..ProfileDef::default()
        },
        ProfileDef {
            name: PLAIN_PROFILE.into(),
            description: "No parsing, one column per line".into(),
            ..ProfileDef::default()
        },
    ]
}

/// Compile the built-in profiles (they are known to be valid).
pub fn compiled_builtins() -> Vec<Arc<Profile>> {
    builtin_profiles()
        .into_iter()
        .map(|d| {
            let mut p = Profile::compile(d).expect("built-in profile compiles");
            p.builtin = true;
            Arc::new(p)
        })
        .collect()
}

/// Pick the best profile for a file from its name and a sample of its first lines.
///
/// Profiles whose globs match the name are preferred if they match the sample reasonably.
/// Otherwise the profile matching the largest share of sample lines wins; ties go to the profile
/// with more columns, then to the earlier one (user profiles come before built-ins). Falls back
/// to the plain-text profile.
pub fn detect_profile(
    profiles: &[Arc<Profile>],
    file_name: &str,
    sample: &[String],
) -> Arc<Profile> {
    let lines: Vec<&str> = sample
        .iter()
        .map(String::as_str)
        .filter(|l| !l.trim().is_empty())
        .take(50)
        .collect();
    let plain = || {
        profiles
            .iter()
            .find(|p| p.is_plain())
            .cloned()
            .unwrap_or_else(|| Arc::new(Profile::compile(ProfileDef::default()).expect("plain")))
    };
    if lines.is_empty() {
        return plain();
    }
    // (glob match, ratio bucket, column count)
    type Score = (bool, u32, usize);
    let mut best: Option<(Score, &Arc<Profile>)> = None;
    for p in profiles.iter().filter(|p| !p.is_plain()) {
        let matched = lines.iter().filter(|l| p.matches(l)).count();
        let ratio = matched as f32 / lines.len() as f32;
        let threshold = if p.is_multiline() { 0.3 } else { 0.6 };
        // multiline profiles must at least match the first line
        if ratio < threshold || (p.is_multiline() && !p.matches(lines[0])) {
            continue;
        }
        // ratios within 5% count as equal
        let key = (
            p.matches_file_name(file_name),
            (ratio * 20.0).round() as u32,
            p.columns().len(),
        );
        if best.as_ref().is_none_or(|(k, _)| key > *k) {
            best = Some((key, p));
        }
    }
    best.map_or_else(plain, |(_, p)| Arc::clone(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(s: &str) -> Vec<String> {
        s.lines().map(String::from).collect()
    }

    #[test]
    fn splits_lines() {
        let p = Profile::compile(ProfileDef {
            regex: r"^(?<level>\w+): (?<message>.*)$".into(),
            ..ProfileDef::default()
        })
        .unwrap();
        let mut cells = vec![];
        assert!(p.split("INFO: hello", &mut cells));
        assert_eq!(cells, vec!["INFO", "hello"]);
        assert!(!p.split("no match", &mut cells));
        assert_eq!(cells, vec!["", "no match"]);
    }

    #[test]
    fn compile_errors() {
        let bad = |regex: &str, ts: Option<&str>| {
            Profile::compile(ProfileDef {
                regex: regex.into(),
                timestamp: ts.map(|c| TimestampDef {
                    column: c.into(),
                    format: "auto".into(),
                }),
                ..ProfileDef::default()
            })
        };
        assert!(matches!(bad("(", None), Err(ProfileError::Regex(_))));
        assert!(matches!(bad("(.*)", None), Err(ProfileError::NoColumns)));
        assert!(matches!(
            bad("(?<a>.*)", Some("time")),
            Err(ProfileError::MissingTimestampColumn(_))
        ));
    }

    #[test]
    fn builtins_compile_and_detect() {
        let profiles = compiled_builtins();
        let detect = |name: &str, text: &str| {
            detect_profile(&profiles, name, &lines(text))
                .name()
                .to_string()
        };
        assert_eq!(
            detect(
                "app.log",
                "2026-12-08 10:15:00.123 [main] INFO  com.example.App - started\n\
                 2026-12-08 10:15:01.000 [main] ERROR com.example.App - boom\n\
                 java.lang.RuntimeException: boom\n\tat com.example.App.main(App.java:1)"
            ),
            "Log4j / Logback"
        );
        assert_eq!(
            detect(
                "x.log",
                "2026-12-08T10:15:00Z INFO started\n2026-12-08T10:15:01Z WARN careful"
            ),
            "Timestamp Level Message"
        );
        assert_eq!(
            detect(
                "syslog",
                "Dec  8 10:15:00 host sshd[123]: Accepted key\nDec  8 10:15:01 host cron[5]: run"
            ),
            "Syslog"
        );
        assert_eq!(
            detect(
                "access.log",
                r#"127.0.0.1 - - [08/Dec/2026:10:15:00 +0000] "GET / HTTP/1.1" 200 512 "-" "curl/8""#
            ),
            "Web access log"
        );
        assert_eq!(
            detect(
                "service.log",
                "[2026-12-08 10:15:00.123] [Router] [info] Router started\n\
                 [2026-12-08 10:15:01.000] [Sensor] [warning] [Uart::parse], Unexpected frame\n\
                 Detail: 0x3\n\
                 [2026-12-08 10:15:02.000] [Sensor] [error] [Comm::sync], Could not connect"
            ),
            "spdlog"
        );
        assert_eq!(detect("a.txt", "hello\nworld"), PLAIN_PROFILE);
        assert_eq!(detect("a.txt", ""), PLAIN_PROFILE);
    }

    #[test]
    fn spdlog_columns() {
        let profiles = compiled_builtins();
        let p = profiles.iter().find(|p| p.name() == "spdlog").unwrap();
        let mut cells = vec![];
        assert!(p.split(
            "[2026-12-08 10:15:01.000] [Sensor] [warning] [Uart::parse], Bad frame",
            &mut cells
        ));
        assert_eq!(
            cells,
            [
                "2026-12-08 10:15:01.000",
                "Sensor",
                "warning",
                "Uart::parse",
                "Bad frame"
            ]
        );
        assert!(p.split(
            "[2026-12-08 10:15:01.000] [Router] [info] Router started",
            &mut cells
        ));
        assert_eq!(cells[3], "");
        assert_eq!(cells[4], "Router started");
    }

    #[test]
    fn scan_returns_timestamps() {
        let profiles = compiled_builtins();
        let p = profiles
            .iter()
            .find(|p| p.name() == "Timestamp Level Message")
            .unwrap();
        assert!(p.scan("2026-12-08 10:15:00 INFO x").unwrap().is_some());
        assert!(p.scan("\tat foo").is_none());
    }
}
