//! Bounded file reads and atomic editor saves, extracted from Tauri's fs service.
use super::*;
use std::{borrow::Cow, io::Read};

pub const MAX_TEXT_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_LINE_BYTES: usize = 16 * 1024;
const MAX_PREVIEW_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct TextDocument {
    pub text: String,
    pub encoding: TextEncoding,
    pub read_only: bool,
    pub ending: LineEnding,
    pub mixed: bool,
    /// Original bytes are retained to detect an external edit before saving.
    pub disk: Vec<u8>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextEncoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    GuessedGbk,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineEnding {
    Lf,
    CrLf,
    Cr,
}
impl LineEnding {
    pub fn separator(self) -> &'static str {
        match self {
            Self::Lf => "\n",
            Self::CrLf => "\r\n",
            Self::Cr => "\r",
        }
    }
}

fn endings(raw: &str) -> impl Iterator<Item = LineEnding> + '_ {
    let mut bytes = raw.bytes().peekable();
    std::iter::from_fn(move || loop {
        match bytes.next()? {
            b'\r' if bytes.next_if_eq(&b'\n').is_some() => return Some(LineEnding::CrLf),
            b'\r' => return Some(LineEnding::Cr),
            b'\n' => return Some(LineEnding::Lf),
            _ => {}
        }
    })
}

/// A BOM is authoritative. Never repair malformed input with replacement
/// characters, and never allow an inferred encoding to be written back.
pub(crate) fn decode_text(bytes: &[u8]) -> Result<(Cow<'_, str>, TextEncoding), &'static str> {
    use TextEncoding::*;
    const BINARY: &str = "Binary files cannot be edited.";
    const BAD_UTF16: &str = "Invalid UTF-16 text.";
    let (text, encoding) = if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        let little = bytes[0] == 0xff;
        let (pairs, remainder) = bytes[2..].as_chunks::<2>();
        if !remainder.is_empty() {
            return Err(BAD_UTF16);
        }
        let units = pairs.iter().map(|&bytes| {
            if little {
                u16::from_le_bytes(bytes)
            } else {
                u16::from_be_bytes(bytes)
            }
        });
        let text = char::decode_utf16(units)
            .collect::<Result<String, _>>()
            .map_err(|_| BAD_UTF16)?;
        (Cow::Owned(text), if little { Utf16Le } else { Utf16Be })
    } else if bytes.contains(&0) {
        return Err(BINARY);
    } else if let Some(body) = bytes.strip_prefix(b"\xef\xbb\xbf") {
        (
            Cow::Borrowed(std::str::from_utf8(body).map_err(|_| "Invalid UTF-8 text.")?),
            Utf8Bom,
        )
    } else if let Ok(text) = std::str::from_utf8(bytes) {
        (Cow::Borrowed(text), Utf8)
    } else {
        let text = encoding_rs::GBK
            .decode_without_bom_handling_and_without_replacement(bytes)
            .filter(|s| {
                s.chars().any(|ch| ('\u{3400}'..='\u{9fff}').contains(&ch))
                    && !s
                        .chars()
                        .any(|ch| ch.is_control() && !matches!(ch, '\r' | '\n' | '\t'))
            })
            .ok_or("This file is not UTF-8 text.")?;
        (text, GuessedGbk)
    };
    if text.contains('\0') {
        return Err(BINARY);
    }
    Ok((text, encoding))
}

#[derive(Debug)]
pub enum Document {
    Text(TextDocument),
    /// Immutable bytes for a paged PDF or reflowed Word preview.
    Preview {
        format: &'static str,
        bytes: Vec<u8>,
    },
    Image {
        bytes: Vec<u8>,
        format: &'static str,
        display_format: &'static str,
        width: u32,
        height: u32,
        original_size: usize,
    },
    Video {
        size: u64,
        modified: Option<std::time::SystemTime>,
        /// Remote videos are downloaded within the host preview limit and
        /// kept alive only while the native player needs their local bytes.
        source: Option<std::sync::Arc<TemporaryMedia>>,
    },
    Unsupported(String),
}

