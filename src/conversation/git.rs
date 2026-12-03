use std::{
    env,
    io::{Read, Seek},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use anyhow::{Context, Result, bail};
use nsh_core::prelude::JsObject;

use super::workspace_files;

const DISPLAY_LIMIT: usize = 300;
const PATCH_LIMIT: u64 = 512 * 1024;

#[derive(Debug, JsObject)]
pub struct GitStatus {
    /// The branch name or the abbreviated detached commit.
    pub branch: String,
    /// The project's path within the repository, with a trailing slash when nonempty.
    pub project_prefix: String,
    /// Number of changed paths, including paths beyond the display limit.
    pub total: u64,
    /// Worktree and index status of the displayed paths.
    pub changes: Vec<GitChange>,
}

#[derive(Debug, JsObject)]
pub struct GitChange {
    /// Path relative to the repository root.
    pub path: String,
    /// Git porcelain XY status, or `??` for an untracked path.
    pub status: String,
}

#[derive(Debug, JsObject)]
pub struct GitDiff {
    /// Unified Git patch for the selected path and comparison.
    pub patch: String,
    /// Explanation shown when the patch has no viewable text or uses a conflict side.
    #[prop(skip_none)]
    pub notice: Option<String>,
}

pub(super) fn status(directory: &Path) -> Result<Option<GitStatus>> {
    let executable = git_executable().context("PATH 中找不到 Git")?;
    let output = git(&executable, directory)
        .args(inspect_args(&executable, directory)?)
        .args([
            "status",
            "--porcelain=v2",
            "-z",
            "--branch",
            "--no-ahead-behind",
            "--no-renames",
            "--ignore-submodules=dirty",
            "--untracked-files=all",
        ])
        .output()
        .context("无法运行 Git")?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr);
        if message.starts_with("fatal: not a git repository") {
            return Ok(None);
        }
        bail!("{}", message.trim());
    }
    let prefix = git(&executable, directory)
        .args(["rev-parse", "--show-prefix"])
        .output()
        .context("无法定位项目在 Git 仓库中的路径")?;
    if !prefix.status.success() {
        bail!("{}", String::from_utf8_lossy(&prefix.stderr).trim());
    }
    let root = repository_root(&executable, directory)?;
    let root_handle = workspace_files::open_root(&root).context("无法读取 Git 仓库目录")?;
    let mut status = parse_status(&String::from_utf8_lossy(&output.stdout), |path| {
        workspace_files::reviewable(&root_handle, path)
    });
    status.project_prefix = String::from_utf8_lossy(&prefix.stdout)
        .trim_end_matches(['\r', '\n'])
        .into();
    Ok(Some(status))
}

fn repository_root(executable: &Path, directory: &Path) -> Result<PathBuf> {
    let root_output = git(executable, directory)
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .context("无法定位 Git 仓库")?;
    if !root_output.status.success() {
        bail!("{}", String::from_utf8_lossy(&root_output.stderr).trim());
    }
    let bare_root = std::str::from_utf8(&root_output.stdout)?
        .strip_suffix('\n')
        .context("Git 未返回仓库路径")?;
    Ok(PathBuf::from(if cfg!(windows) {
        bare_root.trim_end_matches('\r')
    } else {
        bare_root
    }))
}

