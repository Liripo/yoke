use std::{
    io::{self, Read},
    path::{Component, Path, PathBuf},
};

#[cfg(not(windows))]
use cap_fs_ext::DirExt;
use cap_fs_ext::{FollowSymlinks, MetadataExt, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, Metadata, OpenOptions},
};
use nsh_core::prelude::JsObject;

const MAX_ENTRIES: usize = 500;
const SCAN_LIMIT: usize = 10_000;
const MAX_PREVIEW_BYTES: u64 = 256 * 1024;

/// Immediate, browsable children of a workspace directory.
#[derive(Debug, JsObject)]
pub struct WorkspaceFileList {
    /// Folders first, then files, sorted by name.
    pub entries: Vec<WorkspaceFileEntry>,
    /// Whether this directory has more entries than the browser can display.
    pub truncated: bool,
}

/// A single row in the workspace file tree.
#[derive(Debug, JsObject)]
pub struct WorkspaceFileEntry {
    /// The bare file or directory name.
    pub name: String,
    /// Path relative to the workspace, with forward slash separators.
    pub path: String,
    /// `directory` or `file`.
    pub kind: String,
}

/// The preview of a regular workspace file.
#[derive(Debug, JsObject)]
pub struct WorkspaceFilePreview {
    /// `text`, `binary`, or `too-large`.
    pub kind: String,
    /// UTF-8 file contents when `kind` is `text`.
    #[prop(skip_none)]
    pub text: Option<String>,
}

// Start at the filesystem anchor and open each component without following links.
// The conversation keeps the resulting handle so navigating cannot re-resolve its root.
pub(super) fn open_root(path: &Path) -> io::Result<Dir> {
    if !path.is_absolute() {
        return Err(denied("项目目录必须是绝对路径。"));
    }
    let anchor: PathBuf = path
        .components()
        .take_while(|part| matches!(part, Component::Prefix(_) | Component::RootDir))
        .collect();
    let mut directory = Dir::open_ambient_dir(&anchor, ambient_authority())?;
    for part in path
        .strip_prefix(&anchor)
        .expect("absolute path has an anchor")
        .components()
    {
        let Component::Normal(name) = part else {
            return Err(denied("项目目录包含无效路径。"));
        };
        if name.to_str().is_some_and(protected_name) {
            return Err(denied("项目目录受保护。"));
        }
        directory = open_directory(&directory, name)?;
    }
    Ok(directory)
}

pub(super) fn open_independent_root(path: &Path) -> io::Result<Dir> {
    let home = std::env::home_dir()
        .ok_or_else(|| denied("找不到用户主目录。"))?
        .canonicalize()?;
    let chats = home.join(".yoke/chat-workspaces");
    let id = path
        .file_name()
        .filter(|_| path.parent() == Some(chats.as_path()))
        .ok_or_else(|| denied("独立聊天目录已变化。"))?;
    let home = open_root(&home)?;
    let yoke = open_directory(&home, ".yoke")?;
    let chats = open_directory(&yoke, "chat-workspaces")?;
    open_directory(&chats, id)
}

pub(super) fn list(root: &Dir, path: &str) -> io::Result<WorkspaceFileList> {
    let directory = if path.is_empty() {
        root.try_clone()?
    } else {
        walk(root, path.split('/'))?
    };
    let mut rows = Vec::new();
    let mut truncated = false;
    for (index, entry) in directory.entries()?.enumerate() {
        if index == SCAN_LIMIT {
            truncated = true;
            break;
        }
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str().filter(|name| browsable_name(name)) else {
            continue;
        };
        let kind = entry.file_type()?;
        if !kind.is_dir() && !kind.is_file() {
            continue;
        }
        #[cfg(windows)]
        if is_reparse_point(&entry.metadata()?) {
            continue;
        }
        rows.push((!kind.is_dir(), name.to_lowercase(), name.to_owned()));
    }
    rows.sort_unstable();
    truncated |= rows.len() > MAX_ENTRIES;
    let entries = rows
        .into_iter()
        .take(MAX_ENTRIES)
        .map(|(is_file, _, name)| WorkspaceFileEntry {
            path: if path.is_empty() {
                name.clone()
            } else {
                format!("{path}/{name}")
            },
            name,
            kind: if is_file { "file" } else { "directory" }.into(),
        })
        .collect();
    Ok(WorkspaceFileList { entries, truncated })
}