#[derive(Debug)]
pub struct TemporaryMedia {
    path: PathBuf,
}
impl TemporaryMedia {
    pub fn path(&self) -> &Path {
        &self.path
    }
}
impl Drop for TemporaryMedia {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Resolve an editor link against its workspace without touching disk.
pub fn resolve_path(path: &Path, cwd: &Path) -> PathBuf {
    if super::remote::is_remote(path) {
        return path.to_path_buf();
    }
    if super::remote::is_remote(cwd) {
        if let Some(remote) = crate::remote::parse_remote_path(&cwd.to_string_lossy()) {
            let path = path.to_string_lossy();
            let host = if path.starts_with('/') || path.as_bytes().get(1) == Some(&b':') {
                path.into_owned()
            } else {
                super::join_path(&remote.host_path, &path)
            };
            return PathBuf::from(crate::remote::remote_path(&remote.environment_id, &host));
        }
    }
    let path = expand_home(path);
    let path = if path.is_absolute() {
        path
    } else {
        cwd.join(path)
    };
    let mut clean = PathBuf::new();
    for component in path.components() {
        if component == std::path::Component::ParentDir {
            clean.pop();
        } else if component != std::path::Component::CurDir {
            clean.push(component);
        }
    }
    clean
}

pub fn read_document(path: &Path) -> Result<Document, String> {
    if super::remote::is_remote(path) {
        let bytes = read_remote_bytes(path)?;
        if is_video_path(path) {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Modified {
                mtime_ms: Option<u64>,
            }
            let stats: Vec<Modified> =
                super::remote::command("stat_files", serde_json::json!({"paths":[path]}))?;
            let modified = stats
                .first()
                .and_then(|info| info.mtime_ms)
                .and_then(|millis| {
                    UNIX_EPOCH.checked_add(std::time::Duration::from_millis(millis))
                });
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let extension = path
                .extension()
                .and_then(|value| value.to_str())
                .unwrap_or("video");
            let temporary = std::env::temp_dir().join(format!(
                "natsu-video-{}-{stamp}.{extension}",
                std::process::id()
            ));
            let mut options = std::fs::OpenOptions::new();
            options.create_new(true).write(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options
                .open(&temporary)
                .map_err(|error| error.to_string())?;
            let source = std::sync::Arc::new(TemporaryMedia { path: temporary });
            file.write_all(&bytes).map_err(|error| error.to_string())?;
            return Ok(Document::Video {
                size: bytes.len() as u64,
                modified,
                source: Some(source),
            });
        }
        return document_from_bytes(path, bytes, 1024 * 1024);
    }
    let path = expand_home(path);
    let file = std::fs::File::open(&path).map_err(|e| e.to_string())?;
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("Not a regular file".into());
    }
    if is_video_path(&path) {
        return Ok(Document::Video {
            size: meta.len(),
            modified: meta.modified().ok(),
            source: None,
        });
    }
    if meta.len() > MAX_PREVIEW_BYTES {
        return Ok(Document::Unsupported(
            "File is too large to preview (maximum 32 MB).".into(),
        ));
    }
    let mut bytes = Vec::new();
    file.take(MAX_PREVIEW_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_PREVIEW_BYTES {
        return Ok(Document::Unsupported(
            "File is too large to preview (maximum 32 MB).".into(),
        ));
    }
    document_from_bytes(&path, bytes, MAX_TEXT_BYTES)
}

fn read_remote_bytes(path: &Path) -> Result<Vec<u8>, String> {
    use base64::Engine;
    let encoded: String =
        super::remote::command("read_binary_file", serde_json::json!({"path":path}))?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|error| format!("Invalid remote file content: {error}"))?;
    if bytes.len() > 10 * 1024 * 1024 {
        return Err("File is too large to preview (maximum 10 MB).".into());
    }
    Ok(bytes)
}

fn document_from_bytes(
    path: &Path,
    bytes: Vec<u8>,
    max_text_bytes: usize,
) -> Result<Document, String> {
    if let Some(format) = ["pdf", "docx", "doc"].into_iter().find(|ext| {
        path.extension()
            .is_some_and(|value| value.eq_ignore_ascii_case(ext))
    }) {
        return Ok(Document::Preview { format, bytes });
    }
    let format = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some("jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("gif")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("webp")
    } else if bytes.starts_with(b"\x00\x00\x01\x00") {
        Some("ico")
    } else if bytes.get(4..8) == Some(b"ftyp")
        && matches!(bytes.get(8..12), Some(b"avif" | b"avis"))
    {
        Some("avif")
    } else if bytes.starts_with(b"BM") && bytes.len() >= 26 && bytes[6..10] == [0; 4] {
        Some("bmp")
    } else {
        None
    };
    if let Some(format) = format {
        let (width, height) = image::ImageReader::new(std::io::Cursor::new(&bytes))
            .with_guessed_format()
            .ok()
            .and_then(|r| r.into_dimensions().ok())
            .unwrap_or((0, 0));
        if (width == 0 || height == 0) && format != "avif" {
            return Ok(Document::Unsupported("Not a readable image.".into()));
        }
        return Ok(Document::Image {
            original_size: bytes.len(),
            bytes,
            format,
            display_format: format,
            width,
            height,
        });
    }
    if path
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "gif" | "webp" | "avif" | "bmp" | "ico"
            )
        })
    {
        return Ok(Document::Unsupported("Not a readable image.".into()));
    }
    if bytes.len() > max_text_bytes {
        return Ok(Document::Unsupported(format!(
            "File is too large to edit (maximum {} MB).",
            max_text_bytes / 1024 / 1024
        )));
    }
    let (raw, encoding) = match decode_text(&bytes) {
        Ok(result) => result,
        Err(reason) => return Ok(Document::Unsupported(reason.into())),
    };
    // Remote write_text_file accepts UTF-8 only.
    let read_only = encoding == TextEncoding::GuessedGbk
        || (super::remote::is_remote(path)
            && matches!(encoding, TextEncoding::Utf16Le | TextEncoding::Utf16Be));
    let text = raw.replace("\r\n", "\n").replace('\r', "\n");
    if text.lines().any(|line| line.len() > MAX_LINE_BYTES) {
        return Ok(Document::Unsupported(
            "This file contains lines too long to edit (maximum 16 KB per line).".into(),
        ));
    }
    let ending = endings(&raw).next().unwrap_or(LineEnding::Lf);
    let mixed = endings(&raw).any(|e| e != ending);
    Ok(Document::Text(TextDocument {
        text,
        encoding,
        read_only,
        ending,
        mixed,
        disk: bytes,
    }))
}

