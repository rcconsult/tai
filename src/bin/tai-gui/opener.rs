//! PDF and Office documents open in the system's default app, the owner's
//! choice (2026-11-28) for Office files and as the PDF tab's fallback. Only
//! document types open this way, so nothing here can run a program: an
//! executable or a script is refused.
//!
//! The path comes from the Files pane or from ppxai, so a file's name is
//! not trusted (from a security review): it's made absolute, so it can't
//! read as a launcher's option, and on Windows a network share is refused
//! (opening one would also send the user's credentials to its host). On
//! Windows the shell opens it (`ShellExecuteW`, verb `open`), not
//! explorer.exe, which parses its command line itself, commas included;
//! on macOS `open`, elsewhere `xdg-open`, each given the absolute path.

use std::path::{Path, PathBuf};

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

/// Open `path` in the system's default app for it.
pub fn open(path: &Path) -> Result<(), String> {
    let name = path.display();
    if !is_document(path) {
        return Err(format!("{name} isn't a PDF or Office document"));
    }
    let path = checked(path)?;
    launch(&path).map_err(|e| format!("{} didn't open: {e}", path.display()))
}

/// `path` made absolute, a file, not on a network share, and still a
/// document once links are followed.
fn checked(path: &Path) -> Result<PathBuf, String> {
    let name = path.display();
    // Before any filesystem call: touching a share already sends the
    // user's credentials to its host (from a security review).
    if !local(path) {
        return Err(format!("{name} is on a network share, which isn't opened"));
    }
    let full = std::fs::canonicalize(path).map_err(|e| format!("{name}: {e}"))?;
    let full = plain(full);
    if !full.is_file() {
        return Err(format!("{name} isn't a file"));
    }
    if !is_document(&full) {
        return Err(format!("{name} leads to something that isn't a document"));
    }
    if cfg!(windows) && full.to_string_lossy().starts_with(r"\\") {
        return Err(format!("{name} is on a network share, which isn't opened"));
    }
    Ok(full)
}

/// Whether `path` names this machine's disks: on Windows a drive path or a
/// relative one, never a share (`\\host\…`, `//host/…`), a device
/// (`\\.\…`) or a verbatim path that isn't a drive. Elsewhere every path is.
fn local(path: &Path) -> bool {
    if !cfg!(windows) {
        return true;
    }
    use std::path::{Component, Prefix};
    if path.to_string_lossy().starts_with("//") {
        return false;
    }
    let drive = match path.components().next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => Some(letter),
            _ => return false,
        },
        // A rooted or relative path is on the current folder's drive.
        _ => std::env::current_dir()
            .ok()
            .and_then(|dir| match dir.components().next() {
                Some(Component::Prefix(p)) => match p.kind() {
                    Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => Some(letter),
                    _ => None,
                },
                _ => None,
            }),
    };
    drive.is_none_or(|letter| !remote_drive(letter))
}

/// Whether drive `letter` is a network drive mapped to a letter (`Z:`), as
/// Windows records it locally (`GetDriveTypeW`, `DRIVE_REMOTE`), without
/// contacting the share.
#[cfg(windows)]
fn remote_drive(letter: u8) -> bool {
    /// `DRIVE_REMOTE` (WinBase.h), spelled here to spare windows-sys a
    /// feature for one constant.
    const DRIVE_REMOTE: u32 = 4;
    let root: Vec<u16> = format!("{}:\\", char::from(letter))
        .encode_utf16()
        .chain(Some(0))
        .collect();
    // SAFETY: `root` is NUL-terminated and outlives the call.
    let kind = unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(root.as_ptr()) };
    kind == DRIVE_REMOTE
}

#[cfg(not(windows))]
fn remote_drive(_letter: u8) -> bool {
    false
}

/// On Windows, `canonicalize` gives `\\?\C:\…`, which some apps don't
/// take; a drive path loses the prefix, and `\\?\UNC\…` becomes `\\…`, so
/// it's caught as a share.
fn plain(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    match text.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => path,
    }
}

#[cfg(windows)]
fn launch(path: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    let wide = |s: &std::ffi::OsStr| s.encode_wide().chain(Some(0)).collect::<Vec<u16>>();
    let verb = wide(std::ffi::OsStr::new("open"));
    let file = wide(path.as_os_str());
    // SAFETY: both strings are NUL-terminated and outlive the call; the
    // other pointers may be null.
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    // Over 32 is success (ShellExecuteW's documented contract).
    if result as isize > 32 {
        Ok(())
    } else {
        Err(format!("ShellExecuteW error {}", result as isize))
    }
}

#[cfg(not(windows))]
fn launch(path: &Path) -> Result<(), String> {
    let launcher = if cfg!(target_os = "macos") {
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
        .map_err(|e| format!("{launcher} didn't start: {e}"))?;
    // Not waited for; a thread reaps the launcher.
    _ = std::thread::Builder::new()
        .name("opener".into())
        .spawn(move || child.wait());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{is_document, open, plain};
    use std::path::{Path, PathBuf};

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

    /// Shares and devices are refused before the file system is touched;
    /// drive and relative paths aren't.
    #[cfg(windows)]
    #[test]
    fn shares_are_refused_first() {
        use super::local;
        for share in [
            r"\\host\share\a.pdf",
            "//host/share/a.pdf",
            r"\\?\UNC\host\share\a.pdf",
            r"\\.\pipe\x.pdf",
            r"\\?\GLOBALROOT\x.pdf",
        ] {
            assert!(!local(Path::new(share)), "{share}");
        }
        for here in [r"C:\w\a.pdf", r"\\?\C:\w\a.pdf", "docs/a.pdf", r"\w\a.pdf"] {
            assert!(local(Path::new(here)), "{here}");
        }
        assert!(open(Path::new(r"\\host\share\a.pdf")).is_err());
    }

    /// A verbatim drive path loses its prefix; a verbatim share becomes a
    /// plain one, which `checked` refuses.
    #[test]
    fn verbatim_paths_are_made_plain() {
        assert_eq!(
            plain(PathBuf::from(r"\\?\C:\w\a.pdf")),
            PathBuf::from(r"C:\w\a.pdf")
        );
        assert_eq!(
            plain(PathBuf::from(r"\\?\UNC\host\share\a.pdf")),
            PathBuf::from(r"\\host\share\a.pdf")
        );
        assert_eq!(plain(PathBuf::from("/w/a.pdf")), PathBuf::from("/w/a.pdf"));
    }
}
