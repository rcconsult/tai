# tai

A terminal app for the ppxai engine, built on
[libghostty-vt](https://github.com/ghostty-org/ghostty) (Ghostty's
embeddable terminal library). It runs on Linux, macOS and Windows 11.

**Status:** two binaries.

- `tai` (milestone (a)): a terminal running your `$SHELL`. On Windows
  it runs `pwsh.exe` from `PATH`, or else `%COMSPEC%`, or else `cmd.exe`.
- `tai-gui` (milestone (b)): tab stacks with terminal panes and
  a chat pane that talks to ppxai's engine
  ([ADR 0011](docs/decisions/0011-native-gui-egui.md)). The chat streams
  ppxai's answers, with interrupt, consent prompts, ppxai's slash
  commands (Tab completes them), a context meter and tool-step progress.
  A preview pane shows the runs that `/run` and `/task` start, with their
  sources, consent card and Resume. `/edit` opens a file in an editor in
  a new terminal tab, and `/show` opens a text file in a viewer tab.
  Workspace tabs (ADR 0016) keep several projects in one window, each
  with its own chat, runs and terminals: the strip above the panes, or
  Ctrl+Alt+1…9, PageUp, PageDown and N (Cmd+Ctrl on macOS). A Files
  pane shows the chat's working folder, with viewers for Markdown, data,
  tables and PDF pages.

[ADR 0001](docs/decisions/0001-stack-rust-libghostty-vt-ppxai-server.md)
explains the stack.

## Install