pub fn is_video_path(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "mp4"
                    | "m4v"
                    | "mov"
                    | "webm"
                    | "ogv"
                    | "avi"
                    | "mkv"
                    | "mpg"
                    | "mpeg"
                    | "3gp"
                    | "3g2"
            )
        })
}

impl TextDocument {
    fn restore_endings<'a>(&self, text: &'a str) -> Result<Cow<'a, str>, String> {
        if !self.mixed {
            return Ok(if self.ending == LineEnding::Lf {
                Cow::Borrowed(text)
            } else {
                Cow::Owned(text.replace('\n', self.ending.separator()))
            });
        }
        let (raw, _) = decode_text(&self.disk)?;
        let original: Vec<_> = endings(&raw).collect();
        let mut restored = vec![self.ending; text.bytes().filter(|b| *b == b'\n').count()];
        // Align unchanged lines across insertions/deletions. For replacements
        // retain the corresponding separator and use the first for new lines.
        let diff = similar::TextDiff::configure()
            .timeout(std::time::Duration::from_millis(100))
            .diff_lines(self.text.as_str(), text);
        for op in diff.ops() {
            for (old, new) in op.old_range().zip(op.new_range()) {
                if let (Some(end), Some(slot)) = (original.get(old), restored.get_mut(new)) {
                    *slot = *end;
                }
            }
        }
        let mut out = String::with_capacity(text.len());
        for (i, line) in text.split('\n').enumerate() {
            out.push_str(line);
            if let Some(end) = restored.get(i) {
                out.push_str(end.separator());
            }
        }
        Ok(Cow::Owned(out))
    }

    fn encode(&self, text: &str) -> Result<Vec<u8>, String> {
        use TextEncoding::*;
        if self.read_only || self.encoding == GuessedGbk {
            return Err("This document is read-only.".into());
        }
        let text = self.restore_endings(text)?;
        let mut out = Vec::with_capacity(text.len());
        match self.encoding {
            Utf8 | Utf8Bom => {
                if self.encoding == Utf8Bom {
                    out.extend_from_slice(b"\xef\xbb\xbf");
                }
                out.extend_from_slice(text.as_bytes());
            }
            Utf16Le | Utf16Be => {
                for unit in std::iter::once(0xfeff).chain(text.encode_utf16()) {
                    let bytes = if self.encoding == Utf16Le {
                        unit.to_le_bytes()
                    } else {
                        unit.to_be_bytes()
                    };
                    out.extend_from_slice(&bytes);
                }
            }
            GuessedGbk => unreachable!(),
        }
        Ok(out)
    }
}

