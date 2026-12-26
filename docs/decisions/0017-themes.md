# ADR 0017: Themes for tai and tai-gui, in Ghostty's format, with light and dark

- **Status:** Accepted 2026-12-26 (owner), proposed 2026-11-29. The two
  open questions are settled as drafted: tai bundles two themes, not
  Ghostty's whole set, and gets a config file now. The light theme is
  GitHub Light Default, and terminals follow a light desktop even with no
  config (decision 4). Reviewed from the sources by the
  macOS session (appearance detection, winit's theme events, the config
  folder) and the Linux session (winit's missing theme on Linux, the
  portal's versions, values and failures, the config folder); their
  changes are in.
- **Deciders:** owner. Written by the Claude session on the Windows dev
  host.
- **Related:** [ADR 0014](0014-shared-terminal-core.md) (one terminal
  core for tai and tai-gui, which this extends),
  [ADR 0011](0011-native-gui-egui.md) (tai-gui),
  [ADR 0001](0001-stack-rust-libghostty-vt-ppxai-server.md) (libghostty-vt).

## Context

The parity survey of ppxai's web app (2026-11-29, ppxai feature/v1.19.5
at 425e24f4) found a dark/light/system theme switch there (`app.js`,
the theme button and the Settings modal) and a `set_theme` side effect
from ppxai's `/theme` (`commands/system.py`), which tai-gui ignores. The
owner asked for the switch only on top of a theme framework in tai, so
that the terminals follow it too and tai and tai-gui don't diverge.

What tai has today (main at 0153bed):

- **Terminal colours** are libghostty-vt's built-in defaults in both
  binaries. tai never sets them, though libghostty-vt has the calls
  (`Terminal::set_default_fg_color`, `set_default_bg_color`,
  `set_default_cursor_color` and `set_default_color_palette`, libghostty-rs
  483ea3d, `crates/libghostty-vt/src/terminal.rs`). The renderers read the
  resulting colours through the shared core (`src/term/rows.rs`), so both
  binaries already draw whatever the terminal's defaults are. A program's
  OSC 4/10/11 queries are answered from them by libghostty-vt.
  (2026-12-26: OSC 10 and 11 only once tai sets them; 0.1.1 answers OSC 4
  alone.)
- **The colour-scheme query** (CSI ? 996 n, mode 2031, which pi turns on)
  is answered with nothing (`src/term/setup.rs`, `on_color_scheme`).
- **tai-gui's panes** follow the OS's dark or light setting through egui
  on Windows and macOS (checked live on macOS 12), and its syntax
  highlighting follows egui's style (`textview.rs`,
  `CodeTheme::from_style`). **On Linux they don't:** winit 0.30.13 reports
  no system theme there (`platform_impl/linux/mod.rs`,
  `ActiveEventLoop::system_theme` returns None, and nothing under
  `linux/` sends `ThemeChanged`), and eframe 0.36.2 seeds egui only from
  it, so tai-gui is always egui's fallback, dark (found by the Linux
  session from the sources).
- **No config file.** tai reads only environment variables
  (`TAI_FRAME_STATS`, `TAI_GRAPHEME_WIDTH`, `TAI_SIXEL`, …).

How Ghostty does it (`src/config/Config.zig` at 108cacb1):

- `theme = <name>` or `theme = light:<name>,dark:<name>`; with both, the
  desktop's light or dark setting picks one.
- A theme is a file in Ghostty's config syntax (`key = value`), looked up
  by name in `<config>/themes/` and then in Ghostty's bundled themes, or by
  absolute path. Ghostty bundles about 400 themes converted from
  iTerm2-Color-Schemes (MIT, `build.zig.zon`, `iterm2_themes`).
- The keys a theme sets: `background`, `foreground`, `palette = N=#rrggbb`,
  `cursor-color`, `cursor-text`, `selection-background`,
  `selection-foreground`. Ghostty lets a theme set any option, and warns
  not to use theme files from untrusted sources.
- `window-theme = auto | system | light | dark` picks the window's own
  light or dark look; `auto` goes by the terminal background's luminance.

## Decision

1. **One theme module shared by both binaries**, `src/theme.rs`, beside
   the terminal core: parse a theme, hold the colours, and apply them to a
   `Terminal` through libghostty-vt's default-colour calls. tai and tai-gui
   call the same `apply` for every terminal they create and again when the
   theme changes. The selection colours go to the shared row reader
   (`src/term/rows.rs`), where the selection is drawn today.

2. **Ghostty's theme format, colours only.** A theme file is Ghostty's
   syntax, so any Ghostty theme file works unchanged in tai. tai reads only
   the colour keys listed above; any other key in a theme file is ignored
   and logged, so a theme file can't change anything but colours.

