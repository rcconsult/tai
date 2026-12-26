//! tai-gui: the egui prototype of ADR 0011.
//!
//! One eframe window on wgpu with two tab stacks (egui_dock): chat beside a
//! terminal and preview stack. The terminal is a libghostty-vt pane on
//! tai's pty (step 2); chat holds a conversation with the engine; preview
//! shows the runs `/run` starts (`runs.rs`). Build and run with
//! `scripts/cargo.sh run --features gui --bin tai-gui`.
//!
//! wgpu's validation: egui-wgpu creates the instance with
//! `InstanceFlags::from_build_config().with_env()` (egui-wgpu 0.36.2,
//! `src/setup.rs`), so `VALIDATION_INDIRECT_CALL` is on and
//! `WGPU_VALIDATION_INDIRECT_CALL=0` turns it off. On Intel Macs tai turns
//! it off unless that variable is set (ADR 0011 decision 3). Debug builds
//! also turn on full validation, so measure in release.

use eframe::egui;
use egui_dock::{
    DockArea, DockState, NodeIndex, Style, TabStyle, TabViewer, tab_viewer::OnCloseResponse,
};

// Modules shared with the macroquad build. Each is compiled into both
// binaries; tai-gui uses only part of some.
#[path = "../../appearance.rs"]
mod appearance;
#[path = "../../cells.rs"]
#[allow(dead_code)]
mod cells;
#[path = "../../config.rs"]
mod config;
#[path = "../../discovery.rs"]
mod discovery;
#[path = "../../fonts.rs"]
#[allow(dead_code)]
mod fonts;
#[path = "../../grapheme.rs"]
mod grapheme;
#[path = "../../identity.rs"]
mod identity;
#[cfg(unix)]
#[path = "../../locale.rs"]
mod locale;
#[path = "../../placeholders.rs"]
mod placeholders;
#[cfg(windows)]
#[path = "../../pty_windows.rs"]
#[allow(dead_code)]
mod pty;
#[cfg(unix)]
#[path = "../../pty_unix.rs"]
#[allow(dead_code)]
mod pty;
#[path = "../../pty_input.rs"]
mod pty_input;
#[path = "../../selection.rs"]
mod selection;
#[path = "../../shell_integration.rs"]
#[cfg_attr(windows, allow(dead_code))]
mod shell_integration;
#[path = "../../shortcuts.rs"]
#[allow(dead_code)]
mod shortcuts;
#[path = "../../sixel.rs"]
mod sixel;
#[path = "../../term/mod.rs"]
mod term;
#[path = "../../theme.rs"]
mod theme;

mod aliases;
mod answer_images;
mod attach;
mod chat;
mod editor;
mod engine;
mod files;
mod gpu;
mod grammar;
mod history;
#[cfg(target_os = "macos")]
mod macos_quit;
mod opener;
mod paste;
mod pdfview;
mod ppxai;
mod runs;
mod sessions;
mod terminal;
mod textview;
mod workspace;

use aliases::{Alias, TermId};
// The pty modules size the pseudo terminal from `crate::Dimensions`.
use terminal::{Dimensions, TerminalPane};

type Terminals = aliases::Terminals<TerminalPane>;

/// The UI's proportional font (fonts/README.md). Only tai-gui uses it.
const INTER_BYTES: &[u8] = include_bytes!("../../../fonts/Inter-Regular.ttf");

/// Whether wgpu's indirect-call validation starts off: on Intel Macs, when
/// WGPU_VALIDATION_INDIRECT_CALL isn't set (ADR 0011 decision 3). An x86_64
/// build under Rosetta also counts; the check it skips is a safety net, not
/// something tai relies on.
fn indirect_validation_off_by_default() -> bool {
    cfg!(all(target_os = "macos", target_arch = "x86_64"))
        && std::env::var_os("WGPU_VALIDATION_INDIRECT_CALL").is_none()
}

/// What a tab shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Tab {
    Chat,
    /// A terminal, by its internal ID (ADR 0013).
    Terminal(TermId),
    Preview,
    /// An image opened from an answer or by `/show`, by its index in
    /// `App::images`.
    Image(usize),
    /// A text file `/show` opened, by its index in `App::texts`.
    Text(usize),
    /// The chat's working folder as a tree (`files.rs`).
    Files,
}

impl Tab {
    /// The tab's title; a terminal's comes from its aliases.
    fn title(self, terminals: &Terminals) -> String {
        match self {
            Tab::Chat => "Chat".into(),
            Tab::Terminal(id) => terminals.title(id),
            Tab::Preview => "Preview".into(),
            Tab::Files => "Files".into(),
            Tab::Image(_) => "Image".into(),
            Tab::Text(_) => "File".into(),
        }
    }
}

/// The starting layout: chat on the left; the first terminal and preview
/// stacked on the right, so rotating between them can be tried.
fn initial_layout(first: TermId) -> DockState<Tab> {
    let mut dock = DockState::new(vec![Tab::Chat]);
    let [chat, _] = dock.main_surface_mut().split_right(
        NodeIndex::root(),
        0.45,
        vec![Tab::Terminal(first), Tab::Preview],
    );
    // The Files pane at the left, narrow, as the web app's sidebar.
    dock.main_surface_mut()
        .split_left(chat, 0.3, vec![Tab::Files]);
    dock
}

/// What a terminal tab's right-click menu asked for. egui_dock's own
/// menu items follow tai's: Eject, and Close, which goes through
/// `on_close` as the tab's close button does.
enum TabAction {
    Rename(TermId),
}

struct Panes<'a> {
    terminals: &'a mut Terminals,
    chat: &'a mut chat::ChatPane,
    runs: &'a mut runs::RunsPane,
    files: &'a mut files::FilesPane,
    engine: &'a engine::Engine,
    history: &'a mut history::History,
    images: &'a [std::path::PathBuf],
    texts: &'a mut [textview::TextFile],
    /// Tabs closed this frame; the app keeps them to show again.
    closed: Vec<Tab>,
    /// Terminals closed this frame, whose shells end.
    ended: Vec<TermId>,
    /// A terminal whose tab was closed while it was busy: the app asks
    /// first.
    confirm: Option<TermId>,
    action: Option<TabAction>,
}

impl TabViewer for Panes<'_> {
    type Tab = Tab;

    fn id(&mut self, tab: &mut Tab) -> egui::Id {
        egui::Id::new(*tab)
    }

    fn title(&mut self, tab: &mut Tab) -> egui::WidgetText {
        match tab {
            Tab::Image(i) => self
                .images
                .get(*i)
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Image".into())
                .into(),
            Tab::Text(i) => self
                .texts
                .get(*i)
                .map_or_else(|| "File".into(), textview::TextFile::title)
                .into(),
            tab => tab.title(self.terminals).into(),
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, tab: &mut Tab) {
        match tab {
            Tab::Terminal(id) => match self.terminals.pane_mut(*id) {
                Some(terminal) => terminal.ui(ui),
                None => {
                    ui.label("The terminal didn't start; see the log.");
                }
            },
            Tab::Chat => self.chat.ui(ui, self.engine, self.history),
            Tab::Preview => self.runs.ui(ui, &mut self.chat.images),
            Tab::Files => self.files.ui(
                ui,
                self.chat.client(),
                self.chat.folder(),
                self.chat.engine_down(),
            ),
            Tab::Image(i) => match self.images.get(*i) {
                Some(path) => answer_images::show_file(ui, path),
                None => {
                    ui.label("No image.");
                }
            },
            Tab::Text(i) => match self.texts.get_mut(*i) {
                Some(file) => file.ui(ui),
                None => {
                    ui.label("No file.");
                }
            },
        }
    }

    // A terminal's tab shows its shell's folder on hover.
    fn on_tab_button(&mut self, tab: &mut Tab, response: &egui::Response) {
        if let Tab::Terminal(id) = *tab
            && let Some(terminal) = self.terminals.pane(id)
            && let Some(folder) = terminal.folder()
        {
            response.clone().on_hover_text(folder.to_string_lossy());
        }
    }

    // A terminal's tab is renamed from its right-click menu.
    fn context_menu(&mut self, ui: &mut egui::Ui, tab: &mut Tab, _path: egui_dock::NodePath) {
        if let Tab::Terminal(id) = *tab
            && ui.button("Rename…").clicked()
        {
            self.action = Some(TabAction::Rename(id));
            ui.close();
        }
    }

    // The terminal draws to its own edges.
    fn clear_background(&self, tab: &Tab) -> bool {
        !matches!(tab, Tab::Terminal(_))
    }

    // Without the dock's margin around it, so the terminal's padding,
    // which takes a full-screen app's colours, reaches the tab's edges.
    fn tab_style_override(&self, tab: &Tab, global: &TabStyle) -> Option<TabStyle> {
        matches!(tab, Tab::Terminal(_)).then(|| {
            let mut style = global.clone();
            style.tab_body.inner_margin = egui::Margin::ZERO;
            style
        })
    }

    // Every pane scrolls itself.
    fn scroll_bars(&self, _tab: &Tab) -> [bool; 2] {
        [false, false]
    }

    // Closing chat's or preview's tab hides it: its pane lives on in the
    // app and View > Show puts it back. Closing a terminal's tab ends its
    // shell (ADR 0013 decision 2).
    fn is_closeable(&self, _tab: &Tab) -> bool {
        true
    }

    fn on_close(&mut self, tab: &mut Tab) -> OnCloseResponse {
        match *tab {
            // An image or file tab just closes; answers and /show open it
            // again.
            Tab::Image(_) | Tab::Text(_) => {}
            // A busy terminal asks first, as Ghostty's
            // confirm-close-surface does.
            Tab::Terminal(id) if self.terminals.pane(id).is_some_and(TerminalPane::busy) => {
                self.confirm = Some(id);
                return OnCloseResponse::Ignore;
            }
            Tab::Terminal(id) => self.ended.push(id),
            tab => self.closed.push(tab),
        }
        OnCloseResponse::Close
    }
}