pub(super) fn diff(directory: &Path, path: &str, group: &str) -> Result<GitDiff> {
    let executable = git_executable().context("PATH 中找不到 Git")?;
    let root = repository_root(&executable, directory)?;
    let root_handle = workspace_files::open_root(&root).context("无法读取 Git 仓库目录")?;
    if !workspace_files::reviewable(&root_handle, path) {
        bail!("此路径不在可审阅的项目范围内。");
    }
    let root = root.as_path();
    let options = inspect_args(&executable, root)?;
    let output = git(&executable, root)
        .args(&options)
        .args([
            "--literal-pathspecs",
            "status",
            "--porcelain=v2",
            "-z",
            "--no-renames",
            "--ignore-submodules=dirty",
            "--untracked-files=all",
            "--",
            path,
        ])
        .output()
        .context("无法读取文件状态")?;
    if !output.status.success() {
        bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
    }
    let filtered = parse_status(&String::from_utf8_lossy(&output.stdout), |entry| {
        entry == path
    });
    let status = filtered
        .changes
        .iter()
        .find(|change| change.path == path)
        .map(|change| change.status.as_str());
    let Some(status) = status else {
        return Ok(no_patch("此处已没有变更，请刷新 Git 文件列表。"));
    };
    let conflicted = matches!(status, "DD" | "AU" | "UD" | "UA" | "DU" | "AA" | "UU");
    let untracked = group == "untracked";

    let mut command = git(&executable, root);
    command.args(options).args([
        "--no-pager",
        "--literal-pathspecs",
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--color=never",
        "--no-renames",
        "--patch",
    ]);
    match group {
        "staged" if status != "??" && !conflicted && !status.starts_with('.') => {
            command.arg("--cached");
        }
        "unstaged" if status != "??" && !status.ends_with('.') => {
            if conflicted {
                command.arg("--ours");
            }
        }
        "untracked" if status == "??" => {
            let canonical_root = root.canonicalize().context("无法解析 Git 仓库路径")?;
            let canonical_file = root
                .join(path)
                .canonicalize()
                .context("无法解析未跟踪的文件路径")?;
            if !canonical_file.starts_with(&canonical_root) || !canonical_file.is_file() {
                return Ok(no_patch("此文件无法以文本预览。"));
            }
            command.arg("--no-index");
        }
        "staged" | "unstaged" | "untracked" => {
            return Ok(no_patch("此处已没有变更，请刷新 Git 文件列表。"));
        }
        _ => bail!("未知的 Git 变更分组。"),
    }
    command.arg("--");
    if untracked {
        command.arg("/dev/null");
    }
    command.arg(path);
    let Some(patch) = read_patch(&mut command, untracked)? else {
        return Ok(no_patch("变更超过 512 KiB，无法在此预览。"));
    };
    if patch.is_empty() {
        Ok(no_patch("没有可显示的文本变更。"))
    } else if patch.lines().any(|line| line.starts_with("@@ ")) {
        Ok(GitDiff {
            patch,
            notice: conflicted.then(|| "冲突文件：与当前分支的冲突前版本比较。".into()),
        })
    } else if patch.lines().any(|line| line.starts_with("Binary files ")) {
        Ok(no_patch("二进制文件没有逐行预览。"))
    } else {
        Ok(no_patch("没有内容行变更。Git 记录了文件状态或属性的变化。"))
    }
}

fn no_patch(notice: &str) -> GitDiff {
    GitDiff {
        patch: String::new(),
        notice: Some(notice.into()),
    }
}

fn read_patch(command: &mut Command, allow_difference_exit: bool) -> Result<Option<String>> {
    let mut stderr = tempfile::tempfile()?;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::from(stderr.try_clone()?))
        .spawn()
        .context("无法读取 Git diff")?;
    let mut bytes = Vec::new();
    let read = child
        .stdout
        .take()
        .expect("piped stdout")
        .take(PATCH_LIMIT + 1)
        .read_to_end(&mut bytes);
    let too_large = bytes.len() as u64 > PATCH_LIMIT;
    if read.is_err() || too_large {
        let _ = child.kill();
    }
    let result = child.wait()?;
    read?;
    if too_large {
        return Ok(None);
    }
    if !(result.success() || allow_difference_exit && result.code() == Some(1)) {
        stderr.rewind()?;
        let mut error = Vec::new();
        stderr.take(8192).read_to_end(&mut error)?;
        bail!("{}", String::from_utf8_lossy(&error).trim());
    }
    Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
}

fn inspect_args(executable: &Path, directory: &Path) -> Result<Vec<String>> {
    let filters = git(executable, directory)
        .args([
            "config",
            "--null",
            "--name-only",
            "--get-regexp",
            r"^filter\..*\.(clean|process|required)$",
        ])
        .output()
        .context("无法读取 Git 过滤器设置")?;
    if !matches!(filters.status.code(), Some(0 | 1)) {
        bail!("{}", String::from_utf8_lossy(&filters.stderr).trim());
    }

    let mut args = vec!["-c".into(), "core.fsmonitor=false".into()];
    // Inspecting a working tree must not run a repository's external filters.
    let keys = std::str::from_utf8(&filters.stdout).context("无法解析 Git 过滤器名称")?;
    for key in keys.split('\0').filter(|key| !key.is_empty()) {
        if key.contains('=') {
            bail!("无法覆盖 Git 过滤器设置 {key}");
        }
        let value = if key.ends_with(".required") {
            "false"
        } else {
            ""
        };
        args.extend(["-c".into(), format!("{key}={value}")]);
    }
    Ok(args)
}

fn git_executable() -> Option<PathBuf> {
    let path = env::var_os("PATH")?;
    let name = if cfg!(windows) { "git.exe" } else { "git" };
    env::split_paths(&path)
        .filter(|directory| directory.is_absolute())
        .map(|directory| directory.join(name))
        .find(|file| file.is_file())
}

fn git(executable: &Path, directory: &Path) -> Command {
    let mut command = Command::new(executable);
    command
        .current_dir(directory)
        .env("LC_ALL", "C")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_TERMINAL_PROMPT", "0");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    command
}

