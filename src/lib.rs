pub mod agent;
pub mod config;
pub mod permissions;

mod conversation;
#[cfg(windows)]
mod gpui_diagnostics;
mod program_status;
mod skills;
#[cfg(windows)]
mod windows_icon;

#[doc(hidden)]
pub mod notifications;

#[cfg(windows)]
#[doc(hidden)]
pub mod windows_sandbox;

pub use conversation::take_terminal_exit_request;

use nsh_core::prelude::*;

pub const APP_ID: &str = "dev.yoke.agent";

/// Run a Windows sandbox helper request before starting a CLI or UI host.
#[cfg(windows)]
pub fn dispatch_windows_sandbox_helper() {
    windows_sandbox::dispatch();
}

/// Flush queued terminal status reports outside NSH rendering callbacks.
pub fn flush_terminal_program_status() -> std::io::Result<()> {
    program_status::flush()
}

/// Report CLI activity on interactive stderr, preserving reply and JSON stdout.
pub fn report_cli_program_status(state: &str) -> bool {
    program_status::report_cli(state)
}

/// Platform integration for Yoke's desktop entry.
#[module]
struct DesktopApp;

#[module(flat)]
impl DesktopApp {
    /// Report idle, working, blocked, done or error through terminal OSC 7501.
    pub(crate) fn report_program_status(state: String) -> bool {
        program_status::report(&state)
    }

    /// Submit a task-completion notification to the native desktop host.
    pub(crate) async fn notify_turn_complete(
        id: String,
        title: String,
        body: String,
    ) -> Result<bool, String> {
        notifications::notify(id, title, body).await
    }

    /// Set Yoke's Dock icon on macOS and window/taskbar icons on Windows.
    pub(crate) async fn set_app_icon() -> Result<(), String> {
        #[cfg(target_os = "macos")]
        {
            dispatch2::run_on_main(|main| {
                use objc2::AnyThread;
                use objc2_app_kit::{NSApplication, NSImage};
                use objc2_foundation::NSData;

                let data = NSData::with_bytes(include_bytes!("../assets/yoke-brand-mark.png"));
                let icon = NSImage::initWithData(NSImage::alloc(), &data)
                    .ok_or("无法读取 Yoke 的应用图标。")?;
                // SAFETY: AppKit receives a non-null image on the main thread.
                unsafe {
                    NSApplication::sharedApplication(main).setApplicationIconImage(Some(&icon))
                };
                Ok(())
            })
        }
        #[cfg(windows)]
        {
            windows_icon::install().await
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        Ok(())
    }
}

#[native_module("yoke/native")]
fn native(registry: &mut Registry) {
    // NSH's generated development hosts enter here instead of our binaries' main.
    #[cfg(windows)]
    dispatch_windows_sandbox_helper();

    #[cfg(windows)]
    gpui_diagnostics::install();

    registry
        .module::<DesktopApp>()
        .class::<conversation::Conversation>();
}
