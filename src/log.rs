//! Журнал в стандартный поток ошибок: подробности видны с `JARVIS_LOG=debug` или ключом `--debug`.

use std::sync::atomic::{AtomicBool, Ordering};

pub static DEBUG: AtomicBool = AtomicBool::new(false);

pub fn debug() -> bool {
    DEBUG.load(Ordering::Relaxed)
}

/// Важное: видно всегда.
#[macro_export]
macro_rules! log {
    ($($arg:tt)*) => {
        eprintln!("{} {}", chrono::Local::now().format("%H:%M:%S"), format_args!($($arg)*))
    };
}

/// Подробности для разбора сбоев.
#[macro_export]
macro_rules! debug {
    ($($arg:tt)*) => {
        if $crate::log::debug() { $crate::log!($($arg)*) }
    };
}