pub(super) fn preview(root: &Dir, path: &str) -> io::Result<WorkspaceFilePreview> {
    let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
    check_name(name)?;
    let directory = if parent.is_empty() && !path.starts_with('/') {
        root.try_clone()?
    } else {
        walk(root, parent.split('/'))?
    };
    check_regular_file(&directory.symlink_metadata(name)?)?;
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt;
        // If the entry changed between checks, opening a FIFO must not block.
        options.custom_flags(libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use cap_std::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;

        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = directory.open_with(name, &options)?;
    let metadata = file.metadata()?;
    check_regular_file(&metadata)?;
    if metadata.len() > MAX_PREVIEW_BYTES {
        return Ok(unavailable("too-large"));
    }
    let mut contents = Vec::new();
    file.take(MAX_PREVIEW_BYTES + 1)
        .read_to_end(&mut contents)?;
    if contents.len() as u64 > MAX_PREVIEW_BYTES {
        return Ok(unavailable("too-large"));
    }
    if contents
        .iter()
        .any(|byte| *byte < b' ' && !matches!(byte, b'\t' | b'\n' | b'\r' | b'\x0c'))
    {
        return Ok(unavailable("binary"));
    }
    let Ok(mut text) = String::from_utf8(contents) else {
        return Ok(unavailable("binary"));
    };
    if text.starts_with('\u{feff}') {
        text.drain(..'\u{feff}'.len_utf8());
    }
    Ok(WorkspaceFilePreview {
        kind: "text".into(),
        text: Some(text),
    })
}

fn unavailable(kind: &str) -> WorkspaceFilePreview {
    WorkspaceFilePreview {
        kind: kind.into(),
        text: None,
    }
}

pub(super) fn reviewable(root: &Dir, path: &str) -> bool {
    if !path.split('/').all(browsable_name) {
        return false;
    }
    let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
    let directory = if parent.is_empty() {
        root.try_clone()
    } else {
        walk(root, parent.split('/'))
    };
    let metadata = directory.and_then(|directory| directory.symlink_metadata(name));
    match metadata {
        // A deleted path has no metadata, but its index diff can still be reviewed.
        Err(error) => error.kind() == io::ErrorKind::NotFound,
        Ok(metadata) => {
            #[cfg(windows)]
            if is_reparse_point(&metadata) {
                return false;
            }
            metadata.is_dir() || check_regular_file(&metadata).is_ok()
        }
    }
}

fn walk<'a>(root: &Dir, names: impl Iterator<Item = &'a str>) -> io::Result<Dir> {
    let mut directory = root.try_clone()?;
    for name in names {
        check_name(name)?;
        directory = open_directory(&directory, Path::new(name))?;
    }
    Ok(directory)
}

#[cfg(not(windows))]
fn open_directory(parent: &Dir, name: impl AsRef<Path>) -> io::Result<Dir> {
    parent.open_dir_nofollow(name)
}

#[cfg(windows)]
fn open_directory(parent: &Dir, name: impl AsRef<Path>) -> io::Result<Dir> {
    use cap_std::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    };

    let mut options = OpenOptions::new();
    options
        .read(true)
        .follow(FollowSymlinks::No)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT);
    let file = parent.open_with(name, &options)?;
    let metadata = file.metadata()?;
    if !metadata.is_dir() || is_reparse_point(&metadata) {
        return Err(denied("无法浏览链接目录。"));
    }
    Ok(Dir::from_std_file(file.into_std()))
}

fn check_regular_file(metadata: &Metadata) -> io::Result<()> {
    if !metadata.is_file() || metadata.nlink() > 1 {
        return Err(denied("无法预览链接或特殊文件。"));
    }
    #[cfg(windows)]
    if is_reparse_point(metadata) {
        return Err(denied("无法预览链接或特殊文件。"));
    }
    Ok(())
}

#[cfg(windows)]
fn is_reparse_point(metadata: &Metadata) -> bool {
    use cap_std::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

fn check_name(name: &str) -> io::Result<()> {
    if browsable_name(name) {
        Ok(())
    } else {
        Err(denied("此路径不在可浏览的项目范围内。"))
    }
}

fn browsable_name(name: &str) -> bool {
    !name.is_empty()
        && !matches!(name, "." | "..")
        && !name.contains(['/', '\0'])
        && !(cfg!(windows) && (name.contains(['\\', ':']) || name.ends_with(['.', ' '])))
        && !protected_name(name)
}

fn protected_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    matches!(
        name.as_str(),
        ".git"
            | ".yoke"
            | ".codex"
            | ".ssh"
            | ".aws"
            | ".gnupg"
            | ".netrc"
            | "_netrc"
            | ".git-credentials"
            | ".env"
    ) || name.strip_prefix(".env.").is_some_and(|suffix| {
        !matches!(
            suffix.rsplit('.').next(),
            Some("example" | "sample" | "template")
        )
    })
}