fn parse_status(output: &str, include: impl Fn(&str) -> bool) -> GitStatus {
    let mut branch = "";
    let mut commit = "";
    let mut changes = Vec::new();
    let mut total = 0;
    for entry in output.split('\0') {
        if let Some(value) = entry.strip_prefix("# branch.head ") {
            branch = value;
        } else if let Some(value) = entry.strip_prefix("# branch.oid ") {
            commit = value;
        } else {
            let change = match entry.as_bytes().first() {
                Some(b'?') => entry.strip_prefix("? ").map(|path| ("??", path)),
                Some(b'1' | b'u') => {
                    // Paths can contain spaces. The porcelain record fixes the number of fields
                    // before the path, and uses a longer prefix for unmerged entries.
                    let fields = if entry.starts_with('1') { 9 } else { 11 };
                    let mut parts = entry.splitn(fields, ' ');
                    parts.nth(1).zip(parts.nth(fields - 3))
                }
                _ => None,
            };
            if let Some((status, path)) = change.filter(|(_, path)| include(path)) {
                total += 1;
                if changes.len() < DISPLAY_LIMIT {
                    changes.push(GitChange {
                        path: path.into(),
                        status: status.into(),
                    });
                }
            }
        }
    }
    let branch = if branch == "(detached)" {
        commit.get(..7).unwrap_or(commit)
    } else {
        branch
    };
    GitStatus {
        branch: branch.into(),
        project_prefix: String::new(),
        total,
        changes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_detached_head_and_paths_with_whitespace() {
        let status = parse_status(
            concat!(
                "# branch.oid abcdef0123456789\0# branch.head (detached)\0",
                "1 MM N... 100644 100644 100644 a b src/hello world.rs\0",
                "u UU N... 100644 100644 100644 100644 a b c src/conflict.rs\0",
                "? notes/新 文件\n.txt\0",
            ),
            |_| true,
        );
        assert_eq!(status.branch, "abcdef0");
        assert_eq!(status.total, 3);
        assert_eq!(status.changes[0].status, "MM");
        assert_eq!(status.changes[0].path, "src/hello world.rs");
        assert_eq!(status.changes[1].status, "UU");
        assert_eq!(status.changes[1].path, "src/conflict.rs");
        assert_eq!(status.changes[2].path, "notes/新 文件\n.txt");
    }

    #[test]
    fn reads_each_change_group_from_the_project_repository_without_writing() {
        let Some(executable) = git_executable() else {
            return;
        };
        let directory = tempfile::tempdir().unwrap();
        let run = |args: &[&str]| {
            let status = git(&executable, directory.path())
                .args(args)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}: {status}");
        };
        run(&["init", "-q"]);
        let subdir = directory.path().join("sub");
        std::fs::create_dir(&subdir).unwrap();
        let name = "sub/a [test].txt";
        let file = directory.path().join(name);
        std::fs::write(&file, "from HEAD\n").unwrap();
        run(&["--literal-pathspecs", "add", "--", name]);
        run(&[
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "user.name=Test",
            "commit",
            "-qm",
            "initial",
        ]);
        std::fs::write(&file, "from index\n").unwrap();
        run(&["--literal-pathspecs", "add", "--", name]);
        std::fs::write(&file, "from worktree\n").unwrap();
        std::fs::write(subdir.join("new file.txt"), "brand new\n").unwrap();
        std::fs::write(subdir.join("binary.dat"), b"\0\x01\x02").unwrap();
        std::fs::write(subdir.join(".env"), "FIXTURE=local\n").unwrap();
        let index = directory.path().join(".git/index");
        let before = std::fs::read(&index).unwrap();

        let status = status(&subdir).unwrap().unwrap();
        assert_eq!(status.project_prefix, "sub/");
        assert_eq!(status.total, 3);
        assert!(diff(&subdir, "sub/.env", "untracked").is_err());
        let staged = diff(&subdir, name, "staged").unwrap().patch;
        assert!(staged.contains("-from HEAD\n+from index\n"), "{staged}");
        let unstaged = diff(&subdir, name, "unstaged").unwrap().patch;
        assert!(
            unstaged.contains("-from index\n+from worktree\n"),
            "{unstaged}"
        );
        let new_file = diff(&subdir, "sub/new file.txt", "untracked")
            .unwrap()
            .patch;
        assert!(new_file.contains("+brand new\n"), "{new_file}");
        assert!(
            diff(&subdir, "sub/binary.dat", "untracked")
                .unwrap()
                .notice
                .unwrap()
                .contains("二进制")
        );
        assert!(diff(&subdir, "../outside", "untracked").is_err());
        assert!(diff(&subdir, name, "untracked").unwrap().patch.is_empty());
        assert_eq!(std::fs::read(&index).unwrap(), before);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "from worktree\n");
    }
}