/// Quit: Cmd+Q on macOS and Ctrl+Shift+Q elsewhere, as in Ghostty
/// (src/config/Config.zig at 108cacb1). egui's own quit shortcut,
/// Command+Q, is Ctrl+Q off macOS, which belongs to the terminal (vim's
/// block selection, emacs' quoted insert, micro's quit), and egui checks it
/// only after the panes have sent it on; so it's turned off at startup and
/// this one is taken before any pane sees the keys (popos-tai).
const QUIT: egui::KeyboardShortcut = egui::KeyboardShortcut::new(
    if cfg!(target_os = "macos") {
        egui::Modifiers::COMMAND
    } else {
        egui::Modifiers::CTRL.plus(egui::Modifiers::SHIFT)
    },
    egui::Key::Q,
);

/// New terminal: Cmd+T on macOS and Ctrl+Shift+T elsewhere, Ghostty's
/// new-tab keys (src/config/Config.zig at 108cacb1). Taken before any pane
/// sees the keys, as QUIT is, so the shell doesn't get it.
const NEW_TERMINAL: egui::KeyboardShortcut = egui::KeyboardShortcut::new(
    if cfg!(target_os = "macos") {
        egui::Modifiers::COMMAND
    } else {
        egui::Modifiers::CTRL.plus(egui::Modifiers::SHIFT)
    },
    egui::Key::T,
);

/// The next theme: tai's key too (src/shortcuts.rs). Taken before any pane
/// sees the keys, as QUIT is.
const NEXT_THEME: egui::KeyboardShortcut = egui::KeyboardShortcut::new(
    if cfg!(target_os = "macos") {
        egui::Modifiers::COMMAND.plus(egui::Modifiers::SHIFT)
    } else {
        egui::Modifiers::CTRL.plus(egui::Modifiers::SHIFT)
    },
    egui::Key::L,
);

/// The chord that zooms the focused pane to the whole window and back, as
/// in WezTerm (Ctrl+Shift+Z) and tmux (prefix z). Ctrl on every platform,
/// as WezTerm does on macOS, since Cmd+Shift+Z is Redo there.
fn zoom_chord(i: &mut egui::InputState) -> bool {
    let mods = egui::Modifiers {
        ctrl: true,
        shift: true,
        ..Default::default()
    };
    i.consume_key(mods, egui::Key::Z)
}

/// What a workspace key asked for (ADR 0016 decision 4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WorkspaceKey {
    /// Ctrl+Alt+1…9: the workspace with that number.
    Go(usize),
    /// Ctrl+Alt+PageUp, and Cmd+Ctrl+Left on macOS.
    Previous,
    /// Ctrl+Alt+PageDown, and Cmd+Ctrl+Right on macOS.
    Next,
    /// Ctrl+Alt+N.
    New,
}

/// Take this frame's workspace key out of `events`, before any pane sees
/// it: Ctrl+Alt with a digit, PageUp, PageDown or N (Cmd+Ctrl on macOS,
/// with Left and Right too, as laptops have no PageUp). A chord that types
/// text is text, not a workspace key: AltGr arrives as Ctrl+Alt on
/// Windows, and on Swiss French, German or Slovak layouts it types `@`,
/// `{`, `~` on the digits; egui-winit sends that text as the next event.
/// The key's repeats are taken too, and do nothing; its release reaches no
/// program, since its press didn't (src/term/keys.rs).
fn take_workspace_key(events: &mut Vec<egui::Event>, macos: bool) -> Option<WorkspaceKey> {
    let chord = |m: &egui::Modifiers| {
        if macos {
            m.mac_cmd && m.ctrl && !m.alt && !m.shift
        } else {
            m.ctrl && m.alt && !m.shift && !m.mac_cmd
        }
    };
    let which = |key: egui::Key| {
        use egui::Key as K;
        Some(match key {
            K::Num1 => WorkspaceKey::Go(1),
            K::Num2 => WorkspaceKey::Go(2),
            K::Num3 => WorkspaceKey::Go(3),
            K::Num4 => WorkspaceKey::Go(4),
            K::Num5 => WorkspaceKey::Go(5),
            K::Num6 => WorkspaceKey::Go(6),
            K::Num7 => WorkspaceKey::Go(7),
            K::Num8 => WorkspaceKey::Go(8),
            K::Num9 => WorkspaceKey::Go(9),
            K::PageUp => WorkspaceKey::Previous,
            K::PageDown => WorkspaceKey::Next,
            K::ArrowLeft if macos => WorkspaceKey::Previous,
            K::ArrowRight if macos => WorkspaceKey::Next,
            K::N => WorkspaceKey::New,
            _ => return None,
        })
    };
    let mut taken = None;
    let mut i = 0;
    while i < events.len() {
        let found = match &events[i] {
            egui::Event::Key {
                key,
                pressed: true,
                repeat,
                modifiers,
                ..
            } if chord(modifiers) => which(*key).map(|k| (k, *repeat)),
            _ => None,
        };
        let types_text = matches!(events.get(i + 1), Some(egui::Event::Text(_)));
        match found {
            Some((key, repeat)) if !types_text => {
                events.remove(i);
                if !repeat && taken.is_none() {
                    taken = Some(key);
                }
            }
            _ => i += 1,
        }
    }
    taken
}

/// Frames per second and what asked for them, logged when
/// `TAI_FRAME_STATS=1`, for ADR 0011's measurements.
struct FrameStats {
    since: std::time::Instant,
    frames: u32,
    busy: std::time::Duration,
    max: std::time::Duration,
    causes: std::collections::BTreeMap<String, u32>,
}

impl FrameStats {
    fn new() -> Option<Self> {
        (std::env::var("TAI_FRAME_STATS").as_deref() == Ok("1")).then(|| Self {
            since: std::time::Instant::now(),
            frames: 0,
            busy: std::time::Duration::ZERO,
            max: std::time::Duration::ZERO,
            causes: Default::default(),
        })
    }

    fn record(&mut self, ctx: &egui::Context, busy: std::time::Duration) {
        self.frames += 1;
        self.busy += busy;
        self.max = self.max.max(busy);
        for cause in ctx.repaint_causes() {
            *self
                .causes
                .entry(format!("{}:{}", cause.file, cause.line))
                .or_default() += 1;
        }
        if self.since.elapsed() >= std::time::Duration::from_secs(1) {
            tracing::info!(
                "frames: {} in {:.2} s, ui time avg {:.2} max {:.2} ms; repaint causes: {:?}",
                self.frames,
                self.since.elapsed().as_secs_f32(),
                self.busy.as_secs_f32() * 1000.0 / self.frames as f32,
                self.max.as_secs_f32() * 1000.0,
                self.causes
            );
            *self = Self {
                since: std::time::Instant::now(),
                frames: 0,
                busy: std::time::Duration::ZERO,
                max: std::time::Duration::ZERO,
                causes: Default::default(),
            };
        }
    }
}

/// A workspace's name being edited in the strip.
struct WsRename {
    index: usize,
    text: String,
    /// The box has taken the focus, with its text selected.
    started: bool,
}

