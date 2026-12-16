//! `rlogg-core` – the GUI-independent heart of rlogg.
//!
//! - [`source`]    – log files: line-offset index, encoding detection, tailing
//! - [`stream`]    – live output of external processes, shown as sources
//! - [`profile`]   – regex format profiles → columns, auto-detection
//! - [`records`]   – multi-line record grouping and timestamps
//! - [`merge`]     – timestamp-ordered interleaving of several sources
//! - [`dataset`]   – one or more sources as rows and columns
//! - [`highlight`] – highlighter rules and rule sets
//! - [`filter`]    – column filters, search, sort keys
//! - [`rows`]      – background filtering / sorting / search of a view
//! - [`config`]    – TOML configuration and session state
//! - [`workspace`] – watched folders

use std::sync::Arc;

pub mod config;
pub mod dataset;
pub mod encoding;
pub mod filter;
pub mod highlight;
pub mod merge;
pub mod profile;
pub mod records;
pub mod rows;
pub mod source;
pub mod stream;
pub mod time;
pub mod workspace;

/// Callback invoked by background workers when new data is available (e.g. to request a
/// repaint of the UI). Must be cheap and non-blocking.
pub type Notifier = Arc<dyn Fn() + Send + Sync>;

/// Map `f` over `items` using all CPU cores (at most 16 threads), keeping the order.
pub(crate) fn par_map<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let threads = std::thread::available_parallelism()
        .map_or(1, std::num::NonZero::get)
        .min(16);
    if threads <= 1 || items.len() < 4096 {
        return items.iter().map(f).collect();
    }
    let chunk = items.len().div_ceil(threads);
    std::thread::scope(|scope| {
        let handles: Vec<_> = items
            .chunks(chunk)
            .map(|part| scope.spawn(|| part.iter().map(&f).collect::<Vec<R>>()))
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().expect("worker thread panicked"))
            .collect()
    })
}

/// Version of `rlogg-core`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
