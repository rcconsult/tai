//! The Files pane: the chat's working folder as a tree, as the web app's
//! file sidebar shows it (`ppxai/web/components/file-tree.js`), listed by
//! ppxai (`GET /files/list`, which skips hidden files and noisy folders
//! such as `node_modules`). One per workspace, following its chat's
//! folder. The owner chose a dock tab and the web app's clicks
//! (2026-11-28): a click shows a file (`/show`), a double-click edits it
//! (`/edit`), a double-click on a folder makes it the working folder
//! (`/cd`), and the right-click menu has the rest. A folder opens in place
//! with its arrow.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use eframe::egui;

use crate::ppxai::{Client, FileEntry, Listing};

/// What the pane asked for; the app carries it out in the workspace.
#[derive(Clone, Debug, PartialEq)]
pub enum FileAction {
    /// `/show <path>`.
    Show(String),
    /// `/edit <path>`.
    Edit(String),
    /// `/cd <path>`.
    Cd(String),
    /// `@path` added to the chat's message.
    Reference(String),
    /// Attached to the chat's next message.
    Attach(PathBuf),
    /// A new terminal in this folder.
    Terminal(String),
    /// A PDF or Office document, opened in the system's app (opener.rs).
    OpenDocument(PathBuf),
}

type Slot = Arc<Mutex<Option<Result<Listing, String>>>>;

/// A folder's entries, or the call that fetches them.
enum Folder {
    Loading(Slot),
    Ready(Vec<FileEntry>),
    Failed(String),
}

#[derive(Default)]
pub struct FilesPane {
    /// The folder shown: the chat's working folder when last drawn.
    root: Option<String>,
    /// Each listed folder, by its full path.
    folders: HashMap<String, Folder>,
    /// The folders shown open.
    open: HashSet<String>,
    /// The entry last clicked, by its full path.
    selected: Option<String>,
    /// A file clicked once, shown when no second click follows in time, so
    /// a double-click edits it without showing it first (found on Linux and
    /// macOS): its relative path and when it was clicked.
    pending_show: Option<(String, f64)>,
    actions: Vec<FileAction>,
}

impl FilesPane {
    pub fn take_actions(&mut self) -> Vec<FileAction> {
        std::mem::take(&mut self.actions)
    }

