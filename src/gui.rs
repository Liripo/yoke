use anyhow::Result;

#[cfg(any(target_os = "macos", target_os = "linux", windows))]
use {nsh_platform_gpui as desktop, nsh_platform_gpui::AppSource, yoke::APP_ID};

#[cfg(any(target_os = "macos", target_os = "linux", windows))]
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

#[cfg(target_os = "macos")]
fn set_app_icon() -> Result<()> {
    use anyhow::Context;
    use objc2::{AnyThread, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::NSData;

    let main = MainThreadMarker::new().context("open the desktop window on the main thread")?;
    let data = NSData::with_bytes(include_bytes!("../assets/yoke-brand-mark.png"));
    let icon = NSImage::initWithData(NSImage::alloc(), &data).context("load the Yoke app icon")?;
    // SAFETY: AppKit receives a non-null image on the main thread.
    unsafe { NSApplication::sharedApplication(main).setApplicationIconImage(Some(&icon)) };
    Ok(())
}

#[cfg(any(target_os = "macos", target_os = "linux", windows))]
fn run_window(source: AppSource) -> Result<()> {
    use anyhow::Context;
    use desktop::{AppOptions, Appearance, open_app_window};
    use std::{cell::RefCell, rc::Rc};

    let startup_error = Rc::new(RefCell::new(None));
    let error = Rc::clone(&startup_error);
    let options = AppOptions {
        app_id: APP_ID.into(),
        title: "Yoke".into(),
        size: (1120, 760),
        appearance: Appearance::Light,
        ..Default::default()
    };
    let application = gpui_kit::application();
    #[cfg(target_os = "macos")]
    {
        let host = options.host.clone();
        application.on_reopen(move |_| {
            let _ = host.send("reopen", serde_json::Value::Null);
        });
    }
    application.run(move |app| {
        gpui_kit::init(app);
        app.on_window_closed(|app, _| {
            if app.windows().is_empty() {
                app.quit();
            }
        })
        .detach();
        let result = (|| {
            #[cfg(target_os = "macos")]
            set_app_icon()?;
            open_app_window(source, options, app).context("open the Yoke desktop window")?;
            Ok(())
        })();
        match result {
            Ok(()) => app.activate(true),
            Err(err) => {
                *error.borrow_mut() = Some(err);
                app.quit();
            }
        }
    });
    startup_error.take().map_or(Ok(()), Err)
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
pub fn run() -> Result<()> {
    anyhow::bail!("the desktop app requires macOS, Windows or Linux");
}
