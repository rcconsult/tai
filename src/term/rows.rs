//! A terminal row into what to draw, for tai and tai-gui alike (ADR 0014,
//! step 4): each cell's background, the glyphs and their faces, Kitty
//! Unicode placeholder runs, and what the padding beside the row may take.
//! Each renderer turns a `Row` into its own draw data: tai a texel per
//! cell, tai-gui a quad, and both the glyph instances through `push_glyphs`.
//!
//! The two renderers used to read rows each their own way and differed in
//! what users saw: tai drew the cursor as a block over its cell, hiding the
//! character, where tai-gui draws the character in the background colour
//! on the cursor's colour, as Ghostty does; and only tai-gui extended the
//! padding in the edge cells' colours (Ghostty's window-padding-color =
//! extend), so a full-screen app's background reaches the window's edge.
//! Both now do what tai-gui did.
//!
//! The preedit of an input method or a dead key (ADR 0015) is drawn here
//! too, over the cursor's row, so both apps show it the same way.

use libghostty_vt::{
    color::Rgb,
    render::{CellIterator, Colors, RowIteration},
    screen::{CellWide, RowSemanticPrompt},
};
use macroquad::color::Color;

use crate::{
    cells::{GlyphAtlas, Instance},
    fonts::{Coverage, Face, SymbolSpan},
    placeholders,
    term::{PADDING, ime::PreeditCell},
    theme,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// One cell's glyph: a grapheme cluster in one face.
#[derive(Clone, Debug, PartialEq)]
pub struct Glyph {
    pub col: u16,
    pub text: String,
    pub face: Face,
    pub fg: Rgb,
    pub bold: bool,
    /// How many cells it spans: 2 for a wide cell, or a narrow symbol from
    /// a fallback face that takes the blank cell after it (`SymbolSpan`).
    pub cells: u8,
}

/// One row, read.
#[derive(Clone, Debug, Default)]
pub struct Row {
    /// Each cell's background, `None` where the terminal's own shows.
    pub bg: Vec<Option<Rgb>>,
    /// Each cell's background including the default, after inverse but
    /// before the selection and the cursor: what the padding beside it may
    /// take.
    pub edge: Vec<Rgb>,
    /// The row's glyphs: the primary font's in cell order, then the
    /// fallback faces', so an icon that spreads into the next cell isn't
    /// covered by that cell's glyph.
    pub glyphs: Vec<Glyph>,
    /// The row's Kitty Unicode placeholder runs (src/placeholders.rs).
    pub virtual_runs: Vec<placeholders::Placement>,
    /// Whether the padding above or below may take this row's colours.
    pub extend: bool,
    /// Lines under cells: the preedit's.
    pub underlines: Vec<Underline>,
}

/// A line under `cells` cells from `col`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Underline {
    pub col: u16,
    pub cells: u16,
    pub color: Rgb,
}

/// The cursor, when it's on the row being read: its column and colour.
#[derive(Clone, Copy, Debug)]
pub struct Cursor {
    pub col: u16,
    pub color: Rgb,
}

