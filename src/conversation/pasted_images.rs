//! Pasted images are owned by all live conversations, including drafts across chat switches.
//! The last conversation releases the private temporary directory; source files are never owned.

use std::{
    collections::HashSet,
    fs::{self, OpenOptions},
    io::{self, Cursor, Write},
    path::PathBuf,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
};

use anyhow::{Context, Result, ensure};
use image::{ExtendedColorType, ImageEncoder, ImageFormat, ImageReader, Limits};
use tempfile::TempDir;

use super::{AttachmentFile, attachments};

const MAX_RAW_BYTES: usize = 128 * 1024 * 1024;
const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;
const MAX_PIXELS: u64 = 32 * 1024 * 1024;
const IMAGE_NAME: &str = "粘贴图片.png";

#[derive(Default)]
struct State {
    directory: Option<TempDir>,
    files: HashSet<PathBuf>,
}

#[derive(Default)]
pub(super) struct PastedImages {
    state: Mutex<State>,
    clipboard_reading: AtomicBool,
}

struct ClipboardReadGuard<'a>(&'a AtomicBool);

impl Drop for ClipboardReadGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

pub(super) fn shared() -> Arc<PastedImages> {
    static STORE: Mutex<Weak<PastedImages>> = Mutex::new(Weak::new());
    let mut weak = STORE.lock().unwrap_or_else(|error| error.into_inner());
    if let Some(images) = weak.upgrade() {
        return images;
    }
    let images = Arc::new(PastedImages::default());
    *weak = Arc::downgrade(&images);
    images
}

impl PastedImages {
    pub(super) fn read_clipboard(&self) -> Result<Option<AttachmentFile>> {
        // A remote terminal's host clipboard is unrelated to what its user pasted.
        if std::env::var_os("SSH_CONNECTION").is_some_and(|value| !value.is_empty()) {
            return Ok(None);
        }
        ensure!(
            self.clipboard_reading
                .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
                .is_ok(),
            "上一次剪贴板读取尚未结束，请稍后重试。"
        );
        let _reading = ClipboardReadGuard(&self.clipboard_reading);
        let mut clipboard = match arboard::Clipboard::new() {
            Ok(clipboard) => clipboard,
            Err(arboard::Error::ClipboardNotSupported) => return Ok(None),
            Err(error) => return Err(error).context("无法打开系统剪贴板"),
        };
        let image = match clipboard.get_image() {
            Ok(image) => image,
            Err(arboard::Error::ContentNotAvailable | arboard::Error::ClipboardNotSupported) => {
                return Ok(None);
            }
            Err(error) => return Err(error).context("无法读取系统图片剪贴板"),
        };
        self.import_rgba(image.width, image.height, image.bytes.as_ref())
            .map(Some)
    }

    pub(super) fn import_encoded(&self, bytes: Vec<u8>) -> Result<AttachmentFile> {
        ensure!(!bytes.is_empty(), "图片为空。");
        ensure!(bytes.len() <= MAX_RAW_BYTES, "原始图片超过 128 MiB。");
        let format = image::guess_format(&bytes).context("剪贴板内容不是可识别的图片。")?;
        ensure!(
            matches!(
                format,
                ImageFormat::Png
                    | ImageFormat::Jpeg
                    | ImageFormat::Gif
                    | ImageFormat::WebP
                    | ImageFormat::Bmp
            ),
            "只支持 PNG、JPEG、GIF、WebP 和 BMP 图片。"
        );
        let (width, height) = ImageReader::with_format(Cursor::new(&bytes), format)
            .into_dimensions()
            .context("无法读取图片尺寸。")?;
        check_dimensions(width as usize, height as usize)?;
        let mut reader = ImageReader::with_format(Cursor::new(&bytes), format);
        let mut limits = Limits::default();
        limits.max_image_width = Some(32768);
        limits.max_image_height = Some(32768);
        limits.max_alloc = Some(MAX_RAW_BYTES as u64);
        reader.limits(limits);
        let image = reader
            .decode()
            .context("无法解码粘贴的图片。")?
            .into_rgba8();
        self.import_rgba(width as usize, height as usize, image.as_raw())
    }

    fn import_rgba(&self, width: usize, height: usize, rgba: &[u8]) -> Result<AttachmentFile> {
        let pixels = check_dimensions(width, height)?;
        ensure!(rgba.len() as u64 == pixels * 4, "图片像素数据不完整。");
        let mut png = CappedPng(Vec::new());
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(rgba, width as u32, height as u32, ExtendedColorType::Rgba8)
            .context("无法编码图片；PNG 附件最多为 8 MiB。")?;
        self.save(&png.0)
    }

    fn save(&self, png: &[u8]) -> Result<AttachmentFile> {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        if state.directory.is_none() {
            state.directory = Some(
                tempfile::Builder::new()
                    .prefix("yoke-pasted-images-")
                    .tempdir()
                    .context("无法创建图片临时目录。")?,
            );
        }
        let image_dir = tempfile::Builder::new()
            .prefix("image-")
            .tempdir_in(state.directory.as_ref().expect("initialized").path())?;
        let path = image_dir.path().join(IMAGE_NAME);
        let encoded_path = path
            .to_str()
            .context("图片临时路径必须为有效的 UTF-8。")?
            .to_owned();
        let mut options = OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options.open(&path)?.write_all(png)?;
        let _ = image_dir.keep();
        state.files.insert(path);
        Ok(AttachmentFile {
            path: encoded_path,
            name: IMAGE_NAME.into(),
        })
    }

