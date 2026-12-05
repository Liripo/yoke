use std::{
    fs::{self, OpenOptions},
    io::Read,
    path::Path,
};

use anyhow::{Context, Result, bail, ensure};
use tokio_util::sync::CancellationToken;

use crate::agent::Attachment;

pub(super) async fn load(
    paths: Vec<String>,
    cancellation: &CancellationToken,
) -> Result<Option<Vec<Attachment>>> {
    if cancellation.is_cancelled() {
        return Ok(None);
    }
    if paths.is_empty() {
        return Ok(Some(Vec::new()));
    }

    let token = cancellation.clone();
    tokio::select! {
        biased;
        _ = cancellation.cancelled() => Ok(None),
        loaded = tokio::task::spawn_blocking(move || read_attachments(paths, &token)) => {
            loaded.context("无法读取附件")?
        }
    }
}

fn read_attachments(
    paths: Vec<String>,
    cancellation: &CancellationToken,
) -> Result<Option<Vec<Attachment>>> {
    let (max_images, image_mb) = (4, 8);
    let (max_documents, document_mb) = (4, 16);
    ensure!(
        paths.len() <= max_images + max_documents,
        "每条消息最多可附加 {max_images} 张图片和 {max_documents} 份文件。"
    );

    let mut images = 0;
    let mut documents = 0;
    let mut attachments = Vec::with_capacity(paths.len());
    for path in &paths {
        if cancellation.is_cancelled() {
            return Ok(None);
        }
        let path = Path::new(path);
        ensure!(path.is_absolute(), "请通过文件选择窗口添加附件。");
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .context("无法读取附件文件名。")?;
        let mime = mime_type(path);
        let limit_mb = if mime.starts_with("image/") {
            images += 1;
            ensure!(
                images <= max_images,
                "每条消息最多可附加 {max_images} 张图片。"
            );
            image_mb
        } else {
            documents += 1;
            ensure!(
                documents <= max_documents,
                "每条消息最多可附加 {max_documents} 份文件。"
            );
            document_mb
        };
        let bytes = read_file(path, limit_mb).with_context(|| format!("无法读取附件 {name:?}"))?;
        if mime.starts_with("text/") && (bytes.contains(&0) || std::str::from_utf8(&bytes).is_err())
        {
            bail!("无法读取附件 {name:?} 的内容。请选择 UTF-8 文本、图片或 PDF。");
        }
        attachments.push(Attachment {
            bytes,
            mime_type: mime,
            name: name.to_owned(),
        });
    }
    Ok(Some(attachments))
}

pub(super) fn read_file(path: &Path, limit_mb: usize) -> Result<Vec<u8>> {
    let limit = (limit_mb * 1024 * 1024) as u64;
    ensure!(fs::metadata(path)?.is_file(), "请选择普通文件。");
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;

        // A selected file may be replaced with a FIFO before it is opened.
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    ensure!(metadata.is_file(), "请选择普通文件。");
    ensure!(metadata.len() <= limit, "文件大小超过 {limit_mb} MiB。");
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    ensure!(!bytes.is_empty(), "文件为空。");
    ensure!(bytes.len() as u64 <= limit, "文件大小超过 {limit_mb} MiB。");
    Ok(bytes)
}

fn mime_type(path: &Path) -> &'static str {
    let extension = path.extension().and_then(|extension| extension.to_str());
    match extension.unwrap_or_default().to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "pdf" => "application/pdf",
        "md" | "markdown" => "text/markdown",
        "csv" => "text/csv",
        _ => "text/plain",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_source_files_as_text_and_rejects_binary_content() {
        let path =
            std::env::temp_dir().join(format!("yoke-attachment-test-{}.rs", std::process::id()));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        let contents = "fn main() { println!(\"你好\"); }";
        std::io::Write::write_all(&mut file, contents.as_bytes()).unwrap();
        drop(file);

        let paths = vec![path.to_str().unwrap().to_owned()];
        let cancellation = CancellationToken::new();
        let source = read_attachments(paths.clone(), &cancellation);
        fs::write(&path, [0, 0xff]).unwrap();
        let binary = read_attachments(paths, &cancellation);
        fs::remove_file(path).unwrap();

        let attachments = source.unwrap().unwrap();
        assert_eq!(attachments[0].mime_type, "text/plain");
        assert_eq!(attachments[0].bytes, contents.as_bytes());
        assert!(binary.is_err());
    }
}
