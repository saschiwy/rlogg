//! `rlogg-core` – the GUI-independent heart of rlogg.
//!
//! Planned modules (see `docs/ARCHITECTURE.md`):
//! - `source`    – memory-mapped log files, line-offset index, encoding detection
//! - `tail`      – file watching, append detection, rotation/truncation handling
//! - `profile`   – regex format profiles → columns
//! - `merge`     – timestamp-ordered interleaving of multiple sources
//! - `highlight` – highlighter rules and rule sets
//! - `filter`    – search and filter evaluation
//! - `config`    – TOML configuration and session state
//!
//! Nothing is implemented yet.

/// Version of `rlogg-core`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
