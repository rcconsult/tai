# Architecture Decision Records (ADRs)

## Index

Status is summarised; the record itself is authoritative.

| # | Decision | Status |
|---|---|---|
| [0001](0001-stack-rust-libghostty-vt-ppxai-server.md) | Rust + libghostty-vt for the UI, ppxai-server as a child process for the engine | ✅ Accepted 2026-10-24; decision 4 superseded by 0010 |
| [0002](0002-windows-11-support.md) | Windows 11 support: MSVC, ConPTY via portable-pty, loopback TCP to the engine | ✅ Accepted 2026-10-24; decision 7's precondition superseded by 0010 |
| [0003](0003-utf-8-everywhere.md) | UTF-8 everywhere, with the locale sensed per OS | ✅ Accepted 2026-10-24 |
| [0004](0004-windows-system-conpty.md) | Use Windows' own ConPTY, not whatever `conpty.dll` the DLL search finds | ✅ Accepted 2026-10-25; superseded by 0007 |
| [0005](0005-kitty-images.md) | Kitty images: identify tai with `TERM_PROGRAM`, and draw virtual placements | ✅ Accepted 2026-10-25 |
| [0006](0006-sixel-to-kitty.md) | Accept Sixel by translating it into Kitty images | ✅ Accepted 2026-10-25; decisions 1 and 3 superseded by 0009 |
| [0007](0007-bundle-conpty.md) | Bundle Microsoft's ConPTY with tai on Windows, so image sequences and DA1 reach tai | ✅ Accepted 2026-10-25 |
| [0008](0008-gpu-cell-renderer.md) | Draw the grid from GPU cell buffers, as Ghostty does, in milestone (a) | ✅ Accepted 2026-10-25; merged 2026-10-25; decision 2's immediate renderer retired by 0012 |
| [0009](0009-sixel-not-advertised.md) | Translate Sixel as xterm draws it, but don't advertise it unless `TAI_SIXEL=1` | ✅ Accepted 2026-10-26 |
| [0010](0010-engine-link-loopback-tcp.md) | Reach ppxai-server over loopback TCP on every platform, then ppxai's strict mode | ✅ Accepted 2026-11-01; `--owned` shipped in ppxai 1.19.5, plain-mode fallback not built |
| [0011](0011-native-gui-egui.md) | A Rust-native GUI on egui, with terminals as panes | ✅ Accepted 2026-11-01, after the prototype |
| [0012](0012-cjk-font-fallback.md) | Ask the OS for fonts that tai lacks, and draw every glyph with skrifa; retire the immediate renderer | ✅ Accepted 2026-11-01; decision 7 superseded by 0015 |
| [0013](0013-terminals-by-alias.md) | Reach a terminal by its number or name, and type a command into it | ✅ Accepted 2026-11-23; tested on all three |
| [0014](0014-shared-terminal-core.md) | One terminal core for tai and tai-gui, under `src/term/`, built in five steps | ✅ Accepted 2026-11-27; all five steps merged |
| [0015](0015-ime-and-dead-keys.md) | IME and dead keys in tai and tai-gui, through one input model in the core | ✅ Accepted 2026-11-28; implemented 2026-11-28 (tai on Linux X11 only) |
| [0016](0016-workspace-tabs.md) | Workspace tabs in tai-gui, each a project of its own (layout, chat, runs, terminals) | ✅ Accepted 2026-11-29; implemented (steps 1-4) |
| [0017](0017-themes.md) | Themes for tai and tai-gui in Ghostty's format, with light and dark | 📝 Proposed 2026-11-29 (draft; light and dark stay until decided) |
| [0018](0018-bundle-ppxai-server.md) | Bundle ppxai-server with tai-gui in the release archives | ✅ Accepted 2026-12-26, from 0.2.0 on all three platforms; not implemented, waits for a ppxai release with a complete Windows notice |

Numbering is sequential. The next record is `0019`.

## About these records

These records follow ppxai's convention (`../ppxai/docs/decisions/README.md`).
Each one is short and dated, and covers a decision where the right choice
isn't obvious or where we deliberately put off the proper solution. Each
names:

- **Context:** the problem and its constraints, with the sources read
  (repo, path, commit subject and sha)
- **Decision:** what we chose
- **Why this and not the alternatives:** the trade-off we accepted
- **Triggers to revisit:** concrete signals that should prompt a re-evaluation

File names follow `NNNN-short-slug.md`, lowercase kebab-case. Never
renumber or reuse a number.

Once a record is Accepted, it doesn't change. To change a decision, write a
new record that supersedes the old one, and add a "Superseded by:" line to
the old one. The one exception is fixing facts to match what actually
shipped without changing the decision, such as a path, a version label or
a ticked checklist. Mark that kind of edit with a dated note.
