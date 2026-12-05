use std::{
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

#[cfg(any(target_os = "linux", windows))]
use super::files::PROTECTED_METADATA_NAMES;
use super::{InteractivePermissions, ToolApproval, ToolProgress, ToolResult, review::ReviewAction};

#[derive(Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum ShellPolicy {
    Workspace,
    ReadOnly,
    FullAccess,
}

impl ShellPolicy {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Workspace => "workspace",
            Self::ReadOnly => "read-only",
            Self::FullAccess => "full-access",
        }
    }
}

pub(super) struct Shell {
    workspace: Arc<PathBuf>,
    policy: ShellPolicy,
    mode: Option<InteractivePermissions>,
}

impl Shell {
    pub(super) fn new(
        workspace: Arc<PathBuf>,
        policy: ShellPolicy,
        mode: Option<InteractivePermissions>,
    ) -> Self {
        Self {
            workspace,
            policy,
            mode,
        }
    }

    fn allows_escalation(&self) -> bool {
        self.policy != ShellPolicy::FullAccess
            && self.mode != Some(InteractivePermissions::Workspace)
    }

    pub(super) fn approval_instructions(&self) -> Option<String> {
        if !self.allows_escalation() {
            return None;
        }
        let writable = if self.policy == ShellPolicy::ReadOnly {
            "The shell sandbox allows writes only in its temporary directory."
        } else {
            "The shell sandbox allows writes in the working directory (except protected paths) and in its temporary directory."
        };
        Some(format!(
            "The shell working directory is {:?}. {writable} Network access is restricted. \
             When a command clearly needs access outside the sandbox, use `shell` with \
             `sandbox_permissions: \"require_escalated\"` and a brief, user-facing approval question \
             as `justification` on the first attempt. For example, use this for creating or deleting \
             a file in the parent directory. Use default permissions for ordinary checks that the \
             sandbox allows. If a necessary command fails because of the sandbox, request approval \
             to retry it. Treat a missing file and other ordinary command failures as command results.",
            self.workspace
        ))
    }

    pub(super) fn definition(&self) -> ToolDefinition {
        let shell = if cfg!(windows) { "cmd.exe" } else { "sh" };
        let access = match self.policy {
            ShellPolicy::Workspace if !self.allows_escalation() => {
                "Commands run in the workspace sandbox without network access. Use file_write for a single external text file that needs approval."
            }
            ShellPolicy::Workspace => {
                "Commands run in the workspace sandbox without network access by default."
            }
            ShellPolicy::ReadOnly => {
                "Commands run in a read-only workspace sandbox without network access by default."
            }
            ShellPolicy::FullAccess => "Commands run with the current process permissions.",
        };
        let mut properties = json!({
            "command": {"type": "string"},
            "timeout_secs": {"type": "integer", "minimum": 1, "maximum": 1800}
        });
        if self.allows_escalation() {
            properties["sandbox_permissions"] = json!({
                "type": "string", "enum": ["use_default", "require_escalated"],
                "description": "Defaults to use_default. Use require_escalated to request approval for running a command outside the sandbox."
            });
            properties["justification"] = json!({
                "type": "string", "description": "A user-facing approval question explaining why the command needs additional access. Required for require_escalated."
            });
            if cfg!(unix) && self.mode != Some(InteractivePermissions::ApproveForMe) {
                properties["prefix_rule"] = json!({
                    "type": "array", "items": {"type": "string"}, "minItems": 1,
                    "description": "For an escalated command, propose a narrow reusable prefix as command arguments, such as [\"git\", \"status\"]. The user can approve this prefix for future invocations in the current project."
                });
            }
        }
        ToolDefinition::new(
            ToolName::new("shell").expect("shell is a valid tool name"),
            format!("Run a {shell} command in the current project. {access}"),
            json!({
                "type": "object",
                "properties": properties,
                "required": ["command"],
                "additionalProperties": false
            }),
        )
    }

