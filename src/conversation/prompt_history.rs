use std::{
    fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};

const LIMIT: usize = 100;

fn history_path() -> Result<PathBuf> {
    Ok(crate::config::config_path()
        .context("找不到 Yoke 配置目录。")?
        .with_file_name("prompt-history.json"))
}

pub(super) fn load() -> Result<Vec<String>> {
    read(&history_path()?)
}

fn read(path: &Path) -> Result<Vec<String>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => ensure!(metadata.is_file(), "输入历史必须为普通文件。"),
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    }
    let file = fs::File::open(path)?;
    let mut prompts: Vec<String> =
        serde_json::from_reader(file).map_err(|_| anyhow::anyhow!("输入历史格式无效。"))?;
    prompts.drain(..prompts.len().saturating_sub(LIMIT));
    Ok(prompts)
}

pub(super) fn remember(prompt: String) -> Result<Vec<String>> {
    let path = history_path()?;
    let parent = path.parent().context("找不到 Yoke 配置目录。")?;
    let mut directory = fs::DirBuilder::new();
    directory.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        directory.mode(0o700);
    }
    directory.create(parent)?;

    let lock_path = path.with_extension("lock");
    ensure!(!lock_path.is_symlink(), "输入历史锁必须为普通文件。");
    let mut options = fs::OpenOptions::new();
    options.create(true).read(true).write(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let lock = options.open(lock_path)?;
    ensure!(lock.metadata()?.is_file(), "输入历史锁必须为普通文件。");
    lock.lock()?;

    let mut prompts = read(&path)?;
    if prompt.trim().is_empty() || prompts.last() == Some(&prompt) {
        return Ok(prompts);
    }
    prompts.push(prompt);
    prompts.drain(..prompts.len().saturating_sub(LIMIT));

    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer(&mut temporary, &prompts)?;
    temporary.write_all(b"\n")?;
    temporary.as_file().sync_all()?;
    temporary.persist(path)?;
    Ok(prompts)
}