/// A terminal tab's rename box.
struct Rename {
    id: TermId,
    text: String,
    error: Option<String>,
    /// The text box has taken the focus once.
    focused: bool,
}

struct App {
    /// The workspaces (ADR 0016), in the strip's order: each one's
    /// layout, chat, runs, and the tabs it opened.
    workspaces: Vec<workspace::Workspace>,
    /// The workspace shown.
    active: usize,
    /// A workspace being renamed in the strip.
    ws_rename: Option<WsRename>,
    /// The chat box's prompt history, one for the window.
    history: history::History,
    /// View > Sessions…, while open.
    sessions: Option<sessions::SessionsWindow>,
    /// A workspace with busy terminals whose close waits for the user's yes.
    confirm_close_ws: Option<usize>,
    stats: Option<FrameStats>,
    /// The terminals by ID, with their aliases. A pane is None when its
    /// shell didn't start.
    terminals: Terminals,
    /// A busy terminal whose tab was closed, waiting for the user's yes.
    confirm_close: Option<TermId>,
    /// The rename box a terminal tab's menu opened.
    renaming: Option<Rename>,
    /// The busy terminals' titles, while the question before quitting is
    /// up.
    confirm_quit: Option<Vec<String>>,
    /// The user said quit: the next close request goes through.
    quit_confirmed: bool,
    /// macOS: the app menu's Quit now closes the window (macos_quit.rs).
    #[cfg(target_os = "macos")]
    quit_rerouted: bool,
    /// The desktop's light or dark setting. None until it decides.
    desktop: Option<appearance::Desktop>,
    /// Whether the terminals have the dark theme's colours.
    shown_dark: bool,
    /// The look the window was told to have, and the OS's then.
    window_told: Option<(egui::SystemTheme, Option<egui::Theme>)>,
    engine: engine::Engine,
}

