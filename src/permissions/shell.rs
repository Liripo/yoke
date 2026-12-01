use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use rig_core::completion::{ToolDefinition, message::ToolName};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::ToolResult;
use super::files::{hard_linked, is_metadata};
use crate::conversation::approvals::ApprovalRelay;

pub(super) struct Shell {
    workspace: Arc<PathBuf>,
    scoped: bool,
}

impl Shell {
    pub(super) fn new(workspace: Arc<PathBuf>, scoped: bool) -> Self {
        Self { workspace, scoped }
    }

    pub(super) fn definition(&self) -> ToolDefinition {
        let shell = if cfg!(windows) { "cmd.exe" } else { "sh" };
        ToolDefinition::new(
            ToolName::new("shell").expect("shell is a valid tool name"),
            format!(
                "Run a {shell} command in the current project. Scoped commands require user approval and run without network access."
            ),
            json!({
                "type": "object",
                "properties": {
                    "command": {"type": "string"},
                    "timeout_secs": {"type": "integer", "minimum": 1, "maximum": 1800}
                },
                "required": ["command"],
                "additionalProperties": false
            }),
        )
    }

    pub(super) async fn call(
        &self,
        args: Value,
        approval: Option<(&str, &ApprovalRelay)>,
        cancellation: &CancellationToken,
    ) -> ToolResult {
        let Some(command) = args.get("command").and_then(Value::as_str) else {
            return ToolResult::error("Expected a shell command.");
        };
        if command.trim().is_empty() || command.len() > 8192 || command.contains('\0') {
            return ToolResult::error("The shell command must contain 1–8192 bytes of text.");
        }
        let seconds = match args.get("timeout_secs") {
            Some(value) => match value.as_u64().filter(|value| (1..=1800).contains(value)) {
                Some(seconds) => seconds,
                None => return ToolResult::error("timeout_secs must be between 1 and 1800."),
            },
            None => 120,
        };
        if self.scoped {
            let Some((id, approval)) = approval else {
                return ToolResult::error("Shell command refused: approval unavailable.");
            };
            let summary = format!("{command:?}\n工作区：{}", self.workspace.display());
            if !approval.approve(id, "shell", summary).await || cancellation.is_cancelled() {
                return ToolResult::error("Shell command refused.");
            }
        }
        let workspace = self.workspace.clone();
        let scoped = self.scoped;
        let command = command.to_owned();
        let token = cancellation.clone();
        match tokio::task::spawn_blocking(move || {
            run(
                &workspace,
                scoped,
                &command,
                Duration::from_secs(seconds),
                &token,
            )
        })
        .await
        {
            Ok(Ok((output, true))) => ToolResult::success(output),
            Ok(Ok((output, false))) => ToolResult::error(output),
            Ok(Err(error)) => ToolResult::error(format!("{error:#}")),
            Err(_) => ToolResult::error("Shell worker stopped unexpectedly."),
        }
    }
}

fn run(
    workspace: &Path,
    scoped: bool,
    line: &str,
    timeout: Duration,
    cancellation: &CancellationToken,
) -> Result<(String, bool)> {
    let started = Instant::now();
    let protected = if scoped {
        inspect_workspace(workspace, started + timeout, cancellation)?
    } else {
        Vec::new()
    };
    ensure!(!cancellation.is_cancelled(), "Shell command cancelled.");
    let scratch = scoped
        .then(|| {
            if cfg!(windows) {
                tempfile::Builder::new()
                    .prefix(".yoke-tmp-")
                    .tempdir_in(workspace)
            } else {
                tempfile::tempdir()
            }
        })
        .transpose()?;
    let mut command = shell_command(line)?;
    command.current_dir(workspace);
    if let Some(scratch) = scratch.as_ref() {
        let scratch = scratch.path().canonicalize()?;
        command.env("HOME", &scratch).env("USERPROFILE", &scratch);
        command
            .env("TMPDIR", &scratch)
            .env("TMP", &scratch)
            .env("TEMP", &scratch);
        let child = spawn_scoped(workspace, &scratch, &protected, command)
            .context("Could not start the workspace sandbox")?;
        return capture(child, started + timeout, cancellation);
    }
    capture(spawn_owned(command)?, started + timeout, cancellation)
}

