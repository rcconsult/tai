//! tai's config file, for tai and tai-gui alike (ADR 0017): `config` in
//! tai's per-user config folder, in Ghostty's `key = value` syntax
//! (`src/cli/args.zig`, `LineIterator`, at 108cacb1). A key tai doesn't
//! know is logged and ignored, so an older tai can read a newer file.

use std::path::{Path, PathBuf};

use crate::theme::Colors;

/// Which of a light and dark pair of themes applies: `window-theme`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WindowTheme {
    /// As the desktop is.
    #[default]
    System,
    Light,
    Dark,
}

/// The names in `theme = <name>` or `theme = light:<name>,dark:<name>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemeNames {
    pub light: String,
    pub dark: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Config {
    pub theme: Option<ThemeNames>,
    pub window_theme: WindowTheme,
    /// The colour keys, which override the theme's.
    pub colors: Colors,
}

impl Config {
    /// The first `config` file in `folders`, or the defaults.
    pub fn load(folders: &[PathBuf]) -> Self {
        for folder in folders {
            let path = folder.join("config");
            match std::fs::read(&path) {
                Ok(bytes) => {
                    tracing::info!("config: {}", path.display());
                    return Self::parse(&String::from_utf8_lossy(&bytes), &path);
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => tracing::warn!("config: {}: {e}", path.display()),
            }
        }
        Self::default()
    }

    /// Parse `text`; `path` is for the log.
    pub fn parse(text: &str, path: &Path) -> Self {
        let mut config = Self::default();
        for (line, key, value) in entries(text) {
            let result = match key {
                "theme" => parse_theme(value).map(|names| config.theme = names),
                "window-theme" => {
                    parse_window_theme(value).map(|theme| config.window_theme = theme)
                }
                _ => match config.colors.set(key, value) {
                    Some(result) => result,
                    None => Err("not a key tai knows".into()),
                },
            };
            if let Err(why) = result {
                tracing::warn!("{}:{line}: {key}: {why}; ignored", path.display());
            }
        }
        config
    }
}

/// The `key = value` lines of a config or theme file, with their numbers.
/// Blank lines and lines starting with `#` are skipped, and one pair of
/// quotes around a value is dropped, as Ghostty reads them.
pub fn entries(text: &str) -> impl Iterator<Item = (usize, &str, &str)> {
    // Windows editors may write a byte order mark.
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    text.lines().enumerate().filter_map(|(i, line)| {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            return None;
        }
        let (key, value) = line.split_once('=').unwrap_or((line, ""));
        let value = value.trim();
        let value = value
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .unwrap_or(value);
        Some((i + 1, key.trim(), value))
    })
}

/// A theme's name, or a light and dark pair, told apart as Ghostty does
/// (`Config.zig`, `Theme.parseCLI`, at 108cacb1): a comma, an equals sign
/// or a colon means a pair, except a Windows drive's colon. Empty is unset.
fn parse_theme(value: &str) -> Result<Option<ThemeNames>, String> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    let colon = value
        .find(':')
        .is_some_and(|at| !(cfg!(windows) && at == 1));
    if !colon && !value.contains([',', '=']) {
        return Ok(Some(ThemeNames {
            light: value.into(),
            dark: value.into(),
        }));
    }
    let (mut light, mut dark) = (None, None);
    for part in value.split(',') {
        let (mode, name) = part
            .split_once(':')
            .ok_or("expected light:<name>,dark:<name>")?;
        let name = name.trim();
        if name.is_empty() {
            return Err("a theme's name is empty".into());
        }
        match mode.trim() {
            "light" => light = Some(name.to_string()),
            "dark" => dark = Some(name.to_string()),
            other => return Err(format!("{other:?} is neither light nor dark")),
        }
    }
    match (light, dark) {
        (Some(light), Some(dark)) => Ok(Some(ThemeNames { light, dark })),
        _ => Err("a pair needs both light and dark".into()),
    }
}

pub fn parse_window_theme(value: &str) -> Result<WindowTheme, String> {
    match value {
        "" | "system" => Ok(WindowTheme::System),
        "light" => Ok(WindowTheme::Light),
        "dark" => Ok(WindowTheme::Dark),
        other => Err(format!("{other:?} isn't system, light or dark")),
    }
}

