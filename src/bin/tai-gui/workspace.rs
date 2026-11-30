//! A workspace (ADR 0016): one project's layout, chat, runs, and the tabs
//! it opened. The window (`App` in main.rs) holds the terminals, the
//! engine and the dialogs; a workspace holds the rest.

use egui_dock::DockState;

use crate::{Tab, TermId, chat, files, initial_layout, runs, textview};

pub struct Workspace {
    /// Its name in the strip.
    pub name: String,
    pub dock: DockState<Tab>,
    /// Tabs the user closed, in the order they closed them.
    pub hidden: Vec<Tab>,
    /// Where each tab was last seen in the dock, so a hidden tab comes
    /// back to its own stack.
    pub last_place: std::collections::HashMap<Tab, egui_dock::NodePath>,
    /// The tabs that shared each tab's stack when last seen; none when it
    /// had a stack of its own. A hidden tab comes back into a companion's
    /// stack: a `last_place` whose stack went with the tab names another
    /// stack by then (found on Linux: the chat came back among the Files).
    pub companions: std::collections::HashMap<Tab, Vec<Tab>>,
    /// The pane shown over the whole window, if one is zoomed.
    pub zoomed: Option<Tab>,
    /// The terminal that last had the focus, where `/terminal` goes.
    pub last_terminal: Option<TermId>,
    /// Where a terminal tab was last seen, so a new one goes there when
    /// every terminal has closed.
    pub terminal_place: Option<egui_dock::NodePath>,
    /// Terminals opened for `/edit`'s editor, which close once their shell
    /// exits (editor.rs types `exit` after the editor), each with the
    /// terminal that had the focus before it, which gets it back.
    pub editors: Vec<(TermId, Option<TermId>)>,
    pub chat: chat::ChatPane,
    pub runs: runs::RunsPane,
    /// The chat's working folder as a tree.
    pub files: files::FilesPane,
    /// The images opened in tabs, which `Tab::Image` indexes.
    pub images: Vec<std::path::PathBuf>,
    /// The text files `/show` opened, which `Tab::Text` indexes.
    pub texts: Vec<textview::TextFile>,
    /// A tab bar was scrolled to its end for a new tab, which egui_dock
    /// settles only while drawing it: the frame is drawn again.
    pub scrolled: bool,
}

impl Workspace {
    /// A workspace named `name` with the starting layout around terminal
    /// `first`.
    pub fn new(first: TermId, name: String) -> Self {
        Self {
            name,
            dock: initial_layout(first),
            hidden: Vec::new(),
            last_place: Default::default(),
            companions: Default::default(),
            zoomed: None,
            last_terminal: Some(first),
            terminal_place: None,
            editors: Vec::new(),
            chat: chat::ChatPane::new(),
            runs: runs::RunsPane::default(),
            files: files::FilesPane::default(),
            images: Vec::new(),
            texts: Vec::new(),
            scrolled: false,
        }
    }

    /// Add `tab` at the end of the stack at `at`, or of the first stack
    /// when `at` has gone, with its tab bar scrolled to the end, so a new
    /// tab past the bar's right edge is in view (found on Linux).
    fn append(&mut self, at: Option<egui_dock::NodePath>, tab: Tab) {
        match at.and_then(|path| self.dock.leaf_mut(path).ok()) {
            Some(leaf) => leaf.append_tab(tab),
            None => self.dock.push_to_first_leaf(tab),
        }
        let Some(path) = self.dock.find_tab(&tab) else {
            return;
        };
        let node = egui_dock::NodePath {
            surface: path.surface,
            node: path.node,
        };
        if let Ok(leaf) = self.dock.leaf_mut(node) {
            // Past any overflow; egui_dock clamps it to the bar's end
            // (`tab_bar_scroll`), after laying the tabs out with it.
            leaf.scroll = -1.0e6;
            self.scrolled = true;
        }
    }

