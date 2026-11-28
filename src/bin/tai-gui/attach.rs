//! Files attached to the next chat message, as the web app's paperclip
//! and drag-and-drop do (`ppxai/web/app.js`, `_stageFile`): read whole,
//! sent base64 in `/chat`'s `files` array, where ppxai checks and
//! preprocesses them (`ppxai/server/routes/chat.py`, `FileAttachment` in
//! `server/models.py`). They come from a drop on the window, a pasted
//! image or the file picker.

use std::path::Path;

/// The web app's limit, which matches the engine's `MAX_FILE_BYTES`.
pub const MAX_BYTES: u64 = 10 * 1024 * 1024;

#[derive(Clone)]
pub struct Attachment {
    /// The file's name, without its folder.
    pub name: String,
    /// A hint: ppxai sniffs images itself.
    pub media_type: String,
    pub bytes: Vec<u8>,
}

impl Attachment {
    /// Read `path`, refused over `MAX_BYTES` or when it's a folder.
    pub fn read(path: &Path) -> Result<Self, String> {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        let meta = std::fs::metadata(path).map_err(|e| format!("{name}: {e}"))?;
        if meta.is_dir() {
            return Err(format!("{name} is a folder; attach files"));
        }
        if meta.len() > MAX_BYTES {
            return Err(format!(
                "{name} is {:.1} MB, over the 10 MB limit",
                meta.len() as f64 / (1024.0 * 1024.0)
            ));
        }
        let bytes = std::fs::read(path).map_err(|e| format!("{name}: {e}"))?;
        Ok(Self {
            media_type: media_type(&name).to_string(),
            name,
            bytes,
        })
    }

    /// An image from the clipboard, as a PNG named `pasted-N.png`.
    pub fn png(n: usize, width: usize, height: usize, rgba: &[u8]) -> Result<Self, String> {
        let image = image::RgbaImage::from_raw(width as u32, height as u32, rgba.to_vec())
            .ok_or("the pasted image's size doesn't match its pixels")?;
        let mut bytes = Vec::new();
        image
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .map_err(|e| format!("couldn't make a PNG of the pasted image: {e}"))?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err("the pasted image is over the 10 MB limit".into());
        }
        Ok(Self {
            name: format!("pasted-{n}.png"),
            media_type: "image/png".into(),
            bytes,
        })
    }

    /// The size as the badge shows it.
    pub fn size(&self) -> String {
        let n = self.bytes.len() as f64;
        if n < 1024.0 {
            format!("{n} B")
        } else if n < 1024.0 * 1024.0 {
            format!("{:.0} KB", n / 1024.0)
        } else {
            format!("{:.1} MB", n / (1024.0 * 1024.0))
        }
    }

    pub fn is_image(&self) -> bool {
        self.media_type.starts_with("image/")
    }
}

/// The media type for a file name's extension; ppxai's preprocessing
/// decides what each kind becomes (an image part, an uploaded PDF or
/// Office file, or inline text).
fn media_type(name: &str) -> &'static str {
    let extension = Path::new(name)
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "pdf" => "application/pdf",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "md" | "markdown" => "text/markdown",
        "csv" => "text/csv",
        "html" | "htm" => "text/html",
        "json" => "application/json",
        "txt" | "log" | "rs" | "py" | "js" | "ts" | "tsx" | "jsx" | "c" | "h" | "cpp" | "hpp"
        | "go" | "java" | "kt" | "rb" | "sh" | "ps1" | "toml" | "yaml" | "yml" | "xml" | "css"
        | "sql" | "ini" | "cfg" => "text/plain",
        _ => "application/octet-stream",
    }
}

/// Standard base64 with padding (RFC 4648), as Python's `b64decode`
/// reads it.
pub fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for (i, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> shift & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{Attachment, base64, media_type};

    /// RFC 4648's test vectors.
    #[test]
    fn base64_matches_rfc_4648() {
        for (plain, encoded) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(plain.as_bytes()), encoded);
        }
        assert_eq!(base64(&[0xff, 0xfe]), "//4=");
    }

    #[test]
    fn media_types_follow_the_extension() {
        assert_eq!(media_type("Shot.PNG"), "image/png");
        assert_eq!(media_type("report.pdf"), "application/pdf");
        assert_eq!(media_type("main.rs"), "text/plain");
        assert_eq!(media_type("blob"), "application/octet-stream");
    }

    /// A pasted image becomes a PNG that decodes back to its pixels.
    #[test]
    fn a_pasted_image_is_a_png() {
        let rgba = [255, 0, 0, 255, 0, 255, 0, 255];
        let a = Attachment::png(1, 2, 1, &rgba).unwrap();
        assert_eq!(a.name, "pasted-1.png");
        let back = image::load_from_memory(&a.bytes).unwrap().to_rgba8();
        assert_eq!(back.as_raw().as_slice(), rgba);
        assert!(Attachment::png(2, 3, 1, &rgba).is_err());
    }

    #[test]
    fn folders_and_missing_files_are_refused() {
        assert!(Attachment::read(&std::env::temp_dir()).is_err());
        assert!(Attachment::read(std::path::Path::new("no-such-file.txt")).is_err());
    }
}
