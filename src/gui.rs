use anyhow::Result;

#[cfg(all(target_os = "macos", feature = "gui"))]
use {nsh_platform_macos::AppSource, yoke::APP_ID};

#[cfg(all(target_os = "macos", feature = "gui"))]
pub fn run(dev: bool) -> Result<()> {
    use nsh_platform_macos::{Bundle, set_ui_sets};

    let sets = vec![nsh_base::registry(), yoke::registry()];
    #[cfg(not(feature = "gui-dev"))]
    anyhow::ensure!(
        !dev,
        "desktop hot reload requires a build with `--features gui-dev`"
    );
    #[cfg(feature = "gui-dev")]
    if dev {
        set_ui_sets(sets.clone());
        nsh_platform_macos::dev::init_logging();
        return crate::ui_dev::run("ui/desktop/App.tsx", &sets, Some("desktop"), |url| {
            run_window(AppSource::DevServer(url))
        });
    }
    set_ui_sets(sets);
    let bundle = Bundle::source(include_str!(concat!(env!("OUT_DIR"), "/yoke-desktop.js")).into());
    run_window(AppSource::Bundle(bundle))
}

#[cfg(all(target_os = "macos", feature = "gui"))]
fn run_window(source: AppSource) -> Result<()> {
    use anyhow::Context;
    use nsh_platform_macos::{
        AppOptions, Appearance,
        objc2::{AnyThread, MainThreadMarker},
        objc2_app_kit::{NSApplication, NSImage},
        objc2_foundation::NSData,
        run_app,
    };

    let main = MainThreadMarker::new().context("open the desktop window on the main thread")?;
    let data = NSData::with_bytes(include_bytes!("../assets/yoke-brand-mark.png"));
    let icon = NSImage::initWithData(NSImage::alloc(), &data).context("load the Yoke app icon")?;
    // SAFETY: AppKit receives a non-null image on the main thread.
    unsafe { NSApplication::sharedApplication(main).setApplicationIconImage(Some(&icon)) };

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

#[cfg(not(all(target_os = "macos", feature = "gui")))]
pub fn run(dev: bool) -> Result<()> {
    if dev {
        anyhow::bail!("desktop hot reload requires macOS and a build with `--features gui-dev`");
    }
    anyhow::bail!("the desktop app requires macOS and a build with `--features gui`");
}
