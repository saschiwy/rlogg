//! Column filters, search and sort keys.

use std::cmp::Ordering;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::highlight::{RecordText, compile_pattern};

/// Severity rank of a log level name (`TRACE` = 0 … `FATAL` = 6).
pub fn level_rank(s: &str) -> Option<u8> {
    let s = s.trim().trim_matches(|c| c == '[' || c == ']');
    let rank = match s.to_ascii_uppercase().as_str() {
        "TRACE" | "TRC" | "VERBOSE" | "FINEST" | "FINER" => 0,
        "DEBUG" | "DBG" | "FINE" => 1,
        "INFO" | "INF" | "INFORMATION" | "CONFIG" => 2,
        "NOTICE" => 3,
        "WARN" | "WARNING" | "WRN" => 4,
        "ERROR" | "ERR" | "SEVERE" => 5,
        "FATAL" | "CRITICAL" | "CRIT" | "ALERT" | "EMERG" | "PANIC" => 6,
        _ => return None,
    };
    Some(rank)
}

/// Comparison operator of a column filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FilterOp {
    /// Cell contains the value.
    #[default]
    Contains,
    /// Cell does not contain the value.
    NotContains,
    /// Cell equals the value.
    Equals,
    /// Cell differs from the value.
    NotEquals,
    /// Cell matches the regex.
    Regex,
    /// Cell ≥ value (log levels by severity, numbers numerically, otherwise text).
    AtLeast,
    /// Cell ≤ value.
    AtMost,
}

impl FilterOp {
    /// All operators for UI selection.
    pub const ALL: [FilterOp; 7] = [
        FilterOp::Contains,
        FilterOp::NotContains,
        FilterOp::Equals,
        FilterOp::NotEquals,
        FilterOp::Regex,
        FilterOp::AtLeast,
        FilterOp::AtMost,
    ];

    /// Display label.
    pub fn label(self) -> &'static str {
        match self {
            FilterOp::Contains => "contains",
            FilterOp::NotContains => "not contains",
            FilterOp::Equals => "=",
            FilterOp::NotEquals => "≠",
            FilterOp::Regex => "regex",
            FilterOp::AtLeast => "≥",
            FilterOp::AtMost => "≤",
        }
    }
}

/// A filter on one column.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ColumnFilter {
    /// Column name.
    pub column: String,
    /// Operator.
    pub op: FilterOp,
    /// Value to compare with.
    pub value: String,
    /// Case-sensitive comparison.
    pub case_sensitive: bool,
    /// Disabled filters are ignored.
    pub enabled: bool,
}

/// A compiled column filter.
#[derive(Debug, Clone)]
pub struct CompiledFilter {
    column: Option<usize>,
    op: FilterOp,
    re: Option<Regex>,
    value: String,
}

impl CompiledFilter {
    /// Compile against the dataset `columns`. Filters on missing columns hide everything.
    pub fn new(f: &ColumnFilter, columns: &[String]) -> Result<Self, regex::Error> {
        let column = columns
            .iter()
            .position(|c| c.eq_ignore_ascii_case(&f.column));
        let re = match f.op {
            FilterOp::Regex => Some(compile_pattern(&f.value, true, f.case_sensitive)?),
            FilterOp::Contains | FilterOp::NotContains | FilterOp::Equals | FilterOp::NotEquals => {
                Some(compile_pattern(&f.value, false, f.case_sensitive)?)
            }
            FilterOp::AtLeast | FilterOp::AtMost => None,
        };
        Ok(Self {
            column,
            op: f.op,
            re,
            value: f.value.clone(),
        })
    }

    /// Whether the record passes this filter.
    pub fn passes(&self, rec: RecordText<'_>) -> bool {
        let Some(cell) = self.column.and_then(|c| rec.cells.get(c)) else {
            return false;
        };
        let re = self.re.as_ref();
        let full = |re: &Regex| {
            re.find(cell)
                .is_some_and(|m| m.start() == 0 && m.end() == cell.len())
        };
        match self.op {
            FilterOp::Contains | FilterOp::Regex => re.is_some_and(|r| r.is_match(cell)),
            FilterOp::NotContains => re.is_some_and(|r| !r.is_match(cell)),
            FilterOp::Equals => re.is_some_and(full),
            FilterOp::NotEquals => re.is_some_and(|r| !full(r)),
            FilterOp::AtLeast => compare_values(cell, &self.value) != Ordering::Less,
            FilterOp::AtMost => compare_values(cell, &self.value) != Ordering::Greater,
        }
    }
}