    pub(super) async fn call(
        &self,
        args: Value,
        approval: Option<&ToolApproval<'_>>,
        cancellation: &CancellationToken,
        progress: &mut ToolProgress<'_>,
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
        let escalation = match args.get("sandbox_permissions") {
            None => None,
            Some(value) if value.as_str() == Some("use_default") => None,
            Some(value) if value.as_str() == Some("require_escalated") => {
                if !self.allows_escalation() {
                    return ToolResult::error(
                        "Shell escalation is unavailable under the active permissions.",
                    );
                }
                let Some(reason) = args
                    .get("justification")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|reason| !reason.is_empty() && reason.len() <= 1024)
                else {
                    return ToolResult::error(
                        "Provide a justification of 1–1024 bytes for shell escalation.",
                    );
                };
                Some(reason)
            }
            Some(_) => return ToolResult::error("Invalid sandbox_permissions for shell."),
        };
        #[cfg(unix)]
        let dangerous = super::shell_safety::force_removes(command);
        #[cfg(not(unix))]
        let dangerous = false;

        if dangerous && self.policy == ShellPolicy::FullAccess {
            return ToolResult::error(
                "rm -f style commands are not permitted. Use a safer approach.",
            );
        }
        let policy = if escalation.is_some() {
            ShellPolicy::FullAccess
        } else {
            self.policy
        };
        if escalation.is_some() || dangerous || self.mode == Some(InteractivePermissions::Untrusted)
        {
            let Some(approval) = approval else {
                return ToolResult::error("Shell command refused: approval unavailable.");
            };
            let cwd = self.workspace.display();
            #[cfg(unix)]
            let command_approval = if dangerous || approval.reviewer.is_some() {
                None
            } else {
                reusable_approval(command, policy, args.get("prefix_rule"))
            };
            #[cfg(not(unix))]
            let command_approval = None;
            let (action, summary) = if let Some(justification) = escalation {
                (
                    ReviewAction::EscalatedShell {
                        command,
                        justification,
                    },
                    format!(
                        "在沙箱外运行，使用 Yoke 进程的文件与网络权限\n{command:?}\n原因：{justification:?}\n工作区：{cwd}"
                    ),
                )
            } else {
                (
                    ReviewAction::SandboxedShell {
                        command,
                        read_only: policy == ShellPolicy::ReadOnly,
                    },
                    format!("确认在当前沙箱内运行命令\n{command:?}\n工作区：{cwd}"),
                )
            };
            if let Err(error) = approval
                .authorize(
                    "shell",
                    &self.workspace,
                    action,
                    command_approval,
                    summary,
                    cancellation,
                    progress,
                )
                .await
            {
                return error;
            }
        }
        progress(crate::agent::ToolStage::Running);
        let workspace = self.workspace.clone();
        let path_text = command.replace('\\', "/");
        let mentions_skill =
            path_text.contains(".agents/skills/") || path_text.contains(".yoke/skills/");
        let command = command.to_owned();
        let token = cancellation.clone();
        match tokio::task::spawn_blocking(move || {
            run(
                &workspace,
                policy,
                &command,
                Duration::from_secs(seconds),
                &token,
            )
        })
        .await
        {
            Ok(Ok((output, true))) => ToolResult::success(output),
            Ok(Ok((mut output, false))) => {
                if policy != ShellPolicy::FullAccess {
                    if mentions_skill {
                        output.push_str("\nTo inspect an enabled skill directory, use list for directory entries and file_read for text, with absolute paths.");
                    }
                    if self.allows_escalation() && likely_sandbox_denial(&output) {
                        output.push_str("\nFor operations that still need access outside the sandbox, request require_escalated with a justification for separate approval.");
                    }
                }
                ToolResult::error(output)
            }
            Ok(Err(error)) => ToolResult::error(format!("{error:#}")),
            Err(_) => ToolResult::error("Shell worker stopped unexpectedly."),
        }
    }
}

fn likely_sandbox_denial(output: &str) -> bool {
    let lower = output.to_ascii_lowercase();
    [
        "operation not permitted",
        "permission denied",
        "read-only file system",
        "access is denied",
        "拒绝访问",
        "拒絕存取",
    ]
    .iter()
    .any(|message| lower.contains(message))
}