3. **A config file, in the same syntax.** `config` in tai's per-user
   config folder (`%APPDATA%\tai\` on Windows,
   `~/Library/Application Support/tai/` on macOS, else `~/.config/tai/`
   there, as Ghostty falls back to XDG (`src/config/file_load.zig` at
   108cacb1); `$XDG_CONFIG_HOME/tai/` or `~/.config/tai/` elsewhere), read
   by both binaries at start. A relative `XDG_CONFIG_HOME` is ignored, as
   the XDG spec says; step 1 applies the same rule to tai-gui's state
   folder (`history.rs`, `state_dir`). This
   record defines its first keys only:
   - `theme = <name>` or `theme = light:<name>,dark:<name>`, as Ghostty;
   - the colour keys above, which override the theme's, as in Ghostty;
   - `window-theme = system | light | dark` (default `system`): which of a
     light/dark pair applies, and tai-gui's panes. Ghostty's `auto` and
     `ghostty` values aren't taken yet.
   Unknown keys are logged and ignored, so later records can add keys
   (fonts, keys) without breaking older files. Environment variables keep
   working as they do.

4. **Where themes come from.** By name from `<config folder>/themes/`, or
   by absolute path, as Ghostty. tai bundles two (`themes/` in the repo,
   compiled in): **tai dark**, which is libghostty-vt's current defaults,
   and **tai light**, which is GitHub Light Default as Ghostty's theme
   archive has it (from primer/github-vscode-theme, MIT, converted by
   iTerm2-Color-Schemes, MIT), named in the theme file with its source and
   licence. With no config, tai uses `light:tai light,dark:tai dark` under
   `window-theme = system`. So on a dark desktop nothing changes for anyone
   who sets nothing, but from step 2 **on a light desktop the terminals
   turn light**, and on Linux so do they and tai-gui's panes where the
   desktop states no preference (decision 5). `window-theme = dark` keeps
   the old look; the release notes say both. Users who want more of
   Ghostty's themes can copy the files into `themes/`; tai doesn't ship
   them.

5. **Light or dark: the OS decides unless told, and both follow it live.**
   - **Windows and macOS.** Both ask the OS in-process, which costs a
     property read: tai at start and again about once a second, tai-gui on
     each frame, and winit's `ThemeChanged` brings a frame when the setting
     changes. (Until step 3, tai-gui took egui's `system_theme`; that keeps
     its old value when the setting changes on macOS while the window has a
     look of its own, decision 6.) On Windows the registry's
     `AppsUseLightTheme`; on macOS the app's effective appearance
     (`NSApplication.effectiveAppearance` matched against Aqua and
     DarkAqua, as Ghostty does, `macos/Sources/App/AppDelegate.swift` at
     108cacb1), which also covers the Auto appearance, not by running
     `defaults`, whose missing key in light mode reads as an error.
   - **Linux, both binaries**, since winit gives tai-gui nothing there: one
     shared reader asks the freedesktop Settings portal for
     `org.freedesktop.appearance` `color-scheme` on a thread of its own,
     and listens for its `SettingChanged` signal. It calls `ReadOne`
     (Settings version 2, xdg-desktop-portal 1.15 and later) and falls
     back to `Read` (version 1, as on Pop!_OS 22.04, whose answer is
     wrapped twice). 1 is dark; 2 and 0 ("no preference", GNOME's default
     appearance) are light, as Ghostty reads libadwaita's
     (`src/apprt/gtk/class/application.zig` at 108cacb1). Only no answer
     at all (no session bus, no portal, `NotFound` or an error) is dark.
     Until a reply comes (a cold portal took over 20 s), the look there is
     stays: dark at the start, after a wait of a few hundred milliseconds. tai-gui applies it with `egui::Context::set_theme`. The D-Bus
     client is zbus, a Linux-only dependency, the first either binary has.
     (zbus 6 dropped its blocking API, so the thread runs the async one in
     `zbus::block_on`.)
   - Terminals are re-coloured whenever the mode changes.
   - Both answer the colour-scheme query (CSI ? 996 n) with the mode in
     use, so programs such as pi and Neovim can pick their colours.

6. **Switching while running.** View > Theme in tai-gui offers System,
   Light and Dark, which set `window-theme` for the running app (not written
   to the config), as Ghostty's `set_window_theme` action does
   (`src/input/Binding.zig` at 108cacb1). **A shortcut in both apps** goes
   to the next of the three (the owner's choice, 2026-12-26; tai has no
   menu): Cmd+Shift+L on macOS, Ctrl+Shift+L elsewhere, which Ghostty's
   defaults leave free. From the desktop's look it goes to the other one,
   then to the first held fast, then back to the desktop's, so the first
   press shows. From a `window-theme` in the config that's the same as the
   desktop's look, the first press goes to the desktop's and shows nothing.
   tai's title bar follows the theme on Windows only, where it's light
   unless the app asks and miniquad 0.4.11 never does (win32-tai):
   `src/title_bar.rs` asks as Windows Terminal does, and miniquad's patch
   12 before the window first shows. On macOS and Linux it
   keeps the OS's look. tai-gui's doesn't follow on Wayland without
   server-side decorations (GNOME), where winit draws its own frame and
   can't colour it (popos-tai). Elsewhere it follows through egui's
   `ViewportCommand::SetTheme`; System sends `SystemDefault`, which clears
   it, because winit stops reporting the OS's changes to a window that has
   its own appearance (winit 0.30.13,
   `src/platform_impl/macos/window_delegate.rs`, the `ThemeChanged`
   handler). egui's own `sync_window_theme` is off for the same reason.
   ppxai's `set_theme` with `dark`, `light` or `system` does the same, as
   the web app takes it. But ppxai's `/theme` answers those three with an
   error (1.19.8, `commands/system.py`, `handle_theme`), so tai-gui takes
   `/theme light`, `dark` and `system` itself; ppxai's other theme names (`standard`,
   `nord`, `matrix`, `tron-legacy`: its Rich TUI's colour sets,
   `ppxai/rich/themes.py`) get a note that tai-gui has light, dark and
   system. egui's panes take its own light or dark look (`Visuals`), and
   the code viewers follow them as they do now.

7. **Steps**, each on its own branch and tested on all three platforms:
   1. `src/theme.rs` and the config reader, with unit tests on Ghostty
      theme files; the two bundled themes; tai and tai-gui apply the theme
      at terminal creation. With no config the screen is unchanged.
      (Done 2026-12-26, tested on all three platforms: `src/config.rs` reads the
      config and `src/theme.rs` the themes. Until step 2, `window-theme =
      system` means dark for the terminals. `light` and `dark` already set
      tai-gui's panes. Programs that ask for the default foreground and
      background, OSC 10 and 11, now get an answer. Ghostty's
      `cell-foreground` and `cell-background` values aren't read.)
   2. Light and dark: the OS setting in both binaries, followed live
      (the Linux portal reader with zbus, shared), and the colour-scheme
      query answered. (Written 2026-12-26: `src/appearance.rs` asks the OS,
      and `theme::follow` changes the theme. A program that set mode 2031
      is told of each change, as Ghostty does.)
   3. tai-gui's View > Theme, the shortcut in both apps, and ppxai's
      `set_theme`. (Written 2026-12-26: `theme::choose` and
      `theme::cycle`.)

## Why this and not the alternatives

- **Ghostty's format, not a new one.** tai's terminal is libghostty, and
  the project's rule is to port Ghostty's approach. Users can reuse
  Ghostty theme files, and a later key (fonts, keybindings) has a
  precedent to follow.
- **Colours only in theme files**, where Ghostty takes any key. A theme
  file is something users download; limiting it to colours removes the
  risk Ghostty documents, at no cost to what themes are for.
- **Two bundled themes, not all of Ghostty's.** The pinned Ghostty's
  archive has 890 files (2026-12-26), about 120 KB compressed, so size
  isn't the reason. The files are upstream's to curate and update, the
  archive has no licence file, and the collection's licence says each
  theme's copyright is its author's. Copying a file is enough for anyone
  who wants more; all 890 use only the keys tai reads. A dark default equal
  to today's keeps step 1 invisible.
- **GitHub Light Default as the light theme.** Its weakest normal colour
  (palette 1 to 6) has a contrast of 4.9 against the background, where
  Catppuccin Latte has 2.3 and Ghostty's Builtin Light 2.1, and its author
  publishes it under MIT.
- **A config file now**, rather than more environment variables: themes
  name files and pairs, which environment variables carry badly, and
  ADR 0011's list (keys, fonts) will need the same file.
- **Not a tai-gui-only switch for its panes.** That was the smaller
  option, but its terminals would stay dark in light mode, and tai would
  have no themes at all, against the rule that the two don't diverge.

## Accepted risks

- **An upgrade changes the terminals of people on a light desktop** who set
  nothing. That's the point of following the desktop; the release notes
  give the way back.
- **tai notices an OS theme change up to a second late**, by asking the
  OS about once a second, where tai-gui hears of it at once. macroquad has
  no theme event.
- **A program's own colours may clash with a theme.** Programs that pick
  colours for a dark background look poor on a light one; the
  colour-scheme answer helps only the programs that ask.
- **Linux desktop detection** relies on the freedesktop portal. With no
  session bus, no portal installed, or no answer in time, it falls back to
  dark. A desktop's portal can also be broken while the desktop is fine
  (seen on the Linux host: a restarted portal with no backend answers
  `NotFound` while GNOME says prefer-dark); `window-theme` in the config
  overrides it.

## Triggers to revisit

- Users ask for more config keys (fonts, keybindings): extend the config
  file in a new record, in Ghostty's terms.
- macroquad or miniquad gains a theme-change event, or tai moves off
  macroquad: take the event instead of asking once a second.
- ppxai sends colours with `set_theme`, or its web app gains themes beyond
  light and dark: map them.
- Users want Ghostty's bundled themes in tai: bundle them as Ghostty does,
  with the MIT licence recorded.