/// Compare two cell values: log levels by severity, numbers numerically, otherwise as text.
pub fn compare_values(a: &str, b: &str) -> Ordering {
    if let (Some(x), Some(y)) = (level_rank(a), level_rank(b)) {
        return x.cmp(&y);
    }
    if let (Ok(x), Ok(y)) = (a.trim().parse::<f64>(), b.trim().parse::<f64>()) {
        return x.total_cmp(&y);
    }
    a.cmp(b)
}

/// Text search over records.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchSpec {
    /// Search text or regex.
    pub text: String,
    /// Treat `text` as regex.
    pub regex: bool,
    /// Case-sensitive search.
    pub case_sensitive: bool,
}

impl SearchSpec {
    /// Compile; `Ok(None)` for an empty search.
    pub fn compile(&self) -> Result<Option<Regex>, regex::Error> {
        if self.text.is_empty() {
            return Ok(None);
        }
        compile_pattern(&self.text, self.regex, self.case_sensitive).map(Some)
    }
}

/// A sortable key extracted from a cell.
#[derive(Debug, Clone, PartialEq)]
pub enum SortKey {
    /// Empty cell (sorts first).
    Empty,
    /// Number, timestamp or level rank.
    Num(f64),
    /// Text.
    Text(String),
}

impl SortKey {
    /// Build a key from a cell value. Levels sort by severity, numbers numerically.
    pub fn from_cell(s: &str) -> SortKey {
        let t = s.trim();
        if t.is_empty() {
            SortKey::Empty
        } else if let Some(r) = level_rank(t) {
            SortKey::Num(f64::from(r))
        } else if let Ok(v) = t.parse::<f64>() {
            SortKey::Num(v)
        } else {
            SortKey::Text(t.to_lowercase())
        }
    }

    /// Total order: empty < numbers < text.
    pub fn compare(&self, other: &SortKey) -> Ordering {
        use SortKey::{Empty, Num, Text};
        match (self, other) {
            (Empty, Empty) => Ordering::Equal,
            (Empty, _) => Ordering::Less,
            (_, Empty) => Ordering::Greater,
            (Num(a), Num(b)) => a.total_cmp(b),
            (Num(_), Text(_)) => Ordering::Less,
            (Text(_), Num(_)) => Ordering::Greater,
            (Text(a), Text(b)) => a.cmp(b),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cols() -> Vec<String> {
        vec!["level".into(), "message".into()]
    }

    fn check(op: FilterOp, value: &str, cell: &str) -> bool {
        let f = CompiledFilter::new(
            &ColumnFilter {
                column: "level".into(),
                op,
                value: value.into(),
                case_sensitive: false,
                enabled: true,
            },
            &cols(),
        )
        .unwrap();
        let cells = vec![cell.to_string(), String::new()];
        f.passes(RecordText {
            cells: &cells,
            raw: cell,
        })
    }

    #[test]
    fn level_filters() {
        assert!(check(FilterOp::AtLeast, "WARN", "ERROR"));
        assert!(check(FilterOp::AtLeast, "warn", "WARNING"));
        assert!(!check(FilterOp::AtLeast, "WARN", "INFO"));
        assert!(check(FilterOp::AtMost, "INFO", "DEBUG"));
    }

    #[test]
    fn text_filters() {
        assert!(check(FilterOp::Contains, "rr", "ERROR"));
        assert!(check(FilterOp::NotContains, "x", "ERROR"));
        assert!(check(FilterOp::Equals, "error", "ERROR"));
        assert!(!check(FilterOp::Equals, "err", "ERROR"));
        assert!(check(FilterOp::NotEquals, "err", "ERROR"));
        assert!(check(FilterOp::Regex, "^E.*R$", "ERROR"));
        assert!(check(FilterOp::AtLeast, "10", "9.5e1"));
    }

    #[test]
    fn missing_column_hides() {
        let f = CompiledFilter::new(
            &ColumnFilter {
                column: "nope".into(),
                ..ColumnFilter::default()
            },
            &cols(),
        )
        .unwrap();
        let cells = vec![String::new(); 2];
        assert!(!f.passes(RecordText {
            cells: &cells,
            raw: ""
        }));
    }

    #[test]
    fn sort_keys() {
        let mut keys: Vec<SortKey> = ["b", "", "10", "2", "ERROR", "a"]
            .iter()
            .map(|s| SortKey::from_cell(s))
            .collect();
        keys.sort_by(SortKey::compare);
        assert_eq!(
            keys,
            vec![
                SortKey::Empty,
                SortKey::Num(2.0),
                SortKey::Num(5.0),
                SortKey::Num(10.0),
                SortKey::Text("a".into()),
                SortKey::Text("b".into()),
            ]
        );
    }
}
