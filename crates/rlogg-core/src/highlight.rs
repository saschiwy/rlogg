//! Highlighter rules and rule sets.
//!
//! Rules are evaluated top to bottom in the order of the active rule sets. For row styles the
//! first matching rule wins; for match highlights earlier rules win where matches overlap.
//! Rules can also act as filters (hide matching records / show only matching records).

use std::ops::Range;

use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};

/// An sRGBA color, serialized as `#rrggbb` or `#rrggbbaa`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Rgba(pub [u8; 4]);

impl Rgba {
    /// Parse `#rgb`, `#rrggbb` or `#rrggbbaa`.
    pub fn parse(s: &str) -> Option<Rgba> {
        let h = s.trim().strip_prefix('#')?;
        let byte = |i: usize| u8::from_str_radix(h.get(i..i + 2)?, 16).ok();
        match h.len() {
            3 => {
                let mut c = [255; 4];
                for (i, ch) in h.chars().enumerate() {
                    let v = ch.to_digit(16)? as u8;
                    c[i] = v * 17;
                }
                Some(Rgba(c))
            }
            6 => Some(Rgba([byte(0)?, byte(2)?, byte(4)?, 255])),
            8 => Some(Rgba([byte(0)?, byte(2)?, byte(4)?, byte(6)?])),
            _ => None,
        }
    }
}

impl TryFrom<String> for Rgba {
    type Error = String;
    fn try_from(s: String) -> Result<Self, Self::Error> {
        Rgba::parse(&s)
            .ok_or_else(|| format!("invalid color `{s}` (expected #rrggbb or #rrggbbaa)"))
    }
}

impl From<Rgba> for String {
    fn from(c: Rgba) -> String {
        let [r, g, b, a] = c.0;
        if a == 255 {
            format!("#{r:02x}{g:02x}{b:02x}")
        } else {
            format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
        }
    }
}

/// Visual style of a rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Style {
    /// Text color.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fg: Option<Rgba>,
    /// Background color.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bg: Option<Rgba>,
    /// Bold text.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub bold: bool,
    /// Italic text.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub italic: bool,
    /// Underlined text.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub underline: bool,
}

/// What a rule does when it matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RuleAction {
    /// Apply the style.
    #[default]
    Highlight,
    /// Hide matching records.
    Hide,
    /// Show only records matching at least one `show-only` rule.
    ShowOnly,
}

impl RuleAction {
    /// All actions for UI selection.
    pub const ALL: [RuleAction; 3] = [
        RuleAction::Highlight,
        RuleAction::Hide,
        RuleAction::ShowOnly,
    ];

    /// Display label.
    pub fn label(self) -> &'static str {
        match self {
            RuleAction::Highlight => "Highlight",
            RuleAction::Hide => "Hide",
            RuleAction::ShowOnly => "Show only",
        }
    }
}

/// Which part a highlight rule colors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Scope {
    /// The whole row.
    #[default]
    Row,
    /// Only the matched text.
    Match,
}

/// One rule as stored in TOML.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RuleDef {
    /// Disabled rules are ignored.
    pub enabled: bool,
    /// Text or regex to match.
    pub pattern: String,
    /// Treat `pattern` as a regular expression.
    pub regex: bool,
    /// Case-sensitive matching.
    pub case_sensitive: bool,
    /// Only match inside this column (empty = whole record).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub column: String,
    /// Highlight / hide / show only.
    pub action: RuleAction,
    /// Row or match highlighting.
    pub scope: Scope,
    /// Style for highlight rules.
    pub style: Style,
}

impl Default for RuleDef {
    fn default() -> Self {
        Self {
            enabled: true,
            pattern: String::new(),
            regex: false,
            case_sensitive: false,
            column: String::new(),
            action: RuleAction::Highlight,
            scope: Scope::Row,
            style: Style::default(),
        }
    }
}

