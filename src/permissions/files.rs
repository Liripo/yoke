use std::{
    ffi::{OsStr, OsString},
    fs,
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use cap_fs_ext::{DirExt, FollowSymlinks, MetadataExt, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use rig_tools::{
    MAX_FILE_BYTES, MAX_FILES,
    process::{Launcher, Process, Spawn},
    workspace::{Contents, Listed, Listing, Local, Stat, Workspace},
};

use super::Permissions;

#[derive(Debug)]
pub(super) struct WorkspaceFiles {
    root: PathBuf,
    directory: Option<Dir>,
    scope: Permissions,
}

impl WorkspaceFiles {
    pub(super) fn new(root: PathBuf, scope: Permissions) -> io::Result<Self> {
        let directory = (scope != Permissions::FullAccess)
            .then(|| Dir::open_ambient_dir(&root, ambient_authority()))
            .transpose()?;
        Ok(Self {
            root,
            directory,
            scope,
        })
    }

    fn full(&self) -> bool {
        self.scope == Permissions::FullAccess
    }

    pub(super) fn path(&self, path: &str) -> PathBuf {
        self.root.join(crate::config::expand_home(Path::new(path)))
    }

    fn relative<'a>(&self, path: &'a Path, write: bool) -> io::Result<&'a Path> {
        let relative = path
            .strip_prefix(&self.root)
            .map_err(|_| denied("Path is outside the workspace."))?;
        for component in relative.components() {
            match component {
                Component::Normal(name) if valid_name(name) => {
                    if name.eq_ignore_ascii_case(".yoke") || (write && is_metadata(name)) {
                        return Err(denied("Path is protected by workspace permissions."));
                    }
                }
                Component::CurDir => {}
                _ => return Err(denied("Path is outside the workspace.")),
            }
        }
        Ok(relative)
    }

    fn directory(&self, path: &Path, create: bool) -> io::Result<Dir> {
        let relative = self.relative(path, create)?;
        let mut directory = self
            .directory
            .as_ref()
            .expect("scoped workspace has a directory handle")
            .try_clone()?;
        for component in relative.components() {
            if let Component::Normal(name) = component {
                directory = match directory.open_dir_nofollow(name) {
                    Err(error) if create && error.kind() == io::ErrorKind::NotFound => {
                        match directory.create_dir(name) {
                            Ok(()) => {}
                            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                            Err(error) => return Err(error),
                        }
                        directory.open_dir_nofollow(name)?
                    }
                    result => result?,
                };
            }
        }
        Ok(directory)
    }

    fn parent<'a>(&self, path: &'a Path, create: bool) -> io::Result<(Dir, &'a OsStr)> {
        let relative = self.relative(path, create)?;
        let name = relative
            .file_name()
            .ok_or_else(|| denied("Expected a file in the workspace."))?;
        let base = path
            .parent()
            .ok_or_else(|| denied("Expected a parent directory."))?;
        Ok((self.directory(base, create)?, name))
    }

    pub(super) fn list(&self, path: &Path) -> io::Result<String> {
        let folder = if self.full() {
            Dir::open_ambient_dir(path, ambient_authority())?
        } else {
            self.directory(path, false)?
        };
        let mut entries = Vec::new();
        for entry in folder.entries()? {
            let entry = entry?;
            let name = entry.file_name();
            if !self.full() && (name.eq_ignore_ascii_case(".yoke") || !valid_name(&name)) {
                continue;
            }
            let suffix = if entry.file_type()?.is_dir() { "/" } else { "" };
            entries.push(format!("{}{suffix}", name.to_string_lossy()));
            if entries.len() == MAX_FILES {
                break;
            }
        }
        entries.sort_unstable();
        Ok(entries.join("\n"))
    }

    pub(super) fn text(&self, path: &Path) -> io::Result<String> {
        let contents = self.read(path, MAX_FILE_BYTES + 1)?;
        if contents.size > MAX_FILE_BYTES || contents.bytes.len() as u64 > MAX_FILE_BYTES {
            return Err(io::Error::other("File exceeds the supported size."));
        }
        String::from_utf8(contents.bytes).map_err(io::Error::other)
    }

    pub(super) fn check_write_path(&self, path: &Path) -> io::Result<()> {
        if !self.full() {
            self.relative(path, true)?;
        }
        match self.stat(path)? {
            Stat::File {
                read_only: false, ..
            }
            | Stat::Missing => Ok(()),
            _ => Err(denied(
                "Expected a writable regular file or a missing path.",
            )),
        }
    }
}

fn denied(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, message)
}

fn valid_name(name: &OsStr) -> bool {
    #[cfg(windows)]
    {
        let name = name.to_string_lossy();
        !name.contains(':') && !name.ends_with(['.', ' '])
    }
    #[cfg(not(windows))]
    {
        let _ = name;
        true
    }
}

pub(super) fn is_metadata(name: &OsStr) -> bool {
    [".git", ".agents", ".codex", ".yoke"]
        .iter()
        .any(|protected| name.eq_ignore_ascii_case(OsStr::new(protected)))
}

pub(super) fn hard_linked(path: &Path, metadata: &fs::Metadata) -> io::Result<bool> {
    #[cfg(unix)]
    {
        let _ = path;
        Ok(metadata.nlink() > 1)
    }
    #[cfg(windows)]
    {
        let _ = metadata;
        let file = fs::File::open(path)?;
        Ok(cap_std::fs::Metadata::from_file(&file)?.nlink() > 1)
    }
}

