//! Minimal stderr logging: `[argus-desktop  12.34s] message`.
//!
//! `info!` always prints; `debug!` prints when `ARGUS_LOG=debug`. Never log prompt text, paths
//! of the user's files or anything else the daemon reports about conversations.

use std::sync::OnceLock;
use std::time::Instant;

static START: OnceLock<Instant> = OnceLock::new();
static DEBUG: OnceLock<bool> = OnceLock::new();

/// Starts the clock; call first thing in `main`.
pub fn init() {
    START.get_or_init(Instant::now);
    DEBUG.get_or_init(|| std::env::var("ARGUS_LOG").is_ok_and(|v| v.eq_ignore_ascii_case("debug")));
}

/// True when debug lines are printed.
pub fn debug_enabled() -> bool {
    *DEBUG.get_or_init(|| false)
}

/// Writes one line to stderr.
pub fn write(args: std::fmt::Arguments<'_>) {
    let elapsed = START.get_or_init(Instant::now).elapsed().as_secs_f32();
    eprintln!("[argus-desktop {elapsed:6.2}s] {args}");
}

/// Always printed.
macro_rules! info {
    ($($arg:tt)*) => { $crate::log::write(format_args!($($arg)*)) };
}

/// Printed with `ARGUS_LOG=debug`.
macro_rules! debug {
    ($($arg:tt)*) => {
        if $crate::log::debug_enabled() { $crate::log::write(format_args!($($arg)*)) }
    };
}

pub(crate) use {debug, info};
