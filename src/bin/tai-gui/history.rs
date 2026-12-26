//! The chat box's prompt history: Up recalls earlier prompts and Down
//! comes back, as in the web app (`ppxai/web/app.js`, "Command history")
//! and Claude Code. One history for the window, shared by every
//! workspace's chat, kept in a file so it survives a restart (the owner's
//! choice, 2026-11-29). The newest 100 prompts are kept, as the web app
//! does. A prompt carrying a secret (`/token set …`) is never kept; the
//! chat decides that (`chat::redact`).
//!
//! The file is JSON lines, one prompt per line, oldest first, so a prompt
//! with newlines stays one entry: `%APPDATA%\tai\history.jsonl` on
//! Windows, `~/Library/Application Support/tai/history.jsonl` on macOS,
//! and `$XDG_STATE_HOME/tai/history.jsonl` (else `~/.local/state/…`) on
//! Linux. Two tai-gui windows each keep their own copy; the one that
//! saves last wins.

use std::path::{Path, PathBuf};

/// How many prompts are kept, as in the web app.
const KEEP: usize = 100;

pub struct History {
    /// Oldest first.
    entries: Vec<String>,
    /// Where the entries are saved, if a place was found.
    path: Option<PathBuf>,
    /// While recalling: how far back, 1 being the newest.
    back: usize,
    /// What was in the box before the first Up, given back by the last
    /// Down.
    draft: String,
}

impl History {
    /// The history saved in the default place, or an empty one.
    pub fn load() -> Self {
        Self::load_from(default_path())
    }

    fn load_from(path: Option<PathBuf>) -> Self {
        let entries = path
            .as_deref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|text| parse(&text))
            .unwrap_or_default();
        Self {
            entries,
            path,
            back: 0,
            draft: String::new(),
        }
    }

    /// Note a sent prompt, unless it repeats the newest, and save.
    pub fn add(&mut self, prompt: &str) {
        self.back = 0;
        self.draft.clear();
        let prompt = prompt.trim();
        if prompt.is_empty() || self.entries.last().is_some_and(|last| last == prompt) {
            return;
        }
        self.entries.push(prompt.to_string());
        let extra = self.entries.len().saturating_sub(KEEP);
        self.entries.drain(..extra);
        if let Some(path) = &self.path
            && let Err(e) = save(path, &self.entries)
        {
            eprintln!(
                "tai-gui: couldn't save the prompt history to {}: {e}",
                path.display()
            );
        }
    }

    /// The prompt before the one shown (Up), keeping `input` as the draft
    /// the first time. None at the oldest.
    pub fn older(&mut self, input: &str) -> Option<String> {
        if self.back == self.entries.len() {
            return None;
        }
        if self.back == 0 {
            self.draft = input.to_string();
        }
        self.back += 1;
        Some(self.entries[self.entries.len() - self.back].clone())
    }

    /// The prompt after the one shown (Down), and the draft after the
    /// newest. None when not recalling.
    pub fn newer(&mut self) -> Option<String> {
        match self.back {
            0 => None,
            1 => {
                self.back = 0;
                Some(std::mem::take(&mut self.draft))
            }
            _ => {
                self.back -= 1;
                Some(self.entries[self.entries.len() - self.back].clone())
            }
        }
    }

    /// The box was edited: the next Up starts from the newest again.
    pub fn edited(&mut self) {
        self.back = 0;
    }
}

fn parse(text: &str) -> Vec<String> {
    let mut entries: Vec<String> = text
        .lines()
        .filter_map(|line| serde_json::from_str::<String>(line).ok())
        .collect();
    let extra = entries.len().saturating_sub(KEEP);
    entries.drain(..extra);
    entries
}

/// Written to a temporary file and renamed, so a crash never leaves half a
/// history. Prompts can be private, so on Unix the folder is the user's
/// alone (0700) and the file too (0600), whatever the umask; on Windows,
/// `%APPDATA%` is already the user's own.
fn save(path: &Path, entries: &[String]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(dir)?;
    }
    let mut text = String::new();
    for entry in entries {
        text.push_str(&serde_json::to_string(entry).unwrap_or_default());
        text.push('\n');
    }
    let temporary = path.with_extension("jsonl.tmp");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    std::io::Write::write_all(&mut options.open(&temporary)?, text.as_bytes())?;
    std::fs::rename(&temporary, path)
}

fn default_path() -> Option<PathBuf> {
    Some(state_dir()?.join("history.jsonl"))
}

/// tai's own per-user folder for what it keeps: `%APPDATA%/tai` on
/// Windows, `~/Library/Application Support/tai` on macOS, and
/// `$XDG_STATE_HOME/tai` (else `~/.local/state/tai`) elsewhere. A relative
/// `XDG_STATE_HOME` is ignored, as the XDG base directory spec says.
pub fn state_dir() -> Option<PathBuf> {
    let var = |name: &str| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let dir = if cfg!(windows) {
        var("APPDATA")?
    } else if cfg!(target_os = "macos") {
        var("HOME")?.join("Library/Application Support")
    } else {
        var("XDG_STATE_HOME")
            .filter(|d| d.is_absolute())
            .or_else(|| Some(var("HOME")?.join(".local/state")))?
    };
    Some(dir.join("tai"))
}

#[cfg(test)]
mod tests {
    use super::History;

    fn history(entries: &[&str]) -> History {
        let mut h = History::load_from(None);
        for e in entries {
            h.add(e);
        }
        h
    }

    /// Up walks back from the newest and stops at the oldest; Down walks
    /// forward and gives back what was being typed.
    #[test]
    fn up_and_down_walk_the_prompts_and_keep_the_draft() {
        let mut h = history(&["one", "two", "three"]);
        assert_eq!(h.older("draft").as_deref(), Some("three"));
        assert_eq!(h.older("three").as_deref(), Some("two"));
        assert_eq!(h.older("two").as_deref(), Some("one"));
        assert_eq!(h.older("one"), None);
        assert_eq!(h.newer().as_deref(), Some("two"));
        assert_eq!(h.newer().as_deref(), Some("three"));
        assert_eq!(h.newer().as_deref(), Some("draft"));
        assert_eq!(h.newer(), None);
    }

    #[test]
    fn a_repeat_of_the_newest_is_kept_once_and_only_100_are_kept() {
        let mut h = history(&["a", "a", "b", "a"]);
        assert_eq!(h.entries, ["a", "b", "a"]);
        for n in 0..120 {
            h.add(&n.to_string());
        }
        assert_eq!(h.entries.len(), 100);
        assert_eq!(h.entries[0], "20");
        assert_eq!(h.older("").as_deref(), Some("119"));
    }

    /// A prompt with newlines is one entry in the file, and lines that
    /// aren't JSON strings are skipped.
    #[test]
    fn the_file_round_trips_multi_line_prompts() {
        let dir = std::env::temp_dir().join(format!("tai-history-{}", std::process::id()));
        let path = dir.join("history.jsonl");
        let mut h = History::load_from(Some(path.clone()));
        h.add("first\nsecond line");
        h.add("/clear");
        let mut text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.lines().count(), 2);
        text.push_str("not json\n");
        std::fs::write(&path, text).unwrap();
        let h = History::load_from(Some(path));
        assert_eq!(h.entries, ["first\nsecond line", "/clear"]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
