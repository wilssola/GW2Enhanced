//! The lines go to the log of the mod (`Host::log`).

/// Writes one line.
pub fn line(text: std::fmt::Arguments) {
    if let Some(host) = crate::hooks::host() {
        (host.log)(text);
    }
}

/// Writes a formatted line to the log.
#[macro_export]
macro_rules! log {
    ($($t:tt)*) => { $crate::log::line(format_args!($($t)*)) };
}