fn inspect_workspace(
    workspace: &Path,
    deadline: Instant,
    cancellation: &CancellationToken,
) -> Result<Vec<PathBuf>> {
    if let Some(home) = std::env::home_dir().and_then(|home| home.canonicalize().ok()) {
        ensure!(
            !home.starts_with(workspace),
            "Select a project directory inside or outside your home directory before running shell commands."
        );
    }

    let mut pending = vec![workspace.to_owned()];
    let mut protected = Vec::new();
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(directory)? {
            ensure!(!cancellation.is_cancelled(), "Shell command cancelled.");
            ensure!(
                Instant::now() < deadline,
                "Shell workspace check timed out."
            );
            let entry = entry?;
            let entry_type = entry.file_type()?;
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
                ensure!(
                    entry.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
                    "Shell command refused because the workspace contains a reparse point."
                );
            }
            if (entry_type.is_file() || entry_type.is_dir()) && is_metadata(&entry.file_name()) {
                protected.push(entry.path());
                continue;
            }
            if entry_type.is_dir() {
                pending.push(entry.path());
            } else if entry_type.is_file() {
                ensure!(
                    !hard_linked(&entry.path(), &entry.metadata()?)?,
                    "Shell command refused because the workspace contains a hard-linked file."
                );
            } else if !entry_type.is_symlink() {
                anyhow::bail!(
                    "Shell command refused because the workspace contains a special file."
                );
            }
        }
    }
    Ok(protected)
}

fn shell_command(line: &str) -> Result<Command> {
    #[cfg(windows)]
    {
        let root = std::env::var_os("SystemRoot")
            .context("Could not locate the Windows system directory")?;
        let bin = Path::new(&root).join("System32");
        use std::os::windows::process::CommandExt;
        let mut command = Command::new(bin.join("cmd.exe"));
        command
            .env_clear()
            .env("SystemRoot", &root)
            .env("PATH", &bin);
        command
            .args(["/d", "/s", "/c"])
            .raw_arg(format!("\"{line}\""));
        Ok(command)
    }
    #[cfg(not(windows))]
    {
        let mut command = Command::new("/bin/sh");
        command.env_clear().env(
            "PATH",
            "/usr/bin:/bin:/usr/sbin:/sbin:/opt/homebrew/bin:/usr/local/bin",
        );
        command.args(["-c", line]);
        Ok(command)
    }
}

#[cfg(target_os = "macos")]
fn spawn_scoped(
    workspace: &Path,
    scratch: &Path,
    _: &[PathBuf],
    command: Command,
) -> io::Result<Child> {
    let mut seatbelt = Command::new("/usr/bin/sandbox-exec");
    let mut project = std::ffi::OsString::from("PROJECT=");
    project.push(workspace.as_os_str());
    let mut temp = std::ffi::OsString::from("SCRATCH=");
    temp.push(scratch.as_os_str());
    seatbelt.env_clear().envs(
        command
            .get_envs()
            .filter_map(|(key, value)| Some((key, value?))),
    );
    seatbelt
        .current_dir(workspace)
        .arg("-D")
        .arg(project)
        .arg("-D")
        .arg(temp)
        .arg("-p")
        .arg(include_str!("seatbelt.sbpl"))
        .arg(command.get_program())
        .args(command.get_args());
    spawn_owned(seatbelt)
}

#[cfg(target_os = "linux")]
fn spawn_scoped(
    workspace: &Path,
    scratch: &Path,
    protected: &[PathBuf],
    command: Command,
) -> io::Result<Child> {
    let program = ["/usr/bin/bwrap", "/bin/bwrap"]
        .into_iter()
        .find(|program| Path::new(program).is_file())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "Install bubblewrap to run scoped shell commands.",
            )
        })?;
    let mut bwrap = Command::new(program);
    bwrap.env_clear().envs(
        command
            .get_envs()
            .filter_map(|(key, value)| Some((key, value?))),
    );
    bwrap.args([
        "--unshare-all",
        "--die-with-parent",
        "--new-session",
        "--cap-drop",
        "ALL",
        "--tmpfs",
        "/",
        "--dev",
        "/dev",
        "--proc",
        "/proc",
        "--tmpfs",
        "/tmp",
    ]);
    for path in [
        "/usr",
        "/bin",
        "/sbin",
        "/lib",
        "/lib32",
        "/lib64",
        "/etc/ld.so.cache",
        "/etc/localtime",
    ] {
        if Path::new(path).exists() {
            bwrap.args(["--ro-bind", path, path]);
        }
    }
    for path in [workspace, scratch] {
        bwrap.arg("--bind").arg(path).arg(path);
    }
    for path in protected {
        if path.is_dir() {
            bwrap.arg("--tmpfs").arg(path).arg("--remount-ro").arg(path);
        } else {
            bwrap.args(["--ro-bind", "/dev/null"]).arg(path);
        }
    }
    bwrap
        .arg("--chdir")
        .arg(workspace)
        .arg("--")
        .arg(command.get_program())
        .args(command.get_args());
    spawn_owned(bwrap)
}

