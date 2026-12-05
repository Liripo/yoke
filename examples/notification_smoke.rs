//! Explicitly submit one synthetic desktop notification without opening a window.
//!
//! Run with `cargo run --locked --features gui --example notification_smoke`.
//! Add `-- --no-notify` to exercise host startup and graceful exit without a toast.

#[cfg(all(
    feature = "gui",
    any(windows, target_os = "macos", target_os = "linux")
))]
fn main() -> std::process::ExitCode {
    use std::{
        cell::Cell,
        hash::{DefaultHasher, Hash, Hasher},
        rc::Rc,
        time::Duration,
    };

    use gpui_kit as gui;

    #[cfg(windows)]
    let _apartment = match yoke::notifications::DesktopApartment::initialize() {
        Ok(guard) => guard,
        Err(error) => {
            eprintln!("notification_smoke startup_error={error}");
            return std::process::ExitCode::FAILURE;
        }
    };
    let no_notify = std::env::args().any(|arg| arg == "--no-notify");
    let submitted = Rc::new(Cell::new(no_notify));
    let accepted = submitted.clone();
    gui::application().run(move |app| {
        gui::init(app);
        yoke::notifications::install(app, |_| {});
        app.spawn(async move |app| {
            if !no_notify {
                let tag = format!("yoke-smoke-{}", std::process::id());
                let mut hasher = DefaultHasher::new();
                let platform_tag: gui::SharedString = tag.clone().into();
                platform_tag.hash(&mut hasher);
                let native_tag = format!("{:016x}", hasher.finish());
                match yoke::notifications::notify(
                    tag.clone(),
                    "Yoke 通知测试".into(),
                    "任务完成通知已接通".into(),
                )
                .await
                {
                    Ok(value) => {
                        accepted.set(value);
                        eprintln!(
                            "notification_smoke tag={tag} native_tag={native_tag} submitted={value}"
                        );
                    }
                    Err(error) => {
                        eprintln!("notification_smoke tag={tag} submit_error={error}");
                    }
                }
            }
            app.background_executor()
                .timer(Duration::from_secs(2))
                .await;
            app.update(|app| app.quit());
        })
        .detach();
    });
    if submitted.get() {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    }
}

#[cfg(not(all(
    feature = "gui",
    any(windows, target_os = "macos", target_os = "linux")
)))]
fn main() -> std::process::ExitCode {
    eprintln!(
        "notification_smoke requires the gui feature on Windows, macOS, or Linux. \
         Run: cargo run --locked --features gui --example notification_smoke"
    );
    std::process::ExitCode::FAILURE
}
