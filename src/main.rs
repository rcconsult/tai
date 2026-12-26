//! tai milestone (a): a terminal running `$SHELL` in a PTY on libghostty-vt.
//!
//! Taken from uzaaft/libghostty-rs `example/ghostling_rs/src/main.rs` at tag
//! v0.2.2 (a3a9676, "release: 0.2.2"), licensed MIT OR Apache-2.0. tai's
//! changes: window title, XTVERSION and log name, `COLORTERM`, a login shell on macOS, default signal handling for the
//! shell, HiDPI and baseline fixes, the copy/paste/font-size shortcuts in
//! `shortcuts.rs`, icon font fallback in `fonts.rs`, and the grid drawn
//! from cell buffers and tai's own glyph atlas (ADRs 0008 and 0012).
//!
//! Original description follows.
//!
//! A Rust port of Ghostling, using the `ghostty` crate for safe, idiomatic
//! `libghostty-vt` Rust bindings, and macroquad instead of raylib for
//! window management and rendering.
//!
//! This is quite a feature-rich implementation of a terminal emulator in
//! spite of its ~1kLoC size, which goes to show how much heavy-lifting
//! `libghostty-vt` is able to achieve behind a simple interface.

#![deny(unsafe_code)] // Well, almost.
use std::{
    cell::Cell,
    time::{Duration, Instant},
};

use macroquad::{
    input::utils,
    miniquad::{
        CursorIcon, EventHandler, KeyMods, conf,
        window::{order_quit, set_mouse_cursor},
    },
    prelude::*,
};

use libghostty_vt::{
    Terminal, build_info,
    color::Rgb,
    key::{self, Key},
    kitty::graphics::{Graphics, PlacementIterator},
    mode::Mode,
    point::{Coordinate, Point},
    render::{CellIterator, Dirty, RenderState, RowIterator},
    screen::RowSemanticPrompt,
};

use crate::fonts::{Coverage, Face, Typeface};
use crate::pty::{Child, Pty, PtyError};
use crate::shortcuts::Action;

mod appearance;
mod cells;
mod clipboard;
mod config;
mod discovery;
mod fonts;
mod grapheme;
mod identity;
mod locale;
mod placeholders;
#[cfg(windows)]
#[path = "pty_windows.rs"]
mod pty;
mod pty_input;
mod selection;
mod term;
// tai starts shells with it; only tai-gui reads the folder they report.
#[allow(dead_code)]
mod shell_integration;
mod shortcuts;
mod sixel;
mod theme;
#[cfg(windows)]
mod title_bar;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// A material that copies a texture to the screen without blending.
///
/// Drawing a glyph into the frame's render target blends the alpha channel
/// too, which leaves alpha below 1 on antialiased edges. Presenting that
/// texture with macroquad's default alpha blending then mixes those edges
/// with the back buffer and darkens them. The shaders are macroquad's
/// default ones (vendor/macroquad/src/quad_gl.rs, `shader` module).
fn present_material() -> Result<Material> {
    const VERTEX: &str = r#"#version 100
    attribute vec3 position;
    attribute vec2 texcoord;
    attribute vec4 color0;

    varying lowp vec2 uv;
    varying lowp vec4 color;

    uniform mat4 Model;
    uniform mat4 Projection;

    void main() {
        gl_Position = Projection * Model * vec4(position, 1);
        color = color0 / 255.0;
        uv = texcoord;
    }"#;
    const FRAGMENT: &str = r#"#version 100
    varying lowp vec4 color;
    varying lowp vec2 uv;

    uniform sampler2D Texture;

    void main() {
        gl_FragColor = color * texture2D(Texture, uv);
    }"#;
    let shader = ShaderSource::Glsl {
        vertex: VERTEX,
        fragment: FRAGMENT,
    };
    // The default pipeline params have blending off.
    Ok(load_material(shader, MaterialParams::default())?)
}

// ---------------------------------------------------------------------------
// Adjustable constants for the renderer. All of these are chosen empirically,
// so feel free to tweak and tune these settings to your liking :)
// ---------------------------------------------------------------------------

// The padding from the window's edges is the terminal core's, shared with
// tai-gui (src/term/mod.rs).
use crate::term::PADDING;

/// Notches of a mouse wheel in miniquad's wheel travel, which differs by
/// platform (miniquad 0.4.11 src/native): WM_MOUSEWHEEL's WHEEL_DELTA,
/// 120, on Windows; on macOS a line delta times 10, or a trackpad's
/// points; on Linux, X11 sends exactly 1 per button 4 or 5 press and
/// Wayland surface pixels, about 10 per notch. tai can't tell X11 from
/// Wayland, so a travel of exactly 1 counts as X11's notch.
fn wheel_notches(travel: f32) -> f32 {
    if cfg!(windows) {
        travel / 120.0
    } else if cfg!(target_os = "linux") && travel.abs() == 1.0 {
        travel
    } else {
        travel / 10.0
    }
}

/// Hold the mouse for tai's window while a button is down, as winit does
/// for tai-gui. miniquad 0.4.11 never calls SetCapture, so once a drag
/// left the window Windows sent it no WM_MOUSEMOVE, and a selection
/// couldn't autoscroll past the edge, and a button let go outside the
/// window never reached tai. With the capture, both reach miniquad's
/// window procedure, which takes the signed coordinates past the edge.
#[cfg(windows)]
#[allow(unsafe_code)]
fn capture_mouse(held: bool, captured: &mut bool) {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetActiveWindow, ReleaseCapture, SetCapture,
    };
    if held == *captured {
        return;
    }
    // SAFETY: user32 calls with no pointers, from the thread that owns the
    // window (macroquad runs tai's loop on it); GetActiveWindow is that
    // thread's own active window, or null.
    unsafe {
        if held {
            let hwnd = GetActiveWindow();
            if hwnd.is_null() {
                return;
            }
            SetCapture(hwnd);
        } else {
            ReleaseCapture();
        }
    }
    *captured = held;
}

/// Horizontal gap between cells. This is usually not necessary for
/// TrueType fonts, but for bitmap fonts like macroquad's builtin font
/// this should be set to a positive value.
const CELL_GAP: f32 = 0.0;

/// Vertical gap between rows.
const ROW_GAP: f32 = 12.0;

/// How long to wait for the shell's echo after sending typed input. Reading
/// right after the write finds nothing yet, which put each echo a frame late.
/// A shell echoes within a millisecond or two; the wait ends as soon as it
/// does, so this only bounds the frame time when nothing comes back.
const ECHO_WAIT: Duration = Duration::from_millis(4);

/// How far into a frame the pty's output may be parsed before the frame is
/// drawn. Parsing stops earlier once the queued output runs out. A child
/// that never pauses can't starve the screen, and parsing still gets most
/// of a 60 Hz frame: a fixed 8 ms per frame halved flood throughput on
/// Linux and cost about 40% on macOS.
const PARSE_DEADLINE: Duration = Duration::from_millis(14);