impl App {
    /// Bring everything to the theme in use: the desktop's while it
    /// decides, else the config's or the user's choice (ADR 0017).
    fn show_theme(&mut self, ctx: &egui::Context) {
        use config::WindowTheme;
        if theme::current().window == WindowTheme::System {
            let desktop = self.desktop.get_or_insert_with(|| {
                let ctx = ctx.clone();
                appearance::Desktop::new(move || ctx.request_repaint())
            });
            // Asked on every frame: egui draws one when the OS says its
            // setting changed (Windows, macOS), and none while idle.
            if let Some(dark) = desktop.is_dark(std::time::Duration::ZERO) {
                theme::follow(dark);
            }
        }
        let theme = theme::current();
        ctx.set_theme(if theme.dark {
            egui::Theme::Dark
        } else {
            egui::Theme::Light
        });
        // The title bar. While the desktop decides it's left to the OS, as
        // winit reports the OS's changes only then on macOS; on Linux the
        // window is told, as winit doesn't know the desktop's setting.
        let window = match theme.window {
            WindowTheme::System if cfg!(any(windows, target_os = "macos")) => {
                egui::SystemTheme::SystemDefault
            }
            _ if theme.dark => egui::SystemTheme::Dark,
            _ => egui::SystemTheme::Light,
        };
        // Again when the OS's setting changes: on Windows winit then gives
        // the title bar the OS's look, whatever it was told.
        let told = Some((window, ctx.system_theme()));
        if self.window_told != told {
            self.window_told = told;
            ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(window));
        }
        if self.shown_dark != theme.dark {
            self.shown_dark = theme.dark;
            for terminal in self.terminals.panes_mut() {
                terminal.theme_changed();
            }
        }
    }

    /// `/terminal [alias]`, or a command to type into a terminal (ppxai's
    /// `open_terminal` and `run_shell`), from workspace `w`'s chat, for the
    /// terminal the alias names, or the one that last had the focus in `w`
    /// (ADR 0013 decision 3). Aliases are window-wide (ADR 0016 decision
    /// 2): a terminal another workspace holds is brought forward there, and
    /// that workspace is shown when `w` is the one shown. A running shell
    /// is brought forward where it is; one that has exited, or never
    /// started, is started again in the folder the request names; an
    /// alias no terminal holds gets a new terminal in `w`.
    fn open_terminal(&mut self, w: usize, request: chat::TerminalRequest, ctx: &egui::Context) {
        let before = self.workspaces[w]
            .last_terminal
            .filter(|id| self.terminals.contains(*id));
        let (id, new) = match request.name.as_deref().map(Alias::parse) {
            _ if request.new => (self.terminals.add(None, None, None), true),
            Some(Err(why)) => {
                self.workspaces[w]
                    .chat
                    .note(format!("No terminal opened: {why}."));
                return;
            }
            Some(Ok(alias)) => match self.terminals.find(&alias) {
                Some(id) => (id, false),
                None => (self.terminals.add_for(&alias, None), true),
            },
            None => match before.or_else(|| self.terminals_in(w).first().copied()) {
                Some(id) => (id, false),
                None => (self.terminals.add(None, None, None), true),
            },
        };
        let home = if new {
            w
        } else {
            self.workspace_of(id).unwrap_or(w)
        };
        self.workspaces[home].last_terminal = Some(id);
        if request.run && new {
            self.workspaces[home].editors.push((id, before));
        }
        let running = self.terminals.pane(id).is_some_and(|t| !t.exited());
        if !running && !self.start_terminal(w, id, request.cwd.as_deref(), ctx) {
            // A new terminal that didn't start doesn't keep its alias.
            if new {
                self.terminals.remove(id);
            }
            return;
        }
        let title = self.terminals.title(id);
        let Some(terminal) = self.terminals.pane_mut(id) else {
            return;
        };
        match request.command {
            Some(command) => match terminal.type_command(&command, request.run) {
                Ok(true) => {}
                Ok(false) => self.workspaces[w].chat.note(format!(
                    "{title} isn't at its prompt, so this wasn't typed there: `{command}`"
                )),
                Err(e) => {
                    tracing::warn!("typing a command: {e}");
                    self.workspaces[w]
                        .chat
                        .note(format!("Run in {title}: `{command}`"));
                }
            },
            None => terminal.focus(),
        }
        self.workspaces[home].focus_tab(Tab::Terminal(id));
        // The user's own chat brings the terminal's workspace forward; a
        // chat in the background doesn't move the user.
        if w == self.active {
            self.switch_to(home);
        }
    }

    /// Carry out what workspace `w`'s Files pane asked for: its commands
    /// run in its chat, as if typed.
    fn file_action(&mut self, w: usize, action: files::FileAction, ctx: &egui::Context) {
        use files::FileAction as A;
        let ws = &mut self.workspaces[w];
        match action {
            A::Show(path) => ws.chat.run_command(format!("/show {path}"), ctx),
            A::OpenDocument(path) => match opener::open(&path) {
                Ok(()) => ws
                    .chat
                    .note(format!("Opened {} in the system's app", path.display())),
                Err(why) => ws.chat.note(why),
            },
            A::Edit(path) => ws.chat.run_command(format!("/edit {path}"), ctx),
            A::Cd(path) => ws.chat.run_command(format!("/cd {path}"), ctx),
            A::Reference(reference) => {
                ws.chat.add_reference(&reference);
                ws.focus_tab(Tab::Chat);
            }
            A::Attach(path) => {
                ws.chat.attach_paths([path]);
                ws.focus_tab(Tab::Chat);
            }
            A::Terminal(folder) => {
                let request = chat::TerminalRequest {
                    cwd: Some(folder),
                    command: None,
                    name: None,
                    run: false,
                    new: true,
                };
                self.open_terminal(w, request, ctx);
            }
        }
    }

    /// View > New terminal: a shell in the conversation's folder, in a tab
    /// beside the terminal that last had the focus.
    fn new_terminal(&mut self, ctx: &egui::Context) {
        let w = self.active;
        let id = self.terminals.add(None, None, None);
        let folder = self.workspaces[w].chat.folder().map(str::to_string);
        if !self.start_terminal(w, id, folder.as_deref(), ctx) {
            self.terminals.remove(id);
            return;
        }
        if let Some(terminal) = self.terminals.pane_mut(id) {
            terminal.focus();
        }
        self.workspaces[w].focus_tab(Tab::Terminal(id));
    }

    /// Start a shell for terminal `id`, in `cwd` or tai-gui's own folder.
    /// Says so in workspace `w`'s chat when it fails.
    fn start_terminal(
        &mut self,
        w: usize,
        id: TermId,
        cwd: Option<&str>,
        ctx: &egui::Context,
    ) -> bool {
        let cwd = cwd.map(std::path::Path::new);
        match fonts::Coverage::new()
            .map_err(Into::into)
            .and_then(|coverage| TerminalPane::new(coverage, ctx.clone(), cwd))
        {
            Ok(terminal) => {
                // A restarted shell's old pane, exited, goes with it.
                if let Some(old) = self.terminals.remove_pane(id) {
                    old.close();
                }
                self.terminals.set_pane(id, terminal);
                true
            }
            Err(e) => {
                tracing::error!("the terminal didn't start: {e}");
                self.workspaces[w]
                    .chat
                    .note(format!("The terminal didn't start: {e}"));
                false
            }
        }
    }

    /// Close a terminal: its tab goes from whichever workspace holds it,
    /// its shell ends off the UI thread and its aliases are free again.
    fn end_terminal(&mut self, id: TermId) {
        for ws in &mut self.workspaces {
            if let Some(path) = ws.dock.find_tab(&Tab::Terminal(id)) {
                ws.dock.remove_tab(path);
            }
            if ws.zoomed == Some(Tab::Terminal(id)) {
                ws.zoomed = None;
            }
            if ws.last_terminal == Some(id) {
                ws.last_terminal = None;
            }
        }
        if let Some(pane) = self.terminals.remove(id) {
            // Dropping the pane closes the pseudo console on the UI
            // thread; logged to see that it doesn't hold the window.
            let started = std::time::Instant::now();
            pane.close();
            tracing::info!("closed a terminal in {:?}", started.elapsed());
        }
    }

    /// The terminals workspace `w` holds: its terminal tabs, and its
    /// editors' terminals.
    fn terminals_in(&self, w: usize) -> Vec<TermId> {
        let ws = &self.workspaces[w];
        let mut ids: Vec<TermId> = ws
            .dock
            .iter_all_tabs()
            .filter_map(|(_, tab)| match tab {
                Tab::Terminal(id) => Some(*id),
                _ => None,
            })
            .collect();
        for (id, _) in &ws.editors {
            if !ids.contains(id) {
                ids.push(*id);
            }
        }
        ids
    }

    /// The workspace that holds terminal `id`, if any does.
    fn workspace_of(&self, id: TermId) -> Option<usize> {
        (0..self.workspaces.len()).find(|&w| self.terminals_in(w).contains(&id))
    }

    /// Show workspace `k`. The one left loses the keyboard (ADR 0016
    /// decision 6): its terminals end any composition and forget held
    /// keys.
    fn switch_to(&mut self, k: usize) {
        if k == self.active || k >= self.workspaces.len() {
            return;
        }
        for id in self.terminals_in(self.active) {
            if let Some(terminal) = self.terminals.pane_mut(id) {
                terminal.blur();
            }
        }
        self.active = k;
        self.ws_rename = None;
    }

    /// A new workspace after the others, with the starting layout and a
    /// shell, in the folder of the workspace shown (ADR 0016 decision 5).
    fn new_workspace(&mut self, ctx: &egui::Context) {
        let from = self.active;
        let folder = self.workspaces[from].chat.folder().map(str::to_string);
        let id = self.terminals.add(None, None, None);
        if !self.start_terminal(from, id, folder.as_deref(), ctx) {
            self.terminals.remove(id);
            return;
        }
        let name = (1..)
            .map(|n| format!("Workspace {n}"))
            .find(|name| !self.workspaces.iter().any(|ws| &ws.name == name))
            .unwrap_or_default();
        let mut ws = workspace::Workspace::new(id, name);
        ws.chat.start_in(folder);
        self.workspaces.push(ws);
        self.switch_to(self.workspaces.len() - 1);
        if let Some(terminal) = self.terminals.pane_mut(id) {
            terminal.focus();
        }
    }

    /// Close workspace `k`, asking first when one of its terminals is busy
    /// (ADR 0013's rule). The last workspace stays.
    fn close_workspace(&mut self, k: usize) {
        if self.workspaces.len() < 2 || k >= self.workspaces.len() {
            return;
        }
        let busy = self
            .terminals_in(k)
            .into_iter()
            .any(|id| self.terminals.pane(id).is_some_and(TerminalPane::busy));
        if busy {
            self.confirm_close_ws = Some(k);
        } else {
            self.end_workspace(k);
        }
    }

    /// Close workspace `k` now: its shells end, its runs' watchers stop,
    /// and its chat's slot is left for ppxai to drop.
    fn end_workspace(&mut self, k: usize) {
        if self.workspaces.len() < 2 || k >= self.workspaces.len() {
            return;
        }
        for id in self.terminals_in(k) {
            self.end_terminal(id);
        }
        self.workspaces[k].runs.stop();
        self.workspaces.remove(k);
        if self.active > k || self.active >= self.workspaces.len() {
            self.active = self.active.saturating_sub(1);
        }
        self.ws_rename = None;
    }

    /// The workspace strip (ADR 0016 decision 3): a tab per workspace,
    /// double-click to rename, × to close, + for a new one.
    fn workspace_strip(&mut self, ui: &mut egui::Ui) {
        let mut switch = None;
        let mut close = None;
        let mut new = false;
        // A rename that ended: the workspace, and its new name (None when
        // cancelled).
        let mut renamed: Option<(usize, Option<String>)> = None;
        let mut start_rename = None;
        let several = self.workspaces.len() > 1;
        egui::Panel::top("workspace-strip").show(ui, |ui| {
            ui.horizontal(|ui| {
                for (i, ws) in self.workspaces.iter().enumerate() {
                    match &mut self.ws_rename {
                        Some(rename) if rename.index == i => {
                            let edit = ui.add(
                                egui::TextEdit::singleline(&mut rename.text).desired_width(120.0),
                            );
                            if !rename.started {
                                // Selected, so typing replaces the old name.
                                edit.request_focus();
                                select_all(ui.ctx(), edit.id, &rename.text);
                                rename.started = true;
                            } else if edit.lost_focus() {
                                let (enter, escape) = ui.input(|i| {
                                    (
                                        i.key_pressed(egui::Key::Enter),
                                        i.key_pressed(egui::Key::Escape),
                                    )
                                });
                                // The Enter or Escape is the box's, not the
                                // terminal's that takes the focus back this
                                // frame (an Escape there makes the shell
                                // read the next key as Alt+key).
                                ui.input_mut(|i| {
                                    if enter {
                                        i.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
                                    }
                                    if escape {
                                        i.consume_key(egui::Modifiers::NONE, egui::Key::Escape);
                                    }
                                });
                                let name = rename.text.trim().to_string();
                                renamed = Some((i, (!escape && !name.is_empty()).then_some(name)));
                            }
                        }
                        _ => {
                            let tab = ui.selectable_label(i == self.active, &ws.name);
                            if tab.double_clicked() {
                                start_rename = Some(i);
                            } else if tab.clicked() {
                                switch = Some(i);
                            }
                        }
                    }
                    if several
                        && ui
                            .small_button("×")
                            .on_hover_text(format!("Close {}", ws.name))
                            .clicked()
                    {
                        close = Some(i);
                    }
                    ui.separator();
                }
                if ui.button("+").on_hover_text("New workspace").clicked() {
                    new = true;
                }
            });
        });
        if let Some((i, name)) = renamed {
            self.ws_rename = None;
            if let Some(name) = name
                && let Some(ws) = self.workspaces.get_mut(i)
            {
                ws.name = name;
            }
        }
        if let Some(i) = start_rename {
            self.ws_rename = Some(WsRename {
                index: i,
                text: self.workspaces[i].name.clone(),
                started: false,
            });
        }
        if let Some(i) = switch {
            self.switch_to(i);
        }
        if let Some(i) = close {
            self.close_workspace(i);
        }
        if new {
            self.new_workspace(ui.ctx());
        }
    }

    /// The questions before a busy terminal closes and before quitting,
    /// and the rename box.
    fn dialogs(&mut self, ctx: &egui::Context) {
        if let Some(busy) = &self.confirm_quit {
            let mut answer = None;
            let modal = egui::Modal::new(egui::Id::new("confirm-quit")).show(ctx, |ui| {
                ui.strong("Quit tai?");
                ui.label(format!(
                    "These terminals may be running a command: {}. Quitting \
                     ends their shells and everything running in them.",
                    busy.join(", ")
                ));
                ui.horizontal(|ui| {
                    // Enter answers with the action, as a dialog's default
                    // button does; Escape cancels (Modal::should_close).
                    if ui.button("Quit").clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter))
                    {
                        answer = Some(true);
                    }
                    if ui.button("Cancel").clicked() {
                        answer = Some(false);
                    }
                });
            });
            if modal.should_close() && answer.is_none() {
                answer = Some(false);
            }
            match answer {
                Some(true) => {
                    self.confirm_quit = None;
                    self.quit_confirmed = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                Some(false) => self.confirm_quit = None,
                None => {}
            }
        }
        if let Some(id) = self.confirm_close {
            let title = self.terminals.title(id);
            let mut answer = None;
            let modal = egui::Modal::new(egui::Id::new("confirm-close-terminal")).show(ctx, |ui| {
                ui.strong(format!("Close {title}?"));
                ui.label(
                    "Its shell may be running a command. Closing ends the shell \
                     and everything running in it.",
                );
                ui.horizontal(|ui| {
                    if ui.button("Close").clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter))
                    {
                        answer = Some(true);
                    }
                    if ui.button("Cancel").clicked() {
                        answer = Some(false);
                    }
                });
            });
            if modal.should_close() && answer.is_none() {
                answer = Some(false);
            }
            match answer {
                Some(true) => {
                    self.confirm_close = None;
                    self.end_terminal(id);
                }
                Some(false) => self.confirm_close = None,
                None => {}
            }
        }
        if let Some(k) = self.confirm_close_ws {
            let name = self
                .workspaces
                .get(k)
                .map_or_else(String::new, |ws| ws.name.clone());
            let mut answer = None;
            let modal =
                egui::Modal::new(egui::Id::new("confirm-close-workspace")).show(ctx, |ui| {
                    ui.strong(format!("Close {name}?"));
                    ui.label(
                        "Some of its terminals may be running a command. Closing \
                     the workspace ends their shells and everything running in them.",
                    );
                    ui.horizontal(|ui| {
                        if ui.button("Close").clicked()
                            || ui.input(|i| i.key_pressed(egui::Key::Enter))
                        {
                            answer = Some(true);
                        }
                        if ui.button("Cancel").clicked() {
                            answer = Some(false);
                        }
                    });
                });
            if modal.should_close() && answer.is_none() {
                answer = Some(false);
            }
            match answer {
                Some(true) => {
                    self.confirm_close_ws = None;
                    self.end_workspace(k);
                }
                Some(false) => self.confirm_close_ws = None,
                None => {}
            }
        }
        if let Some(rename) = &mut self.renaming {
            let title = self.terminals.title(rename.id);
            let mut done = None;
            let modal = egui::Modal::new(egui::Id::new("rename-terminal")).show(ctx, |ui| {
                ui.strong(format!("Rename {title}"));
                ui.weak(
                    "A name (lowercase letters, digits and -, with a letter), \
                     or a number to renumber it; empty takes the name away.",
                );
                let edit = ui.text_edit_singleline(&mut rename.text);
                if !rename.focused {
                    edit.request_focus();
                    // Selected, so a retry after a refusal replaces the
                    // refused text instead of adding to it (popos-tai).
                    select_all(ui.ctx(), edit.id, &rename.text);
                    rename.focused = true;
                }
                let entered = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if let Some(error) = &rename.error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
                ui.horizontal(|ui| {
                    if ui.button("Rename").clicked() || entered {
                        done = Some(true);
                    }
                    if ui.button("Cancel").clicked() {
                        done = Some(false);
                    }
                });
            });
            if modal.should_close() && done.is_none() {
                done = Some(false);
            }
            match done {
                Some(true) => {
                    let text = rename.text.trim();
                    let done = match Alias::parse(text) {
                        _ if text.is_empty() => self.terminals.rename(rename.id, None),
                        Ok(Alias::Number(n)) => self.terminals.renumber(rename.id, n),
                        Ok(Alias::Name(name)) => self.terminals.rename(rename.id, Some(&name)),
                        Err(why) => Err(why),
                    };
                    match done {
                        Ok(()) => self.renaming = None,
                        Err(why) => {
                            rename.error = Some(why);
                            // Enter took the focus from the box: give it
                            // back, so the next try can be typed.
                            rename.focused = false;
                        }
                    }
                }
                Some(false) => self.renaming = None,
                None => {}
            }
        }
    }

    /// The View menu: zoom, and the hidden tabs to show again.
    fn menu_bar(&mut self, ui: &mut egui::Ui) {
        let mut new_terminal = false;
        let mut new_workspace = false;
        let mut switch = None;
        egui::Panel::top("menu-bar").show(ui, |ui| {
            egui::MenuBar::new().ui(ui, |ui| {
                ui.menu_button("View", |ui| {
                    let shortcut = ui.ctx().format_shortcut(&NEW_TERMINAL);
                    let button = egui::Button::new("New terminal").shortcut_text(shortcut);
                    if ui.add(button).clicked() {
                        new_terminal = true;
                        ui.close();
                    }
                    if ui.button("New workspace").clicked() {
                        new_workspace = true;
                        ui.close();
                    }
                    let chat = &self.workspaces[self.active].chat;
                    if ui
                        .add_enabled(chat.client().is_some(), egui::Button::new("Sessions…"))
                        .clicked()
                    {
                        if let Some(client) = chat.client() {
                            self.sessions = Some(sessions::SessionsWindow::open(
                                client,
                                chat.answers(),
                                ui.ctx(),
                            ));
                        }
                        ui.close();
                    }
                    for (i, ws) in self.workspaces.iter().enumerate() {
                        if ui.radio(i == self.active, &ws.name).clicked() {
                            switch = Some(i);
                            ui.close();
                        }
                    }
                    ui.separator();
                    let zoom = if self.workspaces[self.active].zoomed.is_some() {
                        "Restore layout"
                    } else {
                        "Zoom pane"
                    };
                    let button = egui::Button::new(zoom).shortcut_text("Ctrl+Shift+Z");
                    if ui.add(button).clicked() {
                        self.workspaces[self.active].toggle_zoom();
                        ui.close();
                    }
                    ui.menu_button("Theme", |ui| {
                        use config::WindowTheme;
                        let now = theme::current().window;
                        for (window, name) in [
                            (WindowTheme::System, "System"),
                            (WindowTheme::Light, "Light"),
                            (WindowTheme::Dark, "Dark"),
                        ] {
                            if ui.radio(window == now, name).clicked() {
                                theme::choose(window);
                                // The next frame shows it (`show_theme`).
                                ui.ctx().request_repaint();
                                ui.close();
                            }
                        }
                        ui.weak(format!(
                            "{} for the next",
                            ui.ctx().format_shortcut(&NEXT_THEME)
                        ));
                    });
                    ui.separator();
                    // The panes that hide rather than close, ticked while
                    // shown: one click hides a pane, and its neighbours take
                    // the space, or puts it back where it was.
                    let ws = &mut self.workspaces[self.active];
                    for tab in [Tab::Files, Tab::Chat, Tab::Preview] {
                        let mut shown = !ws.hidden.contains(&tab);
                        if ui
                            .checkbox(&mut shown, tab.title(&self.terminals))
                            .clicked()
                        {
                            if shown {
                                ws.hidden.retain(|t| *t != tab);
                                ws.zoomed = None;
                                ws.show(tab);
                            } else {
                                ws.hide(tab);
                            }
                            ui.close();
                        }
                    }
                });
                if let Some(tab) = self.workspaces[self.active].zoomed {
                    ui.weak(format!(
                        "{} zoomed: Ctrl+Shift+Z restores the layout",
                        tab.title(&self.terminals)
                    ));
                }
            });
        });
        if new_terminal {
            self.new_terminal(ui.ctx());
        }
        if new_workspace {
            self.new_workspace(ui.ctx());
        }
        if let Some(i) = switch {
            self.switch_to(i);
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let started = std::time::Instant::now();
        #[cfg(target_os = "macos")]
        if !self.quit_rerouted {
            self.quit_rerouted = macos_quit::quit_closes_the_window();
        }
        // Quitting with a busy terminal asks first, as closing its tab
        // does; Ghostty's confirm-close-surface covers quitting too
        // (src/config/Config.zig at 108cacb1).
        if !self.quit_confirmed && ui.ctx().input(|i| i.viewport().close_requested()) {
            let busy = self.terminals.titles_where(TerminalPane::busy);
            if !busy.is_empty() {
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.confirm_quit = Some(busy);
            }
        }
        // Read the shells' output even while their tabs are hidden.
        for terminal in self.terminals.panes_mut() {
            // The pty's reader wakes egui when output arrives. A frame
            // reads only so much of it (terminal.rs, PARSE_BUDGET), so
            // after a read, come back for the rest.
            if terminal.pump() {
                ui.ctx().request_repaint();
            }
        }
        // Files dropped on the window go to the terminal that has the
        // keyboard, as their paths at its prompt, or else are attached to
        // the shown workspace's chat, which comes to the front (attach.rs).
        // winit says nothing of where a drop lands, and an OS drag sends
        // the window no pointer moves, so the keyboard decides, and the
        // overlay says which.
        let keyboard = self.terminals.find_where(TerminalPane::has_keyboard);
        let dropped: Vec<std::path::PathBuf> = ui.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        if !dropped.is_empty() {
            match keyboard.and_then(|id| self.terminals.pane_mut(id)) {
                Some(terminal) => {
                    if let Err(e) = terminal.paste_paths(&dropped) {
                        tracing::error!("failed to paste dropped paths: {e}");
                    }
                    // An image is shown too, in a tab of its own, where tai
                    // draws it in the terminal (src/main.rs), only at the
                    // shell's marked prompt: a program in front of it, such
                    // as an agent reading the path, keeps the terminal, which
                    // a tab in its stack would cover (found with pi).
                    if terminal.at_prompt() {
                        let ws = &mut self.workspaces[self.active];
                        for path in dropped.iter().filter(|p| term::images::is_shown_image(p)) {
                            ws.open_image(path.clone());
                        }
                    }
                }
                None => {
                    let ws = &mut self.workspaces[self.active];
                    ws.chat.attach_paths(dropped);
                    ws.focus_tab(Tab::Chat);
                }
            }
        }
        if ui.input(|i| !i.raw.hovered_files.is_empty()) {
            let hint = match keyboard {
                Some(id) => format!("Drop to paste the path into {}", self.terminals.title(id)),
                None => "Drop to attach to the chat".to_string(),
            };
            let screen = ui.ctx().content_rect();
            let painter = ui.ctx().layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::new("drop-to-attach"),
            ));
            painter.rect_filled(screen, 0.0, egui::Color32::from_black_alpha(160));
            painter.text(
                screen.center(),
                egui::Align2::CENTER_CENTER,
                hint,
                egui::FontId::proportional(22.0),
                egui::Color32::WHITE,
            );
        }
        // Workspace keys, taken before any pane sees them (ADR 0016).
        let macos = cfg!(target_os = "macos");
        match ui.input_mut(|i| take_workspace_key(&mut i.events, macos)) {
            Some(WorkspaceKey::Go(n)) => self.switch_to(n - 1),
            Some(WorkspaceKey::Previous) => {
                let n = self.workspaces.len();
                self.switch_to((self.active + n - 1) % n);
            }
            Some(WorkspaceKey::Next) => {
                self.switch_to((self.active + 1) % self.workspaces.len());
            }
            Some(WorkspaceKey::New) => self.new_workspace(ui.ctx()),
            None => {}
        }
        // Taken before any pane sees the keys, so the shell doesn't get it.
        if ui.input_mut(zoom_chord) {
            self.workspaces[self.active].toggle_zoom();
        }
        // Exactly Cmd+T on macOS: egui matches a shortcut that names no
        // Shift with Shift held too, and Cmd+Shift+T is Ghostty's undo
        // (found on macOS).
        let macos_shift = |i: &egui::InputState| cfg!(target_os = "macos") && i.modifiers.shift;
        if ui.input_mut(|i| !macos_shift(i) && i.consume_shortcut(&NEW_TERMINAL)) {
            self.new_terminal(ui.ctx());
        }
        // A close request, which asks first when a terminal is busy.
        if ui.input_mut(|i| i.consume_shortcut(&QUIT)) {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if ui.input_mut(|i| i.consume_shortcut(&NEXT_THEME)) {
            theme::cycle();
            ui.ctx().request_repaint();
        }
        self.show_theme(ui.ctx());
        self.menu_bar(ui);
        self.workspace_strip(ui);

        // Every workspace's chat and runs go on while it isn't shown: the
        // answer in flight, finished jobs, the slot kept alive (ADR 0016).
        for ws in &mut self.workspaces {
            ws.chat.update(ui.ctx(), &self.engine);
            ws.runs.update(ui.ctx());
        }
        for w in 0..self.workspaces.len() {
            // An editor's terminal closes once its shell has exited; one
            // where the editor didn't start stays, with the shell's error.
            // The terminal that had the focus before comes back, not
            // whichever tab egui_dock brings forward in the editor's place.
            let done: Vec<(TermId, Option<TermId>)> = self.workspaces[w]
                .editors
                .iter()
                .copied()
                .filter(|&(id, _)| self.terminals.pane(id).is_none_or(TerminalPane::exited))
                .collect();
            self.workspaces[w].editors.retain(|e| !done.contains(e));
            for (id, before) in done {
                if self.terminals.contains(id) {
                    self.end_terminal(id);
                    if let Some(back) = before.filter(|b| self.terminals.contains(*b)) {
                        if let Some(terminal) = self.terminals.pane_mut(back) {
                            terminal.focus();
                        }
                        self.workspaces[w].last_terminal = Some(back);
                        self.workspaces[w].focus_tab(Tab::Terminal(back));
                    }
                }
            }
            // The chat can take the folder of its workspace's terminal that
            // last had the focus.
            let folder = self.workspaces[w]
                .last_terminal
                .and_then(|id| self.terminals.pane(id))
                .filter(|t| !t.exited())
                .and_then(TerminalPane::folder);
            self.workspaces[w].chat.set_terminal_folder(folder);
        }

        let ws = &mut self.workspaces[self.active];
        ws.remember_places();
        let mut panes = Panes {
            terminals: &mut self.terminals,
            chat: &mut ws.chat,
            runs: &mut ws.runs,
            files: &mut ws.files,
            engine: &self.engine,
            history: &mut self.history,
            images: &ws.images,
            texts: &mut ws.texts,
            closed: Vec::new(),
            ended: Vec::new(),
            confirm: None,
            action: None,
        };
        if let Some(mut tab) = ws.zoomed {
            // The dock keeps its layout; the zoomed pane is drawn alone.
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ui, |ui| panes.ui(ui, &mut tab));
        } else {
            let mut style = Style::from_egui(ui.style().as_ref());
            // egui_dock keeps a separator `extra` points from its split's
            // edges and writes the clamped fraction back. A zoom shrinks the
            // split in points, so at the default 175 a zoom in moved the
            // separators for good (found on macOS). In the window's pixels
            // the minimum is the same at every zoom, so a zoom moves none.
            style.separator.extra /= ui.ctx().zoom_factor();
            DockArea::new(&mut ws.dock)
                .style(style)
                .show_leaf_close_all_buttons(false)
                // A collapsed stack gives its space back only in a split
                // above or below, and tai-gui's panes sit side by side;
                // View's pane toggles hide a pane instead.
                .show_leaf_collapse_buttons(false)
                .show_inside(ui, &mut panes);
            // The tabs were laid out with the unclamped scroll; egui_dock
            // has clamped it now, so the frame is drawn again with it.
            if std::mem::take(&mut ws.scrolled) {
                ui.ctx().request_discard("a tab bar scrolled to a new tab");
            }
        }
        let closed = std::mem::take(&mut panes.closed);
        let ended = std::mem::take(&mut panes.ended);
        let confirm = panes.confirm.take();
        let action = panes.action.take();
        self.workspaces[self.active].hidden.extend(closed);
        for id in ended {
            self.end_terminal(id);
        }
        if confirm.is_some() {
            self.confirm_close = confirm;
        }
        if let Some(TabAction::Rename(id)) = action {
            self.renaming = Some(Rename {
                id,
                text: self.terminals.name(id).unwrap_or_default().to_string(),
                error: None,
                focused: false,
            });
        }
        self.dialogs(ui.ctx());
        if let Some(window) = &mut self.sessions {
            let ws = &mut self.workspaces[self.active];
            let (open, load) = window.ui(ui.ctx(), ws.chat.can_load(), ws.chat.answers());
            if let Some(name) = load {
                ws.chat.load_session(Some(name), ui.ctx());
                ws.focus_tab(Tab::Chat);
            }
            if !open {
                self.sessions = None;
            }
        }
        let focused = self.workspaces[self.active]
            .dock
            .find_active_focused()
            .map(|(_, tab)| *tab);
        if let Some(Tab::Terminal(id)) = focused {
            self.workspaces[self.active].last_terminal = Some(id);
        }
        for w in 0..self.workspaces.len() {
            // Runs started in chat open in the preview, and what the run
            // pane did goes into the transcript.
            let opened = self.workspaces[w].chat.take_opened();
            if !opened.is_empty() {
                for open in opened {
                    self.workspaces[w].runs.open(open, ui.ctx());
                }
                self.workspaces[w].reveal(Tab::Preview);
            }
            for note in self.workspaces[w].runs.take_notes() {
                self.workspaces[w].chat.note(note);
            }
            for request in self.workspaces[w].chat.take_terminals() {
                self.open_terminal(w, request, ui.ctx());
            }
            for file in self.workspaces[w].chat.take_viewers() {
                self.workspaces[w].open_text(file);
            }
            for action in self.workspaces[w].files.take_actions() {
                self.file_action(w, action, ui.ctx());
            }
        }
        // Answers are model output, and a Markdown link can name any
        // scheme: file:, or a Windows protocol handler. Only web links open
        // (in the browser); an answer's "open in Preview" link opens its
        // image here. The hover still shows the full target.
        let mut open = answer_images::take_open();
        ui.ctx().output_mut(|o| {
            o.commands.retain(|command| match command {
                egui::OutputCommand::OpenUrl(link) => {
                    if let Some(path) = link.url.strip_prefix(answer_images::OPEN_SCHEME) {
                        open.push(path.into());
                        false
                    } else if chat::is_web_link(&link.url) {
                        true
                    } else {
                        tracing::warn!("not opening a non-web link: {}", link.url);
                        false
                    }
                }
                _ => true,
            })
        });
        for path in open {
            self.workspaces[self.active].open_image(path);
        }
        if let Some(stats) = &mut self.stats {
            stats.record(ui.ctx(), started.elapsed());
        }
    }

    fn on_exit(&mut self) {
        for ws in &self.workspaces {
            ws.runs.stop();
        }
        tracing::info!("exit: stopping the engine");
        self.engine.stop();
        tracing::info!("exit: closing the terminals");
        drop(self.terminals.drain());
        tracing::info!("exit: done");
    }
}