#[cfg(unix)]
fn reusable_approval(
    command: &str,
    scope: ShellPolicy,
    requested: Option<&Value>,
) -> Option<super::CommandApproval> {
    use super::{
        CommandApproval, CommandRule,
        shell_safety::{ReusableScript, allows_prefix, reusable_script},
    };

    let commands = match reusable_script(command)? {
        ReusableScript::Commands(commands) => commands,
        ReusableScript::Exact => {
            return Some(CommandApproval::Exact(CommandRule {
                scope,
                prefix: vec!["/bin/sh".into(), "-c".into(), command.to_owned()],
            }));
        }
    };
    let candidates = match requested {
        Some(request) => request
            .as_array()
            .and_then(|items| {
                items
                    .iter()
                    .map(|item| item.as_str().map(str::to_owned))
                    .collect::<Option<Vec<_>>>()
            })
            .filter(|prefix| allows_prefix(prefix))
            .into_iter()
            .collect(),
        None => commands.clone(),
    };
    Some(CommandApproval::Prefix {
        commands,
        candidates,
        scope,
    })
}

fn run(
    workspace: &Path,
    policy: ShellPolicy,
    line: &str,
    timeout: Duration,
    cancellation: &CancellationToken,
) -> Result<(String, bool)> {
    let started = Instant::now();
    let scoped = policy != ShellPolicy::FullAccess;
    ensure!(!cancellation.is_cancelled(), "Shell command cancelled.");
    if scoped && let Some(home) = std::env::home_dir().and_then(|home| home.canonicalize().ok()) {
        ensure!(
            !home.starts_with(workspace),
            "Select a project directory inside or outside your home directory before running shell commands."
        );
    }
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
        #[cfg(windows)]
        command.env("LOCALAPPDATA", &scratch);
        let child = spawn_scoped(workspace, &scratch, policy, command)
            .context("Could not start the workspace sandbox")?;
        return capture(child, started + timeout, cancellation);
    }
    capture(spawn_owned(command)?, started + timeout, cancellation)
}

#[cfg(any(target_os = "linux", windows))]
fn protected_workspace_paths(workspace: &Path) -> io::Result<Vec<(PathBuf, std::fs::FileType)>> {
    let mut protected = Vec::new();
    for name in PROTECTED_METADATA_NAMES {
        let path = workspace.join(name);
        let metadata = match std::fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        let file_type = metadata.file_type();
        #[cfg(windows)]
        let reparse_point = {
            use std::os::windows::fs::MetadataExt;
            use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
            metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        };
        #[cfg(not(windows))]
        let reparse_point = false;
        if reparse_point || !(file_type.is_file() || file_type.is_dir()) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("Could not protect workspace metadata path {path:?}."),
            ));
        }
        protected.push((path, file_type));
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
        // Group initialization so a false IF never swallows the user command.
        command.args(["/d", "/s", "/c"]).raw_arg(format!(
            r#""(if defined TEMP if not exist "%TEMP%\" mkdir "%TEMP%")&{line}""#
        ));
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
    policy: ShellPolicy,
    command: Command,
) -> io::Result<Child> {
    let mut seatbelt = Command::new("/usr/bin/sandbox-exec");
    let mut project = std::ffi::OsString::from("PROJECT=");
    project.push(workspace.as_os_str());
    let mut temp = std::ffi::OsString::from("SCRATCH=");
    temp.push(scratch.as_os_str());
    let mut writable = std::ffi::OsString::from("WRITABLE=");
    writable.push(if policy == ShellPolicy::ReadOnly {
        scratch
    } else {
        workspace
    });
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
        .arg("-D")
        .arg(writable)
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
    policy: ShellPolicy,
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
    let workspace_mount = if policy == ShellPolicy::ReadOnly {
        "--ro-bind"
    } else {
        "--bind"
    };
    bwrap
        .arg(workspace_mount)
        .arg(workspace)
        .arg(workspace)
        .arg("--bind")
        .arg(scratch)
        .arg(scratch);
    for (path, file_type) in protected_workspace_paths(workspace)? {
        if !path.ends_with(".yoke") {
            bwrap.arg("--ro-bind").arg(&path).arg(&path);
        } else if file_type.is_dir() {
            bwrap
                .arg("--tmpfs")
                .arg(&path)
                .arg("--remount-ro")
                .arg(&path);
        } else {
            bwrap.args(["--ro-bind", "/dev/null"]).arg(&path);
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
    scratch: &Path,
    policy: ShellPolicy,
    command: Command,
) -> io::Result<Child> {
    use crate::windows_sandbox::{self, Policy};

    let policy = Policy {
        read: if policy == ShellPolicy::ReadOnly {
            vec![workspace.to_owned()]
        } else {
            Vec::new()
        },
        write: if policy == ShellPolicy::ReadOnly {
            vec![scratch.to_owned()]
        } else {
            vec![workspace.to_owned()]
        },
        deny: protected_workspace_paths(workspace)?
            .into_iter()
            .map(|(path, _)| path)
            .collect(),
    };
    spawn_owned(windows_sandbox::command(policy, command)?)
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn spawn_scoped(_: &Path, _: &Path, _: ShellPolicy, _: Command) -> io::Result<Child> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "This platform has no workspace sandbox.",
    ))
}