#[macroquad::main(macroquad_conf)]
async fn main() -> Result<()> {
    // Make libghostty-vt emit through the same tracing subscriber.
    // SAFETY: no other thread exists yet, so none is inside libghostty.
    #[allow(unsafe_code)]
    unsafe { libghostty_vt::set_logger(Some(Box::new(libghostty_vt::log::TracingLogger))) }?;

    // Font sizes are in logical (screen) points; the glyph atlas rasterizes
    // glyphs at font_size * dpi_scale, so they stay crisp on HiDPI / Retina
    // displays without scaling here.
    let coverage = Coverage::new()?;

    // Compute the initial grid from the window size
    // and measured cell metrics.
    let mut dims = Dimensions::new(&coverage, shortcuts::DEFAULT_FONT_SIZE);
    let (cols, rows) = dims.grid_size();

    // Track window size so we only recalculate the grid on actual changes.
    //
    // This is kept in a Cell<T> since the terminal effect handler
    // has to keep a reference to it, and we also want to modify it in the
    // main loop below. Don't worry, this is completely safe and is just
    // here to make the Rust compiler happy.
    let grid_size = Cell::new((cols, rows));
    // Same for the cell size in physical pixels, which changes with the
    // DPI scale.
    let cell_pixels = Cell::new(dims.cell_pixels());
    // When a font-size change resizes the grid. Each resize reflows the
    // screen and makes the shell redraw its prompt, so a run of size steps
    // is applied once, after the last one.
    let mut resize_due: Option<Instant> = None;

    // Spawn a child shell connected to a pseudo-terminal. On Windows this
    // restricts tai's DLL search to its own folder and System32 (ADR 0007),
    // so keep it after the window and GL context exist, as it is here inside
    // macroquad::main.
    let (pty, mut child) = Pty::new(dims, None)?;

    // Install the PNG decoder Kitty images need (src/term/images.rs). It's
    // process-global, so it goes before any terminal is created.
    // SAFETY: the pty's reader thread never calls libghostty (its types are
    // !Send), and no terminal exists yet.
    #[allow(unsafe_code)]
    unsafe {
        term::images::install_png_decoder()
    };

    // The desktop's light or dark setting, asked for once it decides.
    let mut desktop = None;
    follow_desktop(&mut desktop);

    // Create a ghostty virtual terminal with the computed grid, with the
    // options tai and tai-gui share (src/term/setup.rs). It holds all the
    // parsed screen state (cells, cursor, styles, modes) but knows nothing
    // about the pty or the window.
    let mut terminal = term::setup::new_terminal(cols, rows, dims.cell_pixels())?;

    // Accept Kitty images, as tai-gui does (src/term/images.rs).
    term::images::enable(&mut terminal)?;

    // Answer programs' queries: device attributes, sizes, XTVERSION and the
    // rest, as tai-gui does (src/term/setup.rs).
    term::setup::answer_queries(
        &mut terminal,
        |data| pty.reply(data),
        || (grid_size.get(), cell_pixels.get()),
    )?;

    // Create the objects used in rendering the terminal, including the
    // render state and various reusable iterators.
    let mut renderer = Renderer::new()?;

    // Create various objects used for input handling and encoding.
    // These include a key encoder, a reusable key event object, a mouse
    // encoder, a reusable mouse event object, and a byte buffer storing
    // encoded events to be written back into the PTY.
    //
    // The encoders translate input events into the correct VT escape
    // sequences, respecting terminal modes like application cursor keys,
    // the Kitty keyboard protocol, SGR mouse reporting and tracking modes,
    // etc.
    let mut input = Input::new()?;

    // Translates Sixel images in the pty's output into Kitty images.
    let mut sixel = sixel::Translator::new();

    tracing::info!(
        "tai | simd: {}, optimize: {:?}",
        if build_info::supports_simd()? {
            "enabled"
        } else {
            "disabled"
        },
        build_info::optimize_mode()?,
    );
    tracing::info!("Initialized terminal with size {cols}x{rows}");

    // The look the title bar was last given.
    #[cfg(windows)]
    let mut title_bar_dark = None;

    let mut stats = FrameStats::new();
    // The selection badge's text, while there is a selection.
    let mut selection_badge: Option<String> = None;

    // Each frame: handle resize → read pty → process input → render.
    loop {
        let frame_start = Instant::now();
        // Recalculate grid dimensions when the window is resized.
        // We update both the ghostty terminal (so it reflows text) and the
        // pty's winsize (so the child shell knows about the new size and
        // can send SIGWINCH to its foreground process group).
        if dims.update(&coverage) {
            apply_dims(dims, &grid_size, &cell_pixels, &mut terminal, &pty)?;
            resize_due = None;
        } else if resize_due.is_some_and(|due| Instant::now() >= due) {
            resize_due = None;
            // Skip it when the steps cancelled out (up three, down three).
            if (dims.grid_size(), dims.cell_pixels()) != (grid_size.get(), cell_pixels.get()) {
                apply_dims(dims, &grid_size, &cell_pixels, &mut terminal, &pty)?;
            }
        }

        // Follow the desktop from light to dark and back.
        if follow_desktop(&mut desktop) {
            term::setup::theme_changed(&mut terminal, |report| pty.reply(report))?;
        }
        // Here for the shortcut on the frame before too. The window opened
        // with the start's look (`macroquad_conf`).
        #[cfg(windows)]
        {
            let dark = theme::current().dark;
            if title_bar_dark != Some(dark) {
                title_bar_dark = Some(dark);
                title_bar::set_dark(dark);
            }
        }

        // Do different things based on whether the child process
        // (the user shell) is still active or not. We only want to keep
        // processing inputs and communicate with the child when it's
        // alive, and when it's exited we should handle cleanup properly.
        input.update_mouse_cursor(&terminal, dims, matches!(child, Child::Active(_)))?;

        // Typing or output can move or clear the selection.
        let mut content_changed = false;
        // The render state's dirty flags track cells, not the selection.
        let mut selection_cleared = false;
        match child {
            Child::Active(_) => {
                // Forward keyboard/mouse input only while the child is alive.
                input.handle_keyboard_input(&terminal)?;
                // A key that sends input clears the selection, as Ghostty's
                // default selection-clear-on-typing does (src/Surface.zig at
                // 108cacb1, keyCallback). Paste and mouse reports don't.
                if !input.response.is_empty() && terminal.selection()?.is_some() {
                    terminal.set_selection(None)?;
                    selection_cleared = true;
                }
                input.handle_mouse_input(&mut terminal, dims)?;

                // Run the app shortcuts the keyboard handler picked out.
                for action in std::mem::take(&mut input.actions) {
                    match action {
                        Action::NextTheme => {
                            if theme::cycle() {
                                term::setup::theme_changed(&mut terminal, |report| {
                                    pty.reply(report)
                                })?;
                            }
                        }
                        Action::Copy => copy_selection(&terminal)?,
                        Action::Paste => {
                            if let Some(text) = clipboard::get() {
                                let bracketed = terminal.mode(Mode::BRACKETED_PASTE)?;
                                input
                                    .response
                                    .extend(shortcuts::encode_paste(&text, bracketed)?);
                            }
                        }
                        Action::FontBigger | Action::FontSmaller | Action::FontReset => {
                            let size = shortcuts::next_font_size(dims.font_size, action);
                            if size != dims.font_size {
                                // The renderer starts an empty glyph atlas for
                                // the new size.
                                dims = Dimensions::new(&coverage, size);
                                // Draw at the new size right away; resize the
                                // grid once the steps stop.
                                resize_due = Some(Instant::now() + shortcuts::RESIZE_SETTLE);
                            }
                        }
                    }
                }

                // Files dropped on the window: their paths at the prompt,
                // quoted for the shell and not run, as tai-gui pastes them
                // into a terminal (shortcuts.rs, `dropped_paths`). An image
                // is shown too, here in the terminal (`show_dropped_image`),
                // where tai-gui opens a tab for it, but only at a prompt the
                // shell marks (OSC 133): not over a full-screen program,
                // and not where tai can't tell where the shell's line is.
                let dropped: Vec<std::path::PathBuf> = macroquad::input::get_dropped_files()
                    .into_iter()
                    .filter_map(|f| f.path)
                    .collect();
                if dropped.iter().any(|p| term::images::is_shown_image(p))
                    && terminal.is_cursor_at_prompt()?
                {
                    let (cols, rows) = grid_size.get();
                    let (cell_w, cell_h) = cell_pixels.get();
                    // At most the screen's width, and half its height.
                    let fit = (u32::from(cols) * cell_w, u32::from(rows) * cell_h / 2);
                    for path in dropped.iter().filter(|p| term::images::is_shown_image(p)) {
                        match dropped_image(path, fit) {
                            Ok((rgba, width, height)) => {
                                show_dropped_image(&mut terminal, &rgba, width, height, cell_h)?;
                                content_changed = true;
                            }
                            Err(e) => tracing::warn!("dropped image {}: {e}", path.display()),
                        }
                    }
                }
                let text =
                    shortcuts::dropped_paths(dropped.iter().map(|p| p.as_path()), cfg!(windows));
                if !text.is_empty() {
                    let bracketed = terminal.mode(Mode::BRACKETED_PASTE)?;
                    input
                        .response
                        .extend(shortcuts::encode_paste(&text, bracketed)?);
                }

                // Write the composed response back to the PTY,
                // and clear it in preparation of the next frame.
                let typed = !input.response.is_empty();
                content_changed |= typed;
                pty.write(&input.response);
                input.response.clear();
                // Give the shell a moment to echo what was just typed, so the
                // echo is drawn this frame instead of the next one.
                if typed {
                    pty.wait_readable(ECHO_WAIT);
                }

                // Sixel images become Kitty images on the way in (ADR 0006).
                let cell_height = cell_pixels.get().1;
                let mut write = |bytes: &[u8]| {
                    content_changed = true;
                    sixel.feed(bytes, cell_height, &mut |out| terminal.vt_write(out));
                };
                match pty.read(&mut write, frame_start + PARSE_DEADLINE) {
                    Ok(_) => {}
                    Err(PtyError::EndOfStream) => {
                        // EOF — the child's side of the pty is closed.
                        child.mark_exited();
                    }
                    Err(PtyError::OtherError(e)) => {
                        // Other error — the child's side of the pty is closed.
                        tracing::error!("failed to read from pty: {e}");
                        child.mark_exited();
                    }
                }
            }
            // Try to reap the child if it had already exited.
            //
            // EOF can arrive before the child is waitable, so a single
            // WNOHANG attempt right at EOF may miss.  We also check for
            // signal death so the banner can report it properly.
            Child::Exited(_) => {
                child.try_reap();
                // FIXME: For some reason the child isn't being reaped properly.
                // Let's just unconditionally quit for now.
                order_quit();
            }
            Child::Reaped(ref status) => {
                tracing::info!("Child process exited: {status:?}");
                order_quit();
            }
        }

        // Draw the current terminal screen. Mouse buttons and the wheel may
        // change what's shown without changing any cell (a selection being
        // dragged, the viewport scrolled), so they always redraw. Typing
        // doesn't need to: the shell's echo changes cells.
        let mouse_active = mouse_wheel() != (0.0, 0.0)
            || [MouseButton::Left, MouseButton::Right, MouseButton::Middle]
                .into_iter()
                .any(|b| is_mouse_button_down(b) || is_mouse_button_released(b));
        if mouse_active || content_changed || selection_cleared {
            selection_badge = selection::text(&terminal)?.map(|text| selection::summary(&text));
        }
        let render_start = Instant::now();
        renderer.render_terminal(
            &terminal,
            dims,
            &coverage,
            input.keys.preedit(),
            mouse_active || selection_cleared,
        )?;
        input.place_ime(renderer.cursor(), dims);
        if let Some(badge) = &selection_badge {
            renderer.draw_selection_badge(badge, dims, &coverage);
        }
        let render_end = Instant::now();
        next_frame().await;
        if let Some(stats) = stats.as_mut() {
            stats.record(frame_start, render_start, render_end, Instant::now());
        }
    }
}

/// Per-second frame timings, logged when `TAI_FRAME_STATS=1`, for comparing
/// renderers (ADR 0008).
struct FrameStats {
    since: Instant,
    frames: u32,
    /// Sums and maxima, in seconds: the whole frame, the renderer's CPU
    /// side, and `next_frame` (macroquad's own draws and the buffer swap).
    total: (f64, f64),
    render: (f64, f64),
    present: (f64, f64),
}

impl FrameStats {
    fn new() -> Option<Self> {
        (std::env::var("TAI_FRAME_STATS").as_deref() == Ok("1")).then(|| Self {
            since: Instant::now(),
            frames: 0,
            total: (0.0, 0.0),
            render: (0.0, 0.0),
            present: (0.0, 0.0),
        })
    }

    fn record(&mut self, start: Instant, render: Instant, rendered: Instant, end: Instant) {
        let add = |acc: &mut (f64, f64), d: Duration| {
            acc.0 += d.as_secs_f64();
            acc.1 = acc.1.max(d.as_secs_f64());
        };
        add(&mut self.total, end - start);
        add(&mut self.render, rendered - render);
        add(&mut self.present, end - rendered);
        self.frames += 1;
        if end - self.since >= Duration::from_secs(1) {
            let n = f64::from(self.frames);
            let ms = |acc: (f64, f64)| (acc.0 / n * 1000.0, acc.1 * 1000.0);
            let (t, r, p) = (ms(self.total), ms(self.render), ms(self.present));
            tracing::info!(
                "frames {} | frame avg {:.2} max {:.2} ms | render avg {:.2} max {:.2} ms | next_frame avg {:.2} max {:.2} ms",
                self.frames,
                t.0,
                t.1,
                r.0,
                r.1,
                p.0,
                p.1
            );
            *self = Self::new().expect("stats are on");
        }
    }
}