fn regular(metadata: &cap_std::fs::Metadata) -> io::Result<()> {
    if !metadata.is_file() {
        return Err(denied(
            "Expected a regular file. Links and special files are blocked.",
        ));
    }
    if metadata.nlink() > 1 {
        return Err(denied("Refusing access to a hard-linked file."));
    }
    Ok(())
}

impl Workspace for WorkspaceFiles {
    fn stat(&self, path: &Path) -> io::Result<Stat> {
        if self.full() {
            return Local.stat(path);
        }
        let result = if path == self.root || path == self.root.join(".") {
            self.directory(path, false)?.dir_metadata()
        } else {
            self.parent(path, false)
                .and_then(|(parent, name)| parent.symlink_metadata(name))
        };
        match result {
            Ok(meta) if meta.is_dir() => Ok(Stat::Dir),
            Ok(meta) if meta.is_file() => {
                regular(&meta)?;
                Ok(Stat::File {
                    size: meta.len(),
                    read_only: meta.permissions().readonly(),
                    modified: meta.modified().ok().map(|time| time.into_std()),
                })
            }
            Ok(_) => Ok(Stat::Other),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Stat::Missing),
            Err(error) => Err(error),
        }
    }

    fn read(&self, path: &Path, limit: u64) -> io::Result<Contents> {
        if self.full() {
            return Local.read(path, limit);
        }
        let (parent, name) = self.parent(path, false)?;
        regular(&parent.symlink_metadata(name)?)?;
        let mut options = OpenOptions::new();
        options.read(true).follow(FollowSymlinks::No);
        #[cfg(unix)]
        {
            use cap_std::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NONBLOCK);
        }
        let file = parent.open_with(name, &options)?;
        let metadata = file.metadata()?;
        regular(&metadata)?;
        let mut bytes = Vec::new();
        file.take(limit).read_to_end(&mut bytes)?;
        Ok(Contents {
            bytes,
            size: metadata.len(),
        })
    }

    fn write(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        if self.full() {
            return Local.write(path, bytes);
        }
        if self.scope != Permissions::WorkspaceWrite {
            return Err(denied("This session is read-only."));
        }
        let (parent, name) = self.parent(path, true)?;
        let permissions = match parent.symlink_metadata(name) {
            Ok(metadata) => {
                regular(&metadata)?;
                if metadata.permissions().readonly() {
                    return Err(denied("File is read-only."));
                }
                Some(metadata.permissions())
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };

        static NEXT: AtomicU64 = AtomicU64::new(0);
        let temp_name = format!(
            ".yoke-write-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use cap_std::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = parent.open_with(&temp_name, &options)?;
        let result = (|| {
            file.write_all(bytes)?;
            if let Some(permissions) = permissions {
                file.set_permissions(permissions)?;
            }
            drop(file);
            parent.rename(&temp_name, &parent, name)
        })();
        if result.is_err() {
            let _ = parent.remove_file(&temp_name);
        }
        result
    }

    fn remove(&self, _path: &Path) -> io::Result<()> {
        Err(denied("This tool cannot remove files."))
    }

    fn rename(&self, _from: &Path, _to: &Path) -> io::Result<()> {
        Err(denied("This tool cannot move files."))
    }

    fn canonical(&self, path: &Path) -> PathBuf {
        // Keep the supplied path until the capability-backed operation opens it.
        path.to_owned()
    }

    fn files(&self, root: &Path, glob: Option<&str>, listing: Listing) -> io::Result<Listed> {
        if self.full() {
            return Local.files(root, glob, listing);
        }
        let glob = glob
            .map(globset::Glob::new)
            .transpose()
            .map_err(io::Error::other)?
            .map(|glob| glob.compile_matcher());
        if matches!(self.stat(root)?, Stat::File { .. }) {
            return Ok(Listed {
                files: vec![root.to_owned()],
                failed: Vec::new(),
            });
        }

        let mut listed = Listed::default();
        let mut directories = vec![(root.to_owned(), self.directory(root, false)?)];
        while let Some((path, folder)) = directories.pop() {
            for entry in folder.entries()? {
                let entry = entry?;
                let name = entry.file_name();
                if name.eq_ignore_ascii_case(".yoke") || !valid_name(&name) {
                    continue;
                }
                let entry_type = entry.file_type()?;
                let path = path.join(&name);
                let below = path.strip_prefix(root).expect("joined to the search root");
                if !listing.keeps(below, entry_type.is_dir()) {
                    continue;
                }
                if entry_type.is_dir() {
                    directories.push((path, folder.open_dir_nofollow(&name)?));
                } else if entry_type.is_file()
                    && glob.as_ref().is_none_or(|glob| glob.is_match(below))
                {
                    listed.files.push(path);
                    if listed.files.len() == MAX_FILES {
                        return Ok(listed);
                    }
                }
            }
        }
        Ok(listed)
    }

    fn spawn(
        &self,
        _: &Launcher,
        _: Option<&Path>,
        _: &OsStr,
        _: &[OsString],
        _: Spawn,
    ) -> io::Result<Process> {
        Err(denied(
            "Shell commands require the separately configured launcher.",
        ))
    }
}
