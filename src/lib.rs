pub mod agent;
pub mod config;
pub mod permissions;

mod conversation;
mod skills;

pub use conversation::take_terminal_exit_request;

use nsh_core::prelude::*;

pub const APP_ID: &str = "dev.yoke.agent";

/// Platform integration for Yoke's desktop entry.
#[module]
struct DesktopApp;

#[module(flat)]
impl DesktopApp {
    /// Set the running macOS application's Dock icon to the bundled Yoke mark.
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
        #[cfg(not(target_os = "macos"))]
        Ok(())
    }
}

#[native_module("yoke/native")]
fn native(registry: &mut Registry) {
    registry
        .module::<DesktopApp>()
        .class::<conversation::Conversation>();
}
