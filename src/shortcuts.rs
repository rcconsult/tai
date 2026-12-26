//! App-level shortcuts: copy, paste, font size and theme.
//!
//! Bindings follow Ghostty's defaults. On macOS they use Cmd; on Linux,
//! copy and paste need Ctrl+Shift so plain Ctrl+C and Ctrl+V still reach
//! the shell. A chord that maps to an [`Action`] is handled by tai and is
//! never sent to the PTY.

use std::time::{Duration, Instant};

use libghostty_vt::{key::Mods, paste};
use macroquad::input::KeyCode;

/// Default font size in logical points: 12, the size of tai-gui's chat
/// and panes' text, so a terminal reads alike beside them (the owner's
/// choice, 2026-11-28; it was 10).
pub const DEFAULT_FONT_SIZE: u16 = 12;
/// Smallest and largest font size the font-size shortcuts allow.
pub const MIN_FONT_SIZE: u16 = 8;
pub const MAX_FONT_SIZE: u16 = 48;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Copy,
    Paste,
    FontBigger,
    FontSmaller,
    FontReset,
    /// The next of light, dark and the desktop's (theme.rs, `cycle`).
    NextTheme,
}

/// Map a key press to an app shortcut, if it is one.
///
/// `macos` selects the platform's bindings, so both sets can be tested on
/// any host.
pub fn action_for(key: KeyCode, mods: Mods, macos: bool) -> Option<Action> {
    let shift = mods.contains(Mods::SHIFT);
    let others = mods.difference(Mods::SHIFT);

    // The one modifier (besides Shift) every binding requires.
    let primary = if macos { Mods::SUPER } else { Mods::CTRL };
    if others != primary {
        return None;
    }

    match key {
        // On Linux, Ctrl+C and Ctrl+V without Shift belong to the shell.
        KeyCode::C if macos || shift => Some(Action::Copy),
        KeyCode::V if macos || shift => Some(Action::Paste),
        // "+" is Shift+= on most layouts, so accept "=" with or without Shift.
        KeyCode::Equal => Some(Action::FontBigger),
        KeyCode::Minus if !shift => Some(Action::FontSmaller),
        KeyCode::Key0 if !shift => Some(Action::FontReset),
        // tai's own (ADR 0017): Ghostty's `set_window_theme` has no default
        // key, and it binds nothing to L (src/config/Config.zig at 108cacb1).
        KeyCode::L if shift => Some(Action::NextTheme),
        _ => None,
    }
}

/// The font size after a font-size action, clamped to the allowed range.
/// Other actions leave it unchanged.
pub fn next_font_size(current: u16, action: Action) -> u16 {
    match action {
        Action::FontBigger => current.saturating_add(1).min(MAX_FONT_SIZE),
        Action::FontSmaller => current.saturating_sub(1).max(MIN_FONT_SIZE),
        Action::FontReset => DEFAULT_FONT_SIZE,
        Action::Copy | Action::Paste | Action::NextTheme => current,
    }
}

/// How long a font-size chord must be held before it repeats, and how often
/// it repeats after that. macroquad reports a held key as one press, so tai
/// times the repeat itself rather than following the OS key repeat.
pub const REPEAT_DELAY: Duration = Duration::from_millis(400);
pub const REPEAT_INTERVAL: Duration = Duration::from_millis(100);

/// How long after the last font-size step tai waits before resizing the
/// grid, so a run of steps (held or tapped) reflows and redraws once.
pub const RESIZE_SETTLE: Duration = Duration::from_millis(300);

/// Whether holding the action's chord repeats it, as in Ghostty. Only the
/// font-size steps do: repeating copy, paste or reset would be harmful or
/// pointless.
pub fn repeats(action: Action) -> bool {
    matches!(action, Action::FontBigger | Action::FontSmaller)
}

/// A repeating shortcut whose key is still held.
#[derive(Clone, Copy, Debug)]
pub struct Held {
    pub key: KeyCode,
    pub action: Action,
    next: Instant,
}

impl Held {
    pub fn new(key: KeyCode, action: Action, now: Instant) -> Self {
        Self {
            key,
            action,
            next: now + REPEAT_DELAY,
        }
    }

    /// Whether the action fires again at `now`. It fires at most once per
    /// call, and the next repeat counts from `now`, so a slow frame (a font
    /// reload) doesn't cause a burst of steps afterwards.
    pub fn due(&mut self, now: Instant) -> bool {
        if now < self.next {
            return false;
        }
        self.next = now + REPEAT_INTERVAL;
        true
    }
}

/// Encode clipboard text for writing to the PTY.
///
/// libghostty-vt does the work: it replaces unsafe control bytes (ESC
/// among them, which defuses an embedded `ESC[201~`) with spaces, and
/// either wraps the text in bracketed-paste markers or turns newlines
/// into carriage returns.
///
/// Windows' clipboard ends lines with CR LF, and the encoder turns each LF
/// into CR, so CR LF became two Enters. Windows Terminal sends one CR for a
/// CR LF (`src/types/utils.cpp`, `FilterStringForPaste`, at
/// microsoft/terminal 703ef7f969), so CR LF becomes LF first.
pub fn encode_paste(text: &str, bracketed: bool) -> libghostty_vt::error::Result<Vec<u8>> {
    let mut data = text.replace("\r\n", "\n").into_bytes();
    // Room for the input plus the two 6-byte bracketed-paste markers.
    let mut buf = vec![0u8; data.len() + 12];
    let len = paste::encode(&mut data, bracketed, &mut buf)?;
    buf.truncate(len);
    Ok(buf)
}