/// Read `row`'s cells. Colours: inverse swaps foreground and background,
/// and so does the selection where `theme` sets no colour for it; the
/// cursor's cell takes the cursor colour, its glyph the theme's cursor text
/// or else the default background. Each glyph's face is the one `coverage` picks for
/// its whole cluster, trimmed to what tai draws without a shaper.
///
/// `preedit` is the text being composed, laid out on this row
/// (`ime::layout`), or empty. It covers the cells under it, in the
/// terminal's colours and underlined, and hides the cursor, as Ghostty
/// draws it (`renderer/generic.zig`, `addPreeditCell`, at 108cacb1).
#[allow(clippy::too_many_arguments)]
pub fn read_row<'alloc>(
    row: &RowIteration<'alloc, '_>,
    cell_it: &mut CellIterator<'alloc>,
    colors: &Colors,
    theme: &theme::Colors,
    coverage: &Coverage,
    cursor: Option<Cursor>,
    preedit: &[PreeditCell],
    text: &mut String,
) -> Result<Row> {
    let cursor = if preedit.is_empty() { cursor } else { None };
    let raw = row.raw_row()?;
    let prompt = !matches!(raw.semantic_prompt(), Ok(RowSemanticPrompt::None) | Err(_));
    let placeholder_row = raw.has_kitty_virtual_placeholder()?;
    let mut out = Row::default();
    let mut placeholder_cells = Vec::new();
    // Each cell's own background and first character, for `extends`.
    let mut extend_cells = Vec::new();
    let mut icons: Vec<Glyph> = Vec::new();
    // Whether the last cell drew a narrow fallback glyph, which may take
    // this cell too.
    let mut icon_open = false;
    let mut span = SymbolSpan::default();
    let mut cells = cell_it.update(row)?;
    let mut col: u16 = 0;
    while let Some(cell) = cells.next() {
        let graphemes = cell.graphemes_len()?;
        if graphemes > 0 {
            cell.graphemes_utf8(text)?;
        }
        let first = (graphemes > 0).then(|| text.chars().next()).flatten();
        // SymbolSpan sees every cell, in order.
        let grow = span.next(first);
        if std::mem::take(&mut icon_open)
            && grow
            && let Some(icon) = icons.last_mut()
        {
            icon.cells = 2;
        }
        let raw_bg = cell.bg_color()?;
        extend_cells.push((raw_bg, first));
        let mut fg = cell.fg_color()?.unwrap_or(colors.foreground);
        let mut has_bg = raw_bg.is_some();
        let mut bg = raw_bg.unwrap_or(colors.background);
        let mut bold = false;
        if graphemes > 0 && cell.has_styling()? {
            let style = cell.style()?;
            // Inverse (reverse video) swaps foreground and background.
            if style.inverse {
                std::mem::swap(&mut fg, &mut bg);
                has_bg = true;
            }
            bold = style.bold;
        }
        out.edge.push(bg);
        // Selected cells take the theme's colours, or reverse video.
        if cell.is_selected()? {
            (fg, bg) = (
                theme.selection_foreground.unwrap_or(bg),
                theme.selection_background.unwrap_or(fg),
            );
            has_bg = true;
        }
        if let Some(cursor) = cursor
            && cursor.col == col
        {
            bg = cursor.color;
            has_bg = true;
            fg = theme.cursor_text.unwrap_or(colors.background);
        }
        out.bg.push(has_bg.then_some(bg));

        // A placeholder cell shows part of an image, drawn with the images;
        // its own character has no glyph.
        let placeholder = if placeholder_row {
            let cell_placeholder = crate::term::images::placeholder_cell(cell)?;
            let is = cell_placeholder.is_some();
            placeholder_cells.push(cell_placeholder);
            is
        } else {
            false
        };
        if graphemes > 0 && !placeholder {
            let face = coverage.cluster_face(text);
            if face != Face::Blank && !text.is_empty() {
                let wide = cell.raw_cell()?.wide()? == CellWide::Wide;
                let glyph = Glyph {
                    col,
                    text: text.clone(),
                    face,
                    fg,
                    bold,
                    cells: if wide { 2 } else { 1 },
                };
                if face == Face::Primary {
                    out.glyphs.push(glyph);
                } else {
                    // A narrow fallback glyph may take the next cell too.
                    icon_open = !wide;
                    icons.push(glyph);
                }
            }
        }
        col += 1;
    }
    out.glyphs.append(&mut icons);
    out.extend = extends(prompt, &extend_cells, colors.background);
    if placeholder_row {
        out.virtual_runs = placeholders::row_placements(placeholder_cells);
    }
    overlay_preedit(&mut out, preedit, colors, coverage);
    Ok(out)
}

/// The preedit over a read row: its cells take the terminal's background,
/// the glyphs under them go, and its clusters are drawn in the terminal's
/// foreground, underlined.
fn overlay_preedit(row: &mut Row, preedit: &[PreeditCell], colors: &Colors, coverage: &Coverage) {
    let (Some(first), Some(last)) = (preedit.first(), preedit.last()) else {
        return;
    };
    let start = first.col;
    let end = last.col + u16::from(last.cells);
    row.glyphs
        .retain(|g| g.col + u16::from(g.cells) <= start || g.col >= end);
    for col in start..end {
        if let Some(bg) = row.bg.get_mut(usize::from(col)) {
            *bg = Some(colors.background);
        }
    }
    for cell in preedit {
        let mut text = cell.text.clone();
        let face = coverage.cluster_face(&mut text);
        if face != Face::Blank && !text.is_empty() {
            row.glyphs.push(Glyph {
                col: cell.col,
                text,
                face,
                fg: colors.foreground,
                bold: false,
                cells: cell.cells,
            });
        }
    }
    row.underlines.push(Underline {
        col: start,
        cells: end - start,
        color: colors.foreground,
    });
}