/// Draw a dropped image in the terminal, a full-width block of its own,
/// only where the shell marks its prompt (OSC 133, from tai's shell
/// integration): without the marks tai can't tell where the shell's line
/// is, and the shell's redraw would write over the image (seen on macOS),
/// so only the path is pasted. Rows are inserted above the prompt's first
/// row and the image drawn there: the prompt, what's typed and the cursor
/// move down together, so a shell that redraws its line with relative
/// moves (zsh) still lands on it. On Windows the image goes below the
/// cursor's line instead: ConPTY keeps its own copy of the screen and the
/// shell's line is drawn where ConPTY has it, so inserted rows would put
/// the image over the line (seen with PSReadLine), while below it the line
/// stays in place on the prompt's row.
fn show_dropped_image(
    terminal: &mut Terminal<'_, '_>,
    rgba: &[u8],
    width: usize,
    height: usize,
    cell_height: u32,
) -> Result<()> {
    let image_rows = u16::try_from(sixel::cell_rows(height, cell_height)).unwrap_or(u16::MAX);
    let commands = sixel::kitty_commands(rgba, width, height);
    if cfg!(windows) {
        terminal.vt_write(b"\r\n");
        for command in &commands {
            terminal.vt_write(command);
        }
        for _ in 0..image_rows {
            terminal.vt_write(b"\r\n");
        }
        return Ok(());
    }
    let rows = terminal.rows()?;
    let (x, mut y) = (terminal.cursor_x()?, terminal.cursor_y()?);
    // The prompt's first row: up from the cursor past its continuation
    // rows (Ghostty marks a prompt's later rows so, src/terminal/Screen.zig
    // at 108cacb1).
    let mut top = y;
    while top > 0 {
        let row = terminal
            .grid_ref(Point::Active(Coordinate {
                x: 0,
                y: u32::from(top),
            }))?
            .row()?;
        if row.semantic_prompt()? != RowSemanticPrompt::Continuation {
            break;
        }
        top -= 1;
    }
    // Room for the prompt to move down into: scroll the screen up into
    // the scrollback as far as needed.
    let below = rows.saturating_sub(1).saturating_sub(y);
    if below < image_rows {
        let scroll = image_rows - below;
        terminal.vt_write(format!("\x1b[{rows};1H").as_bytes());
        for _ in 0..scroll {
            terminal.vt_write(b"\n");
        }
        top = top.saturating_sub(scroll);
        y = y.saturating_sub(scroll);
    }
    // Blank rows above the prompt (CSI L), the image on the first, and the
    // cursor back where the shell left it, moved down with its prompt.
    terminal.vt_write(format!("\x1b[{};1H\x1b[{image_rows}L", top + 1).as_bytes());
    for command in &commands {
        terminal.vt_write(command);
    }
    terminal.vt_write(format!("\x1b[{};{}H", y + image_rows + 1, x + 1).as_bytes());
    Ok(())
}

/// The largest side and allocation a dropped image may decode to, as for
/// tai-gui's answer images (answer_images.rs): a bigger one is refused.
const DROPPED_MAX_SIDE: u32 = 8192;
const DROPPED_MAX_ALLOC: u64 = 256 * 1024 * 1024;

/// An image file dropped on the terminal as RGBA pixels, scaled down to
/// fit `fit` (width and height in pixels), with its width and height: for
/// `sixel::kitty_commands`, which shows it at the cursor.
fn dropped_image(path: &std::path::Path, fit: (u32, u32)) -> Result<(Vec<u8>, usize, usize)> {
    let mut reader = image::ImageReader::open(path)?.with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(DROPPED_MAX_SIDE);
    limits.max_image_height = Some(DROPPED_MAX_SIDE);
    limits.max_alloc = Some(DROPPED_MAX_ALLOC);
    reader.limits(limits);
    let mut image = reader.decode()?;
    let (w, h) = (fit.0.max(1), fit.1.max(1));
    if image.width() > w || image.height() > h {
        image = image.resize(w, h, image::imageops::FilterType::Triangle);
    }
    let rgba = image.to_rgba8();
    let (width, height) = (rgba.width() as usize, rgba.height() as usize);
    Ok((rgba.into_raw(), width, height))
}

/// Push new grid dimensions to the terminal (so it reflows text) and to the
/// pty's winsize (so the child shell gets SIGWINCH).
fn apply_dims(
    dims: Dimensions,
    grid_size: &Cell<(u16, u16)>,
    cell_pixels: &Cell<(u32, u32)>,
    terminal: &mut Terminal<'_, '_>,
    pty: &Pty,
) -> Result<()> {
    let (cols, rows) = dims.grid_size();
    grid_size.set((cols, rows));
    cell_pixels.set(dims.cell_pixels());
    let (cell_w, cell_h) = dims.cell_pixels();
    terminal.resize(cols, rows, cell_w, cell_h)?;
    pty.resize(dims);
    Ok(())
}

/// Follow the desktop's light or dark setting while it decides (ADR 0017).
/// Returns whether the theme changed.
fn follow_desktop(desktop: &mut Option<appearance::Desktop>) -> bool {
    /// How often macOS and Windows are asked.
    const INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);
    theme::current().window == config::WindowTheme::System
        && desktop
            .get_or_insert_with(|| appearance::Desktop::new(|| {}))
            .is_dark(INTERVAL)
            .is_some_and(theme::follow)
}

