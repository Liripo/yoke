use std::{
    ffi::{OsStr, OsString},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::SystemTime,
};

use cap_fs_ext::{DirExt, FollowSymlinks, MetadataExt, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, Metadata, OpenOptions},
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

pub(super) struct ApprovedWrite {
    path: PathBuf,
    directory: Dir,
    target: WriteTarget,
}

#[derive(PartialEq, Eq)]
enum WriteTarget {
    Create,
    Replace(FileRevision),
}

impl WriteTarget {
    fn observe(directory: &Dir, name: &OsStr) -> io::Result<Self> {
        match writable_metadata(directory, name)? {
            Some(metadata) => Ok(Self::Replace(FileRevision::from_metadata(&metadata)?)),
            None => Ok(Self::Create),
        }
    }
}

#[derive(PartialEq, Eq)]
struct FileRevision {
    identity: (u64, u64),
    size: u64,
    modified: SystemTime,
    #[cfg(unix)]
    changed: (i64, i64),
}

impl FileRevision {
    fn from_metadata(metadata: &Metadata) -> io::Result<Self> {
        Ok(Self {
            identity: (metadata.dev(), metadata.ino()),
            size: metadata.len(),
            modified: metadata.modified()?.into_std(),
            #[cfg(unix)]
            changed: (
                cap_std::fs::MetadataExt::ctime(metadata),
                cap_std::fs::MetadataExt::ctime_nsec(metadata),
            ),
        })
    }
}

impl ApprovedWrite {
    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    pub(super) fn existing_bytes(&self) -> Option<u64> {
        match &self.target {
            WriteTarget::Create => None,
            WriteTarget::Replace(file) => Some(file.size),
        }
    }

    pub(super) fn write(self, bytes: &[u8]) -> io::Result<String> {
        let parent = self.path.parent().expect("approved file has a parent");
        let current = open_external_directory(parent)?.dir_metadata()?;
        let original = self.directory.dir_metadata()?;
        if (original.dev(), original.ino()) != (current.dev(), current.ino()) {
            return Err(denied(
                "The approved directory changed. Request approval again.",
            ));
        }
        let name = self.path.file_name().expect("approved file has a name");
        write_at(&self.directory, name, bytes, Some(&self.target))?;
        Ok(format!("Wrote {}", self.path.display()))
    }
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

    pub(super) fn skill_scope(root: PathBuf, relative: &Path) -> io::Result<(Self, PathBuf)> {
        for part in relative.components() {
            let Component::Normal(name) = part else {
                return Err(denied("Path is outside the skill directory."));
            };
            check_external_name(name)?;
        }
        let path = root.join(relative);
        let directory = open_resolved_directory(&root, |name| {
            if valid_name(name) {
                Ok(())
            } else {
                Err(denied("Invalid skill directory name."))
            }
        })?;
        Ok((
            Self {
                root,
                directory: Some(directory),
                scope: Permissions::ReadOnly,
            },
            path,
        ))
    }

    fn full(&self) -> bool {
        self.scope == Permissions::FullAccess
    }

    pub(super) fn path(&self, path: &str) -> PathBuf {
        self.root.join(crate::config::expand_home(Path::new(path)))
    }

    pub(super) fn root(&self) -> &Path {
        &self.root
    }

    pub(super) fn scope(&self) -> Permissions {
        self.scope
    }

    pub(super) fn prepare_approved_write(&self, path: &Path) -> io::Result<Option<ApprovedWrite>> {
        if self.scope == Permissions::WorkspaceWrite && self.relative(path, true).is_ok() {
            return Ok(None);
        }
        for component in path.components() {
            if let Component::Normal(name) = component {
                check_external_name(name)?;
            }
        }
        let Some(name) = path.file_name() else {
            return Ok(None);
        };
        let parent = path
            .parent()
            .ok_or_else(|| denied("Expected a parent directory."))?;
        let parent = parent.canonicalize()?;
        for component in parent.components() {
            if let Component::Normal(name) = component {
                check_external_name(name)?;
            }
        }
        if self.scope == Permissions::WorkspaceWrite && parent.starts_with(&self.root) {
            return Ok(None);
        }
        let directory = open_external_directory(&parent)?;
        let target = WriteTarget::observe(&directory, name)?;
        Ok(Some(ApprovedWrite {
            path: parent.join(name),
            directory,
            target,
        }))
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

fn check_external_name(name: &OsStr) -> io::Result<()> {
    if !valid_name(name) || is_metadata(name) {
        return Err(denied("Path is protected by workspace permissions."));
    }
    Ok(())
}

fn open_external_directory(path: &Path) -> io::Result<Dir> {
    open_resolved_directory(path, check_external_name)
}

fn open_resolved_directory(
    path: &Path,
    check_name: impl Fn(&OsStr) -> io::Result<()>,
) -> io::Result<Dir> {
    let anchor: PathBuf = path
        .components()
        .take_while(|part| matches!(part, Component::Prefix(_) | Component::RootDir))
        .collect();
    let mut directory = Dir::open_ambient_dir(&anchor, ambient_authority())?;
    for part in path
        .strip_prefix(&anchor)
        .expect("absolute directory has an anchor")
        .components()
    {
        let Component::Normal(name) = part else {
            return Err(denied("Expected a resolved directory."));
        };
        check_name(name)?;
        directory = directory.open_dir_nofollow(name)?;
    }
    Ok(directory)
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

pub(super) const PROTECTED_METADATA_NAMES: &[&str] =
    &[".git", ".agents", ".codex", ".aws", ".yoke"];

fn is_metadata(name: &OsStr) -> bool {
    PROTECTED_METADATA_NAMES
        .iter()
        .any(|protected| name.eq_ignore_ascii_case(OsStr::new(protected)))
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
        write_at(&parent, name, bytes, None)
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

fn writable_metadata(parent: &Dir, name: &OsStr) -> io::Result<Option<Metadata>> {
    match parent.symlink_metadata(name) {
        Ok(metadata) => {
            regular(&metadata)?;
            if metadata.permissions().readonly() {
                return Err(denied("File is read-only."));
            }
            Ok(Some(metadata))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn write_at(
    parent: &Dir,
    name: &OsStr,
    bytes: &[u8],
    approved: Option<&WriteTarget>,
) -> io::Result<()> {
    let existing = writable_metadata(parent, name)?;
    let create_only = matches!(approved, Some(WriteTarget::Create));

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
        if let Some(metadata) = existing {
            file.set_permissions(metadata.permissions())?;
        }
        drop(file);
        if let Some(approved) = approved
            && &WriteTarget::observe(parent, name)? != approved
        {
            return Err(denied(
                "The target changed during approval. Request approval for the current file.",
            ));
        }
        if create_only {
            parent.hard_link(&temp_name, parent, name)
        } else {
            parent.rename(&temp_name, parent, name)
        }
    })();
    if create_only || result.is_err() {
        let _ = parent.remove_file(&temp_name);
    }
    result
}