/// Every row's underlines as rectangles (x, y, width, height in logical
/// units from the pane's corner) with their colours: just below the
/// baseline, a pixel-ish thick, inside the cell.
pub fn underline_rects(
    rows: &[impl AsRef<Row>],
    cell_width: f32,
    cell_height: f32,
    baseline: f32,
) -> Vec<([f32; 4], Rgb)> {
    let thickness = (cell_height / 16.0).round().max(1.0);
    let below = (baseline + thickness).min(cell_height - thickness);
    let mut out = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let y = PADDING + i as f32 * cell_height + below;
        for line in &row.as_ref().underlines {
            out.push((
                [
                    PADDING + f32::from(line.col) * cell_width,
                    y,
                    f32::from(line.cells) * cell_width,
                    thickness,
                ],
                line.color,
            ));
        }
    }
    out
}

/// The glyph instances of a row whose top is at `y`, each glyph placed in
/// its face's size and rise (`Coverage::place`).
#[allow(clippy::too_many_arguments)]
pub fn push_glyphs(
    atlas: &mut GlyphAtlas,
    coverage: &Coverage,
    out: &mut Vec<Instance>,
    row: &Row,
    y: f32,
    cell_width: f32,
    baseline: f32,
    font_size: u16,
    dpi_scale: f32,
) {
    for glyph in &row.glyphs {
        let place = coverage.place(glyph.face, font_size, glyph.cells);
        atlas.push_text(
            out,
            coverage.font(glyph.face),
            glyph.face,
            &glyph.text,
            PADDING + f32::from(glyph.col) * cell_width,
            y + baseline - place.rise,
            place.font_size,
            dpi_scale,
            Color::from_rgba(glyph.fg.r, glyph.fg.g, glyph.fg.b, 255),
            glyph.bold,
        );
    }
}

/// The padding around the grid in the colours of the nearest cells, as
/// Ghostty's `window-padding-color = extend` draws it (src/renderer/
/// generic.zig and shaders.metal at 108cacb1): a full-screen app with its
/// own background, such as Helix, then fills the pane without a frame in
/// the terminal's default colour. The sides always take the edge cells'
/// colours; the top and bottom only when the nearest row allows it
/// (`extends`). Colours equal to the default `background` are left out, as
/// the pane is already that colour. Rectangles are x, y, width, height in
/// logical units from the pane's corner.
pub fn padding_rects(
    rows: &[impl AsRef<Row>],
    width: f32,
    height: f32,
    cell_width: f32,
    cell_height: f32,
    background: Rgb,
) -> Vec<([f32; 4], Rgb)> {
    let mut out = Vec::new();
    // One strip of the padding above or below a row, in runs of one colour.
    let strip = |edge: &[Rgb], y: f32, h: f32, out: &mut Vec<([f32; 4], Rgb)>| {
        let mut run: Option<(f32, Rgb)> = None;
        for (c, &color) in edge.iter().enumerate() {
            let start = if c == 0 {
                0.0
            } else {
                PADDING + c as f32 * cell_width
            };
            if let Some((x, held)) = run
                && held != color
            {
                out.push(([x, y, start - x, h], held));
                run = None;
            }
            run.get_or_insert((start, color));
        }
        if let Some((x, held)) = run {
            out.push(([x, y, width - x, h], held));
        }
    };
    let mut y = PADDING;
    for row in rows.iter().map(AsRef::as_ref) {
        if let (Some(&first), Some(&last)) = (row.edge.first(), row.edge.last()) {
            out.push(([0.0, y, PADDING, cell_height], first));
            let right = PADDING + row.edge.len() as f32 * cell_width;
            out.push(([right, y, width - right, cell_height], last));
        }
        y += cell_height;
    }
    if let Some(top) = rows.first().map(AsRef::as_ref).filter(|r| r.extend) {
        strip(&top.edge, 0.0, PADDING, &mut out);
    }
    if let Some(bottom) = rows.last().map(AsRef::as_ref).filter(|r| r.extend) {
        strip(&bottom.edge, y, height - y, &mut out);
    }
    out.retain(|(rect, color)| *color != background && rect[2] > 0.0 && rect[3] > 0.0);
    out
}

/// Whether the padding may take a row's colours (Ghostty's
/// `neverExtendBg`, src/renderer/row.zig): not a prompt row, and no cell
/// with the default background or a powerline glyph, which is drawn to fit
/// its cell exactly.
fn extends(prompt: bool, cells: &[(Option<Rgb>, Option<char>)], background: Rgb) -> bool {
    !prompt
        && cells.iter().all(|&(bg, first)| {
            bg.is_some_and(|bg| bg != background) && !first.is_some_and(is_powerline)
        })
}

