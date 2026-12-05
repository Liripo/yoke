//! Opt-in startup logs for NSH's Windows GPUI development host.
//!
//! NSH's dev logger drops GPUI Info records, including the reason a windowed
//! launch falls back to headless. Install before NSH initializes that logger.

use log::{Level, LevelFilter, Log, Metadata, Record};

struct StartupLogger;

fn enabled(metadata: &Metadata<'_>) -> bool {
    metadata.level() <= Level::Warn
        || (metadata.level() <= Level::Info && metadata.target().starts_with("gpui"))
}

impl Log for StartupLogger {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        enabled(metadata)
    }

    fn log(&self, record: &Record<'_>) {
        if enabled(record.metadata()) {
            use std::io::Write;
            let _ = writeln!(
                std::io::stderr().lock(),
                "{} {}: {}",
                record.level(),
                record.target(),
                record.args()
            );
        }
    }

    fn flush(&self) {}
}

pub(crate) fn install() {
    if std::env::var_os("YOKE_GPUI_DIAGNOSTICS").as_deref() != Some("1".as_ref()) {
        return;
    }
    static LOGGER: StartupLogger = StartupLogger;
    if log::set_logger(&LOGGER).is_ok() {
        log::set_max_level(LevelFilter::Info);
        eprintln!("Yoke GPUI startup diagnostics enabled");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_gpui_startup_causes_without_enabling_provider_or_http_info_logs() {
        let metadata = |level, target| Metadata::builder().level(level).target(target).build();
        assert!(enabled(&metadata(Level::Info, "gpui_windows::platform")));
        assert!(enabled(&metadata(Level::Info, "gpui::platform")));
        assert!(enabled(&metadata(Level::Warn, "nsh_platform_gpui::app")));
        assert!(!enabled(&metadata(Level::Debug, "gpui_windows::platform")));
        assert!(!enabled(&metadata(Level::Info, "rig_core::completion")));
        assert!(!enabled(&metadata(Level::Info, "reqwest::connect")));
    }
}
