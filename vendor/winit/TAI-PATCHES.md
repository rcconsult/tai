# Vendored winit

Source: the crates.io release of winit 0.30.13 (rust-windowing/winit),
Apache-2.0, the version eframe 0.36.2 pulls in. Only `src/`, `build.rs`,
`Cargo.toml`, the licence, the README and `FEATURES.md` are vendored; the
first commit that adds this directory is the release unchanged, so
`git diff` against it shows every patch.

tai's root `Cargo.toml` uses this copy through `[patch.crates-io]`, for
`tai-gui`. The owner chose to vendor it (2026-11-28) so `tai-gui` gets
text the macOS text input system hands over with no key (ADR 0015).

## Patches

1. `Cargo.toml`: the examples, tests and dev-dependencies are gone (their
   files aren't vendored), and `[lints.rust] warnings = "allow"`, as for
   macroquad and miniquad.
2. `src/platform_impl/macos/view.rs`, `insertText:replacementRange:`:
   text with no composition, sent outside `keyDown` (the emoji picker,
   dictation), is an `Ime::Commit`, even with IME off (the picker takes
   the key window, so the app has turned IME off by then). Upstream commits
   only with marked text, so that text was dropped. A new `in_key_down`
   flag, set around `interpretKeyEvents`, keeps typed text going as the
   key's text, as before.
3. `src/platform_impl/macos/menu.rs`: an empty "Edit" menu in the
   default menu bar, where AppKit adds "Emoji & Symbols" (Ctrl+Cmd+Space)
   and dictation, as in any Mac app; the menu-bar item needs the title
   too, or AppKit leaves the menu empty. It has no items of its own, so no
   key equivalent takes Cmd+C/V/X/A from the app.
4. Linux, Wayland: KDE's window blur is gone, with the
   `wayland-protocols-plasma` crate only it used
   (`types/kwin_blur.rs`, `state.rs`, `window/state.rs`, `Cargo.toml`).
   That crate generates code from KDE's protocol files, `blur.xml` among
   them, which are LGPL-2.1-or-later, and tai-gui links it statically. tai
   uses no blur; `set_blur` now only logs, as it did on a compositor
   without the protocol.
5. Windows, light and dark (`dark_mode.rs`, `window.rs`, `event_loop.rs`,
   and the `Win32_System_Registry` feature): whether apps are dark is read
   from the registry before asking uxtheme, whose answer can be old when
   `WM_SETTINGCHANGE` arrives, and `set_theme` redraws the title bar and
   records the theme it set. Backported from upstream's
   "fix(windows): use registry value to detect dark mode" (9b8e2afe61cc)
   and "win32: refresh title bar on `Window::set_theme`" (a4af50ec138b). tai's own part: `set_theme` also records the theme as
   preferred, as only window creation did, so a settings change doesn't put
   the OS's look on the title bar of a window with a theme of its own.

Drop a patch once a winit release that eframe uses does the same.