fn is_powerline(c: char) -> bool {
    matches!(c as u32, 0xE0B0..=0xE0C8 | 0xE0CA | 0xE0CC..=0xE0D2 | 0xE0D4)
}

impl AsRef<Row> for Row {
    fn as_ref(&self) -> &Row {
        self
    }
}

#[cfg(test)]
mod tests {
    use libghostty_vt::color::Rgb;

    use super::{Cursor, Row, Underline, extends, padding_rects, read_row, underline_rects};
    use crate::{fonts::Face, term::PADDING, theme};

    /// The first row after `line`, read with the cursor where it is.
    fn first_row(line: &[u8]) -> (Row, Rgb, Rgb) {
        first_row_with(line, "")
    }

    /// The same, with `preedit` laid out at the cursor.
    fn first_row_with(line: &[u8], preedit: &str) -> (Row, Rgb, Rgb) {
        first_row_themed(line, preedit, &theme::Colors::default(), false)
    }

    /// The same in `theme`'s colours, with everything selected if `select`.
    fn first_row_themed(
        line: &[u8],
        preedit: &str,
        theme: &theme::Colors,
        select: bool,
    ) -> (Row, Rgb, Rgb) {
        use libghostty_vt::{
            Terminal,
            render::{CellIterator, RenderState, RowIterator},
        };
        let coverage = crate::fonts::Coverage::without_discovery().unwrap();
        let mut terminal = Terminal::new(10, 2).unwrap();
        theme.apply(&mut terminal).unwrap();
        terminal.vt_write(line);
        if select {
            let all = terminal.select_all().unwrap().expect("content");
            terminal.set_selection(Some(&all)).unwrap();
        }
        let mut state = RenderState::new().unwrap();
        let mut rows = RowIterator::new().unwrap();
        let mut cells = CellIterator::new().unwrap();
        let snapshot = state.update(&terminal).unwrap();
        let colors = snapshot.colors().unwrap();
        let cursor = snapshot
            .cursor_viewport()
            .unwrap()
            .filter(|vp| vp.y == 0)
            .map(|vp| Cursor {
                col: vp.x,
                color: Rgb { r: 9, g: 9, b: 9 },
            });
        let mut row_it = rows.update(&snapshot).unwrap();
        let row = row_it.next().unwrap();
        let mut text = String::new();
        let preedit = match cursor {
            Some(c) if !preedit.is_empty() => crate::term::ime::layout(preedit, c.col, 10),
            _ => Vec::new(),
        };
        let read = read_row(
            row, &mut cells, &colors, theme, &coverage, cursor, &preedit, &mut text,
        )
        .unwrap();
        (read, colors.foreground, colors.background)
    }

    /// Selected cells swap their colours unless the theme sets them, each
    /// colour on its own.
    #[test]
    fn a_selection_takes_the_themes_colours_or_swaps() {
        let (one, two) = (Rgb { r: 1, g: 1, b: 1 }, Rgb { r: 2, g: 2, b: 2 });
        let (row, fg, bg) = first_row_themed(b"ab", "", &theme::Colors::default(), true);
        assert_eq!((row.bg[0], row.glyphs[0].fg), (Some(fg), bg));
        let mut colors = theme::Colors {
            selection_background: Some(one),
            ..Default::default()
        };
        let (row, _, bg) = first_row_themed(b"ab", "", &colors, true);
        assert_eq!((row.bg[0], row.glyphs[0].fg), (Some(one), bg));
        colors.selection_foreground = Some(two);
        let (row, ..) = first_row_themed(b"ab", "", &colors, true);
        assert_eq!((row.bg[0], row.glyphs[0].fg), (Some(one), two));
        // Not selected: untouched.
        let (row, fg, _) = first_row_themed(b"ab", "", &colors, false);
        assert_eq!((row.bg[0], row.glyphs[0].fg), (None, fg));
    }

    /// The character under the cursor takes the theme's cursor text.
    #[test]
    fn the_cursors_character_takes_the_themes_colour() {
        let two = Rgb { r: 2, g: 2, b: 2 };
        let line = b"ab\x1b[1G";
        let (row, _, bg) = first_row(line);
        assert_eq!(row.glyphs[0].fg, bg);
        let colors = theme::Colors {
            cursor_text: Some(two),
            ..Default::default()
        };
        let (row, ..) = first_row_themed(line, "", &colors, false);
        assert_eq!(row.glyphs[0].fg, two);
    }

