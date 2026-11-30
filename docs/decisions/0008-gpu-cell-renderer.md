# ADR 0008: Draw the grid from GPU cell buffers, as Ghostty does

- **Status:** Accepted 2026-10-25 (owner). The prototype and its macOS
  measurements follow on their own branch (decision 3). (2026-10-31: merged
  to main on 2026-10-25 as 36d27d3; see Notes.)
- **Deciders:** owner. Written by the Claude session on the macOS dev host.
- **Superseded in part by:** [ADR 0012](0012-cjk-font-fallback.md), which
  retires the immediate renderer that decision 2 kept for
  `TAI_APPLE_GFX=metal`, and the Metal opt-in with it, and replaces
  decision 1's fontdue rasterising with skrifa and zeno.
- **Related:** [ADR 0001](0001-stack-rust-libghostty-vt-ppxai-server.md)
  (milestone (a) renders with macroquad; milestone (b) moves to winit +
  wgpu; one trigger is macroquad not holding an interactive frame rate on
  the weaker dev host), [ADR 0011](0011-native-gui-egui.md) (decision 2:
  the cell renderer on wgpu in tai-gui, while `tai` keeps the GLSL path),
  [ADR 0014](0014-shared-terminal-core.md) (the shared terminal core).

## Context

tai draws the terminal grid with macroquad's immediate-mode calls. Each
frame it walks the rows of libghostty-vt's render state and calls
`draw_rectangle` for backgrounds and `draw_text_ex` for glyphs, onto a kept
frame texture (`src/main.rs`, the renderer). Three changes made on
2026-10-25 borrowed ideas from Ghostty without changing that model:

- **Two passes** (6b62237): all backgrounds first, with same-colour
  neighbours on a row merged, then all glyphs. Before this, alternating a
  background rectangle and a glyph texture per cell gave macroquad about
  10k draw calls per frame on a full-colour screen. The CPU went into the
  Intel GL driver's per-call work while the GPU sat 97% idle.
- **Dirty rows** (d6a3717): only rows libghostty-vt marks dirty, plus the
  old and new cursor rows, are redrawn onto the kept texture.
- **Glyph pre-caching** (c0cc9cc): a frame's text is measured before any
  of it is drawn, because macroquad's font atlas can grow mid-frame and
  replace the texture that already-queued glyphs point at.

Ghostty's renderer works differently (`src/renderer/generic.zig` at
a887df42, `rebuildCells`, `rebuildRow`, `drawFrame`):

- It keeps the grid on the CPU as **cell buffers**: one background colour
  per cell, and one text instance per glyph (atlas position and size,
  bearings, grid position, colour, flags). Only dirty rows are rebuilt.
- Each frame uploads the buffers and draws the grid in **two GPU draws**:
  one full-screen pass whose fragment shader reads each pixel's cell colour
  (`shaders/glsl/cell_bg.f.glsl`), and one instanced draw of quads, one per
  glyph (`cell_text.v.glsl`, `cell_text.f.glsl`).
- It owns its **glyph atlas** (`src/font/Atlas.zig`), so it controls when
  the atlas grows and what happens to glyphs already placed.

Measured on the macOS dev host (Intel HD 5000, OpenGL, dev builds), with
current main:

- Full-screen colour fill at 12 fps: 18–21% CPU.
- 22 MB `cat` flood: about 0.8–1.0 s.
- ppxaide: 40–55 fps, 2–8% CPU.
- Typing feels delayed, also with builds from before these changes. The
  cause hasn't been measured; drawing is one suspect.

On Linux, popos-tai measured that a full redraw of 131×29 coloured cells
in a debug build on llvmpipe (software GL) takes about as long as the
14 ms parse window, so a flood gets about half the wall time. That reading
isn't proven.

Constraints for a port into the current stack:

- **OpenGL version.** Ghostty's GL renderer needs OpenGL 4.3
  (`src/renderer/OpenGL.zig`, `MIN_VERSION_MAJOR`/`MINOR`) and its shaders
  are `#version 430 core` with SSBOs (`layout(binding = 1, std430)
  readonly buffer bg_cells`). macOS stops at OpenGL 4.1, and miniquad
  0.4.11 asks for a 3.2 core profile (`src/native/macos.rs`). The shaders
  can't be copied; they have to be rewritten without SSBOs.
- **miniquad can do it.** Its `draw` takes `num_instances`, and vertex
  buffers can step `PerInstance` (`src/graphics.rs`). macroquad hands out
  the miniquad context through `get_internal_gl()`, whose `flush()` draws
  macroquad's own batch first. Instancing needs GL 3.3 or
  ARB_instanced_arrays. The macOS 4.1 core context and Mesa have it; the
  Windows drivers tai runs on haven't been checked.
- **Metal** is opt-in (`TAI_APPLE_GFX=metal`) and would need its own MSL
  shaders.
- **libghostty-vt types are `!Send`**, so building the cell buffers stays
  on the main thread, as the current renderer does.

## Decision

1. **Port Ghostty's cell-buffer renderer into milestone (a) now**, on
   miniquad under macroquad, instead of waiting for winit + wgpu in
   milestone (b).
   - **CPU side:** per-row cell buffers rebuilt from dirty rows, as in
     `rebuildRow`. A background colour per cell, and a text instance per
     glyph.
   - **Glyph atlas:** tai's own, with glyphs rasterised by fontdue (already
     a dependency), modelled on `src/font/Atlas.zig`. When it grows it
     copies the old contents instead of repacking, so placed glyphs keep
     their position and the pre-caching of c0cc9cc becomes unnecessary.
   - **Backgrounds:** a `cols × rows` RGBA texture, sampled with nearest
     filtering by a full-screen pass. This replaces the SSBO of
     `cell_bg.f.glsl`.
   - **Text:** one instanced draw, with the per-glyph data as
     per-instance vertex attributes instead of an SSBO. The shader math
     ports from `cell_text.v.glsl`.
   - Cursor, selection, Kitty images and icons keep their current
     macroquad drawing on top, until they need to move too.
   - Record the Ghostty paths and the a887df42 pin in the code, as for
     other ports.
2. **OpenGL first.** Write GLSL that runs on a 3.2 core context (macOS),
   Mesa and Windows. Under `TAI_APPLE_GFX=metal`, tai keeps the current
   renderer until MSL shaders exist.
3. **Gate on the weakest host.** Build it on its own branch and test it on
   the macOS dev host first. It goes to the Linux and Windows sessions only
   when it passes there:
   - It renders the same as main: the glyph stress test, ppxaide, the
     long coloured prompt, font steps (Cmd+= and Cmd+0), and both the 1x
     and Retina displays.
   - It's no slower than main on the colour fill (CPU), the flood (wall
     time) and ppxaide (fps and CPU), and we measure keypress-to-frame
     latency on both.
   - If it fails the performance gate, it stays unmerged and this record
     says why.
4. **Milestone (b) reuses it.** The CPU side (cell buffers, glyph atlas)
   doesn't depend on macroquad. Moving to wgpu then means new GPU code
   only.

## Why this and not the alternatives

- **Wait for wgpu in milestone (b).** Nothing would be thrown away, but
  tai would ride on immediate-mode drawing, with its per-call driver cost
  and macroquad's atlas behaviour, for the whole of milestone (a). The
  CPU side of the port is needed in (b) anyway; only the shaders and the
  draw calls are milestone-(a) code.
- **Keep tuning the immediate-mode renderer.** The two-pass and dirty-row
  changes got most of the easy wins. What's left (per-glyph quads built
  on the CPU each frame, an atlas tai doesn't control) is what Ghostty's
  design removes.
- **Copy Ghostty's GLSL as is.** It needs OpenGL 4.3 and SSBOs, which
  macOS doesn't have.
- **Move to wgpu now, ahead of milestone (b).** That swaps the windowing
  and input layer (winit) at the same time, which is a much larger change
  than the renderer alone, and wgpu on this Intel Mac hasn't been tried.

## Accepted risks