#[cfg(windows)]
fn spawn_scoped(
    workspace: &Path,
    _: &Path,
    protected: &[PathBuf],
    command: Command,
) -> io::Result<Child> {
    use std::os::windows::process::CommandExt;
    use workbench_appcontainer::{FLAG, Policy};

    fn plain_path(path: &Path) -> io::Result<String> {
        let path = path
            .to_str()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Path is not Unicode."))?;
        Ok(if let Some(share) = path.strip_prefix(r"\\?\UNC\") {
            format!(r"\\{share}")
        } else {
            path.strip_prefix(r"\\?\").unwrap_or(path).to_owned()
        })
    }

    let policy = Policy {
        write: vec![plain_path(workspace)?],
        deny: protected
            .iter()
            .map(|path| plain_path(path))
            .collect::<io::Result<_>>()?,
        ..Policy::default()
    };
    let mut launcher = Command::new(std::env::current_exe()?);
    launcher.env_clear().envs(
        command
            .get_envs()
            .filter_map(|(key, value)| Some((key, value?))),
    );
    launcher
        .current_dir(workspace)
        .arg(FLAG)
        .arg(policy.encoded());
    // cmd has different quoting rules from the Windows C argument parser.
    let line = command
        .get_args()
        .map(|arg| arg.to_string_lossy())
        .collect::<Vec<_>>()
        .join(" ");
    launcher.raw_arg(format!(
        "\"{}\" {line}",
        command.get_program().to_string_lossy()
    ));
    spawn_owned(launcher)
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn spawn_scoped(_: &Path, _: &Path, _: &[PathBuf], _: Command) -> io::Result<Child> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "This platform has no workspace sandbox.",
    ))
}

fn spawn_owned(mut command: Command) -> io::Result<Child> {
    rig_tools::process::detach(&mut command);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
}

struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        rig_tools::process::kill_group(&mut self.0);
        let deadline = Instant::now() + Duration::from_millis(250);
        while let Ok(None) = self.0.try_wait() {
            if Instant::now() >= deadline {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}

fn capture(
    child: Child,
    deadline: Instant,
    cancellation: &CancellationToken,
) -> Result<(String, bool)> {
    let mut child = Running(child);
    let stdout = output_reader(child.0.stdout.take());
    let stderr = output_reader(child.0.stderr.take());
    let result = loop {
        let state = child.0.try_wait()?;
        if cancellation.is_cancelled() {
            break Err(anyhow::anyhow!("Shell command cancelled."));
        }
        if let Some(status) = state {
            break Ok(status);
        }
        if Instant::now() >= deadline {
            break Err(anyhow::anyhow!("Shell command timed out."));
        }
        thread::sleep(Duration::from_millis(20));
    };
    drop(child);
    let status = result?;
    let mut output = finish_output(stdout);
    output.push_str(&finish_output(stderr));
    if !status.success() {
        output.push_str(&format!("\nShell exited with status {:?}.", status.code()));
    }
    Ok((output, status.success()))
}

fn output_reader(pipe: Option<impl Read + Send + 'static>) -> thread::JoinHandle<String> {
    thread::spawn(move || {
        const LIMIT: usize = 64 * 1024;
        let Some(mut pipe) = pipe else {
            return String::new();
        };
        let mut output = Vec::new();
        let _ = (&mut pipe)
            .take((LIMIT + 1) as u64)
            .read_to_end(&mut output);
        let truncated = output.len() > LIMIT;
        if truncated {
            let _ = io::copy(&mut pipe, &mut io::sink());
        }
        output.truncate(LIMIT);
        let mut text = String::from_utf8_lossy(&output).into_owned();
        if truncated {
            text.push_str("\n[output truncated]");
        }
        text
    })
}

fn finish_output(reader: thread::JoinHandle<String>) -> String {
    let deadline = Instant::now() + Duration::from_millis(250);
    while !reader.is_finished() {
        if Instant::now() >= deadline {
            return "[output pipe did not close]".into();
        }
        thread::sleep(Duration::from_millis(10));
    }
    reader.join().unwrap_or_default()
}
