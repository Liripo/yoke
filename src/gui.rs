use anyhow::Result;

#[cfg(all(target_os = "macos", feature = "gui"))]
use nsh_platform_macos as desktop;
#[cfg(all(windows, feature = "gui"))]
use nsh_platform_windows as desktop;

#[cfg(all(any(target_os = "macos", windows), feature = "gui"))]
use {desktop::AppSource, yoke::APP_ID};

#[cfg(all(any(target_os = "macos", windows), feature = "gui"))]
pub fn run() -> Result<()> {
    use desktop::set_ui_sets;

    let sets = vec![nsh_base::registry(), yoke::registry()];
    #[cfg(feature = "gui-dev")]
    {
        set_ui_sets(sets.clone());
        desktop::dev::init_logging();
        crate::ui_dev::run("ui/desktop/App.tsx", &sets, Some("desktop"), |url| {
            run_window(AppSource::DevServer(url))
        })
    }
    #[cfg(not(feature = "gui-dev"))]
    {
        set_ui_sets(sets);
        let bundle = desktop::Bundle::source(
            include_str!(concat!(env!("OUT_DIR"), "/yoke-desktop.js")).into(),
        );
        run_window(AppSource::Bundle(bundle))
    }
}

#[cfg(all(target_os = "macos", feature = "gui"))]
fn set_app_icon() -> Result<()> {
    use anyhow::Context;
    use nsh_platform_macos::{
        objc2::{AnyThread, MainThreadMarker},
        objc2_app_kit::{NSApplication, NSImage},
        objc2_foundation::NSData,
    };

    let main = MainThreadMarker::new().context("open the desktop window on the main thread")?;
    let data = NSData::with_bytes(include_bytes!("../assets/yoke-brand-mark.png"));
    let icon = NSImage::initWithData(NSImage::alloc(), &data).context("load the Yoke app icon")?;
    // SAFETY: AppKit receives a non-null image on the main thread.
    unsafe { NSApplication::sharedApplication(main).setApplicationIconImage(Some(&icon)) };
    Ok(())
}

#[cfg(all(any(target_os = "macos", windows), feature = "gui"))]
fn run_window(source: AppSource) -> Result<()> {
    use desktop::{AppOptions, Appearance, run_app};

    #[cfg(target_os = "macos")]
    set_app_icon()?;

    let result = run_app(
        source,
        AppOptions {
            app_id: APP_ID.into(),
            title: "Yoke".into(),
            size: (1120, 760),
            appearance: Appearance::Light,
            ..Default::default()
        },
    );
    anyhow::ensure!(
        result == std::process::ExitCode::SUCCESS,
        "desktop window failed"
    );
    Ok(())
}

#[cfg(not(all(any(target_os = "macos", windows), feature = "gui")))]
pub fn run() -> Result<()> {
    anyhow::bail!("the desktop app requires macOS or Windows and a build with `--features gui`");
}