/// A named set of rules as stored in TOML.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RuleSetDef {
    /// Unique name.
    pub name: String,
    /// Active by default in new views.
    pub enabled: bool,
    /// If not empty, only activate by default for these profiles.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub profiles: Vec<String>,
    /// The rules.
    #[serde(rename = "rule")]
    pub rules: Vec<RuleDef>,
}

impl Default for RuleSetDef {
    fn default() -> Self {
        Self {
            name: "New rule set".into(),
            enabled: true,
            profiles: Vec::new(),
            rules: Vec::new(),
        }
    }
}

impl RuleSetDef {
    /// Whether this set is active by default for a view using `profile`.
    pub fn default_active_for(&self, profile: &str) -> bool {
        self.enabled && (self.profiles.is_empty() || self.profiles.iter().any(|p| p == profile))
    }
}

/// Compile a text-or-regex pattern.
pub fn compile_pattern(
    pattern: &str,
    regex: bool,
    case_sensitive: bool,
) -> Result<Regex, regex::Error> {
    let src = if regex {
        pattern.to_string()
    } else {
        regex::escape(pattern)
    };
    RegexBuilder::new(&src)
        .case_insensitive(!case_sensitive)
        .size_limit(50 * 1024 * 1024)
        .build()
}

#[derive(Debug, Clone)]
struct CompiledRule {
    re: Regex,
    /// `None` = whole record, `Some(i)` = column index.
    column: Option<usize>,
    action: RuleAction,
    scope: Scope,
    style: Style,
}

/// The text of a record as seen by rules and filters.
#[derive(Debug, Clone, Copy)]
pub struct RecordText<'a> {
    /// Cell values, one per dataset column.
    pub cells: &'a [String],
    /// The full raw record (all lines joined with `\n`).
    pub raw: &'a str,
}

/// Active rules compiled against a list of columns.
#[derive(Debug, Clone, Default)]
pub struct Highlighter {
    rules: Vec<CompiledRule>,
    has_show_only: bool,
    /// Invalid rules: (rule set name, rule index, error).
    pub errors: Vec<(String, usize, String)>,
}

impl Highlighter {
    /// Compile the enabled rules of `sets` for `columns`. Rules restricted to a column that
    /// does not exist are skipped; invalid patterns are reported in `errors`.
    pub fn new<'a>(sets: impl IntoIterator<Item = &'a RuleSetDef>, columns: &[String]) -> Self {
        let mut h = Highlighter::default();
        for set in sets {
            for (i, r) in set.rules.iter().enumerate() {
                if !r.enabled || r.pattern.is_empty() {
                    continue;
                }
                let column = if r.column.is_empty() {
                    None
                } else if let Some(c) = columns
                    .iter()
                    .position(|c| c.eq_ignore_ascii_case(&r.column))
                {
                    Some(c)
                } else {
                    continue;
                };
                match compile_pattern(&r.pattern, r.regex, r.case_sensitive) {
                    Ok(re) => {
                        h.has_show_only |= r.action == RuleAction::ShowOnly;
                        h.rules.push(CompiledRule {
                            re,
                            column,
                            action: r.action,
                            scope: r.scope,
                            style: r.style,
                        });
                    }
                    Err(e) => h.errors.push((set.name.clone(), i, e.to_string())),
                }
            }
        }
        h
    }

    /// `true` if any rule hides or filters records.
    pub fn has_filters(&self) -> bool {
        self.rules.iter().any(|r| r.action != RuleAction::Highlight)
    }

    fn rule_matches(r: &CompiledRule, rec: RecordText<'_>) -> bool {
        match r.column {
            None => r.re.is_match(rec.raw),
            Some(c) => rec.cells.get(c).is_some_and(|v| r.re.is_match(v)),
        }
    }

    /// Whether the record passes the filter rules.
    pub fn is_visible(&self, rec: RecordText<'_>) -> bool {
        let mut shown = !self.has_show_only;
        for r in &self.rules {
            match r.action {
                RuleAction::Highlight => {}
                RuleAction::Hide => {
                    if Self::rule_matches(r, rec) {
                        return false;
                    }
                }
                RuleAction::ShowOnly => {
                    if !shown && Self::rule_matches(r, rec) {
                        shown = true;
                    }
                }
            }
        }
        shown
    }

    /// Style of the whole row: the first matching row-scope rule.
    pub fn row_style(&self, rec: RecordText<'_>) -> Option<Style> {
        self.rules
            .iter()
            .filter(|r| r.action == RuleAction::Highlight && r.scope == Scope::Row)
            .find(|r| Self::rule_matches(r, rec))
            .map(|r| r.style)
    }

    /// Non-overlapping, sorted highlighted byte ranges within cell `col`.
    pub fn cell_spans(&self, col: usize, text: &str) -> Vec<(Range<usize>, Style)> {
        let mut spans: Vec<(Range<usize>, Style)> = Vec::new();
        for r in &self.rules {
            if r.action != RuleAction::Highlight
                || r.scope != Scope::Match
                || r.column.is_some_and(|c| c != col)
            {
                continue;
            }
            for m in r.re.find_iter(text) {
                if m.start() == m.end() {
                    continue;
                }
                add_span(&mut spans, m.range(), r.style);
            }
        }
        spans.sort_by_key(|(r, _)| r.start);
        spans
    }
}

