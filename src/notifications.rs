//! System notifications submitted through the desktop host's GPUI event loop.
//!
//! A successful submission does not guarantee delivery: the operating system can
//! suppress notifications, and GPUI does not expose its platform delivery result.

#[cfg(all(windows, feature = "gui"))]
pub use apartment::DesktopApartment;

#[cfg(all(windows, feature = "gui"))]
mod apartment {
    use std::{marker::PhantomData, rc::Rc};

    use windows_sys::Win32::System::Ole::{OleInitialize, OleUninitialize};

    /// Keep OLE initialized until every GPUI platform object has been destroyed.
    ///
    /// GPUI Windows 0.1.19 uninitializes OLE before releasing its notification COM
    /// fields. Create this guard before the application and retain it until
    /// `Application::run` returns. It must be initialized and dropped on the UI
    /// thread, so the guard deliberately cannot be sent or shared between threads.
    pub struct DesktopApartment(PhantomData<Rc<()>>);

    impl DesktopApartment {
        /// Add one balanced OLE reference on the current GUI thread.
        pub fn initialize() -> Result<Self, std::io::Error> {
            // SAFETY: the reserved argument must be null. Successful initialization
            // (including S_FALSE) adds one reference, paired by this guard's Drop.
            let result = unsafe { OleInitialize(std::ptr::null()) };
            if result < 0 {
                return Err(std::io::Error::other(format!(
                    "initialize desktop OLE apartment: HRESULT 0x{:08x}",
                    result as u32
                )));
            }
            Ok(Self(PhantomData))
        }
    }

    impl Drop for DesktopApartment {
        fn drop(&mut self) {
            // SAFETY: initialize succeeded on this same thread, and the !Send guard
            // outlives the GPUI application and its notification COM objects.
            unsafe { OleUninitialize() };
        }
    }
}

/// Submit a completion notification when the native desktop host is installed.
///
/// `true` means GPUI accepted the call on its UI thread, not that the operating
/// system displayed a banner. A CLI, TUI, or other host returns `false`.
pub async fn notify(id: String, title: String, body: String) -> Result<bool, String> {
    #[cfg(all(
        feature = "gui",
        any(windows, target_os = "macos", target_os = "linux")
    ))]
    {
        bridge::notify(id, title, body).await
    }
    #[cfg(not(all(
        feature = "gui",
        any(windows, target_os = "macos", target_os = "linux")
    )))]
    {
        let _ = (id, title, body);
        Ok(false)
    }
}

/// Install native notification delivery and activation handling on the UI thread.
///
/// Call before opening the desktop window. Activation callbacks receive the
/// original notification ID and run on the UI thread. Reinstalling replaces the
/// previous service; requests still queued for that service return `false`.
#[cfg(all(
    feature = "gui",
    any(windows, target_os = "macos", target_os = "linux")
))]
pub fn install(app: &mut gpui_kit::App, on_press: impl Fn(String) + 'static) {
    bridge::install(app, on_press);
}