    /// `engine_down`: ppxai-server couldn't start, so no folder will come.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        client: Option<&Client>,
        folder: Option<&str>,
        engine_down: bool,
    ) {
        let (Some(client), Some(folder)) = (client, folder) else {
            ui.weak(if engine_down {
                concat!(
                    "The Files pane lists the chat's folder through ppxai-server, ",
                    "which couldn't start; the chat says why."
                )
            } else {
                "Waiting for the chat's folder…"
            });
            return;
        };
        if self.root.as_deref() != Some(folder) {
            self.root = Some(folder.to_string());
            self.folders.clear();
            self.open.clear();
            self.selected = None;
        }
        self.collect();
        // A single click shows its file once the double-click time has
        // passed (egui's `max_double_click_delay`).
        let now = ui.input(|i| i.time);
        let delay = ui.ctx().options(|o| o.input_options.max_double_click_delay);
        if let Some((path, at)) = self.pending_show.take() {
            if now - at >= delay {
                self.actions.push(FileAction::Show(path));
            } else {
                self.pending_show = Some((path, at));
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_secs_f64(delay - (now - at)));
            }
        }
        ui.horizontal(|ui| {
            if ui
                .small_button("⬆")
                .on_hover_text("Make the parent folder the working folder")
                .clicked()
                && let Some(parent) = Path::new(folder).parent()
            {
                self.actions
                    .push(FileAction::Cd(parent.to_string_lossy().into_owned()));
            }
            if ui.small_button("↻").on_hover_text("List again").clicked() {
                self.folders.clear();
            }
            ui.label(egui::RichText::new(folder).strong())
                .on_hover_text("The chat's working folder");
        });
        ui.separator();
        egui::ScrollArea::both()
            .auto_shrink(false)
            .show(ui, |ui| self.folder(ui, client, folder, 0));
    }

    /// The entries of `path`, indented `depth` steps, with open folders'
    /// entries under them.
    fn folder(&mut self, ui: &mut egui::Ui, client: &Client, path: &str, depth: usize) {
        let entries = match self.folders.get(path) {
            None => {
                self.list(ui.ctx(), client, path);
                ui.weak("…");
                return;
            }
            Some(Folder::Loading(_)) => {
                ui.weak("…");
                return;
            }
            Some(Folder::Failed(why)) => {
                ui.colored_label(ui.visuals().error_fg_color, why.as_str());
                return;
            }
            Some(Folder::Ready(entries)) => entries.clone(),
        };
        if entries.is_empty() && depth == 0 {
            ui.weak("This folder is empty.");
        }
        for entry in entries {
            let full = join(path, &entry.name);
            let open = self.open.contains(&full);
            let label = if entry.is_dir {
                format!("{} {}", if open { "▼" } else { "▶" }, entry.name)
            } else {
                format!("   {}", entry.name)
            };
            let response = ui
                .horizontal(|ui| {
                    ui.add_space(depth as f32 * 14.0);
                    ui.selectable_label(self.selected.as_ref() == Some(&full), label)
                })
                .inner;
            let response = match entry.size {
                Some(size) if !entry.is_dir => response.on_hover_text(format!("{size} bytes")),
                _ => response,
            };
            if response.double_clicked() {
                self.pending_show = None;
                let document = crate::opener::is_document(Path::new(&full));
                let pdf = full.to_lowercase().ends_with(".pdf");
                // A document isn't edited as text (found on Linux: a
                // double-click loaded a .docx's bytes into the editor): a
                // PDF is shown, and an Office file was opened by the first
                // click already.
                match (entry.is_dir, document, pdf) {
                    (true, _, _) => self.actions.push(FileAction::Cd(full.clone())),
                    (false, true, true) => {
                        self.actions.push(FileAction::Show(self.relative(&full)))
                    }
                    (false, true, false) => {}
                    (false, false, _) => self.actions.push(FileAction::Edit(self.relative(&full))),
                }
            } else if response.clicked() {
                self.selected = Some(full.clone());
                if entry.is_dir {
                    if open {
                        self.open.remove(&full);
                    } else {
                        self.open.insert(full.clone());
                    }
                } else if crate::opener::is_document(Path::new(&full))
                    && !full.to_lowercase().ends_with(".pdf")
                {
                    // ppxai's /show can't read Office files; a PDF goes
                    // through /show to a tab of its own.
                    self.actions
                        .push(FileAction::OpenDocument(PathBuf::from(&full)));
                } else {
                    let time = ui.input(|i| i.time);
                    self.pending_show = Some((self.relative(&full), time));
                }
            }
            response.context_menu(|ui| self.menu(ui, &full, entry.is_dir));
            if entry.is_dir && self.open.contains(&full) {
                self.folder(ui, client, &full, depth + 1);
            }
        }
    }

    fn menu(&mut self, ui: &mut egui::Ui, full: &str, is_dir: bool) {
        let relative = self.relative(full);
        let mut picked = None;
        if is_dir {
            if ui.button("Make it the working folder").clicked() {
                picked = Some(FileAction::Cd(full.to_string()));
            }
            if ui.button("Open a terminal here").clicked() {
                picked = Some(FileAction::Terminal(full.to_string()));
            }
        } else {
            if ui.button("Show").clicked() {
                picked = Some(FileAction::Show(relative.clone()));
            }
            if ui.button("Edit").clicked() {
                picked = Some(FileAction::Edit(relative.clone()));
            }
            if ui
                .button("Add @ reference to the message")
                .on_hover_text("ppxai reads the file into the message when it's sent")
                .clicked()
            {
                picked = Some(FileAction::Reference(reference(&relative)));
            }
            if ui.button("Attach to the message").clicked() {
                picked = Some(FileAction::Attach(PathBuf::from(full)));
            }
            if ui.button("Open a terminal in its folder").clicked() {
                let parent = Path::new(full)
                    .parent()
                    .map_or_else(|| full.to_string(), |p| p.to_string_lossy().into_owned());
                picked = Some(FileAction::Terminal(parent));
            }
        }
        if let Some(action) = picked {
            self.actions.push(action);
            ui.close();
        }
        if ui.button("Copy path").clicked() {
            ui.ctx().copy_text(full.to_string());
            ui.close();
        }
    }

    /// `full` relative to the root when it's under it, which is what the
    /// commands and an `@` reference read best; else `full`.
    fn relative(&self, full: &str) -> String {
        self.root
            .as_deref()
            .and_then(|root| Path::new(full).strip_prefix(root).ok())
            .map_or_else(|| full.to_string(), |p| p.to_string_lossy().into_owned())
    }

    fn list(&mut self, ctx: &egui::Context, client: &Client, path: &str) {
        let slot: Slot = Arc::default();
        let (filled, asked, wanted, repaint) = (
            Arc::clone(&slot),
            client.clone(),
            path.to_string(),
            ctx.clone(),
        );
        let spawned = std::thread::Builder::new()
            .name("files-list".into())
            .spawn(move || {
                let listing = asked.list_files(&wanted);
                if let Ok(mut slot) = filled.lock() {
                    *slot = Some(listing);
                }
                repaint.request_repaint();
            });
        self.folders.insert(
            path.to_string(),
            match spawned {
                Ok(_) => Folder::Loading(slot),
                Err(e) => Folder::Failed(format!("couldn't start a thread: {e}")),
            },
        );
    }

    fn collect(&mut self) {
        for folder in self.folders.values_mut() {
            let Folder::Loading(slot) = folder else {
                continue;
            };
            let done = slot.lock().ok().and_then(|mut s| s.take());
            match done {
                Some(Ok(listing)) => *folder = Folder::Ready(listing.files),
                Some(Err(why)) => *folder = Folder::Failed(why),
                None => {}
            }
        }
    }
}

/// A folder's child: ppxai names folders with a trailing `/`.
fn join(folder: &str, name: &str) -> String {
    Path::new(folder)
        .join(name.trim_end_matches('/'))
        .to_string_lossy()
        .into_owned()
}

/// An `@` reference ppxai reads: forward slashes, since its pattern
/// (`engine/context.py`, `FILE_PATTERNS`) takes no backslash.
fn reference(relative: &str) -> String {
    format!("@{}", relative.replace('\\', "/"))
}

#[cfg(test)]
mod tests {
    use super::{join, reference};

    #[test]
    fn children_and_references() {
        let child = join("/w", "src/");
        assert_eq!(std::path::Path::new(&child), std::path::Path::new("/w/src"));
        assert_eq!(reference("src\\main.rs"), "@src/main.rs");
        assert_eq!(reference("README.md"), "@README.md");
    }
}