/// Add `range` minus the parts already covered by `spans`.
fn add_span(spans: &mut Vec<(Range<usize>, Style)>, range: Range<usize>, style: Style) {
    let mut pieces = vec![range];
    for (covered, _) in spans.iter() {
        let mut next = Vec::new();
        for p in pieces {
            if p.end <= covered.start || p.start >= covered.end {
                next.push(p);
            } else {
                if p.start < covered.start {
                    next.push(p.start..covered.start);
                }
                if p.end > covered.end {
                    next.push(covered.end..p.end);
                }
            }
        }
        pieces = next;
    }
    spans.extend(pieces.into_iter().map(|p| (p, style)));
}

/// Rule sets created on first start.
pub fn default_rule_sets() -> Vec<RuleSetDef> {
    let color = |s: &str| Rgba::parse(s);
    let level = |pattern: &str, fg: &str, bold: bool| RuleDef {
        pattern: pattern.into(),
        regex: true,
        column: "level".into(),
        style: Style {
            fg: color(fg),
            bold,
            ..Style::default()
        },
        ..RuleDef::default()
    };
    let word = |pattern: &str, bg: &str| RuleDef {
        pattern: pattern.into(),
        regex: true,
        case_sensitive: true,
        scope: Scope::Match,
        style: Style {
            bg: color(bg),
            ..Style::default()
        },
        ..RuleDef::default()
    };
    vec![
        RuleSetDef {
            name: "Log levels".into(),
            rules: vec![
                level(r"^(?:FATAL|CRIT(?:ICAL)?|SEVERE)$", "#ff5c57", true),
                level(r"^(?:ERROR|ERR)$", "#ff6b6b", false),
                level(r"^(?:WARN(?:ING)?|WRN)$", "#e0af68", false),
                level(r"^(?:DEBUG|DBG|TRACE)$", "#7f8796", false),
            ],
            ..RuleSetDef::default()
        },
        RuleSetDef {
            name: "Keywords".into(),
            rules: vec![
                word(
                    r"\b(?:ERROR|FATAL|CRITICAL|Exception|Traceback|panicked)\b",
                    "#c0392b66",
                ),
                word(r"\b(?:WARN|WARNING)\b", "#b9770e66"),
            ],
            ..RuleSetDef::default()
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cols() -> Vec<String> {
        vec!["level".into(), "message".into()]
    }

    fn rec<'a>(cells: &'a [String], raw: &'a str) -> RecordText<'a> {
        RecordText { cells, raw }
    }

    #[test]
    fn colors_roundtrip() {
        assert_eq!(Rgba::parse("#ff0000"), Some(Rgba([255, 0, 0, 255])));
        assert_eq!(Rgba::parse("#f00"), Some(Rgba([255, 0, 0, 255])));
        assert_eq!(Rgba::parse("#ff000080"), Some(Rgba([255, 0, 0, 128])));
        assert_eq!(Rgba::parse("red"), None);
        assert_eq!(String::from(Rgba([1, 2, 3, 255])), "#010203");
        assert_eq!(String::from(Rgba([1, 2, 3, 4])), "#01020304");
    }

    #[test]
    fn rule_set_toml_roundtrip() {
        for set in default_rule_sets() {
            let s = toml::to_string(&set).unwrap();
            let back: RuleSetDef = toml::from_str(&s).unwrap();
            assert_eq!(back, set);
        }
        let parsed: RuleSetDef = toml::from_str(
            "name = \"x\"\n[[rule]]\npattern = \"boom\"\nstyle = { fg = \"#ff0000\" }\n",
        )
        .unwrap();
        assert_eq!(parsed.rules[0].style.fg, Some(Rgba([255, 0, 0, 255])));
        assert!(parsed.rules[0].enabled);
    }

    #[test]
    fn row_style_first_match_wins_and_column_restriction() {
        let sets = default_rule_sets();
        let h = Highlighter::new(&sets, &cols());
        let cells = vec!["ERROR".to_string(), "x".to_string()];
        let style = h.row_style(rec(&cells, "ERROR x")).unwrap();
        assert_eq!(style.fg, Rgba::parse("#ff6b6b"));
        // "ERROR" only in the message: level rule does not match
        let cells = vec!["INFO".to_string(), "ERROR in msg".to_string()];
        assert!(h.row_style(rec(&cells, "INFO ERROR in msg")).is_none());
        // without a level column the level rules are skipped
        let h = Highlighter::new(&sets, &["message".to_string()]);
        assert!(h.row_style(rec(&cells[1..], "ERROR")).is_none());
    }

    #[test]
    fn match_spans_do_not_overlap() {
        let set = RuleSetDef {
            rules: vec![
                RuleDef {
                    pattern: "bcd".into(),
                    scope: Scope::Match,
                    ..RuleDef::default()
                },
                RuleDef {
                    pattern: "abcdef".into(),
                    scope: Scope::Match,
                    style: Style {
                        bold: true,
                        ..Style::default()
                    },
                    ..RuleDef::default()
                },
            ],
            ..RuleSetDef::default()
        };
        let h = Highlighter::new([&set], &cols());
        let spans = h.cell_spans(1, "xabcdefx");
        let ranges: Vec<_> = spans.iter().map(|(r, _)| r.clone()).collect();
        assert_eq!(ranges, vec![1..2, 2..5, 5..7]);
        assert!(spans[0].1.bold && !spans[1].1.bold);
    }

    #[test]
    fn filter_rules() {
        let mut set = RuleSetDef::default();
        set.rules.push(RuleDef {
            pattern: "noise".into(),
            action: RuleAction::Hide,
            ..RuleDef::default()
        });
        let h = Highlighter::new([&set], &cols());
        let cells = vec![String::new(), String::new()];
        assert!(h.has_filters());
        assert!(!h.is_visible(rec(&cells, "some NOISE here")));
        assert!(h.is_visible(rec(&cells, "useful")));

        set.rules.push(RuleDef {
            pattern: "keep".into(),
            action: RuleAction::ShowOnly,
            ..RuleDef::default()
        });
        let h = Highlighter::new([&set], &cols());
        assert!(!h.is_visible(rec(&cells, "useful")));
        assert!(h.is_visible(rec(&cells, "keep this")));
        assert!(!h.is_visible(rec(&cells, "keep noise")));
    }

    #[test]
    fn invalid_rules_are_reported() {
        let set = RuleSetDef {
            rules: vec![RuleDef {
                pattern: "(".into(),
                regex: true,
                ..RuleDef::default()
            }],
            ..RuleSetDef::default()
        };
        let h = Highlighter::new([&set], &cols());
        assert_eq!(h.errors.len(), 1);
    }
}
