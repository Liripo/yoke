use std::{
    collections::HashMap,
    env, fs,
    net::Ipv4Addr,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    thread,
    time::{Duration, SystemTime},
};

#[cfg(unix)]
use std::os::unix::fs::MetadataExt;

use anyhow::{Context, Result, anyhow};
use nsh_bundler::{HotBundle, HotPatch, bundle_hot};
use nsh_core::element::{Registry, description::SetDescription};
use nsh_dev::{AppInfo, ClientEvent, DevServer, protocol::WS_PATH};
use nsh_js::{BYTECODE_VERSION, compile_bytecode_with};

const POLL_INTERVAL: Duration = Duration::from_millis(150);

pub(super) fn run(
    entry: &str,
    sets: &[Registry],
    stderr_label: Option<&'static str>,
    launch: impl FnOnce(String) -> Result<()>,
) -> Result<()> {
    let cwd = env::current_dir().context("find current directory")?;
    let entry = cwd
        .ancestors()
        .map(|dir| dir.join(entry))
        .find(|path| path.is_file())
        .with_context(|| format!("run in the Yoke checkout containing `{entry}`"))?;
    let descriptions: Vec<_> = sets.iter().map(SetDescription::from).collect();

    let server = DevServer::start(
        (Ipv4Addr::LOCALHOST, 0).into(),
        BYTECODE_VERSION,
        None,
        move |event| {
            if stderr_label.is_some()
                && let ClientEvent::Log(event) = event
            {
                eprintln!("nsh {:?} {}: {}", event.level, event.target, event.message);
            }
        },
    )
    .context("start the UI development server")?;
    // Match the embedded VM limits of the bundled app.
    server.set_limits(Some(String::new()));
    let url = format!("ws://{}{WS_PATH}", server.local_addr());
    let label = stderr_label.unwrap_or("terminal");
    eprintln!("yoke: {label} development server at {url}");
    eprintln!("yoke: watching {}", entry.display());

    let (stop, closed) = mpsc::channel();
    let watcher = thread::Builder::new()
        .name("yoke-ui-dev".into())
        .spawn(move || rebuild_on_save(&server, &entry, &descriptions, stderr_label, closed))
        .context("start the UI source watcher")?;
    let result = launch(url);
    drop(stop);
    watcher
        .join()
        .map_err(|_| anyhow!("UI source watcher panicked"))?;
    result
}

fn rebuild_on_save(
    server: &DevServer,
    entry: &Path,
    descriptions: &[SetDescription],
    stderr_label: Option<&str>,
    closed: Receiver<()>,
) {
    let directory = entry.parent().expect("UI entry has a directory");
    let mut tracked = source_state(directory, None);
    let mut previous = None;
    let mut failed = false;
    loop {
        let build = || -> Result<HotBundle> {
            let bundle = bundle_hot(entry, descriptions)?;
            publish(server, &bundle, previous.as_ref(), failed, descriptions)?;
            Ok(bundle)
        };
        match build() {
            Ok(bundle) => {
                previous = Some(bundle);
                failed = false;
            }
            Err(error) => {
                if let Some(label) = stderr_label {
                    eprintln!("yoke: {label} build failed: {error}");
                }
                server.publish_error(error.to_string());
                failed = true;
            }
        }
        loop {
            if closed.recv_timeout(POLL_INTERVAL) != Err(RecvTimeoutError::Timeout) {
                return;
            }
            let current = source_state(directory, previous.as_ref());
            if current != tracked {
                tracked = current;
                break;
            }
        }
    }
}

fn publish(
    server: &DevServer,
    bundle: &HotBundle,
    previous: Option<&HotBundle>,
    failed: bool,
    descriptions: &[SetDescription],
) -> Result<()> {
    let patch = match previous {
        Some(previous) if bundle.capabilities == previous.capabilities => {
            match bundle.patch(previous) {
                HotPatch::Update { code, source_map } => Some((code, source_map)),
                // A previously reported error must clear even if a fix restored the prior code.
                HotPatch::Unchanged if failed => Some(("true".into(), None)),
                HotPatch::Unchanged => return Ok(()),
                HotPatch::Reload => None,
            }
        }
        _ => None,
    };
    let (code, source_map) = bundle.script();
    let bytecode = compile_bytecode_with(&code, false, descriptions)?;
    server.set_assets_root(Some(bundle.asset_root.clone()));
    server.serve_files(bundle.assets.iter().map(|path| {
        (
            path.to_string_lossy().into_owned(),
            bundle.asset_root.join(path),
        )
    }));
    server.publish(
        bytecode,
        code,
        source_map,
        AppInfo {
            id: Some(yoke::APP_ID.into()),
            capabilities: bundle
                .capabilities
                .as_ref()
                .map(|caps| caps.to_json().to_string()),
            ..AppInfo::default()
        },
        patch,
        // The host advertises registered UI sets separately from built-in modules.
        bundle
            .natives()
            .iter()
            .filter(|name| descriptions.iter().any(|set| set.specifier == **name))
            .cloned()
            .collect(),
    );
    Ok(())
}

#[derive(PartialEq, Eq)]
struct FileState {
    modified: SystemTime,
    bytes: u64,
    #[cfg(unix)]
    inode: u64,
}

impl FileState {
    fn read(path: &Path) -> Option<Self> {
        let metadata = fs::metadata(path).ok()?;
        Some(Self {
            modified: metadata.modified().ok()?,
            bytes: metadata.len(),
            #[cfg(unix)]
            inode: metadata.ino(),
        })
    }
}

fn source_state(directory: &Path, previous: Option<&HotBundle>) -> HashMap<PathBuf, FileState> {
    let mut files = HashMap::new();
    // Include new source files so an unresolved import can recover on creation.
    collect_files(directory, &mut files);
    if let Some(bundle) = previous {
        for path in &bundle.watch_files {
            if let Some(state) = FileState::read(path) {
                files.insert(path.clone(), state);
            }
        }
    }
    files
}

fn collect_files(directory: &Path, files: &mut HashMap<PathBuf, FileState>) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            collect_files(&path, files);
        } else if let Some(state) = FileState::read(&path) {
            files.insert(path, state);
        }
    }
}
