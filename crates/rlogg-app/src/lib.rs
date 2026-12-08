//! rlogg desktop application (egui/eframe).
//!
//! The binary lives in `main.rs`; the modules are a library so that examples and tests can drive
//! the real UI headlessly (see `examples/screenshots.rs`).

pub mod app;
pub mod editors;
pub mod explorer;
pub mod library;
pub mod tab;
pub mod table;
pub mod theme;
pub mod view;