/// Dropped files' paths as text for a shell prompt, to paste (not run).
///
/// Off Windows, as Ghostty's macOS app does: each shell-sensitive
/// character gets a backslash, and the paths are joined by spaces
/// (`macos/Sources/Ghostty/Ghostty.Shell.swift`, `escape`, and
/// `NSPasteboard+Extension.swift`, `getOpinionatedStringContents`, at
/// 108cacb1). On Windows, as Windows Terminal does: a path with a space is
/// put in double quotes (`src/cascadia/TerminalControl/TermControl.cpp`,
/// `_DragDropHandler`, at microsoft/terminal 9a8127f201). A path with a
/// control character, or one that isn't UTF-8, is left out: no quoting
/// keeps a newline in it from reaching the shell as Enter.
pub fn dropped_paths<'a>(
    paths: impl IntoIterator<Item = &'a std::path::Path>,
    windows: bool,
) -> String {
    const ESCAPED: &str = "\\ ()[]{}<>\"'`!#$&;|*?\t";
    paths
        .into_iter()
        .filter_map(|path| path.to_str())
        .filter(|path| !path.is_empty() && !path.chars().any(|c| c.is_control() && c != '\t'))
        .map(|path| {
            if windows {
                if path.contains(' ') {
                    format!("\"{path}\"")
                } else {
                    path.to_string()
                }
            } else {
                let mut out = String::with_capacity(path.len());
                for c in path.chars() {
                    if ESCAPED.contains(c) {
                        out.push('\\');
                    }
                    out.push(c);
                }
                out
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropped_paths_are_quoted_for_the_shell() {
        use std::path::Path;
        let unix = [Path::new("/tmp/a b/it's (1).txt"), Path::new("/x/$y")];
        assert_eq!(
            dropped_paths(unix, false),
            "/tmp/a\\ b/it\\'s\\ \\(1\\).txt /x/\\$y"
        );
        let windows = [Path::new(r"C:\My Files\a.txt"), Path::new(r"C:\b.txt")];
        assert_eq!(
            dropped_paths(windows, true),
            r#""C:\My Files\a.txt" C:\b.txt"#
        );
        // A newline would be Enter at the prompt.
        let odd = [Path::new("/tmp/a\nrm -rf ~"), Path::new("/ok")];
        assert_eq!(dropped_paths(odd, false), "/ok");
    }

    #[test]
    fn macos_cmd_chords() {
        let cmd = Mods::SUPER;
        assert_eq!(action_for(KeyCode::C, cmd, true), Some(Action::Copy));
        assert_eq!(action_for(KeyCode::V, cmd, true), Some(Action::Paste));
        assert_eq!(
            action_for(KeyCode::Equal, cmd, true),
            Some(Action::FontBigger)
        );
        assert_eq!(
            action_for(KeyCode::Equal, cmd | Mods::SHIFT, true),
            Some(Action::FontBigger)
        );
        assert_eq!(
            action_for(KeyCode::Minus, cmd, true),
            Some(Action::FontSmaller)
        );
        assert_eq!(
            action_for(KeyCode::Key0, cmd, true),
            Some(Action::FontReset)
        );
    }

    #[test]
    fn macos_ctrl_goes_to_the_shell() {
        assert_eq!(action_for(KeyCode::C, Mods::CTRL, true), None);
        assert_eq!(action_for(KeyCode::V, Mods::CTRL, true), None);
        assert_eq!(action_for(KeyCode::C, Mods::SUPER | Mods::CTRL, true), None);
        assert_eq!(action_for(KeyCode::C, Mods::SUPER | Mods::ALT, true), None);
    }

    #[test]
    fn linux_copy_paste_need_ctrl_shift() {
        let ctrl_shift = Mods::CTRL | Mods::SHIFT;
        assert_eq!(
            action_for(KeyCode::C, ctrl_shift, false),
            Some(Action::Copy)
        );
        assert_eq!(
            action_for(KeyCode::V, ctrl_shift, false),
            Some(Action::Paste)
        );
        // Plain Ctrl+C (SIGINT) and Ctrl+V (literal next) stay with the shell.
        assert_eq!(action_for(KeyCode::C, Mods::CTRL, false), None);
        assert_eq!(action_for(KeyCode::V, Mods::CTRL, false), None);
        // Super is not a Linux binding.
        assert_eq!(action_for(KeyCode::C, Mods::SUPER, false), None);
        assert_eq!(action_for(KeyCode::C, ctrl_shift | Mods::ALT, false), None);
    }

    #[test]
    fn linux_font_size() {
        let ctrl = Mods::CTRL;
        assert_eq!(
            action_for(KeyCode::Equal, ctrl, false),
            Some(Action::FontBigger)
        );
        assert_eq!(
            action_for(KeyCode::Equal, ctrl | Mods::SHIFT, false),
            Some(Action::FontBigger)
        );
        assert_eq!(
            action_for(KeyCode::Minus, ctrl, false),
            Some(Action::FontSmaller)
        );
        assert_eq!(
            action_for(KeyCode::Key0, ctrl, false),
            Some(Action::FontReset)
        );
        // Ctrl+Shift+- (Ctrl+_ ) and Ctrl+Shift+0 stay with the shell.
        assert_eq!(action_for(KeyCode::Minus, ctrl | Mods::SHIFT, false), None);
        assert_eq!(action_for(KeyCode::Key0, ctrl | Mods::SHIFT, false), None);
    }

    #[test]
    fn the_theme_key_needs_shift() {
        for (mods, macos) in [(Mods::SUPER, true), (Mods::CTRL, false)] {
            assert_eq!(
                action_for(KeyCode::L, mods | Mods::SHIFT, macos),
                Some(Action::NextTheme)
            );
            // Ctrl+L clears the screen in the shell.
            assert_eq!(action_for(KeyCode::L, mods, macos), None);
        }
        assert!(!repeats(Action::NextTheme));
    }

    #[test]
    fn unmodified_keys_are_not_shortcuts() {
        for macos in [true, false] {
            assert_eq!(action_for(KeyCode::C, Mods::empty(), macos), None);
            assert_eq!(action_for(KeyCode::Equal, Mods::SHIFT, macos), None);
        }
    }

    #[test]
    fn font_size_steps_and_clamps() {
        assert_eq!(next_font_size(10, Action::FontBigger), 11);
        assert_eq!(next_font_size(10, Action::FontSmaller), 9);
        assert_eq!(
            next_font_size(MAX_FONT_SIZE, Action::FontBigger),
            MAX_FONT_SIZE
        );
        assert_eq!(
            next_font_size(MIN_FONT_SIZE, Action::FontSmaller),
            MIN_FONT_SIZE
        );
        assert_eq!(next_font_size(30, Action::FontReset), DEFAULT_FONT_SIZE);
        assert_eq!(next_font_size(30, Action::Copy), 30);
    }

    #[test]
    fn only_font_steps_repeat() {
        assert!(repeats(Action::FontBigger));
        assert!(repeats(Action::FontSmaller));
        assert!(!repeats(Action::FontReset));
        assert!(!repeats(Action::Copy));
        assert!(!repeats(Action::Paste));
    }

    #[test]
    fn held_chord_repeats_after_delay_then_at_interval() {
        let t0 = Instant::now();
        let mut held = Held::new(KeyCode::Equal, Action::FontBigger, t0);
        // The press itself already fired; nothing more before the delay.
        assert!(!held.due(t0));
        assert!(!held.due(t0 + REPEAT_DELAY - Duration::from_millis(1)));
        assert!(held.due(t0 + REPEAT_DELAY));
        assert!(!held.due(t0 + REPEAT_DELAY + Duration::from_millis(1)));
        assert!(held.due(t0 + REPEAT_DELAY + REPEAT_INTERVAL));
    }

    #[test]
    fn held_chord_does_not_burst_after_a_slow_frame() {
        let t0 = Instant::now();
        let mut held = Held::new(KeyCode::Minus, Action::FontSmaller, t0);
        // One frame arrives long after several intervals have passed.
        let late = t0 + REPEAT_DELAY + 5 * REPEAT_INTERVAL;
        assert!(held.due(late));
        assert!(!held.due(late));
        assert!(held.due(late + REPEAT_INTERVAL));
    }

    #[test]
    fn paste_unbracketed_turns_newlines_into_returns() {
        assert_eq!(encode_paste("ls\npwd\n", false).unwrap(), b"ls\rpwd\r");
    }

    #[test]
    fn paste_from_a_windows_clipboard_sends_one_return_per_line() {
        assert_eq!(encode_paste("ls\r\npwd\r\n", false).unwrap(), b"ls\rpwd\r");
        assert_eq!(
            encode_paste("a\r\nb", true).unwrap(),
            b"\x1b[200~a\nb\x1b[201~"
        );
    }

    #[test]
    fn paste_bracketed_wraps_and_keeps_newlines() {
        assert_eq!(
            encode_paste("a\nb", true).unwrap(),
            b"\x1b[200~a\nb\x1b[201~"
        );
    }

    #[test]
    fn paste_cannot_end_bracketed_mode_early() {
        let out = encode_paste("x\x1b[201~rm -rf ~\n", true).unwrap();
        // Only the real end marker may remain.
        let marker = b"\x1b[201~";
        let count = out.windows(marker.len()).filter(|w| w == marker).count();
        assert_eq!(count, 1);
        assert!(out.ends_with(marker));
    }

    #[test]
    fn paste_empty() {
        assert_eq!(encode_paste("", false).unwrap(), b"");
    }
}
