# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project Overview

**tai** is a terminal app that runs the **ppxai engine harness** behind a UI built on **libghostty** (Ghostty's embeddable terminal library).

**Status:** milestone (a), the `tai` terminal, works on Linux, macOS and Windows 11. Milestone (b), `tai-gui` (ADR 0011), shipped with it in 0.1.0 (2026-11-30): workspace tabs (ADR 0016) of terminal panes, a chat pane that holds a conversation with ppxai (`/chat`, with interrupt, consent and ppxai's slash commands; ADR 0010), a preview pane that shows the runs `/run` and `/task` start, with their sources (ppxai ADR 0019), consent card and Resume, a Files pane and file viewers. Both binaries share one terminal core under `src/term/` (ADR 0014). `grammar.rs` ports ppxai's `/task` and `/run` grammar (`engine/task_grammar.py`). `src/main.rs` started as `ghostling_rs` from libghostty-rs v0.2.2, and its header records the provenance and tai's changes. Unit tests cover the shortcut mapping, font-size steps and paste encoding (`src/shortcuts.rs`). Font fallback to the bundled Symbols Nerd Font Mono, Iosevka Fixed and Noto Emoji is in `src/fonts.rs` (tai-gui also bundles Inter for its UI), and `fonts/README.md` records where each font comes from.

## Build

Always build through `scripts/cargo.sh`, never plain `cargo`. libghostty-vt's build script runs whichever `zig` is on `PATH`. The pinned Ghostty needs an exact Zig major.minor, 0.17.x, and that's not the system Zig. On first use, the wrapper fetches Zig into `.local/zig/` (`scripts/fetch-zig.sh`, checked against ziglang.org's sha256) and Ghostty into `.local/ghostty/` (`scripts/fetch-ghostty.sh`). `.cargo/config.toml` points `GHOSTTY_SOURCE_DIR` at that checkout. On Windows it also fetches Microsoft's ConPTY package into `.local/conpty/` (`scripts/fetch-conpty.sh`, sha256-pinned) and copies it next to `tai.exe` in `target/debug` and `target/release` (ADR 0007).

- Build: `scripts/cargo.sh build` (the first build fetches Zig and Ghostty and compiles libghostty-vt, a few minutes)
- Run: `scripts/cargo.sh run` (opens a window running `$SHELL`). tai draws with OpenGL on every platform, from GPU cell buffers (`src/cells.rs`, ADR 0008). ADR 0012 retired the immediate-mode renderer and the Metal opt-in, so an OpenGL older than 3.2 is an error. Fonts are read with skrifa and glyphs filled with zeno (`src/fonts.rs`, ADR 0012). `TAI_FRAME_STATS=1` logs per-second frame timings. `TAI_GRAPHEME_WIDTH=unicode` turns on grapheme clustering (mode 2027) as Ghostty's default does; tai's default is `legacy`, because shells' line editors count widths with wcwidth and desync (`src/grapheme.rs`).
- Shortcuts (`src/shortcuts.rs`, following Ghostty's defaults): on macOS, Cmd+C/V copy and paste and Cmd+= / Cmd+- / Cmd+0 change the font size. On Linux and Windows, it's Ctrl+Shift+C/V and Ctrl+= / Ctrl+- / Ctrl+0. Plain Ctrl+C and Ctrl+V go to the shell. The clipboard backend (`src/clipboard.rs`) is miniquad on Linux and Windows and `arboard` on macOS, because miniquad 0.4.11's macOS clipboard is a no-op stub.
- GUI ([ADR 0011](docs/decisions/0011-native-gui-egui.md)): `scripts/cargo.sh run --features gui --bin tai-gui` runs the egui app (`src/bin/tai-gui/`): tab stacks with a terminal pane, a chat pane that starts `ppxai-server --owned` itself, and a preview pane for runs (`runs.rs`). It needs ppxai 1.19.5 or later, for `--owned`: `scripts/fetch-ppxai.sh` pins the release that `scripts/cargo.sh` puts beside tai-gui, where it looks first (ADR 0018; `TAI_PPXAI_SERVER` picks another). It shares the terminal core (`src/term/`, ADR 0014) and tai's other modules (`cells.rs`, `fonts.rs`, `shortcuts.rs`, the pty modules and more) through `#[path]`. On Windows it uses wgpu's GL backend unless `WGPU_BACKEND` says otherwise; on Intel Macs it turns off wgpu's indirect-call validation itself, which crashes the Iris Pro's Metal shader compiler (`WGPU_VALIDATION_INDIRECT_CALL=1` keeps it on; ADR 0011 decision 3). `TAI_FRAME_STATS=1` logs frames, ui time and egui's repaint causes.
- Lint: `scripts/cargo.sh fmt --check` and `scripts/cargo.sh clippy`, and with `--features gui --all-targets` for tai-gui
- Test: `scripts/cargo.sh test`, or `scripts/cargo.sh test <name>` for a single test. The ppxai contract test is manual, because it starts `ppxai-server` and calls a model: `TAI_PPXAI_SERVER=<ppxai-server> scripts/cargo.sh test --features gui --bin tai-gui -- --ignored contract`

`vendor/macroquad` is macroquad 0.4.16 with a clipboard fix, used through `[patch.crates-io]`. Without the fix, macroquad's built-in UI empties the system clipboard on every Ctrl+C. `vendor/macroquad/TAI-PATCHES.md` lists the patches. When bumping macroquad, check whether upstream has fixed issue #546 before dropping the vendored copy.

`rust-toolchain.toml` pins the exact Rust, which rustup installs on first use. Its standard library is compiled into the binaries, and `scripts/third_party_licenses.py` puts the notice that toolchain ships into the archives.

Three pins move together: the `libghostty-vt` git rev in `Cargo.toml` (a libghostty-rs commit, since 0.2.2 lacks `set_resize_pull_scrollback`), `GHOSTTY_COMMIT` in `scripts/fetch-ghostty.sh` (it must equal the crate's `crates/libghostty-vt-sys/build.rs` pin), and `ZIG_VERSION` in `scripts/fetch-zig.sh` (it must match that Ghostty commit's `build.zig.zon` `minimum_zig_version`). `patches/ghostty/` holds upstream fixes backported onto the pin, which `fetch-ghostty.sh` applies; when the pin moves, drop each patch the new pin already contains. The current pin needs none, so the directory doesn't exist.

## Stack

[ADR 0001](docs/decisions/0001-stack-rust-libghostty-vt-ppxai-server.md) records the decision. In short:

- **Rust**, using **libghostty-vt** through the `libghostty-vt` crate, pinned to a libghostty-rs git rev. Pin the Ghostty commit with `GHOSTTY_SOURCE_DIR` (see Build). Full libghostty (`ghostty.h`) supports Apple platforms only, and Ghostty says it's not for outside embedders.
- libghostty-vt has no renderer and no PTY. tai draws the screen and spawns the child process itself.
- **Milestone (a):** a PTY running `$SHELL` or ppxai's TUI, rendered with macroquad (from `ghostling_rs`, with audio off). **Milestone (b):** a native UI on egui over wgpu, with terminals as panes (ADR 0011, accepted after the `tai-gui` prototype).
- **Engine:** tai launches `ppxai-server --owned` with a per-launch `PPXAI_API_TOKEN` as its own child process, on every platform, and reads the port from its first stdout line ([ADR 0010](docs/decisions/0010-engine-link-loopback-tcp.md); `--owned` is ppxai ADR 0017, released in ppxai 1.19.5). `src/bin/tai-gui/engine.rs` implements it. Don't run the engine in-process, which would force a Python host. Don't use stdio JSON-RPC either: it has no interrupt or consent handling.
- All of ppxai's wire format lives in **one Rust client module** (`src/bin/tai-gui/ppxai.rs`), covering one-shot (`/v1/oneshot`, stable, no streaming), chat (`/chat` SSE + `/interrupt` + `/consent`, internal) and tasks (`/v1/agent/*` SSE, not yet sealed). Pin the ppxai version and keep a tai-side contract test for the unstable routes.
- Ghostty's macOS build stamps its objects with a minimum of macOS 13.0. The statically linked `tai` binary still gets rustc's default (10.12 on x86_64) and runs on macOS 12 (ADR 0001 notes). Watch for libghostty-vt calling APIs newer than macOS 12.

Record new architecture decisions in `docs/decisions/`, following its README.

## Sister Projects

tai is built from pieces of two sibling checkouts, taken as needed:

- **`../ppxai`** is the source of the engine. Read its `CLAUDE.md` before using the engine. Its key facts change from release to release, so check them there rather than copying them here.
  - The in-process entry point is `from ppxai.engine import EngineClient`. Since ADR 0016, `from ppxai import EngineClient` no longer works.
  - ppxai pins the import surface that outside consumers rely on in `tests/test_consumer_import_surface.py`. If tai imports new engine modules, that test may need updating in ppxai.
  - The engine also has an HTTP/SSE server mode (`ppxai-server`), which is the one tai uses (ADR 0001). ppxai's `docs/api-gateway.md` is the authority on which routes are stable. The import-surface test above doesn't cover the HTTP routes. tai's own contract test does.
- **`../ppxai-sre`** is the source of the agentic code. Look in `agents/`, `libs/` and `mcp-servers/`. It already embeds the engine in-process, so use it as the reference for doing that. Read its `AGENTS.md`, which `CLAUDE.md` links to, before reusing code from it.

When you bring code over from either project, record where it came from: the repo, the path, and the commit **subject** as well as the sha. ppxai rebases its long-lived branches, so its shas don't stay valid.
- **ppxai runtime data:** `~/.ppxai/` holds sessions, logs, runs, checkpoints and similar data, shared with the other ppxai clients.

## Coding Discipline

These rules come from `../ppxai/CLAUDE.md` and the owner's global `~/.claude/CLAUDE.md`. The global rules on model tiering for subagents and on `rtk` still apply here.

- **Verify, don't assume.** Before you call an anomaly "pre-existing", "unrelated" or "expected", run the check that proves it: `git stash` and rerun, `git blame`, parse just the section you edited, or run `<binary> --version` after a build. If you can't verify, say so: "I'm assuming X because Y, but haven't confirmed." The same standard of evidence applies both to "this is broken" and to "no, it's fine".
- **Make sure an empty result really ran.** A check that never ran prints the same nothing as a check that found nothing. Don't add `2>/dev/null` to a verification command. Print the exit status when "found nothing" is the finding. `grep` exits 1 for no match and 2 for an error.
- **Don't expand scope.** Do what was asked. If you spot something else worth doing, mention it and wait for a yes.
- **Read the source, not summaries.** Commit subjects, ADR titles and subagent reports point you somewhere. They don't prove anything. Open the files that matter, especially when a change in ppxai might affect tai.
- **Check Ghostty before inventing a fix.** libghostty-vt gives tai only the VT layer. Ghostty's app layer has already solved most of what sits above it, so look there first and port its approach:
  - First read the libghostty-vt header for the API you're calling (`.local/ghostty/include/ghostty/vt/`). `key/event.h`, for example, says not to pass C0 control characters as key text, which tai only learned by debugging Ctrl+C.
  - Then read how Ghostty's own app does it: input in `src/input/` and `src/apprt/`, fonts in `src/font/`, locale and OS integration in `src/os/`.
  - When you port from Ghostty, record the path and the pinned commit in the code or the commit message, as for the sister projects.
  - Ghostty doesn't run on Windows. For ConPTY and Windows input, use Windows Terminal (`microsoft/terminal`) as the reference.
  - Quirks of macroquad and miniquad are tai's own; see `docs/lessons/`.
  - Other apps on libghostty have met the same gaps (IME, grapheme clusters, ConPTY resize, font fallback); `docs/lessons/from-libghostty-projects.md` records what they learned and what licence their code is under.
- **No release actions without explicit permission each time.** That covers tagging, creating releases, force-pushing, rewriting pushed history and merging to the default branch.
- **Python code taken from ppxai keeps ppxai's rules:**
  - Python 3.15+ with type hints, dataclasses, `async` for I/O, and pytest.
  - No function-level internal imports and no `if TYPE_CHECKING:`. Break import cycles with a `Protocol` in a leaf module instead (see ppxai's `docs/patterns/protocol-dependency-inversion.md`).
- **Write down hazards in the repo.** When you find a hazard that's true on any machine, can be confirmed with grep, and changes what someone does, propose recording it in the repo, for example under `docs/lessons/`. Don't commit it without asking. Per-host AI memory doesn't sync between machines.

## Commit Guidelines

- Don't add Claude credits, `Co-Authored-By` lines, `Claude-Session:` lines or "Generated with Claude Code" lines to commits or PRs. This is ppxai's rule, applied here too.
- Never commit secrets, hostnames, usernames, file paths containing usernames or environment-specific details. In docs and PRs, use placeholders such as `/path/to/project`.

## Repo Conventions

- `.local/` is gitignored scratch space for local-only files.
