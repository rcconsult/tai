//! PDF and Office documents open in the system's default app, the owner's
//! choice (2026-11-28): egui can't draw a PDF, and ppxai's Office preview
//! needs LibreOffice on the server. Only document types open this way, so
//! nothing here can run a program: an executable or a script is refused.

use std::path::Path;

/// The extensions opened in the system's app.
const DOCUMENTS: [&str; 11] = [
    "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "odt", "ods", "odp", "rtf",
];

/// Whether `path` is a document the system's app opens.
pub fn is_document(path: &Path) -> bool {
    path.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .is_some_and(|e| DOCUMENTS.contains(&e.as_str()))
}

/// Open `path` in the system's default app for it: Explorer's association
/// on Windows, `open` on macOS, `xdg-open` elsewhere. Not waited for; a
/// thread reaps the launcher.
pub fn open(path: &Path) -> Result<(), String> {
    let name = path.display();
    if !is_document(path) {
        return Err(format!("{name} isn't a PDF or Office document"));
    }
    if !path.is_file() {
        return Err(format!("{name} isn't a file"));
    }
    let launcher = if cfg!(windows) {
        "explorer.exe"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let mut child = std::process::Command::new(launcher)
        .arg(path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("{launcher} didn't start for {name}: {e}"))?;
    _ = std::thread::Builder::new()
        .name("opener".into())
        .spawn(move || child.wait());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{is_document, open};
    use std::path::Path;

    #[test]
    fn only_documents_open() {
        assert!(is_document(Path::new("/w/Report.PDF")));
        assert!(is_document(Path::new("slides.pptx")));
        assert!(!is_document(Path::new("setup.exe")));
        assert!(!is_document(Path::new("run.sh")));
        assert!(!is_document(Path::new("README")));
        assert!(open(Path::new("tool.bat")).is_err());
        assert!(open(Path::new("no-such-file.pdf")).is_err());
    }
}