fn main() -> eframe::Result {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
                // egui_commonmark asks egui_extras for image loaders, which
                // tai-gui builds without: its own are in answer_images.rs.
                "info,egui_extras::loaders=error".into()
            }),
        )
        .init();

    // The PNG decoder Kitty images need (src/term/images.rs). It's
    // process-global, so it goes before any terminal is created.
    // SAFETY: no terminal exists yet, and only this thread uses
    // libghostty-vt (its types are !Send; the pty threads never touch it).
    unsafe { term::images::install_png_decoder() };

    let mut options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport: egui::ViewportBuilder::default()
            .with_title("tai")
            .with_inner_size([1200.0, 760.0]),
        ..Default::default()
    };
    // egui-wgpu prefers the high-performance GPU, which on a laptop with two
    // wakes the discrete one for a mostly idle window. A terminal doesn't
    // need it, so prefer the integrated GPU; WGPU_POWER_PREF=high overrides.
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut options.wgpu_options.wgpu_setup {
        setup.power_preference = eframe::wgpu::PowerPreference::from_env()
            .unwrap_or(eframe::wgpu::PowerPreference::LowPower);
        // ADR 0011: on Windows, GL by default. Vulkan cost about 300 MB
        // more on the AMD host (531 against 224 MB) and DX12 didn't start
        // there (DxcCreateInstance fails). WGPU_BACKEND overrides.
        if cfg!(windows) && eframe::wgpu::Backends::from_env().is_none() {
            setup.instance_descriptor.backends = eframe::wgpu::Backends::GL;
        }
        // ADR 0011 decision 3: indirect-call validation's compute pipeline
        // crashes the Metal shader compiler on the Intel Iris Pro Mac, and
        // the device is lost. Off on Intel Macs unless
        // WGPU_VALIDATION_INDIRECT_CALL says otherwise (=1 keeps it on).
        if indirect_validation_off_by_default() {
            setup
                .instance_descriptor
                .flags
                .remove(eframe::wgpu::InstanceFlags::VALIDATION_INDIRECT_CALL);
        }
    }
    let result = eframe::run_native(
        "tai",
        options,
        Box::new(|cc| {
            if let Some(render) = &cc.wgpu_render_state {
                let info = render.adapter.get_info();
                tracing::info!(
                    "GPU: {} ({:?}, {:?})",
                    info.name,
                    info.backend,
                    info.device_type
                );
            }
            if let Some(render) = &cc.wgpu_render_state {
                gpu::CellPass::install(render);
            }
            // `show_theme` tells the window its look. egui would tell it the
            // panes', and on macOS winit then reports no change of the OS's.
            cc.egui_ctx.options_mut(|o| o.sync_window_theme = false);
            // A blinking text cursor in a focused text box kept egui
            // drawing about 30 frames a second (6-12% of a core on the
            // Windows host), so the chat input's cursor holds still.
            cc.egui_ctx
                .all_styles_mut(|style| style.visuals.text_cursor.blink = false);
            // The chat's, the panes' and the menus' text at the terminals'
            // size, so they read alike (egui's default body and buttons are
            // 12.5, its monospace 12). Ctrl+= / Ctrl+- (Cmd on macOS) zoom
            // the whole window, terminals included: egui's keyboard zoom
            // changes pixels_per_point, which the terminal's cells follow.
            let size = f32::from(shortcuts::DEFAULT_FONT_SIZE);
            cc.egui_ctx.all_styles_mut(|style| {
                for (text_style, font) in style.text_styles.iter_mut() {
                    match text_style {
                        egui::TextStyle::Body
                        | egui::TextStyle::Button
                        | egui::TextStyle::Monospace => font.size = size,
                        _ => {}
                    }
                }
            });
            // Chat links come from model output: show where one goes before
            // it's clicked. egui shows a link's URL on hover only with this
            // set (egui 0.36.2 `widgets/hyperlink.rs`); it's off by default.
            cc.egui_ctx
                .all_styles_mut(|style| style.url_in_tooltip = true);
            // Code in chat answers (Markdown code blocks and inline code)
            // uses egui's monospace family. Put the terminal's font first in
            // it, so code reads the same in both panes.
            cc.egui_ctx.add_font(egui::epaint::text::FontInsert::new(
                "JetBrainsMono-Medium",
                egui::FontData::from_static(fonts::PRIMARY_BYTES),
                vec![egui::epaint::text::InsertFontFamily {
                    family: egui::FontFamily::Monospace,
                    priority: egui::epaint::text::FontPriority::Highest,
                }],
            ));
            // Prose (chat, menus, tabs) in Inter Regular. egui's own
            // proportional font is Ubuntu Light, thin to read at length.
            // Bundled like the terminal fonts (fonts/README.md).
            cc.egui_ctx.add_font(egui::epaint::text::FontInsert::new(
                "Inter-Regular",
                egui::FontData::from_static(INTER_BYTES),
                vec![egui::epaint::text::InsertFontFamily {
                    family: egui::FontFamily::Proportional,
                    priority: egui::epaint::text::FontPriority::Highest,
                }],
            ));
            answer_images::install(&cc.egui_ctx);
            // tai-gui takes its own quit chord (QUIT).
            cc.egui_ctx.options_mut(|o| o.quit_shortcuts.clear());
            let terminal = fonts::Coverage::new()
                .map_err(Into::into)
                .and_then(|coverage| TerminalPane::new(coverage, cc.egui_ctx.clone(), None))
                .map_err(|e| tracing::error!("the terminal didn't start: {e}"))
                .ok();
            let mut terminals = Terminals::default();
            let first = terminals.add(None, None, terminal);
            Ok(Box::new(App {
                workspaces: vec![{
                    // Only the first workspace offers ppxai's last session;
                    // a new one starts a conversation of its own.
                    let mut ws = workspace::Workspace::new(first, "Workspace 1".into());
                    ws.chat.offer_restore();
                    ws
                }],
                active: 0,
                ws_rename: None,
                history: history::History::load(),
                sessions: None,
                confirm_close_ws: None,
                terminals,
                confirm_close: None,
                renaming: None,
                confirm_quit: None,
                quit_confirmed: false,
                #[cfg(target_os = "macos")]
                quit_rerouted: false,
                desktop: None,
                shown_dark: theme::current().dark,
                window_told: None,
                stats: FrameStats::new(),
                engine: engine::Engine::start(cc.egui_ctx.clone()),
            }))
        }),
    );
    // ADR 0011 decision 3: name the opt-out when the GPU device didn't
    // start. wgpu's indirect-draw validation crashes the shader compiler
    // on some Intel Macs (Iris Pro, macOS 12), and the device is lost.
    if let Err(eframe::Error::Wgpu(e)) = &result
        && std::env::var("WGPU_VALIDATION_INDIRECT_CALL").as_deref() != Ok("0")
        && !indirect_validation_off_by_default()
    {
        tracing::error!(
            "the GPU device didn't start ({e}). If the log above shows a shader \
             compiler error, try again with WGPU_VALIDATION_INDIRECT_CALL=0"
        );
    }
    result
}