fn spawn_owned(mut command: Command) -> io::Result<Child> {
    rig_tools::process::detach(&mut command);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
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
        let mut text = decode_output(&output);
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

// Windows builtins write the OEM code page to redirected pipes. Prefer UTF-8
// (used by most development tools), then decode the system OEM page.
fn decode_output(output: &[u8]) -> String {
    if let Ok(text) = std::str::from_utf8(output) {
        return text.to_owned();
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Globalization::{GetOEMCP, MultiByteToWideChar};
        let mut wide = vec![0u16; output.len()];
        // SAFETY: both buffers have the specified lengths; neither is retained.
        let count = unsafe {
            MultiByteToWideChar(
                GetOEMCP(),
                0,
                output.as_ptr(),
                output.len() as i32,
                wide.as_mut_ptr(),
                wide.len() as i32,
            )
        };
        if count > 0 {
            return String::from_utf16_lossy(&wide[..count as usize]);
        }
    }
    String::from_utf8_lossy(output).into_owned()
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    #[test]
    fn full_access_shell_runs_dir_and_preserves_exit_status_without_temp() {
        let workspace = tempfile::tempdir().unwrap();
        std::fs::write(workspace.path().join("listed.txt"), "fixture").unwrap();
        let cancellation = CancellationToken::new();
        let (output, success) = run(
            workspace.path(),
            ShellPolicy::FullAccess,
            "dir /b",
            Duration::from_secs(5),
            &cancellation,
        )
        .unwrap();
        assert!(success, "{output}");
        assert_eq!(output.trim(), "listed.txt");
        let (output, success) = run(
            workspace.path(),
            ShellPolicy::FullAccess,
            "echo stdout&echo stderr 1>&2&exit /b 7",
            Duration::from_secs(5),
            &cancellation,
        )
        .unwrap();
        assert!(!success);
        assert!(output.contains("stdout"), "{output}");
        assert!(output.contains("stderr"), "{output}");
        assert!(output.contains("Some(7)"), "{output}");
    }

    #[test]
    fn windows_shell_runs_dir_with_existing_and_new_temp_directories() {
        let workspace = tempfile::tempdir().unwrap();
        std::fs::write(workspace.path().join("listed.txt"), "fixture").unwrap();
        for temp in [
            workspace.path().to_owned(),
            workspace.path().join("new-temp"),
        ] {
            let mut command = shell_command("dir /b").unwrap();
            command.current_dir(workspace.path()).env("TEMP", &temp);
            let (output, success) = capture(
                spawn_owned(command).unwrap(),
                Instant::now() + Duration::from_secs(5),
                &CancellationToken::new(),
            )
            .unwrap();
            assert!(success, "{output}");
            assert!(output.lines().any(|line| line == "listed.txt"), "{output}");
            assert!(temp.is_dir());
        }
    }
}
