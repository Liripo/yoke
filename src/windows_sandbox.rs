//! Native Windows PSEC execution, following Codex's MXC sandbox backend.
//! Filesystem and network restrictions live in the process security environment;
//! starting a command never edits host ACLs or falls back to an unrestricted token.

use std::{io, path::PathBuf, process::Command};

use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use mxc_sdk::v1::{self, configs};
use serde::{Deserialize, Serialize};

// tracelogging 1.2.3 uses documented Advapi32 exports on MSVC and GNU Windows.
#[link(name = "advapi32")]
unsafe extern "system" {}

/// Internal helper entry, dispatched before a CLI or NSH host starts its UI.
pub const FLAG: &str = "--yoke-windows-sandbox";

/// Explicit filesystem grants; paths absent from these lists remain inaccessible.
#[derive(Default, Serialize, Deserialize)]
pub struct Policy {
    pub read: Vec<PathBuf>,
    pub write: Vec<PathBuf>,
    pub deny: Vec<PathBuf>,
}

#[derive(Serialize, Deserialize)]
struct Invocation {
    policy: Policy,
    command_line: String,
    directory: PathBuf,
    environment: Vec<(String, String)>,
}

/// Wrap a prepared Windows shell command while retaining its exact cmd quoting.
/// Only its explicitly selected environment reaches the sandboxed workload.
pub fn command(policy: Policy, mut command: Command) -> io::Result<Command> {
    rig_tools::process::detach(&mut command);
    let invocation = Invocation {
        policy,
        command_line: format!(
            "\"{}\" {}",
            unicode(command.get_program())?,
            command
                .get_args()
                .map(unicode)
                .collect::<io::Result<Vec<_>>>()?
                .join(" ")
        ),
        directory: command
            .get_current_dir()
            .map(PathBuf::from)
            .unwrap_or(std::env::current_dir()?),
        environment: command
            .get_envs()
            .filter_map(|(key, value)| value.map(|value| (key, value)))
            .map(|(key, value)| Ok((unicode(key)?, unicode(value)?)))
            .collect::<io::Result<_>>()?,
    };
    let payload = serde_json::to_vec(&invocation).map_err(io::Error::other)?;
    let mut launcher = Command::new(std::env::current_exe()?);
    // SDK setup uses the host profile; the workload receives only invocation.environment.
    launcher
        .current_dir(&invocation.directory)
        .arg(FLAG)
        .arg(STANDARD.encode(payload));
    Ok(launcher)
}

fn unicode(value: impl AsRef<std::ffi::OsStr>) -> io::Result<String> {
    value.as_ref().to_str().map(str::to_owned).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Windows sandbox requires Unicode paths and environment values.",
        )
    })
}

fn plain_path(path: &std::path::Path) -> Result<String> {
    let path = unicode(path)?;
    Ok(if let Some(share) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{share}")
    } else {
        path.strip_prefix(r"\\?\").unwrap_or(&path).to_owned()
    })
}

/// Handle a sandbox request before ordinary argument parsing or UI registration.
pub fn dispatch() {
    if std::env::args_os().nth(1).as_deref() != Some(FLAG.as_ref()) {
        return;
    }
    match launch() {
        Ok(code) => std::process::exit(code),
        Err(error) => {
            eprintln!("Windows sandbox could not start the command: {error:#}");
            std::process::exit(126);
        }
    }
}

fn launch() -> Result<i32> {
    let payload = std::env::args().nth(2).context("Missing sandbox request")?;
    // Do not include serde diagnostics: they can quote command or environment values.
    let invocation: Invocation = STANDARD
        .decode(payload)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .context("Invalid sandbox request")?;
    let probe = v1::probe(None).context("Could not probe native Windows isolation")?;
    ensure!(
        probe.error.is_none() && probe.probes.base_container_api_present,
        "Native PSEC is unavailable. Update Windows 11 to a supported, fully patched build; sandboxed commands require native process isolation."
    );
    let mut read = invocation.policy.read;
    read.push(
        std::env::var_os("SystemRoot")
            .context("SystemRoot is not set")?
            .into(),
    );
    let mut filesystem = configs::ProcessContainerFilesystem::default();
    // cmd dir/vol query their volume root even when listing a granted subdirectory.
    // Enumeration is separate from recursive content reads and never grants writes.
    // Do NOT put a volume root in readonly_paths (that permits whole-volume reads).
    for path in read.iter().chain(&invocation.policy.write) {
        if let Some(root) = path.ancestors().last() {
            let root = plain_path(root)?;
            if !filesystem.enumerate_paths.contains(&root) {
                filesystem.enumerate_paths.push(root);
            }
        }
    }
    let mut process_container = configs::ProcessContainerConfig::default();
    process_container.capabilities = vec!["registryRead".into()];
    process_container.filesystem = Some(filesystem);
    let mut ui = configs::ProcessContainerUi::default();
    ui.isolation = configs::ProcessContainerUiIsolation::Desktop;
    process_container.ui = Some(ui);
    let paths = |paths: &[PathBuf]| {
        paths
            .iter()
            .map(|path| plain_path(path))
            .collect::<Result<Vec<_>>>()
    };
    let request = v1::ContainerRequest {
        working_directory: Some(plain_path(&invocation.directory)?),
        environment: Some(invocation.environment),
        inherit_default_environment: Some(false),
        filesystem: Some(v1::FilesystemPolicy {
            readonly_paths: paths(&read)?,
            readwrite_paths: paths(&invocation.policy.write)?,
            denied_paths: paths(&invocation.policy.deny)?,
            ..Default::default()
        }),
        network: Some(v1::NetworkPolicy {
            egress: Some(v1::NetworkEgressPolicy {
                default: Some(v1::NetworkAction::Deny),
                ..Default::default()
            }),
            ingress: Some(v1::NetworkIngressPolicy {
                default: Some(v1::NetworkAction::Deny),
                host_loopback: Some(v1::NetworkAction::Deny),
            }),
            ..Default::default()
        }),
        ui: Some(v1::UiPolicy {
            disable: false,
            ..Default::default()
        }),
        containment: v1::Containment::ProcessContainer(process_container),
        ..v1::ContainerRequest::new(invocation.command_line)
    };
    let mut options = v1::SpawnExtendedOptions::default();
    options.stdio = v1::SpawnStdio::Inherit;
    // The SDK owns a KILL_ON_JOB_CLOSE job: killing this helper also kills descendants.
    let mut child = v1::spawn_with_extended_options(request, options)?;
    match child.wait().context("Waiting for the sandboxed command")? {
        v1::WaitResult::Exited(code) => Ok(code),
        v1::WaitResult::TimedOut => anyhow::bail!("Sandboxed command timed out"),
    }
}