fn denied(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn lists_one_level_and_hides_protected_paths() {
        let workspace = tempfile::tempdir().unwrap();
        let path = workspace.path().canonicalize().unwrap();
        fs::create_dir_all(path.join("src/nested")).unwrap();
        fs::create_dir(path.join(".git")).unwrap();
        fs::write(path.join(".env.local"), "fixture").unwrap();
        fs::write(path.join(".env.example"), "EXAMPLE=").unwrap();
        fs::write(path.join("README.md"), "Hello").unwrap();
        fs::write(path.join("src/main.rs"), "fn main() {}\n").unwrap();
        let root = open_root(&path).unwrap();

        let listing = list(&root, "").unwrap();
        let paths: Vec<_> = listing
            .entries
            .iter()
            .map(|entry| (entry.path.as_str(), entry.kind.as_str()))
            .collect();
        assert_eq!(
            paths,
            [
                ("src", "directory"),
                (".env.example", "file"),
                ("README.md", "file")
            ]
        );
        assert!(!listing.truncated);
        let children = list(&root, "src").unwrap().entries;
        assert_eq!(children[0].path, "src/nested");
        assert_eq!(children[1].path, "src/main.rs");
        assert!(list(&root, ".Git").is_err());
        assert!(preview(&root, ".env.local").is_err());
        assert!(open_root(&path.join(".git")).is_err());
    }

    #[test]
    fn distinguishes_preview_states_and_rejects_escape_paths() {
        let workspace = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let path = workspace.path().canonicalize().unwrap();
        fs::write(path.join("文字.rs"), "\u{feff}fn main() {}\n").unwrap();
        fs::write(path.join("bytes"), [0x00, 0x01, 0xff]).unwrap();
        fs::File::create(path.join("large"))
            .unwrap()
            .set_len(MAX_PREVIEW_BYTES + 1)
            .unwrap();
        fs::write(outside.path().join("private"), "fixture").unwrap();
        fs::hard_link(outside.path().join("private"), path.join("hard-link")).unwrap();
        let root = open_root(&path).unwrap();

        assert_eq!(
            preview(&root, "文字.rs").unwrap().text.as_deref(),
            Some("fn main() {}\n")
        );
        assert_eq!(preview(&root, "bytes").unwrap().kind, "binary");
        assert_eq!(preview(&root, "large").unwrap().kind, "too-large");
        assert!(preview(&root, "hard-link").is_err());
        for invalid in [
            "",
            "/文字.rs",
            "../private",
            "dir/../文字.rs",
            "dir//文字.rs",
        ] {
            assert!(preview(&root, invalid).is_err(), "{invalid}");
        }
        #[cfg(windows)]
        for invalid in [r"dir\文字.rs", "文字.rs:stream", "文字.rs."] {
            assert!(preview(&root, invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn reports_truncation_and_keeps_directories_first() {
        let workspace = tempfile::tempdir().unwrap();
        let path = workspace.path().canonicalize().unwrap();
        for n in 0..=MAX_ENTRIES {
            fs::File::create(path.join(format!("file-{n:04}"))).unwrap();
        }
        fs::create_dir(path.join("z-last-folder")).unwrap();

        let root = open_root(&path).unwrap();
        let listing = list(&root, "").unwrap();
        assert!(listing.truncated);
        assert_eq!(listing.entries.len(), MAX_ENTRIES);
        assert_eq!(listing.entries[0].path, "z-last-folder");
        assert_eq!(listing.entries[1].path, "file-0000");
    }

    #[cfg(unix)]
    #[test]
    fn refuses_directory_and_file_symlinks() {
        use std::os::unix::fs::symlink;

        let workspace = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let path = workspace.path().canonicalize().unwrap();
        fs::write(outside.path().join("private"), "fixture").unwrap();
        symlink(outside.path(), path.join("folder-link")).unwrap();
        symlink(outside.path().join("private"), path.join("file-link")).unwrap();
        let root = open_root(&path).unwrap();

        assert!(list(&root, "").unwrap().entries.is_empty());
        assert!(list(&root, "folder-link").is_err());
        assert!(preview(&root, "folder-link/private").is_err());
        assert!(preview(&root, "file-link").is_err());
    }
}