    /// A preedit at the cursor covers the cells under it in the
    /// terminal's colours, hides the cursor, and is underlined.
    #[test]
    fn a_preedit_covers_its_cells_and_hides_the_cursor() {
        // "abcd", the cursor back on the "b", composing "にx".
        let (row, fg, bg) = first_row_with(b"abcd\x1b[2G", "にx");
        let cursor = Rgb { r: 9, g: 9, b: 9 };
        assert!(!row.bg.contains(&Some(cursor)));
        assert_eq!(row.bg[..5], [None, Some(bg), Some(bg), Some(bg), None]);
        let glyphs: Vec<_> = row
            .glyphs
            .iter()
            .map(|g| (g.col, g.text.as_str(), g.fg, g.cells))
            .collect();
        assert_eq!(glyphs[0], (0, "a", fg, 1));
        assert!(glyphs.contains(&(1, "に", fg, 2)));
        assert!(glyphs.contains(&(3, "x", fg, 1)));
        assert!(!glyphs.iter().any(|g| ["b", "c", "d"].contains(&g.1)));
        assert_eq!(
            row.underlines,
            [Underline {
                col: 1,
                cells: 3,
                color: fg
            }]
        );
        let rects = underline_rects(&[row], 10.0, 20.0, 15.0);
        assert_eq!(rects.len(), 1);
        let ([x, y, w, h], color) = rects[0];
        assert_eq!((x, w, color), (crate::term::PADDING + 10.0, 30.0, fg));
        assert!(y > crate::term::PADDING + 15.0 && y + h <= crate::term::PADDING + 20.0);
    }

    /// Inverse swaps a cell's colours, and the cursor's cell takes the
    /// cursor colour with its glyph in the background colour, as Ghostty
    /// draws a block cursor; the rest keep the terminal's background.
    #[test]
    fn a_row_reads_inverse_and_the_cursor_into_its_cells() {
        // "ab", then an inverse "c", then the cursor back on the "a".
        let (row, fg, bg) = first_row(b"ab\x1b[7mc\x1b[0m\x1b[1G");
        let cursor = Rgb { r: 9, g: 9, b: 9 };
        assert_eq!(row.bg[..4], [Some(cursor), None, Some(fg), None]);
        let glyphs: Vec<_> = row
            .glyphs
            .iter()
            .map(|g| (g.col, g.text.as_str(), g.fg, g.face))
            .collect();
        assert_eq!(
            glyphs,
            [
                (0, "a", bg, Face::Primary),
                (1, "b", fg, Face::Primary),
                (2, "c", bg, Face::Primary),
            ]
        );
        // The padding takes the colours before the cursor's.
        assert_eq!(row.edge[..3], [bg, bg, fg]);
        assert!(!row.extend, "default cells keep the padding plain");
    }

    /// A full-screen app's background reaches the pane's edges (Ghostty's
    /// `window-padding-color = extend`); a shell's default one doesn't
    /// draw, and a row with a default cell keeps the top or bottom plain.
    #[test]
    fn the_padding_takes_the_edge_cells_colours() {
        let (width, height) = (2.0 * PADDING + 30.0 + 4.0, 2.0 * PADDING + 40.0 + 7.0);
        let rgb = |v| Rgb { r: v, g: v, b: v };
        let (bg, a, b) = (rgb(0), rgb(1), rgb(2));
        let row = |edge: [Rgb; 3], extend| Row {
            edge: edge.to_vec(),
            extend,
            ..Default::default()
        };
        let p = PADDING;
        let right = p + 30.0;
        // Top: a, a, b in two runs; bottom row has a default cell.
        let rows = [row([a, a, b], true), row([b, a, bg], false)];
        assert_eq!(
            padding_rects(&rows, width, height, 10.0, 20.0, bg),
            vec![
                ([0.0, p, p, 20.0], a),
                ([right, p, p + 4.0, 20.0], b),
                ([0.0, p + 20.0, p, 20.0], b),
                ([0.0, 0.0, p + 20.0, p], a),
                ([p + 20.0, 0.0, width - p - 20.0, p], b),
            ]
        );
        let shell = [row([bg, bg, bg], false), row([bg, bg, bg], false)];
        assert!(padding_rects(&shell, width, height, 10.0, 20.0, bg).is_empty());

        let black = Rgb { r: 0, g: 0, b: 0 };
        let blue = Some(Rgb { r: 0, g: 0, b: 9 });
        assert!(extends(false, &[(blue, None), (blue, Some('x'))], black));
        assert!(!extends(true, &[(blue, None)], black), "a prompt row");
        assert!(!extends(false, &[(blue, None), (None, None)], black));
        assert!(!extends(false, &[(Some(black), None)], black));
        assert!(!extends(false, &[(blue, Some('\u{e0b0}'))], black));
    }
}