/// Preserve permissions and symlinks, and refuse to overwrite a changed file.
pub fn save_document(path: &Path, document: &TextDocument, text: &str) -> Result<Vec<u8>, String> {
    if text.len() > MAX_TEXT_BYTES || text.split('\n').any(|line| line.len() > MAX_LINE_BYTES) {
        return Err("Text exceeds the editor size limit.".into());
    }
    let bytes = document.encode(text)?;
    let remote = super::remote::is_remote(path);
    if bytes.len() > if remote { 1024 * 1024 } else { MAX_TEXT_BYTES } {
        return Err("Text exceeds the editor size limit.".into());
    }
    if remote {
        if read_remote_bytes(path)? != document.disk {
            return Err("The file changed on disk. Reload it before saving your edits.".into());
        }
        let content = std::str::from_utf8(&bytes).map_err(|_| "File is not valid UTF-8.")?;
        super::remote::command::<()>(
            "write_text_file",
            serde_json::json!({"path":path,"content":content}),
        )?;
        return Ok(bytes);
    }
    let destination = std::fs::canonicalize(expand_home(path)).map_err(|e| e.to_string())?;
    if !matches_disk(&destination, &document.disk)? {
        return Err("The file changed on disk. Reload it before saving your edits.".into());
    }
    let parent = destination.parent().ok_or("File has no parent directory")?;
    let name = destination
        .file_name()
        .ok_or("Invalid file name")?
        .to_string_lossy();
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temporary = parent.join(format!(".{name}.natsu-{}-{stamp}.tmp", std::process::id()));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(|e| e.to_string())?;
    let result = (|| {
        file.write_all(&bytes).map_err(|e| e.to_string())?;
        file.sync_all().map_err(|e| e.to_string())?;
        let permissions = std::fs::metadata(&destination)
            .map_err(|e| e.to_string())?
            .permissions();
        std::fs::set_permissions(&temporary, permissions).map_err(|e| e.to_string())?;
        // Check again after writing, so an edit during the save is also caught.
        if !matches_disk(&destination, &document.disk)? {
            return Err("The file changed on disk. Reload it before saving your edits.".into());
        }
        drop(file);
        std::fs::rename(&temporary, &destination).map_err(|e| e.to_string())?;
        if let Ok(dir) = std::fs::File::open(parent) {
            let _ = dir.sync_all();
        }
        Ok(bytes)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

fn matches_disk(path: &Path, expected: &[u8]) -> Result<bool, String> {
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    if file.metadata().map_err(|e| e.to_string())?.len() != expected.len() as u64 {
        return Ok(false);
    }
    let mut bytes = Vec::with_capacity(expected.len());
    file.take(expected.len() as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    Ok(bytes == expected)
}

#[cfg(test)]
mod tests {
    #[test]
    fn document_preview_routes_before_text_and_preserves_read_limits() {
        for ext in ["PDF", "Docx", "dOc"] {
            let bytes = b"not even a valid document".to_vec();
            let path = PathBuf::from(format!("notes.{ext}"));
            assert!(matches!(document_from_bytes(&path,bytes.clone(),1),
                Ok(Document::Preview{format, bytes: data}) if format.eq_ignore_ascii_case(ext) && data == bytes));
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("huge.pdf");
        std::fs::File::create(&path)
            .unwrap()
            .set_len(MAX_PREVIEW_BYTES + 1)
            .unwrap();
        assert!(matches!(read_document(&path), Ok(Document::Unsupported(_))));
    }

    use super::*;
    #[test]
    fn remote_links_resolve_inside_the_host_and_text_keeps_host_limits() {
        let cwd = Path::new("remote://linux/home/code");
        assert_eq!(
            resolve_path(Path::new("../file.rs"), cwd),
            Path::new("remote://linux/home/file.rs")
        );
        assert_eq!(
            resolve_path(Path::new("/etc/file.rs"), cwd),
            Path::new("remote://linux/etc/file.rs")
        );
        assert_eq!(
            resolve_path(Path::new("remote://other/code/file.rs"), cwd),
            Path::new("remote://other/code/file.rs")
        );
        assert!(matches!(
            document_from_bytes(cwd, vec![b'a'; 1024 * 1024 + 1], 1024 * 1024).unwrap(),
            Document::Unsupported(_)
        ));
        let Document::Text(document) = document_from_bytes(
            Path::new("remote://linux/home/code/a.txt"),
            b"\xef\xbb\xbfa\r\n".to_vec(),
            1024 * 1024,
        )
        .unwrap() else {
            panic!("expected text")
        };
        assert_eq!(
            document.encode("changed\n").unwrap(),
            b"\xef\xbb\xbfchanged\r\n"
        );
    }
    #[test]
    fn atomic_saves_preserve_crlf_bom_permissions_and_reject_external_changes() {
        let root = std::env::temp_dir().join(format!("natsu-document-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("source.rs");
        std::fs::write(&path, b"\xef\xbb\xbffn main() {}\r\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let Document::Text(mut doc) = read_document(&path).unwrap() else {
            panic!()
        };
        assert_eq!(doc.text, "fn main() {}\n");
        doc.disk = save_document(&path, &doc, "// 🙂\n").unwrap();
        assert_eq!(
            std::fs::read(&path).unwrap(),
            "\u{feff}// 🙂\r\n".as_bytes()
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o755
            );
        }
        std::fs::write(&path, "external").unwrap();
        assert!(save_document(&path, &doc, "draft")
            .unwrap_err()
            .contains("changed on disk"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "external");
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn utf16_preserves_byte_order_bom_surrogates_and_mixed_endings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("my note.txt");
        for little in [true, false] {
            let encode = |s: &str| {
                std::iter::once(0xfeff)
                    .chain(s.encode_utf16())
                    .flat_map(|u| {
                        if little {
                            u.to_le_bytes()
                        } else {
                            u.to_be_bytes()
                        }
                    })
                    .collect::<Vec<_>>()
            };
            std::fs::write(&path, encode("甲\n二\r\n🙂\r最后")).unwrap();
            let Document::Text(mut doc) = read_document(&path).unwrap() else {
                panic!("text")
            };
            assert_eq!(doc.text, "甲\n二\n🙂\n最后");
            assert!(doc.mixed && !doc.read_only);
            let changed = "甲\n改\n🙂\n最后";
            doc.disk = save_document(&path, &doc, changed).unwrap();
            doc.text = changed.into();
            assert_eq!(doc.disk, encode("甲\n改\r\n🙂\r最后"));
            save_document(&path, &doc, "new\n甲\n改\n🙂\n最后").unwrap();
            assert_eq!(
                std::fs::read(&path).unwrap(),
                encode("new\n甲\n改\r\n🙂\r最后")
            );
        }
        for invalid in [
            &[0xff, 0xfe, 1][..],
            &[0xfe, 0xff, 0xd8, 0],
            &[0xff, 0xfe, 0, 0],
        ] {
            assert!(decode_text(invalid).is_err());
        }
    }

    #[test]
    fn csv_bm_prefix_is_text_and_encoding_guesses_cannot_be_saved() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("my report.csv");
        let csv = "BMI,weight,height\r\n22,70,1.78\n";
        std::fs::write(&path, csv).unwrap();
        let Document::Text(doc) = read_document(&path).unwrap() else {
            panic!("csv")
        };
        assert_eq!(doc.encode(&doc.text).unwrap(), csv.as_bytes());
        let gbk = b"\xd6\xd0\xce\xc4\r\n";
        std::fs::write(&path, gbk).unwrap();
        let Document::Text(doc) = read_document(&path).unwrap() else {
            panic!("gbk")
        };
        assert_eq!(doc.encoding, TextEncoding::GuessedGbk);
        assert_eq!(doc.text, "中文\n");
        assert!(doc.read_only);
        assert!(save_document(&path, &doc, "replacement").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), gbk);
        let Document::Text(remote) = document_from_bytes(
            Path::new("remote://host/path.txt"),
            vec![0xff, 0xfe, b'A', 0],
            1024,
        )
        .unwrap() else {
            panic!("remote")
        };
        assert!(remote.read_only);
    }

    #[test]
    fn editor_saves_keep_each_line_ending_convention() {
        let path =
            std::env::temp_dir().join(format!("natsu-line-endings-{}.txt", std::process::id()));
        for eol in ["\n", "\r\n", "\r"] {
            std::fs::write(&path, format!("first{eol}second{eol}")).unwrap();
            let Document::Text(doc) = read_document(&path).unwrap() else {
                panic!("text document")
            };
            assert_eq!(doc.text, "first\nsecond\n");
            save_document(&path, &doc, "🙂\nchanged\n").unwrap();
            assert_eq!(
                std::fs::read_to_string(&path).unwrap(),
                format!("🙂{eol}changed{eol}")
            );
        }
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn binary_invalid_utf8_and_long_lines_are_explicit() {
        let path =
            std::env::temp_dir().join(format!("natsu-document-types-{}", std::process::id()));
        for bytes in [
            vec![0],
            vec![0xff],
            vec![b'x'; MAX_LINE_BYTES + 1],
            vec![b'x'; MAX_TEXT_BYTES + 1],
        ] {
            std::fs::write(&path, bytes).unwrap();
            assert!(matches!(
                read_document(&path).unwrap(),
                Document::Unsupported(_)
            ));
        }
        std::fs::write(&path, b"").unwrap();
        assert!(matches!(read_document(&path).unwrap(), Document::Text(_)));
        std::fs::remove_file(path).unwrap();
    }
}