    /// Bring a tab to the front with the focus: shown again when hidden,
    /// put beside the last terminal (or the first stack) when it isn't in
    /// the dock at all.
    pub fn focus_tab(&mut self, tab: Tab) {
        if self.dock.find_tab(&tab).is_none() && !self.hidden.contains(&tab) {
            let last = self.last_terminal.filter(|id| Tab::Terminal(*id) != tab);
            let beside = last
                .and_then(|id| self.dock.find_tab(&Tab::Terminal(id)))
                .or_else(|| {
                    self.dock
                        .iter_all_tabs()
                        .find(|(_, t)| matches!(t, Tab::Terminal(_)) && **t != tab)
                        .and_then(|(_, t)| self.dock.find_tab(t))
                })
                .map(|p| egui_dock::NodePath {
                    surface: p.surface,
                    node: p.node,
                })
                .or(self.terminal_place);
            self.append(beside, tab);
        }
        self.reveal(tab);
        if let Some(path) = self.dock.find_tab(&tab) {
            _ = self.dock.set_active_tab(path);
            self.dock.set_focused_node_and_surface(egui_dock::NodePath {
                surface: path.surface,
                node: path.node,
            });
        }
    }

    /// Show an image in the Preview stack, in its own tab, or bring its tab
    /// forward if it's open already.
    pub fn open_image(&mut self, path: std::path::PathBuf) {
        let i = match self.images.iter().position(|p| *p == path) {
            Some(i) => i,
            None => {
                self.images.push(path);
                self.images.len() - 1
            }
        };
        self.show_in_preview(Tab::Image(i));
    }

    /// Show a text file `/show` opened in the Preview stack, in its own
    /// tab; a file shown again gets its tab back, with the new text.
    pub fn open_text(&mut self, file: textview::TextFile) {
        let i = match self.texts.iter().position(|f| f.path == file.path) {
            Some(i) => {
                self.texts[i] = file;
                i
            }
            None => {
                self.texts.push(file);
                self.texts.len() - 1
            }
        };
        self.show_in_preview(Tab::Text(i));
    }

    /// Put `tab` in the Preview stack, or where Preview last was, unless
    /// it's open already, and bring it forward.
    pub fn show_in_preview(&mut self, tab: Tab) {
        if self.dock.find_tab(&tab).is_none() {
            let preview = self
                .dock
                .find_tab(&Tab::Preview)
                .map(|p| egui_dock::NodePath {
                    surface: p.surface,
                    node: p.node,
                })
                .or_else(|| self.last_place.get(&Tab::Preview).copied());
            self.append(preview, tab);
        }
        if let Some(path) = self.dock.find_tab(&tab) {
            _ = self.dock.set_active_tab(path);
        }
        self.zoomed = None;
    }

    /// Zoom the focused pane, or the first tab when none has focus yet;
    /// zoomed already, go back to the layout.
    pub fn toggle_zoom(&mut self) {
        self.zoomed = match self.zoomed {
            Some(_) => None,
            None => self
                .dock
                .find_active_focused()
                .map(|(_, tab)| *tab)
                .or_else(|| self.dock.iter_all_tabs().next().map(|(_, tab)| *tab)),
        };
    }

    /// Hide a tab, as its close button does for the chat, preview and
    /// files: it leaves the dock, a stack it leaves empty goes, and its
    /// neighbours take the space. Its pane lives on, and `show` puts it
    /// back where it was (`last_place`).
    pub fn hide(&mut self, tab: Tab) {
        if let Some(path) = self.dock.find_tab(&tab)
            && self.dock.remove_tab(path).is_some()
            && !self.hidden.contains(&tab)
        {
            self.hidden.push(tab);
        }
        if self.zoomed == Some(tab) {
            self.zoomed = None;
        }
    }

