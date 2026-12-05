//! Runtime branding for GPUI hosts, including NSH's resource-less dev host.

use std::{
    io::Cursor,
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use image::{ImageFormat, imageops::FilterType};
use tokio::sync::oneshot;
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM},
    UI::WindowsAndMessaging::{
        CreateIconFromResourceEx, DestroyIcon, EnumWindows, GCLP_HICON, GCLP_HICONSM,
        GetClassNameW, GetWindowThreadProcessId, ICON_BIG, ICON_SMALL, IsWindowVisible,
        LR_DEFAULTCOLOR, SMTO_ABORTIFHUNG, SendMessageTimeoutW, SetClassLongPtrW, WM_SETICON,
    },
};

struct Icons {
    small: usize,
    large: usize,
}

// WM_SETICON and the window class retain these handles, rather than copying
// their pixels. Keep exactly two icons for the process lifetime; Windows frees
// them when the process exits. Integer handles can cross the worker boundary.
static ICONS: OnceLock<Result<Icons, String>> = OnceLock::new();
static REQUESTED: AtomicBool = AtomicBool::new(false);

/// Create icons away from the UI thread and apply them once its window exists.
pub(crate) async fn install() -> Result<(), String> {
    if REQUESTED.swap(true, Ordering::AcqRel) {
        return Ok(());
    }
    let (done, result) = oneshot::channel();
    if let Err(error) = std::thread::Builder::new()
        .name("yoke-window-icon".into())
        .spawn(move || {
            let outcome = apply();
            if outcome.is_err() {
                REQUESTED.store(false, Ordering::Release);
            }
            let _ = done.send(outcome);
        })
    {
        REQUESTED.store(false, Ordering::Release);
        return Err(format!("start application icon worker: {error}"));
    }
    result
        .await
        .map_err(|_| "application icon worker ended unexpectedly".to_owned())?
}

fn make_icons() -> Result<Icons, String> {
    let image = image::load_from_memory_with_format(
        include_bytes!("../assets/yoke-brand-mark.png"),
        ImageFormat::Png,
    )
    .map_err(|error| format!("decode application icon: {error}"))?;
    let make = |side: u32| -> Result<usize, String> {
        let resized = image.resize_exact(side, side, FilterType::Lanczos3);
        let mut encoded = Cursor::new(Vec::new());
        resized
            .write_to(&mut encoded, ImageFormat::Png)
            .map_err(|error| format!("encode application icon: {error}"))?;
        let data = encoded.into_inner();
        // SAFETY: data holds a complete PNG icon resource until the function
        // returns. User32 copies its pixels into a newly owned HICON.
        let icon = unsafe {
            CreateIconFromResourceEx(
                data.as_ptr(),
                data.len() as u32,
                1,
                0x0003_0000,
                side as i32,
                side as i32,
                LR_DEFAULTCOLOR,
            )
        };
        if icon.is_null() {
            Err(format!(
                "create application icon: {}",
                std::io::Error::last_os_error()
            ))
        } else {
            Ok(icon as usize)
        }
    };
    let small = make(32)?;
    match make(256) {
        Ok(large) => Ok(Icons { small, large }),
        Err(error) => {
            // SAFETY: no window received this newly created icon yet.
            unsafe { DestroyIcon(small as _) };
            Err(error)
        }
    }
}

struct WindowUpdate<'a> {
    icons: &'a Icons,
    deadline: Instant,
    applied: usize,
}

unsafe extern "system" fn set_icon(window: HWND, state: LPARAM) -> i32 {
    // SAFETY: EnumWindows calls synchronously with the live stack context.
    let state = unsafe { &mut *(state as *mut WindowUpdate<'_>) };
    if Instant::now() >= state.deadline {
        return 0;
    }
    let mut process = 0;
    // SAFETY: valid output storage; no window outside this process is changed.
    unsafe { GetWindowThreadProcessId(window, &mut process) };
    if process != std::process::id() || unsafe { IsWindowVisible(window) } == 0 {
        return 1;
    }
    let mut class = [0u16; 64];
    // SAFETY: the class-name buffer is writable for the specified length.
    let length = unsafe { GetClassNameW(window, class.as_mut_ptr(), class.len() as i32) };
    if String::from_utf16_lossy(&class[..length.max(0) as usize]) != "GpuiFast::Window" {
        return 1;
    }
    // Class defaults also cover settings windows opened after this worker exits.
    // SAFETY: matching process-owned GPUI window and process-lifetime HICONs.
    unsafe {
        SetClassLongPtrW(window, GCLP_HICON, state.icons.large as isize);
        SetClassLongPtrW(window, GCLP_HICONSM, state.icons.small as isize);
    }
    let mut updated = true;
    for (kind, icon) in [
        (ICON_SMALL, state.icons.small),
        (ICON_BIG, state.icons.large),
    ] {
        let remaining = state
            .deadline
            .saturating_duration_since(Instant::now())
            .as_millis()
            .min(100) as u32;
        if remaining == 0 {
            return 0;
        }
        let mut previous = 0;
        // SAFETY: WM_SETICON takes an HICON; a bounded send avoids blocking a
        // busy UI thread, while `previous` is valid writable result storage.
        updated &= unsafe {
            SendMessageTimeoutW(
                window,
                WM_SETICON,
                kind as usize,
                icon as isize,
                SMTO_ABORTIFHUNG,
                remaining,
                &mut previous,
            )
        } != 0;
    }
    if updated {
        state.applied += 1;
    }
    1
}

fn apply() -> Result<(), String> {
    let icons = ICONS
        .get_or_init(make_icons)
        .as_ref()
        .map_err(Clone::clone)?;
    let mut state = WindowUpdate {
        icons,
        deadline: Instant::now() + Duration::from_secs(5),
        applied: 0,
    };
    loop {
        // SAFETY: the callback's stack context outlives this synchronous call.
        unsafe { EnumWindows(Some(set_icon), &mut state as *mut _ as isize) };
        if state.applied > 0 {
            return Ok(());
        }
        if Instant::now() >= state.deadline {
            return Err(
                "no visible GPUI window accepted the application icon within 5 seconds".into(),
            );
        }
        std::thread::sleep(Duration::from_millis(40));
    }
}