/// Copy the selection to the clipboard. Does nothing without a selection.
fn copy_selection(terminal: &Terminal<'_, '_>) -> Result<()> {
    if let Some(text) = selection::text(terminal)? {
        clipboard::set(&text);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

struct Renderer<'alloc> {
    render_state: RenderState<'alloc>,
    row_it: RowIterator<'alloc>,
    cell_it: CellIterator<'alloc>,
    placement_it: PlacementIterator<'alloc>,
    /// The last drawn frame, kept in a texture so a frame where nothing
    /// changed only copies it to the screen instead of drawing every cell.
    frame: Option<Frame>,
    /// Copies the frame to the screen with blending off. See
    /// [`present_material`].
    present_material: Material,
    /// The cell-buffer renderer of ADR 0008, tai's only renderer since
    /// ADR 0012.
    cells: CellGrid,
    /// Image textures, kept between frames (src/term/images.rs).
    image_textures: term::images::TextureCache<Texture2D>,
}

/// The state of the cell-buffer renderer (ADR 0008). Each viewport row's
/// backgrounds and glyph instances are rebuilt only when the row is dirty,
/// as Ghostty's `rebuildRow` does (src/renderer/generic.zig at a887df42),
/// and every changed frame draws all rows from them: the backgrounds as
/// one texture with a texel per cell, the text as one instanced draw.
struct CellGrid {
    text: cells::TextPass,
    atlas: cells::GlyphAtlas,
    rows: Vec<RowCells>,
    /// What the rows and the atlas were built for.
    dims: Option<Dimensions>,
    bg_texture: Option<Texture2D>,
    bg_pixels: Vec<u8>,
    instances: Vec<cells::Instance>,
}

/// One viewport row, as last built.
#[derive(Default)]
struct RowCells {
    /// The row as the terminal core read it (src/term/rows.rs).
    read: term::rows::Row,
    /// A colour per cell; transparent where the terminal's background shows.
    bg: Vec<[u8; 4]>,
    text: Vec<cells::Instance>,
}

impl AsRef<term::rows::Row> for RowCells {
    fn as_ref(&self) -> &term::rows::Row {
        &self.read
    }
}

impl CellGrid {
    /// Fails when the OpenGL context can't run it. tai has no other
    /// renderer since ADR 0012 retired the immediate-mode one.
    fn new() -> Result<Self> {
        let text = cells::TextPass::new()
            .map_err(|why| format!("tai needs OpenGL 3.2 with instancing to draw: {why}"))?;
        let atlas_height = cells::ATLAS_MAX_HEIGHT.min(text.max_texture_size);
        tracing::info!(
            "renderer: cells (OpenGL {}, GLSL {}, glyph atlas up to {atlas_height} px)",
            text.gl_version,
            text.glsl
        );
        Ok(Self {
            atlas: cells::GlyphAtlas::new(atlas_height),
            text,
            rows: Vec::new(),
            dims: None,
            bg_texture: None,
            bg_pixels: Vec::new(),
            instances: Vec::new(),
        })
    }
}

/// A drawn terminal frame and what it was drawn from.
struct Frame {
    target: RenderTarget,
    dims: Dimensions,
    /// Whether the cursor was drawn, and where. The render state's dirty
    /// flags track cell contents, so the cursor is compared separately.
    cursor: Option<(u16, u16)>,
    /// The preedit drawn at the cursor (ADR 0015), compared the same way.
    preedit: Option<String>,
}

impl<'alloc> Renderer<'alloc> {
    /// The cursor's cell as last drawn, if it was.
    fn cursor(&self) -> Option<(u16, u16)> {
        self.frame.as_ref().and_then(|f| f.cursor)
    }

    fn new() -> Result<Self> {
        Ok(Self {
            render_state: RenderState::new()?,
            row_it: RowIterator::new()?,
            cell_it: CellIterator::new()?,
            placement_it: PlacementIterator::new()?,
            frame: None,
            present_material: present_material()?,
            cells: CellGrid::new()?,
            image_textures: Default::default(),
        })
    }

    /// Render the current terminal screen with the cell-buffer renderer
    /// (ADR 0008). Each row's cells are read into per-row buffers, only
    /// when the row is dirty.
    ///
    /// Redraw only when something changed, as Ghostty does: its renderer
    /// draws on a wakeup from the IO thread and skips clean frames
    /// (src/renderer/Thread.zig at a887df42). The render state reports
    /// changed cells; the cursor, the window and font size, and input
    /// (a selection being dragged) are checked here too. Otherwise the
    /// last frame is copied to the screen.
    fn render_terminal(
        &mut self,
        terminal: &Terminal<'alloc, '_>,
        dims: Dimensions,
        coverage: &Coverage,
        preedit: Option<&str>,
        force: bool,
    ) -> Result<()> {
        let grid = &mut self.cells;
        let snapshot = self.render_state.update(terminal)?;
        let cursor = if snapshot.cursor_visible()? {
            snapshot.cursor_viewport()?.map(|vp| (vp.x, vp.y))
        } else {
            None
        };
        let unchanged = !force
            && snapshot.dirty()? == Dirty::Clean
            && self.frame.as_ref().is_some_and(|f| {
                f.dims == dims && f.cursor == cursor && f.preedit.as_deref() == preedit
            });
        if unchanged {
            if let Some(frame) = &self.frame {
                Self::present(frame, &self.present_material);
            }
            return Ok(());
        }
        let graphics = terminal.kitty_graphics().ok().flatten();

        // Mouse input can change the selection or the viewport without
        // marking rows, so it rebuilds every row, as do new dimensions.
        let rebuild = force || snapshot.dirty()? == Dirty::Full || grid.dims != Some(dims);
        if grid
            .dims
            .is_none_or(|d| d.font_size != dims.font_size || d.dpi_scale != dims.dpi_scale)
        {
            // A new glyph size: start an empty atlas, as Ghostty builds a
            // new one per font size and frees the old ones
            // (`src/font/SharedGridSet.zig`, `ref`/`deref`, at a887df42).
            grid.atlas.clear();
        }
        grid.dims = Some(dims);

        // The cursor is drawn into its cell (term::rows::read_row), so the
        // rows it left and entered are read again.
        let old_cursor_row = self.frame.as_ref().and_then(|f| f.cursor).map(|(_, y)| y);
        let cursor_row = cursor.map(|(_, y)| y);
        if self.frame.as_ref().is_none_or(|f| f.dims != dims) {
            let target = render_target(
                (dims.window_width * dims.dpi_scale).round() as u32,
                (dims.window_height * dims.dpi_scale).round() as u32,
            );
            target.texture.set_filter(FilterMode::Nearest);
            self.frame = Some(Frame {
                target,
                dims,
                cursor,
                preedit: None,
            });
        }
        let frame = self.frame.as_mut().expect("frame was just created");
        frame.cursor = cursor;
        frame.preedit = preedit.map(str::to_owned);
        let mut camera =
            Camera2D::from_display_rect(Rect::new(0.0, 0.0, dims.window_width, dims.window_height));
        // A render target is drawn upside down compared with the screen.
        camera.zoom.y = -camera.zoom.y;
        camera.render_target = Some(frame.target.clone());
        set_camera(&camera);

        let colors = snapshot.colors()?;
        let CellGrid {
            text: text_pass,
            atlas,
            rows,
            bg_texture,
            bg_pixels,
            instances,
            ..
        } = grid;

        let theme = theme::current();
        let cursor_color = colors.cursor.unwrap_or(colors.foreground);
        let cols = snapshot.cols()?;
        let mut row_it = self.row_it.update(&snapshot)?;
        let mut text = String::with_capacity(16);
        let mut row_index = 0;
        let mut y = PADDING;

        while let Some(row) = row_it.next() {
            if rows.len() <= row_index {
                rows.push(RowCells::default());
            }
            let index = row_index as u16;
            if !rebuild
                && !row.dirty()?
                && old_cursor_row != Some(index)
                && cursor_row != Some(index)
            {
                y += dims.cell_height;
                row_index += 1;
                continue;
            }
            let built = &mut rows[row_index];
            // The row, read by the terminal core tai-gui shares
            // (src/term/rows.rs), into a texel per cell and glyphs.
            let on_row = cursor
                .filter(|&(_, cy)| cy == index)
                .map(|(col, _)| term::rows::Cursor {
                    col,
                    color: cursor_color,
                });
            // The preedit, laid out on the cursor's row (src/term/ime.rs).
            let preedit_cells = match (on_row, preedit) {
                (Some(c), Some(p)) => term::ime::layout(p, c.col, cols),
                _ => Vec::new(),
            };
            built.read = term::rows::read_row(
                row,
                &mut self.cell_it,
                &colors,
                &theme.colors,
                coverage,
                on_row,
                &preedit_cells,
                &mut text,
            )?;
            built.bg.clear();
            built.bg.extend(
                built
                    .read
                    .bg
                    .iter()
                    .map(|bg| bg.map_or([0; 4], |c| [c.r, c.g, c.b, 255])),
            );
            built.text.clear();
            term::rows::push_glyphs(
                atlas,
                coverage,
                &mut built.text,
                &built.read,
                y,
                dims.cell_width,
                dims.baseline,
                dims.font_size,
                dims.dpi_scale,
            );
            row.set_dirty(false)?;
            y += dims.cell_height;
            row_index += 1;
        }
        rows.truncate(row_index);

        // Every image this frame draws, with its stage (src/term/images.rs).
        let image_draws = match graphics.as_ref() {
            Some(graphics) => {
                let virtual_runs: Vec<(u16, placeholders::Placement)> = rows
                    .iter()
                    .enumerate()
                    .flat_map(|(r, row)| {
                        row.read
                            .virtual_runs
                            .iter()
                            .map(move |run| (r as u16, *run))
                    })
                    .collect();
                term::images::frame_draws(
                    terminal,
                    &mut self.placement_it,
                    graphics,
                    &virtual_runs,
                    image_geometry(dims),
                )?
            }
            None => Vec::new(),
        };
        let mut draw_stage = |stage: term::images::Stage| -> Result<()> {
            match graphics.as_ref() {
                Some(graphics) => {
                    Self::draw_images(&mut self.image_textures, graphics, &image_draws, stage)
                }
                None => Ok(()),
            }
        };

        clear_background(color(colors.background));
        // The padding in the edge cells' colours, as tai-gui and Ghostty's
        // window-padding-color = extend (src/term/rows.rs).
        for (rect, fill) in term::rows::padding_rects(
            rows,
            dims.window_width,
            dims.window_height,
            dims.cell_width,
            dims.cell_height,
            colors.background,
        ) {
            draw_rectangle(rect[0], rect[1], rect[2], rect[3], color(fill));
        }
        draw_stage(term::images::Stage::BelowBackground)?;

        // Backgrounds: one texel per cell, stretched over the grid with
        // nearest filtering, as Ghostty's cell_bg pass looks up each pixel's
        // cell (src/renderer/shaders/glsl/cell_bg.f.glsl at a887df42).
        let cols = rows.iter().map(|r| r.bg.len()).max().unwrap_or(0);
        if cols > 0 {
            bg_pixels.clear();
            bg_pixels.resize(cols * rows.len() * 4, 0);
            for (r, row) in rows.iter().enumerate() {
                let start = r * cols * 4;
                bg_pixels[start..start + row.bg.len() * 4].copy_from_slice(row.bg.as_flattened());
            }
            let (w, h) = (cols as u16, rows.len() as u16);
            let texture = match bg_texture {
                Some(t) if t.width() as u16 == w && t.height() as u16 == h => {
                    t.update_from_bytes(w.into(), h.into(), bg_pixels);
                    t
                }
                _ => {
                    let t = Texture2D::from_rgba8(w, h, bg_pixels);
                    t.set_filter(FilterMode::Nearest);
                    bg_texture.insert(t)
                }
            };
            draw_texture_ex(
                texture,
                PADDING,
                PADDING,
                WHITE,
                DrawTextureParams {
                    dest_size: Some(vec2(
                        cols as f32 * dims.cell_width,
                        rows.len() as f32 * dims.cell_height,
                    )),
                    ..Default::default()
                },
            );
        }

        // Images below the text, Unicode placeholder images among them, go
        // before the glyphs, as in Ghostty and tai-gui. The text pass
        // flushes macroquad's batch first (cells.rs), so they're under it.
        // Lines under cells: the preedit's (src/term/rows.rs).
        for (rect, line) in
            term::rows::underline_rects(rows, dims.cell_width, dims.cell_height, dims.baseline)
        {
            draw_rectangle(rect[0], rect[1], rect[2], rect[3], color(line));
        }

        draw_stage(term::images::Stage::BelowText)?;

        instances.clear();
        for row in rows.iter() {
            instances.extend_from_slice(&row.text);
        }
        text_pass.draw(
            instances,
            atlas,
            camera.matrix(),
            Some(frame.target.render_pass.raw_miniquad_id()),
        );

        draw_stage(term::images::Stage::AboveText)?;

        // Textures of images this frame didn't draw go.
        self.image_textures.end_frame();

        snapshot.set_dirty(Dirty::Clean)?;
        set_default_camera();
        if let Some(frame) = &self.frame {
            Self::present(frame, &self.present_material);
        }
        Ok(())
    }

    /// Draw the selection badge in the bottom-right corner of the window,
    /// over the terminal, straight to the screen.
    fn draw_selection_badge(&mut self, text: &str, dims: Dimensions, coverage: &Coverage) {
        let font = coverage.font(Face::Primary);
        let size = measure_text(font, text, dims.font_size, dims.dpi_scale);
        let pad = dims.cell_width;
        let (w, h) = (size.width + 2.0 * pad, dims.cell_height * 1.2);
        let (x, y) = (
            dims.window_width - w - PADDING,
            dims.window_height - h - PADDING,
        );
        let (fill, ink) = if theme::current().dark {
            (color_u8!(40, 40, 40, 230), WHITE)
        } else {
            (color_u8!(240, 240, 240, 230), BLACK)
        };
        draw_rectangle(x, y, w, h, fill);
        draw_rectangle_lines(x, y, w, h, 1.0, color_u8!(120, 120, 120, 255));
        // Centre the text: offset_y is the distance from its top to its baseline.
        let baseline = y + (h - size.height) / 2.0 + size.offset_y;
        let grid = &mut self.cells;
        grid.instances.clear();
        grid.atlas.push_text(
            &mut grid.instances,
            font,
            Face::Primary,
            text,
            x + pad,
            baseline,
            dims.font_size,
            dims.dpi_scale,
            ink,
            false,
        );
        // Camera2D::matrix flips y when there's no render target, because
        // macroquad's own screen drawing goes through its own projection;
        // the text pass uses this matrix directly, so flip it back.
        let mut screen =
            Camera2D::from_display_rect(Rect::new(0.0, 0.0, dims.window_width, dims.window_height));
        screen.zoom.y = -screen.zoom.y;
        grid.text
            .draw(&grid.instances, &mut grid.atlas, screen.matrix(), None);
    }

    /// Copy a drawn frame to the screen.
    fn present(frame: &Frame, material: &Material) {
        gl_use_material(material);
        draw_texture_ex(
            &frame.target.texture,
            0.0,
            0.0,
            WHITE,
            DrawTextureParams {
                dest_size: Some(vec2(frame.dims.window_width, frame.dims.window_height)),
                ..Default::default()
            },
        );
        gl_use_default_material();
    }

    /// Draw one stage's images from their textures, made when an image is
    /// new or its data changed.
    fn draw_images(
        textures: &mut term::images::TextureCache<Texture2D>,
        graphics: &Graphics<'_>,
        draws: &[(term::images::Stage, term::images::Draw)],
        stage: term::images::Stage,
    ) -> Result<()> {
        for (_, draw) in draws.iter().filter(|(s, _)| *s == stage) {
            let Some(pixels) = term::images::pixels(graphics, draw.image_id)? else {
                continue;
            };
            let (tex, _) = textures.texture(draw.image_id, pixels.generation, || {
                Texture2D::from_rgba8(pixels.width as u16, pixels.height as u16, pixels.data)
            });
            draw_texture_ex(
                tex,
                draw.dest.x,
                draw.dest.y,
                WHITE,
                DrawTextureParams {
                    dest_size: Some(vec2(draw.dest.w, draw.dest.h)),
                    source: Some(Rect {
                        x: draw.source.x,
                        y: draw.source.y,
                        w: draw.source.w,
                        h: draw.source.h,
                    }),
                    ..Default::default()
                },
            );
        }
        Ok(())
    }
}

/// The size of `text` in `font`, as macroquad's `measure_text` measured it
/// (vendor/macroquad/src/text.rs): the advances' sum, the inked height,
/// and how far the ink's top is above the baseline, in logical pixels.
fn measure_text(font: &Typeface, text: &str, font_size: u16, dpi_scale: f32) -> TextDimensions {
    let px = (f32::from(font_size) * dpi_scale).ceil();
    let (mut width, mut min_y, mut max_y) = (0.0, f32::MAX, f32::MIN);
    for ch in text.chars() {
        let m = font.metrics(ch, px);
        width += m.advance_width;
        min_y = min_y.min(m.ymin as f32);
        max_y = max_y.max(m.height as f32 + m.ymin as f32);
    }
    TextDimensions {
        width: width / dpi_scale,
        height: (max_y - min_y) / dpi_scale,
        offset_y: max_y / dpi_scale,
    }
}

/// Convert Ghostty colors to macroquad colors
fn color(rgb: Rgb) -> Color {
    let Rgb { r, g, b } = rgb;
    color_u8!(r, g, b, 255)
}

/// Where the grid is, for src/term/images.rs.
fn image_geometry(dims: Dimensions) -> term::images::Geometry {
    term::images::Geometry {
        cell_width: dims.cell_width,
        cell_height: dims.cell_height,
        dpi_scale: dims.dpi_scale,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Dimensions {
    window_width: f32,
    window_height: f32,
    cell_width: f32,
    cell_height: f32,
    /// Font size in logical points.
    font_size: u16,
    /// Offset from a cell's top edge to the text baseline.
    baseline: f32,
    /// DPI scale the cell metrics were measured at.
    dpi_scale: f32,
}

impl Dimensions {
    fn new(coverage: &Coverage, font_size: u16) -> Self {
        // Measure a representative glyph to derive the monospace cell size,
        // in logical units, the same units we draw in.
        let glyph_size = measure_text(
            coverage.font(Face::Primary),
            "M",
            font_size,
            screen_dpi_scale(),
        );

        // Guard against zero cell dimensions — these would cause division
        // by zero when computing the terminal grid.
        // Add in the cell and row gaps here too to make calculations easier.
        Self {
            cell_width: glyph_size.width.max(1.0) + CELL_GAP,
            cell_height: glyph_size.height.max(1.0) + ROW_GAP,
            // Center the glyph vertically: half the row gap above it, then
            // its ascent (offset_y) down to the baseline.
            font_size,
            baseline: ROW_GAP / 2.0 + glyph_size.offset_y,
            dpi_scale: screen_dpi_scale(),
            window_width: screen_width(),
            window_height: screen_height(),
        }
    }

    /// Cell size in physical pixels, as the terminal and the pty report it.
    fn cell_pixels(self) -> (u32, u32) {
        (
            (self.cell_width * self.dpi_scale) as u32,
            (self.cell_height * self.dpi_scale) as u32,
        )
    }

    fn grid_size(self) -> (u16, u16) {
        let cols = ((self.window_width - 2.0 * PADDING) / self.cell_width).max(1.0) as u16;
        let rows = ((self.window_height - 2.0 * PADDING) / self.cell_height).max(1.0) as u16;
        (cols, rows)
    }

    /// The grid's size in physical pixels, as the pty reports it: whole
    /// cells only, without the padding or the leftover part of a cell.
    /// Programs divide this by the grid size to get the cell size (as
    /// textual-image does to size images), so it must match `cell_pixels`.
    /// This is what Ghostty reports with balanced padding
    /// (`src/renderer/size.zig`, `Size.terminal`, at a887df42).
    fn grid_pixels(self) -> (u16, u16) {
        let (cols, rows) = self.grid_size();
        let (cell_w, cell_h) = self.cell_pixels();
        let px = |cells: u16, cell: u32| (u32::from(cells) * cell).min(u32::from(u16::MAX)) as u16;
        (px(cols, cell_w), px(rows, cell_h))
    }

    fn update(&mut self, coverage: &Coverage) -> bool {
        // The DPI scale may not be final on the first frame, or may change
        // when the window moves between displays; re-measure the cells then.
        if screen_dpi_scale() != self.dpi_scale {
            *self = Self::new(coverage, self.font_size);
            return true;
        }
        if screen_width() == self.window_width && screen_height() == self.window_height {
            return false;
        }
        self.window_width = screen_width();
        self.window_height = screen_height();
        true
    }
    #[cfg(unix)]
    fn to_winsize(self) -> nix::pty::Winsize {
        let (cols, rows) = self.grid_size();
        let (xpixel, ypixel) = self.grid_pixels();
        nix::pty::Winsize {
            ws_col: cols,
            ws_row: rows,
            ws_xpixel: xpixel,
            ws_ypixel: ypixel,
        }
    }
}

// ---------------------------------------------------------------------------
// Input handling
// ---------------------------------------------------------------------------

/// One keyboard event from macroquad's ordered input stream, with the
/// modifiers held when it happened.
enum KeyInput {
    Down {
        keycode: KeyCode,
        mods: key::Mods,
        repeat: bool,
    },
    Up {
        keycode: KeyCode,
        mods: key::Mods,
    },
    Char(char),
    /// The text an input method or a dead key is composing (ADR 0015),
    /// empty when it ends: vendored miniquad's patch 5.
    Preedit(String),
    /// Text an input method committed, or text with no key.
    Commit(String),
    /// The window lost the keyboard focus (vendored miniquad's patch 9).
    FocusLost,
}

/// The keypad as tai-gui gets it: egui has no keypad keys, so its digits,
/// '.', '/', '-', '=' and Enter are the main keys there (egui-winit 0.36.2
/// `key_from_key_code`), for shortcuts and the encoder alike; '+' and '*'
/// have no egui key and stay keypad keys here (text only). Ghostty sends
/// the keypad's own keys: open item in ADR 0014, step 5.
fn keypad_as_main(keycode: KeyCode) -> KeyCode {
    match keycode {
        KeyCode::Kp0 => KeyCode::Key0,
        KeyCode::Kp1 => KeyCode::Key1,
        KeyCode::Kp2 => KeyCode::Key2,
        KeyCode::Kp3 => KeyCode::Key3,
        KeyCode::Kp4 => KeyCode::Key4,
        KeyCode::Kp5 => KeyCode::Key5,
        KeyCode::Kp6 => KeyCode::Key6,
        KeyCode::Kp7 => KeyCode::Key7,
        KeyCode::Kp8 => KeyCode::Key8,
        KeyCode::Kp9 => KeyCode::Key9,
        KeyCode::KpDecimal => KeyCode::Period,
        KeyCode::KpDivide => KeyCode::Slash,
        KeyCode::KpSubtract => KeyCode::Minus,
        KeyCode::KpEqual => KeyCode::Equal,
        KeyCode::KpEnter => KeyCode::Enter,
        other => other,
    }
}

/// Collects the keyboard events macroquad replays to an input subscriber
/// (`utils::repeat_all_miniquad_input`), in the order they happened, and
/// the frame's wheel travel: macroquad's mouse_wheel() keeps only the
/// frame's last wheel event, so notches that arrive together were lost.
#[derive(Default)]
struct KeyEvents {
    keys: Vec<KeyInput>,
    /// Vertical wheel travel in notches, each event converted on its own:
    /// X11's notch is a travel of exactly 1, which a frame's sum isn't
    /// once two arrive together (popos-tai).
    wheel: f32,
}

impl EventHandler for KeyEvents {
    fn update(&mut self) {}
    fn draw(&mut self) {}
    fn key_down_event(&mut self, keycode: KeyCode, keymods: KeyMods, repeat: bool) {
        self.keys.push(KeyInput::Down {
            keycode: keypad_as_main(keycode),
            mods: mods_from(keymods),
            repeat,
        });
    }
    fn key_up_event(&mut self, keycode: KeyCode, keymods: KeyMods) {
        self.keys.push(KeyInput::Up {
            keycode: keypad_as_main(keycode),
            mods: mods_from(keymods),
        });
    }
    fn char_event(&mut self, character: char, _keymods: KeyMods, _repeat: bool) {
        self.keys.push(KeyInput::Char(character));
    }
    fn ime_preedit_event(&mut self, text: &str) {
        self.keys.push(KeyInput::Preedit(text.to_owned()));
    }
    fn ime_commit_event(&mut self, text: &str) {
        self.keys.push(KeyInput::Commit(text.to_owned()));
    }
    fn window_focus_event(&mut self, focused: bool) {
        if !focused {
            self.keys.push(KeyInput::FocusLost);
        }
    }
    fn mouse_wheel_event(&mut self, _x: f32, y: f32) {
        self.wheel += wheel_notches(y);
    }
}

/// Whether `ch` is the character macOS reports for a function key: U+F700
/// to U+F8FF for the arrows, Home, F1 and so on (NSUpArrowFunctionKey...).
/// miniquad passes them on as typed characters. Given as the key's text,
/// the encoder sends that character instead of the key's sequence once a
/// program enables the Kitty keyboard protocol (ESC[>1u), as ppxaide
/// does: U+F701 for the down arrow, not ESC[B (see the test). Ghostty's
/// macOS app drops them
/// the same way (macos/Sources/Ghostty/NSEvent+Extension.swift,
/// `ghosttyCharacters`, at a887df42).
fn is_function_key_char(ch: char) -> bool {
    ('\u{f700}'..='\u{f8ff}').contains(&ch)
}

fn mods_from(keymods: KeyMods) -> key::Mods {
    let mut mods = key::Mods::empty();
    if keymods.shift {
        mods |= key::Mods::SHIFT;
    }
    if keymods.alt {
        mods |= key::Mods::ALT;
    }
    if keymods.ctrl {
        mods |= key::Mods::CTRL;
    }
    if keymods.logo {
        mods |= key::Mods::SUPER;
    }
    mods
}

/// A key press (or repeat) waiting for the characters the platform sends
/// after it.
struct PendingKey {
    action: key::Action,
    key: Key,
    ucp: char,
    mods: key::Mods,
    text: String,
}

struct Input {
    /// Keys to the program (src/term/keys.rs).
    keys: term::keys::Keys,
    response: Vec<u8>,
    /// The mouse: reports, selection and wheel (src/term/pointer.rs).
    pointer: term::pointer::Pointer,
    /// The cursor icon last set, so it is only set again when it changes.
    cursor: Cell<Option<CursorIcon>>,
    /// App shortcuts pressed this frame, run by the main loop.
    actions: Vec<Action>,
    /// Keys whose press was a shortcut, so their release is swallowed too.
    swallowed: Vec<KeyCode>,
    /// A font-size shortcut still held, which keeps stepping.
    held: Option<shortcuts::Held>,
    /// Our subscription to macroquad's ordered input event stream.
    input_subscriber: usize,
    /// This frame's keyboard events, reused between frames.
    key_events: KeyEvents,
    /// The key pressed last, waiting for the characters it produces.
    pending_key: Option<PendingKey>,
    /// Whether characters are dropped until the next key press, because
    /// they belong to a shortcut or a Cmd chord.
    drop_chars: bool,
    /// Whether the platform reports a key's character just before its key
    /// press (X11) rather than just after it (Windows, macOS, Wayland).
    /// `None` until a key with a character shows which.
    chars_before_keys: Option<bool>,
    /// On X11, characters waiting for the key press they belong to.
    lead_text: String,
    /// Whether tai holds the mouse while a button is down (`capture_mouse`).
    #[cfg(windows)]
    mouse_captured: bool,
    /// This frame's wheel travel in notches, from the input stream.
    wheel: f32,
    /// Where the input method's candidate window opens (ADR 0015), and
    /// the area last given to the window, so it's sent only on a change.
    caret: term::ime::Caret,
    ime_area: Option<(i32, i32, i32, i32)>,
}
impl Input {
    fn new() -> Result<Self> {
        Ok(Self {
            keys: term::keys::Keys::new()?,
            response: Vec::with_capacity(64),
            pointer: term::pointer::Pointer::new()?,
            cursor: Cell::new(None),
            actions: Vec::new(),
            swallowed: Vec::new(),
            held: None,
            input_subscriber: utils::register_input_subscriber(),
            key_events: KeyEvents::default(),
            pending_key: None,
            drop_chars: false,
            // miniquad doesn't say whether it ended up on Wayland or X11.
            chars_before_keys: if cfg!(target_os = "linux") {
                None
            } else {
                Some(false)
            },
            lead_text: String::new(),
            #[cfg(windows)]
            mouse_captured: false,
            wheel: 0.0,
            caret: Default::default(),
            ime_area: None,
        })
    }

    /// Read this frame's keyboard events from macroquad's ordered event
    /// stream and use the libghostty key encoder to produce the correct VT
    /// escape sequences, which are then written to the pty. The encoder
    /// respects terminal modes (cursor key application mode, Kitty keyboard
    /// protocol, etc.) so we don't need to maintain our own escape-sequence
    /// tables.
    ///
    /// The stream keeps the order in which keys and characters happened, and
    /// marks auto-repeat. Polling key state instead (is_key_pressed) loses
    /// both: macroquad never reports a repeat as a press, so held non-text
    /// keys didn't repeat, and a frame's characters couldn't be matched to
    /// the keys that produced them, so they could be dropped or reordered.
    fn handle_keyboard_input(&mut self, terminal: &Terminal<'_, '_>) -> Result<()> {
        // macroquad also queues characters for get_char_pressed and never
        // clears that queue itself. tai reads the stream instead, so empty it.
        while get_char_pressed().is_some() {}

        let mut events = std::mem::take(&mut self.key_events);
        utils::repeat_all_miniquad_input(&mut events, self.input_subscriber);
        if self.chars_before_keys.is_none() {
            self.chars_before_keys = Self::char_order(&events.keys);
        }
        let chars_before_keys = self.chars_before_keys == Some(true);
        let order_unknown = self.chars_before_keys.is_none();
        for event in events.keys.drain(..) {
            match event {
                KeyInput::Down {
                    keycode,
                    mods,
                    repeat,
                } => {
                    self.flush_pending_key(terminal)?;
                    // On X11 the key's character came just before it.
                    let lead = std::mem::take(&mut self.lead_text);

                    // A shortcut's key held down: its repeats, and the text
                    // the platform produces for them ("=" for Ctrl+=), never
                    // reach the pty. The held step timer below handles them.
                    if self.swallowed.contains(&keycode) {
                        self.drop_chars = true;
                        continue;
                    }
                    // Keypad '+' is egui's Plus, which tai-gui's shortcut
                    // table reads as '=' (font bigger).
                    let shortcut_key = if keycode == KeyCode::KpAdd {
                        KeyCode::Equal
                    } else {
                        keycode
                    };
                    if !repeat
                        && let Some(shortcut) =
                            shortcuts::action_for(shortcut_key, mods, cfg!(target_os = "macos"))
                    {
                        self.actions.push(shortcut);
                        self.swallowed.push(keycode);
                        if shortcuts::repeats(shortcut) {
                            self.held =
                                Some(shortcuts::Held::new(keycode, shortcut, Instant::now()));
                        }
                        self.drop_chars = true;
                        continue;
                    }

                    // On macOS a Cmd chord is never terminal input, but the
                    // platform still reports its character ("=" for Cmd+=).
                    self.drop_chars = cfg!(target_os = "macos") && mods.contains(key::Mods::SUPER);

                    let mut lead = if self.drop_chars { String::new() } else { lead };

                    // With the order still unknown, held characters belong to
                    // this key only if it's a Ctrl chord (X11 reports 'c' for
                    // Ctrl+C just before it). Not with Alt as well, which is
                    // AltGr on Windows. Otherwise they were typed on their own.
                    if order_unknown
                        && !(mods.contains(key::Mods::CTRL) && !mods.contains(key::Mods::ALT))
                    {
                        self.response.extend_from_slice(lead.as_bytes());
                        lead.clear();
                    }

                    // A key tai has no mapping for: its character, if any,
                    // goes to the pty as plain text. Not in a Ctrl or Cmd
                    // chord (keypad '*' with Ctrl), which types nothing in
                    // tai-gui: egui-winit sends no text with Ctrl or Cmd.
                    // Ctrl with Alt is AltGr on Windows and keeps its text.
                    let Some((key, ucp)) = Self::key_for(keycode) else {
                        let altgr = cfg!(windows) && mods.contains(key::Mods::ALT);
                        let chord = (mods.contains(key::Mods::CTRL) && !altgr)
                            || mods.contains(key::Mods::SUPER);
                        if chord {
                            self.drop_chars = true;
                        } else {
                            self.response.extend_from_slice(lead.as_bytes());
                        }
                        continue;
                    };
                    self.pending_key = Some(PendingKey {
                        action: if repeat {
                            key::Action::Repeat
                        } else {
                            key::Action::Press
                        },
                        key,
                        ucp,
                        mods,
                        text: lead,
                    });
                }
                KeyInput::Up { keycode, mods } => {
                    self.flush_pending_key(terminal)?;
                    self.flush_lead_text();
                    // The release of a shortcut's key is swallowed like its press.
                    if let Some(i) = self.swallowed.iter().position(|&k| k == keycode) {
                        self.swallowed.swap_remove(i);
                        continue;
                    }
                    if let Some((key, ucp)) = Self::key_for(keycode) {
                        let k = term::keys::KeyIn {
                            action: key::Action::Release,
                            key,
                            ucp,
                            mods,
                            text: None,
                            composing: false,
                        };
                        self.keys.encode(terminal, k, &mut self.response)?;
                    }
                }
                // The input method's text being composed, drawn at the
                // cursor (src/term/rows.rs); an empty one ends it.
                KeyInput::Preedit(text) => {
                    self.keys.set_preedit(Some(&text));
                }
                // Its result: typed input, through the encoder as Ghostty
                // sends it (src/term/keys.rs). The key that ended the
                // composition sent nothing of its own.
                // Without the keyboard a composition can't go on, and keys
                // held now are released where tai doesn't see it, as in
                // tai-gui (src/term/keys.rs, Keys::focus_lost).
                KeyInput::FocusLost => {
                    self.flush_pending_key(terminal)?;
                    self.flush_lead_text();
                    self.keys.focus_lost();
                }
                KeyInput::Commit(text) => {
                    self.flush_pending_key(terminal)?;
                    self.flush_lead_text();
                    self.keys.commit(terminal, &text, &mut self.response)?;
                }
                KeyInput::Char(ch) => {
                    // Windows also reports Ctrl+letter, Enter, Tab and
                    // Backspace as control characters (Ctrl+C as U+0003).
                    // Given those as text, the encoder emits CSI u (Ctrl+C
                    // becomes ESC[3;5u) instead of the control byte, and
                    // ConPTY doesn't treat that as Ctrl+C. The encoder
                    // derives control bytes from the key and mods anyway.
                    if ch.is_control() || is_function_key_char(ch) {
                        continue;
                    }
                    if chars_before_keys {
                        self.lead_text.push(ch);
                        continue;
                    }
                    if self.drop_chars {
                        continue;
                    }
                    match &mut self.pending_key {
                        // The character belongs to the key just pressed.
                        Some(pending) => pending.text.push(ch),
                        // Maybe X11 reporting it before its key: hold it
                        // until the next key event decides.
                        None if order_unknown => self.lead_text.push(ch),
                        // No key to attach it to: an unmapped key, or a
                        // character that arrived a frame after its key (seen
                        // in VMs). Write it as it is.
                        None => {
                            let mut buf = [0u8; 4];
                            self.response
                                .extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                        }
                    }
                }
            }
        }
        self.flush_pending_key(terminal)?;
        self.flush_lead_text();
        self.wheel = std::mem::take(&mut events.wheel);
        self.key_events = events;

        // A held font-size shortcut keeps stepping, as in Ghostty, until its
        // key is released or the modifiers no longer make the same chord.
        if let Some(held) = &mut self.held {
            let same_chord = is_key_down(held.key)
                && shortcuts::action_for(
                    held.key,
                    Self::keyboard_mods(),
                    cfg!(target_os = "macos"),
                ) == Some(held.action);
            if !same_chord {
                self.held = None;
            } else if held.due(Instant::now()) {
                self.actions.push(held.action);
            }
        }
        Ok(())
    }

    /// Tell the window where the input method's candidate window opens:
    /// the cursor's cell, once the cursor has settled there
    /// (src/term/ime.rs), in client pixels. Sent only when it moves:
    /// moving it while an input method forwards keys garbles them on X11
    /// (winit #4777, seen in tai-gui).
    fn place_ime(&mut self, cursor: Option<(u16, u16)>, dims: Dimensions) {
        let Some((col, row)) = self.caret.update(cursor) else {
            return;
        };
        let px = |v: f32| (v * dims.dpi_scale).round() as i32;
        let area = (
            px(PADDING + f32::from(col) * dims.cell_width),
            px(PADDING + f32::from(row) * dims.cell_height),
            px(dims.cell_width),
            px(dims.cell_height),
        );
        if self.ime_area != Some(area) {
            self.ime_area = Some(area);
            macroquad::miniquad::window::set_ime_area(area.0, area.1, area.2, area.3);
        }
    }

    /// Characters with no key press after them (a key reported only as a
    /// character): write them as they are.
    fn flush_lead_text(&mut self) {
        self.response.extend_from_slice(self.lead_text.as_bytes());
        self.lead_text.clear();
    }

    /// Learn from the first key with a character whether characters come
    /// just before their key press (Some(true)) or just after it
    /// (Some(false)). Any modifiers count: on X11 Ctrl+C and Ctrl+= still
    /// report 'c' and '=' just before the press, and those are often the
    /// first keys typed. Where Ctrl+C reports U+0003 instead (Windows,
    /// Wayland) it doesn't match, and the order stays unknown.
    fn char_order(events: &[KeyInput]) -> Option<bool> {
        let is_char_of = |event: Option<&KeyInput>, ucp: char| matches!(event, Some(KeyInput::Char(ch)) if ch.to_ascii_lowercase() == ucp);
        events.iter().enumerate().find_map(|(i, event)| {
            let KeyInput::Down {
                keycode,
                repeat: false,
                ..
            } = event
            else {
                return None;
            };
            let (_, ucp) = Self::key_for(*keycode)?;
            if ucp == '\0' {
                return None;
            }
            if i > 0 && is_char_of(events.get(i - 1), ucp) {
                Some(true)
            } else if is_char_of(events.get(i + 1), ucp) {
                Some(false)
            } else {
                None
            }
        })
    }

    /// Encode the key pressed last, with the characters that followed it.
    fn flush_pending_key(&mut self, terminal: &Terminal<'_, '_>) -> Result<()> {
        let Some(pending) = self.pending_key.take() else {
            return Ok(());
        };
        let text = (!pending.text.is_empty()).then_some(pending.text.as_str());

        // The terminal core's rules (src/term/keys.rs), which tai-gui shares.
        let k = term::keys::KeyIn {
            action: pending.action,
            key: pending.key,
            ucp: pending.ucp,
            mods: pending.mods,
            text,
            composing: false,
        };
        self.keys.encode(terminal, k, &mut self.response)
    }

    /// The libghostty key and unshifted codepoint for a macroquad key code.
    fn key_for(keycode: KeyCode) -> Option<(Key, char)> {
        Self::ALL_KEYS
            .iter()
            .find(|(kc, _, _)| *kc == keycode)
            .map(|&(_, key, ucp)| (key, ucp))
    }

    /// Poll macroquad for mouse events and use the libghostty mouse encoder
    /// to produce the correct VT escape sequences, which are then written
    /// to the pty.  The encoder handles tracking mode (X10, normal, button,
    /// any-event) and output format (X10, UTF8, SGR, URxvt, SGR-Pixels)
    /// based on what the terminal application has requested.
    /// One frame of the mouse through the terminal core
    /// (src/term/pointer.rs), which tai-gui shares: this turns macroquad's
    /// state into its input.
    fn handle_mouse_input(
        &mut self,
        terminal: &mut Terminal<'_, '_>,
        dims: Dimensions,
    ) -> Result<()> {
        use term::pointer::{Click, Input as PointerInput, Pos, WHEEL_ROWS};
        let mods = Self::keyboard_mods();
        let (x, y) = mouse_position();
        let pos = Pos { x, y };
        let delta = mouse_delta_position();
        let mut input = PointerInput {
            pointer: Some(pos),
            moved: delta.x.abs() > 1e-6 || delta.y.abs() > 1e-6,
            mods,
            // Notches from the input stream (wheel_notches), WHEEL_ROWS each.
            wheel_rows: std::mem::take(&mut self.wheel) * WHEEL_ROWS,
            ..Default::default()
        };
        for (mb, button) in Self::ALL_MOUSE_BUTTONS {
            input.down[button as usize] = is_mouse_button_down(mb);
            // A fast click or a tap presses and releases within one frame,
            // and both count: the press first, unless the button is down
            // again, when a release came before a new press.
            let order: &[bool] = match (is_mouse_button_pressed(mb), is_mouse_button_released(mb)) {
                (true, true) if is_mouse_button_down(mb) => &[false, true],
                (true, true) => &[true, false],
                (true, false) => &[true],
                (false, true) => &[false],
                (false, false) => &[],
            };
            for &pressed in order {
                input.clicks.push(Click {
                    button,
                    pressed,
                    pos,
                    mods,
                });
            }
        }
        self.pointer
            .frame(terminal, pointer_pane(dims), &input, &mut self.response)?;
        #[cfg(windows)]
        capture_mouse(input.down.iter().any(|&d| d), &mut self.mouse_captured);
        Ok(())
    }

    /// The pointer's shape (src/term/pointer.rs), set only when it changes:
    /// on Windows set_mouse_cursor calls SetCursor right away, and doing
    /// that every frame overwrote the resize arrows Windows shows on the
    /// window border, so the cursor flickered and the border was hard to
    /// grab.
    fn update_mouse_cursor(
        &self,
        terminal: &Terminal<'_, '_>,
        dims: Dimensions,
        input_enabled: bool,
    ) -> Result<()> {
        use term::pointer::{Pos, Shape};
        let shape = if input_enabled {
            let (x, y) = mouse_position();
            self.pointer.shape(
                terminal,
                pointer_pane(dims),
                Some(Pos { x, y }),
                Self::keyboard_mods(),
            )?
        } else {
            Shape::Default
        };
        let cursor = match shape {
            Shape::Default => CursorIcon::Default,
            Shape::Text => CursorIcon::Text,
            Shape::Crosshair => CursorIcon::Crosshair,
        };
        if self.cursor.get() != Some(cursor) {
            set_mouse_cursor(cursor);
            self.cursor.set(Some(cursor));
        }
        Ok(())
    }

    /// Build a Mods bitmask from the current macroquad modifier key state.
    fn keyboard_mods() -> key::Mods {
        let mut mods = key::Mods::empty();
        if is_key_down(KeyCode::LeftShift) || is_key_down(KeyCode::RightShift) {
            mods |= key::Mods::SHIFT;
        }
        if is_key_down(KeyCode::LeftAlt) || is_key_down(KeyCode::RightAlt) {
            mods |= key::Mods::ALT;
        }
        if is_key_down(KeyCode::LeftControl) || is_key_down(KeyCode::RightControl) {
            mods |= key::Mods::CTRL;
        }
        if is_key_down(KeyCode::LeftSuper) || is_key_down(KeyCode::RightSuper) {
            mods |= key::Mods::SUPER;
        }
        mods
    }

    /// macroquad's mouse buttons, as the terminal core counts them.
    const ALL_MOUSE_BUTTONS: [(MouseButton, term::pointer::Button); 3] = [
        (MouseButton::Left, term::pointer::Button::Left),
        (MouseButton::Right, term::pointer::Button::Right),
        (MouseButton::Middle, term::pointer::Button::Middle),
    ];

    /// All macroquad keys we want to check for press/repeat/release events,
    /// with their libghostty equivalent and their unshifted Unicode codepoint,
    /// i.e. character the key produces with no modifiers on a US layout. The
    /// Kitty keyboard protocol requires this to identify keys. Returns NUL
    /// for keys that don't have a natural codepoint (arrows, F-keys, etc.).
    const ALL_KEYS: [(KeyCode, Key, char); 74] = [
        (KeyCode::A, Key::A, 'a'),
        (KeyCode::B, Key::B, 'b'),
        (KeyCode::C, Key::C, 'c'),
        (KeyCode::D, Key::D, 'd'),
        (KeyCode::E, Key::E, 'e'),
        (KeyCode::F, Key::F, 'f'),
        (KeyCode::G, Key::G, 'g'),
        (KeyCode::H, Key::H, 'h'),
        (KeyCode::I, Key::I, 'i'),
        (KeyCode::J, Key::J, 'j'),
        (KeyCode::K, Key::K, 'k'),
        (KeyCode::L, Key::L, 'l'),
        (KeyCode::M, Key::M, 'm'),
        (KeyCode::N, Key::N, 'n'),
        (KeyCode::O, Key::O, 'o'),
        (KeyCode::P, Key::P, 'p'),
        (KeyCode::Q, Key::Q, 'q'),
        (KeyCode::R, Key::R, 'r'),
        (KeyCode::S, Key::S, 's'),
        (KeyCode::T, Key::T, 't'),
        (KeyCode::U, Key::U, 'u'),
        (KeyCode::V, Key::V, 'v'),
        (KeyCode::W, Key::W, 'w'),
        (KeyCode::X, Key::X, 'x'),
        (KeyCode::Y, Key::Y, 'y'),
        (KeyCode::Z, Key::Z, 'z'),
        (KeyCode::Key0, Key::Digit0, '0'),
        (KeyCode::Key1, Key::Digit1, '1'),
        (KeyCode::Key2, Key::Digit2, '2'),
        (KeyCode::Key3, Key::Digit3, '3'),
        (KeyCode::Key4, Key::Digit4, '4'),
        (KeyCode::Key5, Key::Digit5, '5'),
        (KeyCode::Key6, Key::Digit6, '6'),
        (KeyCode::Key7, Key::Digit7, '7'),
        (KeyCode::Key8, Key::Digit8, '8'),
        (KeyCode::Key9, Key::Digit9, '9'),
        (KeyCode::Space, Key::Space, ' '),
        (KeyCode::Enter, Key::Enter, '\0'),
        (KeyCode::Tab, Key::Tab, '\0'),
        (KeyCode::Backspace, Key::Backspace, '\0'),
        (KeyCode::Delete, Key::Delete, '\0'),
        (KeyCode::Escape, Key::Escape, '\0'),
        (KeyCode::Up, Key::ArrowUp, '\0'),
        (KeyCode::Down, Key::ArrowDown, '\0'),
        (KeyCode::Left, Key::ArrowLeft, '\0'),
        (KeyCode::Right, Key::ArrowRight, '\0'),
        (KeyCode::Home, Key::Home, '\0'),
        (KeyCode::End, Key::End, '\0'),
        (KeyCode::PageUp, Key::PageUp, '\0'),
        (KeyCode::PageDown, Key::PageDown, '\0'),
        (KeyCode::Insert, Key::Insert, '\0'),
        (KeyCode::Minus, Key::Minus, '-'),
        (KeyCode::Equal, Key::Equal, '='),
        (KeyCode::LeftBracket, Key::BracketLeft, '['),
        (KeyCode::RightBracket, Key::BracketRight, ']'),
        (KeyCode::Backslash, Key::Backslash, '\\'),
        (KeyCode::Semicolon, Key::Semicolon, ';'),
        (KeyCode::Apostrophe, Key::Quote, '\''),
        (KeyCode::Comma, Key::Comma, ','),
        (KeyCode::Period, Key::Period, '.'),
        (KeyCode::Slash, Key::Slash, '/'),
        (KeyCode::GraveAccent, Key::Backquote, '`'),
        (KeyCode::F1, Key::F1, '\0'),
        (KeyCode::F2, Key::F2, '\0'),
        (KeyCode::F3, Key::F3, '\0'),
        (KeyCode::F4, Key::F4, '\0'),
        (KeyCode::F5, Key::F5, '\0'),
        (KeyCode::F6, Key::F6, '\0'),
        (KeyCode::F7, Key::F7, '\0'),
        (KeyCode::F8, Key::F8, '\0'),
        (KeyCode::F9, Key::F9, '\0'),
        (KeyCode::F10, Key::F10, '\0'),
        (KeyCode::F11, Key::F11, '\0'),
        (KeyCode::F12, Key::F12, '\0'),
    ];
}

/// The window as the terminal core's mouse handling measures it.
fn pointer_pane(dims: Dimensions) -> term::pointer::Pane {
    term::pointer::Pane {
        width: dims.window_width,
        height: dims.window_height,
        cell_width: dims.cell_width,
        cell_height: dims.cell_height,
        dpi_scale: dims.dpi_scale,
        cell_pixels: dims.cell_pixels(),
    }
}

/// Configuration for macroquad.
///
/// The window is resizable and DPI-aware, and on Linux it is an X11
/// window, through XWayland on a Wayland session.
/// OpenGL on every platform: the cell renderer has no Metal shaders, and
/// macroquad's Metal backend leaked GPU memory on the macOS dev host (about
/// 1.2 MB/s while htop redrew) where OpenGL stayed flat (ADR 0012).
fn macroquad_conf() -> Conf {
    // Here and not in `main`, which runs once the window is open: Windows
    // needs the theme before that, and reading it logs.
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    #[cfg(windows)]
    follow_desktop(&mut None);

    Conf {
        window_title: "tai".to_owned(),
        window_resizable: true,
        high_dpi: true,
        platform: conf::Platform {
            // X11 only: miniquad 0.4.11's Wayland backend can't run tai.
            // Without server-side decorations or a libdecor plugin
            // (GNOME) it asserts on a missing xdg_toplevel, and its EGL
            // context is OpenGL ES 2 (no eglBindAPI), where tai needs
            // desktop OpenGL 3.2. Through XWayland, tai's X11 input
            // method covers Wayland too (ADR 0015 decision 5).
            linux_backend: conf::LinuxBackend::X11Only,
            apple_gfx_api: conf::AppleGfxApi::OpenGl,
            // The look at the start; src/title_bar.rs makes the changes.
            #[cfg(windows)]
            windows_dark_title_bar: theme::current().dark,
            ..Default::default()
        },
        ..Default::default()
    }
}

// ---------------------------------------------------------------------------
// System callbacks (process-global, set once at startup)
// ---------------------------------------------------------------------------

/// A decoder that decodes raw PNG data into 8-bit RGBA pixels using
/// `macroquad`'s PNG decoder. The output buffer is allocated through the
/// provided `Allocator` so the library can free it later.
/// This is a full implementation of a pseudo-terminal (PTY) interface.
///
/// Normally we would try to avoid using unsafe code in examples,
/// but pseudo-terminals are very hard to use safely in the general case
/// and as such the standard library does not handle them at all.
///
/// Of course, you could just use any off-the-shelf PTY crate on crates.io,
/// but we'd like to keep this demo self-contained using minimal dependencies,
/// so here you go.
///
/// Windows has no forkpty; `pty_windows.rs` implements the same interface
/// on ConPTY (ADR 0002).
#[cfg(unix)]
#[path = "pty_unix.rs"]
mod pty;

#[cfg(test)]
mod tests {
    use super::{Dimensions, PADDING, keypad_as_main, wheel_notches};
    use crate::term::pointer::WHEEL_ROWS;
    use macroquad::input::KeyCode;

    /// The keypad is the main keys, as egui gives it to tai-gui; '+' and
    /// '*', which egui has no key for, stay keypad keys (text only).
    #[test]
    fn the_keypad_is_the_main_keys_as_in_tai_gui() {
        let pairs = [
            (KeyCode::Kp0, KeyCode::Key0),
            (KeyCode::Kp9, KeyCode::Key9),
            (KeyCode::KpDecimal, KeyCode::Period),
            (KeyCode::KpDivide, KeyCode::Slash),
            (KeyCode::KpSubtract, KeyCode::Minus),
            (KeyCode::KpEqual, KeyCode::Equal),
            (KeyCode::KpEnter, KeyCode::Enter),
            (KeyCode::KpAdd, KeyCode::KpAdd),
            (KeyCode::KpMultiply, KeyCode::KpMultiply),
            (KeyCode::A, KeyCode::A),
        ];
        for (keypad, main) in pairs {
            assert_eq!(keypad_as_main(keypad), main, "{keypad:?}");
        }
    }

    #[test]
    fn a_wheel_notch_scrolls_three_rows_on_each_platform() {
        // One notch, as miniquad reports it here.
        let notch = if cfg!(windows) {
            120.0
        } else if cfg!(target_os = "linux") {
            1.0
        } else {
            10.0
        };
        assert_eq!(wheel_notches(notch) * WHEEL_ROWS, 3.0);
        assert_eq!(wheel_notches(-notch) * WHEEL_ROWS, -3.0);
        // Several notches in one frame all count: each event is converted
        // on its own, then summed, as KeyEvents does.
        let four: f32 = (0..4).map(|_| wheel_notches(notch)).sum();
        assert_eq!(four * WHEEL_ROWS, 12.0);
    }

    fn dims(window: (f32, f32), cell: (f32, f32), dpi_scale: f32) -> Dimensions {
        Dimensions {
            window_width: window.0,
            window_height: window.1,
            cell_width: cell.0,
            cell_height: cell.1,
            font_size: 16,
            baseline: 0.0,
            dpi_scale,
        }
    }

    #[test]
    fn pty_pixels_cover_whole_cells_only() {
        // An 800x600 window with 6x20 cells and 6 px of padding: 131 cols
        // (786 px) and 29 rows (580 px), not the window's 800x600.
        let d = dims((800.0, 600.0), (6.0, 20.0), 1.0);
        assert_eq!(d.grid_size(), (131, 29));
        assert_eq!(d.grid_pixels(), (786, 580));
        // At 2x the pixels double with the cells, and pixels / cells is
        // exactly the cell size the terminal reports (CSI 16 t).
        let d = dims((800.0, 600.0), (6.5, 19.5), 2.0);
        let ((cols, rows), (w, h)) = (d.grid_size(), d.grid_pixels());
        assert_eq!((u32::from(w / cols), u32::from(h / rows)), d.cell_pixels());
        assert_eq!((w % cols, h % rows), (0, 0));
        assert!(f32::from(w) <= (800.0 - 2.0 * PADDING) * 2.0);
    }

    /// The first row's cells after `line` is written, with grapheme
    /// clustering (mode 2027) on or off: each cell's text and width, as
    /// term::rows::read_row reads them. Spacer cells are left out.
    fn first_row_cells(
        line: &str,
        clustering: bool,
    ) -> Vec<(String, libghostty_vt::screen::CellWide)> {
        use libghostty_vt::{
            Terminal,
            mode::Mode,
            render::{CellIterator, RenderState, RowIterator},
        };
        let mut terminal = Terminal::new(40, 2).unwrap();
        terminal.set_scrollback_max_lines(Some(0)).unwrap();
        terminal
            .set_mode(Mode::GRAPHEME_CLUSTER, clustering)
            .unwrap();
        terminal.vt_write(line.as_bytes());
        let mut state = RenderState::new().unwrap();
        let mut rows = RowIterator::new().unwrap();
        let mut cells = CellIterator::new().unwrap();
        let snapshot = state.update(&terminal).unwrap();
        let mut row_it = rows.update(&snapshot).unwrap();
        let row = row_it.next().unwrap();
        let mut cell_it = cells.update(row).unwrap();
        let mut out = Vec::new();
        while let Some(cell) = cell_it.next() {
            if cell.graphemes_len().unwrap() == 0 {
                continue;
            }
            let mut text = String::new();
            cell.graphemes_utf8(&mut text).unwrap();
            out.push((text, cell.raw_cell().unwrap().wide().unwrap()));
        }
        out
    }

    /// What tai draws in each cell of `line`: the cell's text trimmed by
    /// `Coverage::cluster_face`, and whether the cell is wide.
    fn drawn(
        coverage: &crate::fonts::Coverage,
        line: &str,
        clustering: bool,
    ) -> Vec<(String, bool)> {
        first_row_cells(line, clustering)
            .into_iter()
            .map(|(mut text, wide)| {
                coverage.cluster_face(&mut text);
                (text, wide == libghostty_vt::screen::CellWide::Wide)
            })
            .collect()
    }

    #[test]
    fn clusters_draw_within_their_cells_with_mode_2027_off_and_on() {
        let coverage = crate::fonts::Coverage::without_discovery().unwrap();
        let family = "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}";
        let cells = |items: &[(&str, bool)]| {
            items
                .iter()
                .map(|&(t, w)| (t.to_string(), w))
                .chain([("x".to_string(), false)])
                .collect::<Vec<_>>()
        };
        // Off (tai's default): libghostty-vt gives each emoji, skin tone
        // and flag letter its own cells, and tai draws each one there.
        let off = |line: &str| drawn(&coverage, &format!("{line}x"), false);
        assert_eq!(off("e\u{301}"), cells(&[("e\u{301}", false)]));
        assert_eq!(
            off(family),
            cells(&[
                ("\u{1f468}", true),
                ("\u{1f469}", true),
                ("\u{1f467}", true)
            ])
        );
        assert_eq!(
            off("\u{1f44d}\u{1f3fd}"),
            cells(&[("\u{1f44d}", true), ("\u{1f3fd}", true)])
        );
        assert_eq!(
            off("\u{1f1fa}\u{1f1f8}"),
            cells(&[("\u{1f1fa}", true), ("\u{1f1f8}", true)])
        );
        assert_eq!(off("\u{2638}\u{fe0f}"), cells(&[("\u{2638}", false)]));
        // On: each sequence is one wide cell, and tai draws its first emoji
        // there; the rest needs a ligature.
        let on = |line: &str| drawn(&coverage, &format!("{line}x"), true);
        assert_eq!(on("e\u{301}"), cells(&[("e\u{301}", false)]));
        assert_eq!(on(family), cells(&[("\u{1f468}", true)]));
        assert_eq!(on("\u{1f44d}\u{1f3fd}"), cells(&[("\u{1f44d}", true)]));
        assert_eq!(on("\u{1f1fa}\u{1f1f8}"), cells(&[("\u{1f1fa}", true)]));
        assert_eq!(on("\u{2638}\u{fe0f}"), cells(&[("\u{2638}", true)]));
        assert_eq!(on("\u{2638}\u{fe0e}"), cells(&[("\u{2638}", false)]));
    }

    #[test]
    fn resize_pull_scrollback_can_be_turned_off() {
        use libghostty_vt::Terminal;
        // Fill a 5-row screen past its height, then grow it to 10 rows. By
        // default Ghostty pulls 5 scrollback lines down into the new rows,
        // so the cursor moves to the bottom; with the pull off (tai on
        // Windows, for ConPTY) the screen keeps its rows and the cursor stays.
        let cursor_after_growing = |pull: bool| {
            let mut terminal = Terminal::new(20, 5).unwrap();
            terminal.set_scrollback_max_lines(Some(100)).unwrap();
            terminal.set_resize_pull_scrollback(Some(pull)).unwrap();
            for n in 0..20 {
                terminal.vt_write(format!("line {n}\r\n").as_bytes());
            }
            assert_eq!(terminal.cursor_y().unwrap(), 4);
            terminal.resize(20, 10, 9, 18).unwrap();
            terminal.cursor_y().unwrap()
        };
        assert_eq!(cursor_after_growing(true), 9);
        assert_eq!(cursor_after_growing(false), 4);
    }

    #[test]
    fn arrow_with_macos_function_key_text() {
        use libghostty_vt::{
            Terminal,
            key::{self, Key},
        };
        let mut terminal = Terminal::new(80, 24).unwrap();
        terminal.set_scrollback_max_lines(Some(0)).unwrap();
        // Kitty keyboard protocol, disambiguate (what ppxaide pushes).
        terminal.vt_write(b"\x1b[>1u");
        let mut encoder = key::Encoder::new().unwrap();
        let mut event = key::Event::new().unwrap();
        let mut encode = |text: Option<&str>| {
            event
                .set_action(key::Action::Press)
                .set_key(Key::ArrowDown)
                .set_mods(key::Mods::empty())
                .set_consumed_mods(key::Mods::empty())
                .set_unshifted_codepoint('\0')
                .set_utf8(text);
            let mut out = Vec::new();
            encoder
                .set_options_from_terminal(&terminal)
                .encode_to_vec(&event, &mut out)
                .unwrap();
            out
        };
        // Without text the arrow is its CSI sequence; with macOS's function
        // key character as text it would be that character, which is why
        // is_function_key_char drops it.
        assert_eq!(encode(None), b"\x1b[B");
        assert_eq!(encode(Some("\u{f701}")), "\u{f701}".as_bytes());
        assert!(super::is_function_key_char('\u{f701}'));
        assert!(!super::is_function_key_char('a'));
    }
}
