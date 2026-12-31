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

- **Not tested in 0.2.0** (released 2026-12-27): following the light or
  dark setting of a real Linux desktop (only a simulated one, under X11);
  tai-gui on Wayland; Apple Silicon; and a macOS archive downloaded with a
  browser, which macOS quarantines.
- **0.1.0's licence notices are incomplete**: its archives don't name
  wuffs, a UTF-8 decoder, Zig's runtime or Rust's standard library, and
  list some crates (17 to 39 by platform) without their texts. Its Linux
  tai-gui also has KDE protocol code generated from LGPL-2.1 files, which
  the notices don't say. Both are fixed from 0.1.1 on
  (`scripts/third_party_licenses.py`, winit's patch 4); 0.1.0's archives
  are still published as they were.
- **Licences on Windows**: Windows builds use Visual Studio Community
  2026, whose terms allow building open-source applications (owner agreed
  to them for tai, 2026-12-26). Microsoft's C runtime stays linked
  statically (owner, 2026-12-26). The accepted uncertainty, from a reading
  of Microsoft's terms that isn't legal advice:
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