Download the archive for your platform from the
[releases](https://github.com/rcconsult/tai/releases) and unpack it into a
folder of its own. Keep its files together: `tai-gui` starts the
`ppxai-server` beside it for the chat, and on Windows both apps use the
ConPTY files there. On macOS and Linux, link `tai` and `tai-gui` into a
folder on `PATH`, such as `~/.local/bin`. Each release's notes
(`docs/releases/`, and [CHANGELOG.md](CHANGELOG.md)) have the steps and say
what each platform needs. The chat needs an API key for a model provider,
or a local model, set up as for [ppxai](https://github.com/rcconsult/ppxai).

## Build and run

```sh
scripts/cargo.sh run --release
```

It needs Rust from [rustup](https://rustup.rs), which installs the version
`rust-toolchain.toml` pins on first use. Always go through `scripts/cargo.sh`. On first use it fetches the Zig
version that the pinned Ghostty needs, plus the Ghostty source, into
`.local/`. The first build takes a few minutes.

On Linux, the build needs fontconfig's headers (`libfontconfig-dev` on
Debian and Ubuntu, `fontconfig-devel` on Fedora) and `pkg-config`: tai asks
fontconfig for fonts it doesn't bundle, such as CJK.

tai draws with OpenGL 3.2 or newer on every platform. On an older
OpenGL it stops with an error that says what's missing.

To run `tai-gui`:

```sh
scripts/cargo.sh run --release --features gui --bin tai-gui
```

It needs ppxai 1.19.5 or newer, whose
`ppxai-server --owned` it starts itself. 1.19.8 is recommended, the version
tai's contract test last passed against. On macOS and Linux, 1.19.5's server
aborts instead of exiting cleanly when it gets a SIGTERM while tai-gui still
holds its stdin open. From 1.19.7, web search without a Gemini or Perplexity
key needs [a setup step](https://github.com/rcconsult/ppxai/blob/v1.19.8/docs/provider-setup.md).
Before 1.19.8, ppxai doesn't read `@` references in a message with attachments.
It looks
for `ppxai-server` on `TAI_PPXAI_SERVER`, then beside `tai-gui`, then on
`PATH`, then in `~/.ppxai/bin`. `scripts/cargo.sh` puts the pinned release
beside it (`scripts/fetch-ppxai.sh`, ADR 0018). A server without `--owned` stops it with a message; it
doesn't fall back to an older mode yet.

## Shortcuts

| | macOS | Linux and Windows |
|---|---|---|
| Copy selection | Cmd+C | Ctrl+Shift+C |
| Paste | Cmd+V | Ctrl+Shift+V |
| Bigger / smaller / reset font | Cmd+= / Cmd+- / Cmd+0 | Ctrl+= / Ctrl+- / Ctrl+0 |
| Zoom the focused pane (`tai-gui`) | Ctrl+Shift+Z | Ctrl+Shift+Z |
| New terminal (`tai-gui`) | Cmd+T | Ctrl+Shift+T |
| Next theme: light, dark, the desktop's | Cmd+Shift+L | Ctrl+Shift+L |

Plain Ctrl+C and Ctrl+V go to the shell. Drag to select. Hold Option on
macOS, or Ctrl+Alt on Linux and Windows, for a rectangular selection.
While text is selected, a badge in the bottom-right corner counts its
lines and characters. In `tai-gui`'s chat box, Enter sends and
Shift+Enter starts a new line.

## Fonts

Text is drawn with the bundled JetBrains Mono. Nerd Font icons, general
symbols and emoji fall back to bundled fonts (`fonts/README.md`). Anything
else, such as Chinese, Japanese, Korean or Thai, comes from the font your
OS picks for that character in your locale: DirectWrite on Windows,
CoreText on macOS, fontconfig on Linux
([ADR 0012](docs/decisions/0012-cjk-font-fallback.md)). So Han characters
take the forms your language expects. A narrow symbol, such as ☸, may
spread over a blank next cell, by Ghostty's rule.

## Images

tai supports the **Kitty graphics protocol** (PNG). Use a tool that
speaks it, such as `kitten icat` from kitty, or `chafa` if it detects
the protocol.

tai also draws **Sixel**, by translating it into Kitty images
([ADR 0006](docs/decisions/0006-sixel-to-kitty.md)), with the cursor
placed after an image as in xterm. It doesn't advertise Sixel, because
programs that are told about both, such as ppxaide's textual-image,
would pick Sixel over the Kitty placeholders that work today
([ADR 0009](docs/decisions/0009-sixel-not-advertised.md)). Set
`TAI_SIXEL=1` to advertise it.

Images draw the same way in `tai` and in `tai-gui`'s terminal panes,
through the terminal core both share (`src/term/images.rs`, ADR 0014).

iTerm2's `imgcat` doesn't work: it uses iTerm2's own escape sequence
(OSC 1337), which libghostty-vt doesn't implement.

## Config file and themes

`tai` and `tai-gui` read `config` in tai's config folder when they start:
`%APPDATA%\tai\` on Windows, `~/Library/Application Support/tai/` or else
`~/.config/tai/` on macOS, and `~/.config/tai/` on Linux
(`$XDG_CONFIG_HOME/tai/` if that's set). The syntax is Ghostty's:

```
theme = light:tai light,dark:tai dark
window-theme = dark
background = #101010
```

- **`theme`** is one theme, or a light and dark pair. tai bundles `tai dark`
  and `tai light` (GitHub Light Default), its default pair. Other Ghostty theme
  files work too: put them in a `themes` folder beside `config` and name
  them, or give an absolute path. tai reads only a theme's colours.
- **`window-theme`** is `system`, `light` or `dark`: which of the pair
  applies, and how `tai-gui`'s panes look. `system`, the default, follows the
  desktop's setting, also while tai runs. On Linux that setting comes from
  the desktop's Settings portal: no preference there means light, and no
  answer means dark. Cmd+Shift+L (Ctrl+Shift+L on Linux and Windows) goes
  through the three while tai runs; `tai-gui` also has View > Theme, and
  `/theme light`, `dark` or `system` in the chat. These don't change the
  config.
- **The colours** `background`, `foreground`, `cursor-color`, `cursor-text`,
  `selection-background`, `selection-foreground` and `palette = N=#rrggbb`
  override the theme's.

A line tai can't use is logged and skipped.

## Environment variables

| Variable | Effect |
|---|---|
| `TAI_SIXEL=1` | Advertise Sixel to programs (`tai`). |
| `TAI_FRAME_STATS=1` | Log frame timings once a second; `tai-gui` also logs egui's repaint causes. |
| `TAI_PPXAI_SERVER` | The `ppxai-server` that `tai-gui` starts, instead of the one beside it. |
| `WGPU_BACKEND` | `tai-gui`'s GPU backend. On Windows the default is GL, because Vulkan cost about 300 MB more on the test host. |
| `WGPU_VALIDATION_INDIRECT_CALL` | On Intel Macs `tai-gui` turns off wgpu's indirect-call validation, whose shader crashes the Iris Pro's Metal compiler (macOS 12); `=1` keeps it on. Elsewhere, `=0` turns it off. |
| `TAI_GRAPHEME_WIDTH=unicode` | Turn on grapheme clustering (mode 2027) at startup, as Ghostty does by default. tai's default, `legacy`, matches the widths shells' line editors count. |
| `TAI_SHELL_INTEGRATION=0` | Don't load tai's shell integration into zsh or bash. |

## Known gaps

- Input methods and dead keys (ADR 0015) work in both binaries on macOS
  and on Linux under X11; on Windows dead keys are checked and the input
  method path is untested by hand. On X11 the input method's
  candidate window opens at the window's bottom-left, not at the cursor
  (a libX11 limit, kept as it is). ADR 0015's implementation notes list
  what is checked and what is open.
- On Linux `tai` runs on X11 only, through XWayland on a Wayland
  session (ADR 0015 decision 5); the native Wayland work is on branch
  `tai-wayland-native`.
- On macOS and Linux, `tai`'s title bar keeps the desktop's look when you
  choose another. On GNOME under Wayland, `tai-gui`'s doesn't change with
  the theme.
- Emoji are monochrome; colour emoji aren't drawn yet.
- tai doesn't shape text, so scripts that need shaping, such as Arabic or
  Devanagari, draw poorly. A grapheme cluster draws its first character
  and the combining marks on it, such as é written as e and U+0301, in
  one font. An emoji ZWJ sequence, skin tone, flag or keycap needs a
  ligature, so it shows only its first emoji or character.
- macroquad is vendored with a clipboard fix (`vendor/macroquad/TAI-PATCHES.md`).
- Linux, X11: in tai-gui one wheel notch may scroll 6 rows instead of 3.
  Under Xvfb with XTest wheel clicks, winit reports two lines for each
  notch, and tai-gui scrolls 3 rows a line, as Ghostty does. Whether a
  real mouse on a real X server does the same hasn't been checked.
- Windows: tai bundles Microsoft's ConPTY (`conpty.dll` and
  `OpenConsole.exe`, next to `tai.exe`; ADR 0007), because Windows' own
  swallows image sequences. Without those files tai still works, without
  images, and logs a warning. If lines ever show out of order after a
  resize, press Ctrl+L or run `clear` to redraw. Details:
  `docs/lessons/windows-pitfalls.md`.
- Windows: piping `wsl.exe` output (for example `wsl --help | more`)
  shows one character per line, in any terminal, because `wsl.exe`
  writes UTF-16 into pipes. Set `$env:WSL_UTF8 = '1'` first. Details:
  `docs/lessons/windows-pitfalls.md`.
- ppxai's TUI (ppxaide) draws its image panel in tai from ppxai 1.19.5,
  which knows `TERM_PROGRAM=tai` as a Kitty terminal. An older ppxai says
  "Terminal does not support image display"; set
  `PPXAI_IMAGE_PROTOCOL=kitty` before starting it (PowerShell:
  `$env:PPXAI_IMAGE_PROTOCOL = 'kitty'`).

## Licence notes

`src/main.rs` started from libghostty-rs's `ghostling_rs` example (MIT OR
Apache-2.0). The bundled JetBrains Mono font is under the SIL Open Font
License (`fonts/OFL.txt`). The bundled Symbols Nerd Font Mono, used as the
fallback for icons, is MIT, and its icon sets carry their own licences
(`fonts/README.md`). tai-gui's UI font, Inter, is under the SIL Open Font
License (`fonts/Inter-LICENSE.txt`). The bundled Iosevka Fixed, the fallback for general
symbols, is under the SIL Open Font License (`fonts/Iosevka-LICENSE.md`).
The bundled Noto Emoji, the fallback for emoji, is under the SIL Open Font
License (`fonts/NotoEmoji-LICENSE`). Fonts found on your system are read
in place and not copied or bundled.
On Windows, tai bundles Microsoft's ConPTY (`conpty.dll`, `OpenConsole.exe`)
from the `Microsoft.Windows.Console.ConPTY` package, under the MIT licence
(`docs/third-party/microsoft-terminal-LICENSE`). Windows Terminal's notice
(`docs/third-party/microsoft-terminal-NOTICE.md`) covers the third-party code
in it.
