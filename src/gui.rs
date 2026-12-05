use anyhow::Result;

#[cfg(any(target_os = "macos", target_os = "linux", windows))]
use {nsh_platform_gpui as desktop, nsh_platform_gpui::AppSource, yoke::APP_ID};

#[cfg(any(target_os = "macos", target_os = "linux", windows))]
pub fn run() -> Result<()> {
    use anyhow::Context;
    use desktop::{AppOptions, open_app_window};
    use std::{cell::RefCell, rc::Rc};

    #[cfg(windows)]
    let _apartment = yoke::notifications::DesktopApartment::initialize()
        .context("initialize the Yoke desktop runtime")?;

    desktop::set_ui_sets(vec![nsh_base::registry(), yoke::registry()]);
    let bundle =
        desktop::Bundle::source(include_str!(concat!(env!("OUT_DIR"), "/yoke-desktop.js")).into());
    let startup_error = Rc::new(RefCell::new(None));
    let error = Rc::clone(&startup_error);
    let options = AppOptions {
        app_id: APP_ID.into(),
        title: "Yoke".into(),
        size: (1120, 760),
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
    let notification_host = options.host.clone();
    application.run(move |app| {
        gpui_kit::init(app);
        yoke::notifications::install(app, move |id| {
            let _ =
                notification_host.send("yoke.notification-press", serde_json::json!({ "id": id }));
        });
        app.on_window_closed(|app, _| {
            if app.windows().is_empty() {
                app.quit();
            }
        })
        .detach();
        match open_app_window(AppSource::Bundle(bundle), options, app)
            .context("open the Yoke desktop window")
        {
            Ok(_) => app.activate(true),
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
