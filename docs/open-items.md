# Open items

What's known and not yet done, with where it stands. Decisions live in
`docs/decisions/`; this list points at them. Update it when an item is
done or decided.

## Waiting for a decision

- **Web app view (PWA)**: showing a web app, or one with a Python or
  JS/TS backend, inside tai-gui, as ppxai's web app does with its
  `/preview` routes. Options considered: a webview in a tab or a window,
  an embedded browser engine, or the system browser in app mode.
- **A drop on an empty shell prompt**: today the path is pasted as
  anywhere else. Considered: a comment line, a leading space with the
  cursor before the path, or a note from tai that the shell never sees.
- **Images the shell draws**: a dropped image drawn through tai's shell
  integration (a widget that asks tai to draw it and gets a fresh prompt
  below it), instead of rows inserted above the prompt.

## Accepted, being built

- **Themes** ([ADR 0017](decisions/0017-themes.md), accepted 2026-12-26):
  Ghostty's theme format with two bundled themes and a tai config file
  (step 1, done), following the desktop's light or dark setting (step 2, on
  branch `themes-step2`), and switching while running, from tai-gui's View
  menu and with a shortcut in both (step 3, on branch `themes-step3`). 0.2.0
  doesn't wait for it.

## Small parity items (ppxai's web app)

- Welcome quick-command buttons on an empty chat (`/help`, `/tools
  enable`, `/provider list`, `/model list`).
- A time on each message.

## For ppxai

- **Undo without agent mode**: ppxai saves file checkpoints only for
  `/auto` tasks, so tai-gui's Undo stays greyed. Ask ppxai to save them
  for ordinary chat edits.
- **On/off settings shown as True/False** in command results.
- **Old Office attachments**: ppxai 1.19.7 accepts `.doc`, `.xls` and
  `.ppt` files, but its read tools fail on them, so the model can't read
  what tai-gui's chat attached. `.docx`, `.xlsx` and `.pptx` work. ppxai
  should refuse or convert them; a warning in tai-gui is optional.
- **pi and Kitty images**: pi turns on inline images only for terminals
  it knows by `TERM_PROGRAM`; in tai they need `PI_IMAGE_PROTOCOL=kitty`.
  Worth reporting to pi.

## Releases

- **ppxai-server in the archives, for 0.2.0**
  ([ADR 0018](decisions/0018-bundle-ppxai-server.md), accepted
  2026-12-26): the tested `ppxai-server` beside tai-gui on all three
  platforms, so the chat works out of the box. Waits for a ppxai release
  with a complete Windows notice: 1.19.7's leaves out Python's own
  libraries and Microsoft's runtime DLLs. Done in tai: a pinned fetch
  script (`scripts/fetch-ppxai.sh`, at 1.19.7 for development), tai-gui
  looking beside itself first, and packaging with the server's licences.
  To do: pin that ppxai release, and run the contract test against the
  pinned server on each platform.
- **0.1.0's licence notices are incomplete**: its archives don't name
  wuffs, a UTF-8 decoder, Zig's runtime or Rust's standard library, and
  list some crates (17 to 39 by platform) without their texts. Its Linux
  tai-gui also has KDE protocol code generated from LGPL-2.1 files, which
  the notices don't say. Both are fixed in 0.1.1, released 2026-12-26 for
  macOS and Linux (`scripts/third_party_licenses.py`, winit's patch 4).
- **Licences on Windows**: 0.1.1's Windows archive is built after the tag,
  with the notices checked: they carry Windows Terminal's notice
  for ConPTY and name Microsoft's STL instead of libc++. Windows builds
  use Visual Studio Community 2026, whose terms allow building open-source
  applications (owner agreed to them for tai, 2026-12-26). Microsoft's
  C runtime stays linked statically (owner, 2026-12-26). The accepted
  uncertainty, from a reading of Microsoft's terms that isn't legal advice:
  the Windows SDK's list allows linking `libucrt` in, but no list found
  names `libcmt` or `libvcruntime`; and the terms ask that end users agree
  to protect Microsoft's code, which tai's MIT licence and notices haven't
  been checked against. The alternative is shipping `vcruntime140.dll`
  beside the binaries.
- **CI**: each platform's host builds its own archive by hand
  (`.claude/skills/build-install`); there's no GitHub Actions build yet.
- **macOS**: Intel builds only, unsigned and not notarized; Apple Silicon
  runs them under Rosetta.

## Next surveys

- **ppxaide parity**: tai is to replace ppxaide too (ADR 0011's list).

## Dropped

- **Agent mode (`/auto`)** in tai-gui: not needed alongside one-off runs
  and tasks (owner, 2026-11-29).