/// Select all of a text box's text. A box drawn for the first time has no
/// state yet, and is left as egui makes it.
fn select_all(ctx: &egui::Context, id: egui::Id, text: &str) {
    if let Some(mut state) = egui::TextEdit::load_state(ctx, id) {
        let all = egui::text::CCursorRange::two(
            egui::text::CCursor::new(0),
            egui::text::CCursor::new(text.chars().count()),
        );
        state.cursor.set_char_range(Some(all));
        state.store(ctx, id);
    }
}

#[cfg(test)]
mod tests {
    use super::{Tab, Terminals, WorkspaceKey, initial_layout, take_workspace_key};
    use eframe::egui;

    fn key(key: egui::Key, modifiers: egui::Modifiers, repeat: bool) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat,
            modifiers,
        }
    }

    /// Ctrl+Alt+2 is workspace 2 unless it typed text (AltGr+2 is `@` on a
    /// Swiss French layout), and the key never reaches a pane.
    #[test]
    fn a_workspace_key_is_taken_unless_it_types_text() {
        let ctrl_alt = egui::Modifiers {
            ctrl: true,
            alt: true,
            ..Default::default()
        };
        let mut events = vec![key(egui::Key::Num2, ctrl_alt, false)];
        assert_eq!(
            take_workspace_key(&mut events, false),
            Some(WorkspaceKey::Go(2))
        );
        assert!(events.is_empty());

        let mut events = vec![
            key(egui::Key::Num2, ctrl_alt, false),
            egui::Event::Text("@".into()),
        ];
        assert_eq!(take_workspace_key(&mut events, false), None);
        assert_eq!(events.len(), 2);

        // Repeats are taken and do nothing; plain Ctrl+2 isn't a chord.
        let mut events = vec![
            key(egui::Key::PageDown, ctrl_alt, true),
            key(egui::Key::Num2, egui::Modifiers::CTRL, false),
        ];
        assert_eq!(take_workspace_key(&mut events, false), None);
        assert_eq!(events.len(), 1);

        // macOS: Cmd+Ctrl, with Left and Right.
        let cmd_ctrl = egui::Modifiers {
            ctrl: true,
            mac_cmd: true,
            command: true,
            ..Default::default()
        };
        let mut events = vec![key(egui::Key::ArrowRight, cmd_ctrl, false)];
        assert_eq!(
            take_workspace_key(&mut events, true),
            Some(WorkspaceKey::Next)
        );
        let mut events = vec![key(egui::Key::ArrowRight, cmd_ctrl, false)];
        assert_eq!(take_workspace_key(&mut events, false), None);
    }

    #[test]
    fn terminals_are_numbered_after_the_first() {
        let mut terminals = Terminals::default();
        let (a, b) = (
            terminals.add(None, None, None),
            terminals.add(None, None, None),
        );
        assert_eq!(Tab::Terminal(a).title(&terminals), "Terminal");
        assert_eq!(Tab::Terminal(b).title(&terminals), "Terminal 2");
    }

    #[test]
    fn layout_has_chat_beside_a_terminal_and_preview_stack() {
        let first = Terminals::default().add(None, None, None);
        let dock = initial_layout(first);
        let stacks: Vec<Vec<Tab>> = dock
            .main_surface()
            .iter()
            .filter_map(|node| node.tabs().map(<[Tab]>::to_vec))
            .collect();
        assert_eq!(
            stacks,
            // In the dock's node order: the chat's node was split to put
            // Files at its left.
            vec![
                vec![Tab::Terminal(first), Tab::Preview],
                vec![Tab::Files],
                vec![Tab::Chat]
            ]
        );
    }

    /// View's pane toggles: hiding the Files pane removes its stack, so
    /// the chat takes its width, and showing it brings the stack back.
    #[test]
    fn a_hidden_pane_gives_its_space_back() {
        use super::workspace::Workspace;
        use egui_dock::NodeIndex;
        /// The stacks from left to right: the split tree in order.
        fn columns(ws: &Workspace) -> Vec<Vec<Tab>> {
            fn walk(ws: &Workspace, at: NodeIndex, out: &mut Vec<Vec<Tab>>) {
                let tree = ws.dock.main_surface();
                if at.0 >= tree.len() {
                    return;
                }
                if let Some(tabs) = tree[at].tabs() {
                    out.push(tabs.to_vec());
                } else if tree[at].is_parent() {
                    walk(ws, at.left(), out);
                    walk(ws, at.right(), out);
                }
            }
            let mut out = Vec::new();
            walk(ws, NodeIndex::root(), &mut out);
            out
        }
        /// Each column's share of the window's width, left to right, in
        /// thousandths.
        fn widths(ws: &Workspace) -> Vec<u32> {
            fn walk(ws: &Workspace, at: NodeIndex, share: f32, out: &mut Vec<u32>) {
                let tree = ws.dock.main_surface();
                if at.0 >= tree.len() {
                    return;
                }
                match &tree[at] {
                    egui_dock::Node::Leaf(_) => out.push((share * 1000.0).round() as u32),
                    egui_dock::Node::Horizontal(split) => {
                        walk(ws, at.left(), share * split.fraction, out);
                        walk(ws, at.right(), share * (1.0 - split.fraction), out);
                    }
                    _ => {}
                }
            }
            let mut out = Vec::new();
            walk(ws, NodeIndex::root(), 1.0, &mut out);
            out
        }
        // As the app does each frame, then View's toggles.
        fn hide(ws: &mut Workspace, tab: Tab) {
            ws.remember_places();
            ws.hide(tab);
        }
        fn show(ws: &mut Workspace, tab: Tab) {
            ws.remember_places();
            ws.hidden.retain(|t| *t != tab);
            ws.show(tab);
        }
        let first = Terminals::default().add(None, None, None);
        let term = vec![Tab::Terminal(first), Tab::Preview];
        let start = vec![vec![Tab::Files], vec![Tab::Chat], term.clone()];
        let mut ws = Workspace::new(first, "1".into());
        assert_eq!(columns(&ws), start);
        let start_widths = widths(&ws);
        assert_eq!(start_widths, vec![135, 315, 550]);

        // Files: its column goes, and comes back at the chat's left.
        ws.zoomed = Some(Tab::Files);
        hide(&mut ws, Tab::Files);
        assert_eq!(ws.hidden, vec![Tab::Files]);
        assert_eq!(ws.zoomed, None);
        assert_eq!(columns(&ws), vec![vec![Tab::Chat], term.clone()]);
        hide(&mut ws, Tab::Files);
        assert_eq!(ws.hidden, vec![Tab::Files], "hiding twice changes nothing");
        show(&mut ws, Tab::Files);
        assert_eq!(columns(&ws), start);

        // Chat: a column of its own again, not a tab among the Files
        // (found on Linux).
        hide(&mut ws, Tab::Chat);
        assert_eq!(columns(&ws), vec![vec![Tab::Files], term.clone()]);
        show(&mut ws, Tab::Chat);
        assert_eq!(columns(&ws), start);

        // Both, back in either order.
        hide(&mut ws, Tab::Files);
        hide(&mut ws, Tab::Chat);
        assert_eq!(columns(&ws), vec![term.clone()]);
        show(&mut ws, Tab::Chat);
        show(&mut ws, Tab::Files);
        assert_eq!(columns(&ws), start);
        assert_eq!(widths(&ws), start_widths);
        // And the other way round, at the start widths too (found on
        // Linux: Files came back 70 px wide).
        hide(&mut ws, Tab::Files);
        hide(&mut ws, Tab::Chat);
        show(&mut ws, Tab::Files);
        show(&mut ws, Tab::Chat);
        assert_eq!(columns(&ws), start);
        assert_eq!(widths(&ws), start_widths);

        // Preview shares the terminals' stack and goes back into it.
        hide(&mut ws, Tab::Preview);
        assert_eq!(columns(&ws)[2], vec![Tab::Terminal(first)]);
        show(&mut ws, Tab::Preview);
        assert_eq!(columns(&ws), start);
    }
}