#[cfg(all(
    feature = "gui",
    any(windows, target_os = "macos", target_os = "linux")
))]
mod bridge {
    use std::sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    };

    use gpui_kit::{App, SystemNotification};
    use tokio::sync::{mpsc, oneshot};

    const MAX_PENDING: usize = 64;
    const MAX_ID_BYTES: usize = 64;
    const MAX_TITLE_CHARS: usize = 512;
    const MAX_BODY_CHARS: usize = 4096;

    struct Request {
        id: String,
        title: String,
        body: String,
        completed: oneshot::Sender<bool>,
    }

    #[derive(Clone)]
    struct Service {
        generation: u64,
        sender: mpsc::Sender<Request>,
    }

    static SERVICE: Mutex<Option<Service>> = Mutex::new(None);
    static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);

    struct ServiceGuard(u64);

    impl Drop for ServiceGuard {
        fn drop(&mut self) {
            clear(self.0);
        }
    }

    fn service() -> std::sync::MutexGuard<'static, Option<Service>> {
        SERVICE.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn clear(generation: u64) {
        let mut current = service();
        if current
            .as_ref()
            .is_some_and(|active| active.generation == generation)
        {
            *current = None;
        }
    }

    fn is_current(generation: u64) -> bool {
        service()
            .as_ref()
            .is_some_and(|active| active.generation == generation)
    }

    fn validate(id: &str, title: &str, body: &str) -> Result<(), String> {
        if id.trim().is_empty() || id.len() > MAX_ID_BYTES || id.chars().any(char::is_control) {
            return Err("invalid desktop notification ID".into());
        }
        if title.trim().is_empty() || title.chars().count() > MAX_TITLE_CHARS {
            return Err("invalid desktop notification title".into());
        }
        if body.chars().count() > MAX_BODY_CHARS {
            return Err("desktop notification body is too long".into());
        }
        if title
            .chars()
            .chain(body.chars())
            .any(|value| value.is_control() && !matches!(value, '\n' | '\r' | '\t'))
        {
            return Err("desktop notification contains unsupported control characters".into());
        }
        Ok(())
    }

    pub(super) async fn notify(id: String, title: String, body: String) -> Result<bool, String> {
        let Some(active) = service().clone() else {
            return Ok(false);
        };
        validate(&id, &title, &body)?;
        let (completed, completion) = oneshot::channel();
        match active.sender.try_send(Request {
            id,
            title,
            body,
            completed,
        }) {
            Ok(()) => Ok(completion.await.unwrap_or(false)),
            Err(mpsc::error::TrySendError::Closed(_)) => {
                clear(active.generation);
                Ok(false)
            }
            Err(mpsc::error::TrySendError::Full(_)) => {
                Err("desktop notification queue is full".into())
            }
        }
    }

    pub(super) fn install(app: &mut App, on_press: impl Fn(String) + 'static) {
        let generation = NEXT_GENERATION.fetch_add(1, Ordering::Relaxed);
        let (sender, mut receiver) = mpsc::channel::<Request>(MAX_PENDING);
        *service() = Some(Service { generation, sender });

        app.set_app_identity(crate::APP_ID, "Yoke");
        app.on_system_notification_response(move |response, app| {
            if is_current(generation) {
                app.activate(true);
                on_press(response.tag.to_string());
            }
        });
        app.on_app_quit(move |_| {
            clear(generation);
            std::future::ready(())
        })
        .detach();
        app.spawn(async move |app| {
            let _guard = ServiceGuard(generation);
            while let Some(request) = receiver.recv().await {
                if !is_current(generation) {
                    let _ = request.completed.send(false);
                    continue;
                }
                app.update(|app| {
                    app.show_system_notification(SystemNotification {
                        tag: request.id.into(),
                        title: request.title.into(),
                        body: request.body.into(),
                        actions: Vec::new(),
                    });
                });
                let _ = request.completed.send(true);
            }
        })
        .detach();
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn notification_payload_validation() {
            assert!(validate("session-1", "Yoke 任务完成", "完成\n<details> & text").is_ok());
            assert!(validate("", "Yoke", "").is_err());
            assert!(validate(&"x".repeat(MAX_ID_BYTES + 1), "Yoke", "").is_err());
            assert!(validate("session-1", "  ", "").is_err());
            assert!(validate("session-1", "Yoke", "bad\0body").is_err());
            assert!(validate("session-1", "Yoke", &"中".repeat(MAX_BODY_CHARS + 1)).is_err());
        }
    }
}

#[cfg(all(test, not(feature = "gui")))]
mod tests {
    #[test]
    fn no_native_host_returns_false() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        assert!(
            !runtime
                .block_on(super::notify(
                    "session-1".into(),
                    "Yoke".into(),
                    "Task finished".into()
                ))
                .unwrap()
        );
    }
}