    pub(super) fn import_paths(&self, text: &str) -> Result<Vec<AttachmentFile>> {
        let Some(paths) = image_paths(text) else {
            return Ok(Vec::new());
        };
        ensure!(paths.len() <= 4, "每条消息最多可附加 4 张图片。");
        // Ordinary text, including a path that does not exist, remains an ordinary paste.
        if paths.iter().any(|path| !path.is_file()) {
            return Ok(Vec::new());
        }
        let mut imported: Vec<AttachmentFile> = Vec::new();
        for path in paths {
            let result = attachments::read_file(&path, MAX_RAW_BYTES / (1024 * 1024))
                .and_then(|bytes| self.import_encoded(bytes));
            match result {
                Ok(image) => imported.push(image),
                Err(error) => {
                    let _ = self.discard(imported.into_iter().map(|image| image.path).collect());
                    return Err(error);
                }
            }
        }
        Ok(imported)
    }

    pub(super) fn discard(&self, paths: Vec<String>) -> Result<()> {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        for path in paths.into_iter().map(PathBuf::from) {
            if !state.files.contains(&path) {
                continue;
            }
            match fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error).context("无法清理图片临时文件。"),
            }
            state.files.remove(&path);
            if let Some(parent) = path.parent() {
                let _ = fs::remove_dir(parent);
            }
        }
        Ok(())
    }
}

fn check_dimensions(width: usize, height: usize) -> Result<u64> {
    let pixels = (width as u64)
        .checked_mul(height as u64)
        .context("图片尺寸过大。")?;
    ensure!(
        width > 0 && height > 0 && width <= 32768 && height <= 32768 && pixels <= MAX_PIXELS,
        "图片尺寸过大，最多支持 32 Mi 像素。"
    );
    Ok(pixels)
}

struct CappedPng(Vec<u8>);
impl Write for CappedPng {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > MAX_IMAGE_BYTES.saturating_sub(self.0.len()) {
            return Err(io::Error::other("PNG 图片超过 8 MiB"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn image_path(text: &str) -> Option<PathBuf> {
    let path = if text.starts_with("file:") {
        url::Url::parse(text).ok()?.to_file_path().ok()?
    } else {
        PathBuf::from(text)
    };
    if !path.is_absolute() {
        return None;
    }
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    matches!(
        extension.as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp"
    )
    .then_some(path)
}

fn image_paths(text: &str) -> Option<Vec<PathBuf>> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    // An unquoted absolute path can itself contain spaces.
    if let Some(path) = image_path(text).filter(|path| path.is_file()) {
        return Some(vec![path]);
    }
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match quote {
            Some(q) if ch == q => {
                if q == '\'' && chars.peek() == Some(&'\'') {
                    chars.next();
                    word.push('\'');
                } else {
                    quote = None;
                }
            }
            Some(_) => word.push(ch),
            None if ch == '\'' || ch == '"' => quote = Some(ch),
            None if ch.is_whitespace() => {
                if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
            }
            None if cfg!(unix) && ch == '\\' => word.push(chars.next()?),
            None => word.push(ch),
        }
    }
    if quote.is_some() {
        return None;
    }
    if !word.is_empty() {
        words.push(word);
    }
    if words.is_empty() {
        return None;
    }
    words.iter().map(|word| image_path(word)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(store: &PastedImages) -> AttachmentFile {
        store
            .import_rgba(2, 1, &[255, 0, 0, 255, 0, 0, 255, 80])
            .unwrap()
    }

    #[test]
    fn png_preserves_pixels_alpha_and_lives_until_last_owner() {
        let store = Arc::new(PastedImages::default());
        let file = image(&store);
        let path = PathBuf::from(&file.path);
        let directory = path.parent().unwrap().parent().unwrap().to_owned();
        let decoded = image::open(&path).unwrap().into_rgba8();
        assert_eq!(decoded.as_raw(), &[255, 0, 0, 255, 0, 0, 255, 80]);
        let draft_owner = store.clone();
        drop(store);
        assert!(path.is_file());
        drop(draft_owner);
        assert!(!directory.exists());
    }

    #[test]
    fn shared_conversations_keep_one_staging_owner() {
        assert!(Arc::ptr_eq(&shared(), &shared()));
    }

    #[test]
    fn imports_pasted_paths_without_owning_or_deleting_the_original() {
        let source_dir = tempfile::tempdir().unwrap();
        let source = source_dir.path().join("原始 图片.png");
        let seed = PastedImages::default();
        let seed_file = image(&seed);
        fs::copy(&seed_file.path, &source).unwrap();
        let store = PastedImages::default();
        let pasted = store
            .import_paths(&format!("'{}'", source.display()))
            .unwrap();
        assert_eq!(pasted.len(), 1);
        let staged = PathBuf::from(&pasted[0].path);
        store
            .discard(vec![
                source.to_str().unwrap().into(),
                pasted[0].path.clone(),
            ])
            .unwrap();
        assert!(source.is_file());
        assert!(!staged.exists());
        let url = url::Url::from_file_path(&source).unwrap().to_string();
        assert_eq!(store.import_paths(&url).unwrap().len(), 1);
        assert!(
            store
                .import_paths(&format!("说明 {}", source.display()))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn rejects_malformed_and_oversized_pixels_before_encoding() {
        let store = PastedImages::default();
        assert!(store.import_rgba(2, 1, &[0; 4]).is_err());
        assert!(store.import_rgba(0, 1, &[]).is_err());
        assert!(store.import_rgba(32768, 32768, &[]).is_err());
        assert!(store.import_encoded(b"not an image".to_vec()).is_err());
        assert!(store.import_paths("a relative.png").unwrap().is_empty());
    }
}