- Two GPU backends to keep working for a while (GLSL now, wgpu later, and
  MSL if Metal stays). The shaders are small.
- A port can drift from Ghostty's behaviour, for example in glyph
  positioning and bearings. The visual gate above compares against main,
  not against Ghostty.
- Owning the atlas means owning its edge cases, such as glyphs larger than
  a cell and font-size changes invalidating it.

## Triggers to revisit

- The prototype fails the macOS performance gate. Then keep the current
  renderer and supersede this record.
- Milestone (b) starts. Then port the GPU side to wgpu and drop the GLSL
  path.
- Ghostty ships the GPU renderer library ADR 0001 mentions. Then consider
  using it instead.
- tai needs colour glyphs (emoji). Ghostty keeps a separate colour atlas
  for those.

## Notes

- **2026-10-25, prototype measurements on the macOS dev host** (decision 3;
  Intel HD 5000, OpenGL, the 1x display, 131×29 grid). Medians of three
  alternating rounds against main 180bfd9. "Immediate" is the prototype
  build with `TAI_RENDERER=immediate`, which matched main's own binary
  within noise.

  | Test | Immediate, dev | Cells, dev | Immediate, release | Cells, release |
  |---|---|---|---|---|
  | Full-colour fill, CPU | 20.4% | 15.6% | 10.2% | 8.1% |
  | Same with backgrounds, CPU | 22.4% | 16.4% | 13.1% | 10.0% |
  | Fill, render time per frame (max) | 2.4 ms (10.8) | 1.5 ms (6.6) | 0.81 ms (3.9) | 0.34 ms (1.6) |
  | 22 MB `cat` | 0.82 s | 0.69 s | 0.63 s | 0.68 s |
  | One-row update, render time | 0.06 ms | 0.10 ms | 0.04 ms | 0.05 ms |
  | Idle, CPU | 4.0% | 4.3% | 4.0% | 4.0% |

  - The release `cat` times overlap (0.51–0.77 s).
  - A one-row update costs a little more, because every changed frame
    redraws all rows from the buffers instead of repainting one row.
  - Typing, measured with a throwaway key-to-echo probe in release builds:
    zsh echoes in 0.1–0.5 ms on both. In frames over 25 ms during heavy
    ppxaide redraws, the renderer's CPU side took 1.1 ms on average (at
    most 3.0) with cells and 2.3–2.8 ms (at most 6.3) with immediate
    mode. The slow frames were 25–45 ms of
    `next_frame` (buffer swap and GPU) on both renderers. Removing those
    stalls needs a different backend, not a different renderer.
  - A static colourful screen (backgrounds, bold, inverse, icons, true
    colour) is pixel-identical between the two. On a 1000-glyph screen,
    1787 edge pixels at the tops of tall accented glyphs differ by up to
    57/255: macroquad's atlas puts its first row of glyphs against the
    texture edge, so linear filtering brightens their top pixel.
  - Not yet checked: the Retina display, font-size steps, Linux, Windows.

- **2026-10-31, the checks listed above as not yet done** (facts only; the
  decision is unchanged).
  - Linux (Xvfb, Mesa llvmpipe), popos-tai: pixel-identical (AE 0) between
    cells, immediate and main for the torture test, a coloured prompt, font
    steps, mouse selection and both kinds of Kitty image. The later shared
    cell walk (3b3cd50) and partial atlas uploads (e96813e) stayed AE 0,
    including a 2,950-glyph stream. During a flood, render time per frame
    went from 5.1 ms to 1.4 ms.
  - Windows (WGL, OpenGL 3.2 core, so GLSL 1.50), the owner on screen:
    ppxaide looks the same on both renderers at normal and enlarged font,
    and a 1,331-glyph test redraws cleanly after each font step. In
    release, a full-screen repaint renders in 0.18–0.26 ms against
    0.40–0.50 ms.
  - macOS: the owner has used ppxaide on the cell renderer since the mouse
    fixes (8133901). No pixel comparison has been made at 2x, and font
    steps on the Retina panel haven't been checked separately.
