# Open items

What's known and not yet done, with where it stands. Decisions live in
`docs/decisions/`; this list points at them. Update it when an item is
done or decided.

## Waiting for a decision

- **Themes** ([ADR 0017](decisions/0017-themes.md), a draft): Ghostty's
  theme format, a tai config file, light and dark for terminals and
  tai-gui. Open: how many themes to bundle, and whether tai gets a config
  file now. Until it's decided, tai-gui stays with light and dark as egui
  gives them, and on Linux its panes are always dark (winit reports no
  system theme there).
- **Web app view (PWA)**: showing a web app, or one with a Python or
  JS/TS backend, inside tai-gui, as ppxai's web app does with its
  `/preview` routes. Options considered: a webview in a tab or a window,
  an embedded browser engine, or the system browser in app mode.
- **ppxai-server in the archives** ([ADR 0018](decisions/0018-bundle-ppxai-server.md),
  a draft): ship the tested `ppxai-server` beside tai-gui, so the chat
  works out of the box. ppxai 1.19.7's notices name the native libraries
  that 1.19.6's left out, on macOS and Linux; on Windows they still leave
  out Python's own libraries and Microsoft's runtime DLLs. tai would pin one
  ppxai release that shares `~/.ppxai` with the user's other ppxai
  clients. Next: decide whether to accept it for macOS and Linux first.
- **A drop on an empty shell prompt**: today the path is pasted as
  anywhere else. Considered: a comment line, a leading space with the
  cursor before the path, or a note from tai that the shell never sees.
- **Images the shell draws**: a dropped image drawn through tai's shell
  integration (a widget that asks tai to draw it and gets a fresh prompt
  below it), instead of rows inserted above the prompt.

## Small parity items (ppxai's web app)

- Welcome quick-command buttons on an empty chat (`/help`, `/tools
  enable`, `/provider list`, `/model list`).
- A time on each message.

## For ppxai

- **Undo without agent mode**: ppxai saves file checkpoints only for
  `/auto` tasks, so tai-gui's Undo stays greyed. Ask ppxai to save them
  for ordinary chat edits.
- **On/off settings shown as True/False** in command results.
- **pi and Kitty images**: pi turns on inline images only for terminals
  it knows by `TERM_PROGRAM`; in tai they need `PI_IMAGE_PROTOCOL=kitty`.
  Worth reporting to pi.

## Releases

- **0.1.0's licence notices are incomplete**: its archives don't name
  wuffs, a UTF-8 decoder, Zig's runtime or Rust's standard library, and
  list some crates (17 to 39 by platform) without their texts. Its Linux
  tai-gui also has KDE protocol code generated from LGPL-2.1 files, which
  the notices don't say. Both are fixed in 0.1.1, released 2026-12-26 for
  macOS and Linux (`scripts/third_party_licenses.py`, winit's patch 4).
- **Licences on Windows**: 0.1.1 has no Windows archive yet. The notices
  are checked on a Windows host: they now carry Windows Terminal's notice
  for ConPTY and name Microsoft's STL instead of libc++. Windows builds
  use Visual Studio Community 2026, whose terms allow building open-source
  applications (owner agreed to them for tai, 2026-12-26). Still open:
  whether those terms' rules for Distributable Code apply to Microsoft's C
  runtime, which is linked statically and isn't on their list of files.
- **CI**: each platform's host builds its own archive by hand
  (`.claude/skills/build-install`); there's no GitHub Actions build yet.
- **macOS**: Intel builds only, unsigned and not notarized; Apple Silicon
  runs them under Rosetta.

## Next surveys

- **ppxaide parity**: tai is to replace ppxaide too (ADR 0011's list).

## Dropped

- **Agent mode (`/auto`)** in tai-gui: not needed alongside one-off runs
  and tasks (owner, 2026-11-29).