/// tai's config folders, the preferred one first: `%APPDATA%\tai` on
/// Windows; `~/Library/Application Support/tai`, then the XDG one, on
/// macOS, as Ghostty (`src/config/file_load.zig` at 108cacb1); and
/// `$XDG_CONFIG_HOME/tai`, else `~/.config/tai`, elsewhere.
pub fn folders() -> Vec<PathBuf> {
    folders_from(|name| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    })
}

fn folders_from(var: impl Fn(&str) -> Option<PathBuf>) -> Vec<PathBuf> {
    if cfg!(windows) {
        return var("APPDATA").map(|d| d.join("tai")).into_iter().collect();
    }
    let mut out = Vec::new();
    if cfg!(target_os = "macos")
        && let Some(home) = var("HOME")
    {
        out.push(home.join("Library/Application Support/tai"));
    }
    // The XDG base directory spec says to ignore a relative path.
    let xdg = var("XDG_CONFIG_HOME")
        .filter(|d| d.is_absolute())
        .or_else(|| Some(var("HOME")?.join(".config")));
    out.extend(xdg.map(|d| d.join("tai")));
    out
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{Config, ThemeNames, WindowTheme, entries, parse_theme};

    fn parse(text: &str) -> Config {
        Config::parse(text, Path::new("config"))
    }

    fn pair(light: &str, dark: &str) -> Option<ThemeNames> {
        Some(ThemeNames {
            light: light.into(),
            dark: dark.into(),
        })
    }

    #[test]
    fn lines_are_read_as_ghostty_reads_them() {
        let text = "\u{feff}# a comment\r\n\r\n  theme =  \"a b\" \r\npalette = 1=#ff0000\nflag\n";
        assert_eq!(
            entries(text).collect::<Vec<_>>(),
            [
                (3, "theme", "a b"),
                (4, "palette", "1=#ff0000"),
                (5, "flag", "")
            ]
        );
    }

    #[test]
    fn a_theme_is_one_name_or_a_pair() {
        assert_eq!(
            parse_theme("Nord Light"),
            Ok(pair("Nord Light", "Nord Light"))
        );
        assert_eq!(parse_theme("light:a b, dark: c"), Ok(pair("a b", "c")));
        assert_eq!(parse_theme("dark:c,light:a"), Ok(pair("a", "c")));
        assert_eq!(parse_theme(""), Ok(None));
        for bad in [
            "light:a",
            "light:a,dark:",
            "light=a,dark=b",
            "a,b",
            "day:a,dark:b",
        ] {
            assert!(parse_theme(bad).is_err(), "{bad}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_drive_letter_is_no_pair() {
        assert_eq!(parse_theme(r"C:\t\x"), Ok(pair(r"C:\t\x", r"C:\t\x")));
    }

    /// A bad line or an unknown key costs only itself.
    #[test]
    fn bad_lines_are_skipped() {
        let config = parse(
            "font-size = 13\nwindow-theme = auto\nbackground = nonsense\n\
             theme = light:a\nwindow-theme = light\nforeground = #010203",
        );
        assert_eq!(config.window_theme, WindowTheme::Light);
        assert_eq!(config.theme, None);
        assert_eq!(config.colors.background, None);
        assert_eq!(
            config.colors.foreground.map(|c| (c.r, c.g, c.b)),
            Some((1, 2, 3))
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_relative_xdg_folder_is_ignored() {
        use std::path::PathBuf;

        use super::folders_from;

        let folders = |xdg: Option<&str>| {
            folders_from(|name| match name {
                "HOME" => Some(PathBuf::from("/h")),
                "XDG_CONFIG_HOME" => xdg.map(PathBuf::from),
                _ => None,
            })
        };
        let last = |xdg| folders(xdg).pop().unwrap();
        assert_eq!(last(Some("/x")), Path::new("/x/tai"));
        assert_eq!(last(Some("x")), Path::new("/h/.config/tai"));
        assert_eq!(last(None), Path::new("/h/.config/tai"));
        assert_eq!(
            folders(None).len(),
            if cfg!(target_os = "macos") { 2 } else { 1 }
        );
    }
}