    /// Where each tab is now, and which tabs share its stack, so a hidden
    /// one can come back (`show`). Called each frame before the dock is
    /// drawn.
    pub fn remember_places(&mut self) {
        let mut stacks: std::collections::HashMap<egui_dock::NodePath, Vec<Tab>> =
            Default::default();
        for (path, tab) in self.dock.iter_all_tabs() {
            let place = egui_dock::NodePath {
                surface: path.surface,
                node: path.node,
            };
            stacks.entry(place).or_default().push(*tab);
            if matches!(tab, Tab::Terminal(_)) {
                self.terminal_place = Some(place);
            } else {
                self.last_place.insert(*tab, place);
            }
        }
        for tabs in stacks.values() {
            for tab in tabs.iter().filter(|t| !matches!(t, Tab::Terminal(_))) {
                let others = tabs.iter().copied().filter(|t| t != tab).collect();
                self.companions.insert(*tab, others);
            }
        }
    }

    /// Put a hidden tab back where it was, as its stack's active tab with
    /// the focus: into a stack it shared with a tab that's still shown, or,
    /// when it had a stack of its own, as a column of its own again, in
    /// the starting order, Files | Chat | terminals and Preview (closing a
    /// stack's last tab removes the stack, so its old place is gone).
    pub fn show(&mut self, tab: Tab) {
        let companion = self
            .companions
            .get(&tab)
            .into_iter()
            .flatten()
            .find_map(|t| self.dock.find_tab(t));
        let in_main = |t: &Tab| {
            self.dock
                .find_tab(t)
                .filter(|p| p.surface.is_main())
                .map(|p| p.node)
        };
        let chat = in_main(&Tab::Chat);
        let files = in_main(&Tab::Files);
        let terminals = self
            .dock
            .iter_all_tabs()
            .find(|(p, t)| p.surface.is_main() && matches!(t, Tab::Terminal(_) | Tab::Preview))
            .map(|(p, _)| p.node);
        let surface = self.dock.main_surface_mut();
        // Fractions as in `initial_layout`: Files 0.3 of the chat's
        // column, the chat 0.45 of the window beside the terminals. Files
        // without the chat takes the chat's column whole, as hiding the
        // chat gives it, so the chat coming back after it splits it as at
        // the start (found on Linux: at 0.2, Files ended up 70 px wide).
        if let Some(path) = companion {
            let place = egui_dock::NodePath {
                surface: path.surface,
                node: path.node,
            };
            self.append(Some(place), tab);
        } else if let (Tab::Files, Some(right)) = (tab, chat.or(terminals)) {
            let fraction = if chat.is_some() { 0.3 } else { 0.45 };
            surface.split_left(right, fraction, vec![tab]);
        } else if let (Tab::Chat, Some(left)) = (tab, files) {
            surface.split_right(left, 0.3, vec![tab]);
        } else if let (Tab::Chat, Some(right)) = (tab, terminals) {
            surface.split_left(right, 0.45, vec![tab]);
        } else {
            let place = self.last_place.get(&tab).copied();
            self.append(place, tab);
        }
        if let Some(path) = self.dock.find_tab(&tab) {
            _ = self.dock.set_active_tab(path);
            self.dock.set_focused_node_and_surface(egui_dock::NodePath {
                surface: path.surface,
                node: path.node,
            });
        }
    }

    /// Bring a tab to the front, hidden or not, without taking the focus
    /// from the pane that has it.
    pub fn reveal(&mut self, tab: Tab) {
        if let Some(i) = self.hidden.iter().position(|t| *t == tab) {
            self.hidden.remove(i);
            let focused = self.dock.focused_leaf();
            self.show(tab);
            if let Some(path) = focused {
                self.dock.set_focused_node_and_surface(path);
            }
        } else if let Some(path) = self.dock.find_tab(&tab) {
            _ = self.dock.set_active_tab(path);
        }
        if self.zoomed.is_some_and(|z| z != tab) {
            self.zoomed = None;
        }
    }
}
