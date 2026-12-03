use std::path::PathBuf;

#[derive(Clone, Copy)]
pub(super) enum Selection {
    Project,
    Attachments,
}

#[cfg(all(target_os = "macos", feature = "gui"))]
pub(super) async fn open_folder(directory: String) -> Result<(), String> {
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::{NSString, NSURL};

    let (done, opened) = tokio::sync::oneshot::channel();
    dispatch2::DispatchQueue::main().exec_async(move || {
        let result = if std::path::Path::new(&directory).is_dir() {
            let url = NSURL::fileURLWithPath_isDirectory(&NSString::from_str(&directory), true);
            NSWorkspace::sharedWorkspace()
                .openURL(&url)
                .then_some(())
                .ok_or("Finder 无法打开项目文件夹。")
        } else {
            Err("项目文件夹已移动或不可访问。")
        };
        let _ = done.send(result);
    });
    opened
        .await
        .map_err(|_| "Finder 无法打开项目文件夹。")?
        .map_err(str::to_owned)
}

// The NSH development host supplies desktop file requests without Yoke's `gui` feature.
#[cfg(any(
    windows,
    target_os = "linux",
    all(target_os = "macos", not(feature = "gui"))
))]
pub(super) async fn open_folder(directory: String) -> Result<(), String> {
    if !std::path::Path::new(&directory).is_dir() {
        return Err("项目文件夹已移动或不可访问。".into());
    }
    nsh_core::element::open_path(directory).await
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
pub(super) async fn open_folder(_directory: String) -> Result<(), String> {
    Err("打开项目文件夹需要桌面界面。".into())
}

#[cfg(all(target_os = "macos", feature = "gui"))]
pub(super) async fn select(
    directory: PathBuf,
    selection: Selection,
) -> Result<Vec<String>, String> {
    let (done, picked) = tokio::sync::oneshot::channel();
    dispatch2::DispatchQueue::main().exec_async(move || {
        let _ = done.send(open_panel(&directory, selection));
    });
    picked.await.map_err(|_| "选择窗口已关闭。")?
}

#[cfg(all(target_os = "macos", feature = "gui"))]
fn open_panel(directory: &std::path::Path, selection: Selection) -> Result<Vec<String>, String> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSModalResponseCancel, NSModalResponseOK, NSOpenPanel};
    use objc2_foundation::{NSString, NSURL};

    let main = MainThreadMarker::new().ok_or("无法打开选择窗口。")?;
    let panel = NSOpenPanel::openPanel(main);
    let (title, prompt, choose_files) = match selection {
        Selection::Project => ("添加项目", "打开", false),
        Selection::Attachments => ("添加附件", "添加", true),
    };
    panel.setTitle(Some(&NSString::from_str(title)));
    panel.setPrompt(Some(&NSString::from_str(prompt)));
    panel.setCanChooseDirectories(!choose_files);
    panel.setCanChooseFiles(choose_files);
    panel.setAllowsMultipleSelection(choose_files);
    if let Some(path) = directory.to_str() {
        let url = NSURL::fileURLWithPath_isDirectory(&NSString::from_str(path), true);
        panel.setDirectoryURL(Some(&url));
    }
    let response = panel.runModal();
    if response == NSModalResponseCancel {
        return Ok(Vec::new());
    }
    if response != NSModalResponseOK {
        return Err("选择窗口未能打开。".into());
    }
    panel
        .URLs()
        .to_vec()
        .into_iter()
        .map(|url| {
            url.path()
                .map(|path| path.to_string())
                .ok_or_else(|| "无法读取所选路径。".into())
        })
        .collect()
}

#[cfg(any(
    windows,
    target_os = "linux",
    all(target_os = "macos", not(feature = "gui"))
))]
pub(super) async fn select(
    directory: PathBuf,
    selection: Selection,
) -> Result<Vec<String>, String> {
    use nsh_core::{element::pick_paths, file_dialog::OpenDialog};

    let dialog = match selection {
        Selection::Project => OpenDialog::folders().title("添加项目").button_label("打开"),
        Selection::Attachments => OpenDialog::files()
            .multiple(true)
            .title("添加附件")
            .button_label("添加"),
    };
    pick_paths(dialog.directory(directory))
        .await?
        .unwrap_or_default()
        .into_iter()
        .map(|path| {
            path.into_os_string()
                .into_string()
                .map_err(|_| "无法读取所选路径。".into())
        })
        .collect()
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
pub(super) async fn select(
    _directory: PathBuf,
    _selection: Selection,
) -> Result<Vec<String>, String> {
    Err("文件选择需要桌面界面。".into())
}
