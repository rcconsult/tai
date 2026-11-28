//! `/show` of a file, in a tab in the Preview stack. ppxai reads and parses
//! the file (`commands/display.py`, `handle_show`) and tai-gui shows what
//! it sent, as the web app's side panel does:
//! - code and text (`FileViewResult` and an `open_viewer` side effect):
//!   highlighted by syntect (egui_extras, which egui_commonmark already
//!   uses), with line numbers;
//! - Markdown (`MarkdownResult`): rendered, with a Source toggle;
//! - JSON, YAML, TOML, HCL (`TreeResult`): a tree that opens in place, with
//!   expand all, collapse all, a search and the Source toggle;
//! - CSV, TSV (`TableResult`): a table sorted by a click on a header, with
//!   a filter and the Source toggle;
//! - PDF (a `show_pdf` side effect): its pages, drawn by hayro (pdfview.rs),
//!   with a button for the system's viewer.
//!
//! The owner chose tabs over the chat for these (2026-11-28); the chat
//! keeps a line saying what's shown.

use std::path::{Path, PathBuf};

use eframe::egui;
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};

use crate::ppxai::{FileView, TreeNode};

/// The most text a tab shows. ppxai sends the whole file; a longer one is
/// cut here, with a note, so one `/show` can't stall the window.
const SHOWN_BYTES: usize = 512 * 1024;

/// What a tab shows.
enum Body {
    Code(Code),
    Markdown(String),
    Tree {
        root: TreeNode,
        source: Option<Code>,
    },
    Table {
        columns: Vec<String>,
        rows: Vec<Vec<String>>,
        source: Option<Code>,
    },
    Pdf(crate::pdfview::PdfView),
}

/// Text shown as code.
struct Code {
    text: String,
    /// Lines in `text`, for the line numbers.
    lines: usize,
    /// What syntect goes by: the file's extension, else ppxai's language.
    syntax: String,
    /// The whole file was longer than `text`.
    cut: Option<usize>,
}

impl Code {
    fn new(path: &Path, text: &str, language: Option<&str>) -> Self {
        let syntax = path
            .extension()
            .map(|e| e.to_string_lossy().into_owned())
            .or_else(|| language.map(str::to_string))
            .unwrap_or_else(|| "txt".into());
        let (text, cut) = if text.len() > SHOWN_BYTES {
            let mut end = SHOWN_BYTES;
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            // Whole lines only.
            let end = text[..end].rfind('\n').map_or(end, |n| n + 1);
            (text[..end].to_string(), Some(text.len()))
        } else {
            (text.to_string(), None)
        };
        let lines = text.lines().count().max(1);
        Self {
            text,
            lines,
            syntax,
            cut,
        }
    }

    fn ui(&self, ui: &mut egui::Ui) {
        if let Some(size) = self.cut {
            ui.weak(format!(
                "The first {} KB of {} KB.",
                self.text.len() / 1024,
                size / 1024
            ));
        }
        let theme = egui_extras::syntax_highlighting::CodeTheme::from_style(ui.style());
        // Memoized by egui_extras, so it's laid out once, not every frame.
        let job = egui_extras::syntax_highlighting::highlight(
            ui.ctx(),
            ui.style(),
            &theme,
            &self.text,
            &self.syntax,
        );
        let width = self.lines.to_string().len();
        let numbers = (1..=self.lines)
            .map(|n| format!("{n:>width$}"))
            .collect::<Vec<_>>()
            .join("\n");
        egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| {
            ui.horizontal_top(|ui| {
                ui.add(
                    egui::Label::new(egui::RichText::new(numbers).monospace().weak())
                        .wrap_mode(egui::TextWrapMode::Extend)
                        .selectable(false),
                );
                ui.add_space(8.0);
                ui.add(
                    egui::Label::new(job)
                        .wrap_mode(egui::TextWrapMode::Extend)
                        .selectable(true),
                );
            });
        });
    }
}

/// A file open in a viewer tab.
pub struct TextFile {
    pub path: PathBuf,
    body: Body,
    /// The Source toggle: the file's text instead of its rendering.
    source: bool,
    /// The tree's search or the table's filter.
    filter: String,
    /// Bumped by expand all, collapse all and a new search, so the tree's
    /// nodes take `open_all` as their state anew.
    generation: u64,
    open_all: bool,
    /// The table's sort: a column, and whether it goes down.
    sort: Option<(usize, bool)>,
    markdown: CommonMarkCache,
}

impl TextFile {
    /// The file `path` with `text`, which ppxai read; `language` is ppxai's
    /// name for it, used when the file has no extension.
    pub fn new(path: &str, text: &str, language: Option<&str>) -> Self {
        let path = PathBuf::from(path);
        let body = Body::Code(Code::new(&path, text, language));
        Self::with(path, body)
    }

    /// `/show` of Markdown, data or a table, as ppxai parsed it.
    pub fn from_view(view: FileView) -> Self {
        let path = PathBuf::from(view.path());
        let source = |text: Option<String>| text.map(|t| Code::new(&path, &t, None));
        let body = match view {
            FileView::Markdown { text, .. } => Body::Markdown(text),
            FileView::Tree {
                root, source: s, ..
            } => Body::Tree {
                root,
                source: source(s),
            },
            FileView::Table {
                columns,
                rows,
                source: s,
                ..
            } => Body::Table {
                columns,
                rows,
                source: source(s),
            },
        };
        Self::with(path, body)
    }

    /// A PDF, its pages drawn as they come into view.
    pub fn pdf(path: &str, ctx: &egui::Context) -> Self {
        let path = PathBuf::from(path);
        let view = crate::pdfview::PdfView::open(&path, ctx);
        Self::with(path, Body::Pdf(view))
    }

    fn with(path: PathBuf, body: Body) -> Self {
        Self {
            path,
            body,
            source: false,
            filter: String::new(),
            generation: 0,
            open_all: false,
            sort: None,
            markdown: CommonMarkCache::default(),
        }
    }

    /// The tab's title: the file's name.
    pub fn title(&self) -> String {
        name(&self.path)
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        ui.weak(self.path.display().to_string());
        if let Body::Pdf(view) = &mut self.body {
            if ui.button("Open in the system's viewer").clicked()
                && let Err(why) = crate::opener::open(&self.path)
            {
                tracing::warn!("{why}");
            }
            ui.separator();
            view.ui(ui, &self.path);
            return;
        }
        let has_source = match &self.body {
            Body::Code(_) | Body::Pdf(_) => false,
            Body::Markdown(_) => true,
            Body::Tree { source, .. } | Body::Table { source, .. } => source.is_some(),
        };
        let searchable = matches!(self.body, Body::Tree { .. } | Body::Table { .. });
        if has_source || searchable {
            ui.horizontal(|ui| {
                if has_source {
                    ui.toggle_value(&mut self.source, "Source");
                }
                if searchable && !self.source {
                    let hint = if matches!(self.body, Body::Tree { .. }) {
                        "Search"
                    } else {
                        "Filter"
                    };
                    let field = ui.add(
                        egui::TextEdit::singleline(&mut self.filter)
                            .hint_text(hint)
                            .desired_width(180.0),
                    );
                    if field.changed() {
                        self.generation += 1;
                        self.open_all = !self.filter.is_empty();
                    }
                }
                if matches!(self.body, Body::Tree { .. }) && !self.source {
                    if ui.button("Expand all").clicked() {
                        self.generation += 1;
                        self.open_all = true;
                    }
                    if ui.button("Collapse all").clicked() {
                        self.generation += 1;
                        self.open_all = false;
                    }
                }
            });
        }
        ui.separator();
        match &self.body {
            Body::Pdf(_) => {}
            Body::Code(code) => code.ui(ui),
            Body::Markdown(text) if self.source => {
                Code::new(&self.path, text, Some("md")).ui(ui);
            }
            Body::Markdown(text) => {
                egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        CommonMarkViewer::new().show(ui, &mut self.markdown, text);
                    });
            }
            Body::Tree {
                source: Some(code), ..
            }
            | Body::Table {
                source: Some(code), ..
            } if self.source => code.ui(ui),
            Body::Tree { root, .. } => {
                let filter = self.filter.to_lowercase();
                let state = Nodes {
                    file: &self.path,
                    generation: self.generation,
                    open_all: self.open_all,
                    filter: &filter,
                };
                egui::ScrollArea::both()
                    .auto_shrink(false)
                    .show(ui, |ui| state.show(ui, root, &mut Vec::new()));
            }
            Body::Table { columns, rows, .. } => {
                let shown = shown_rows(rows, &self.filter.to_lowercase(), self.sort);
                if let Some(column) = table(ui, columns, rows, &shown, self.sort) {
                    // A click on a header sorts by it, down on a second click.
                    self.sort = match self.sort {
                        Some((c, false)) if c == column => Some((c, true)),
                        _ => Some((column, false)),
                    };
                    // The re-sized columns are laid out on the next frame;
                    // without one, the table stayed drawn half-sized until
                    // the mouse moved (found on macOS).
                    ui.ctx().request_repaint();
                }
            }
        }
    }
}

/// How the tree's nodes are drawn this frame.
struct Nodes<'a> {
    file: &'a Path,
    generation: u64,
    open_all: bool,
    /// Lowercase; empty shows every node.
    filter: &'a str,
}

impl Nodes<'_> {
    /// `node` and, open, its children. `at` is its place in the tree, which
    /// keeps its open state apart from other nodes with the same label.
    fn show(&self, ui: &mut egui::Ui, node: &TreeNode, at: &mut Vec<usize>) {
        if !self.filter.is_empty() && !matches_tree(node, self.filter) {
            return;
        }
        if node.children.is_empty() {
            ui.label(&node.label);
            return;
        }
        let id = egui::Id::new((self.file, self.generation, at.as_slice()));
        let open = self.open_all || at.is_empty();
        egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, open)
            .show_header(ui, |ui| ui.label(&node.label))
            .body(|ui| {
                for (i, child) in node.children.iter().enumerate() {
                    at.push(i);
                    self.show(ui, child, at);
                    at.pop();
                }
            });
    }
}

/// Whether `node` or a node under it has `filter` (lowercase) in its label.
fn matches_tree(node: &TreeNode, filter: &str) -> bool {
    node.label.to_lowercase().contains(filter)
        || node.children.iter().any(|c| matches_tree(c, filter))
}

/// The rows shown: those with `filter` (lowercase) in a cell, in the
/// sort's order. Numbers sort as numbers.
fn shown_rows(rows: &[Vec<String>], filter: &str, sort: Option<(usize, bool)>) -> Vec<usize> {
    let mut shown: Vec<usize> = (0..rows.len())
        .filter(|&r| filter.is_empty() || rows[r].iter().any(|c| c.to_lowercase().contains(filter)))
        .collect();
    if let Some((column, down)) = sort {
        let cell = |r: usize| rows[r].get(column).map_or("", String::as_str);
        shown.sort_by(|&a, &b| {
            let (x, y) = (cell(a), cell(b));
            let order = match (x.trim().parse::<f64>(), y.trim().parse::<f64>()) {
                (Ok(x), Ok(y)) => x.total_cmp(&y),
                _ => x.to_lowercase().cmp(&y.to_lowercase()),
            };
            if down { order.reverse() } else { order }
        });
    }
    shown
}

/// The table, drawing only the rows in view. Returns the column whose
/// header was clicked.
fn table(
    ui: &mut egui::Ui,
    columns: &[String],
    rows: &[Vec<String>],
    shown: &[usize],
    sort: Option<(usize, bool)>,
) -> Option<usize> {
    if shown.len() != rows.len() {
        ui.weak(format!("{} of {} rows", shown.len(), rows.len()));
    }
    let mut clicked = None;
    let height = ui.text_style_height(&egui::TextStyle::Body) + 4.0;
    egui_extras::TableBuilder::new(ui)
        // The columns size themselves again when the sort changes, so the
        // header's ▲ or ▼ isn't clipped (found on Linux).
        .id_salt(("viewer-table", sort))
        .striped(true)
        .resizable(true)
        .columns(
            egui_extras::Column::auto().at_least(40.0).clip(true),
            columns.len().max(1),
        )
        .header(height, |mut header| {
            for (c, name) in columns.iter().enumerate() {
                header.col(|ui| {
                    let mark = match sort {
                        Some((s, false)) if s == c => " ▲",
                        Some((s, true)) if s == c => " ▼",
                        _ => "",
                    };
                    if ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new(format!("{name}{mark}")).strong(),
                            )
                            .frame(false),
                        )
                        .clicked()
                    {
                        clicked = Some(c);
                    }
                });
            }
        })
        .body(|body| {
            body.rows(height, shown.len(), |mut row| {
                let cells = &rows[shown[row.index()]];
                for c in 0..columns.len() {
                    row.col(|ui| {
                        ui.label(cells.get(c).map_or("", String::as_str));
                    });
                }
            });
        });
    clicked
}

fn name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(file: &TextFile) -> &Code {
        match &file.body {
            Body::Code(code) => code,
            _ => panic!("not code"),
        }
    }

    #[test]
    fn the_syntax_comes_from_the_extension_else_the_language() {
        let syntax = |p, l| code(&TextFile::new(p, "", l)).syntax.clone();
        assert_eq!(syntax("/w/a.rs", Some("python")), "rs");
        assert_eq!(syntax("/w/Makefile", Some("makefile")), "makefile");
        assert_eq!(syntax("/w/notes", None), "txt");
        assert_eq!(TextFile::new("/w/a.rs", "", None).title(), "a.rs");
    }

    #[test]
    fn a_long_file_is_cut_at_a_line() {
        let line = "é".repeat(99) + "\n"; // 199 bytes
        let text = line.repeat(SHOWN_BYTES / line.len() + 10);
        let file = TextFile::new("/w/big.txt", &text, None);
        let c = code(&file);
        assert_eq!(c.cut, Some(text.len()));
        assert!(c.text.len() <= SHOWN_BYTES);
        assert!(c.text.ends_with('\n'));
        assert_eq!(c.lines, SHOWN_BYTES / line.len());
        let small = TextFile::new("/w/s.txt", "a\nb", None);
        assert_eq!((code(&small).cut, code(&small).lines), (None, 2));
    }

    /// The filter keeps rows with the text in any cell; a sort orders
    /// numbers as numbers, and down reverses it.
    #[test]
    fn table_rows_filter_and_sort() {
        let rows: Vec<Vec<String>> = [["b", "10"], ["a", "9"], ["c", "100"]]
            .iter()
            .map(|r| r.iter().map(|c| c.to_string()).collect())
            .collect();
        assert_eq!(shown_rows(&rows, "", None), [0, 1, 2]);
        assert_eq!(shown_rows(&rows, "10", None), [0, 2]);
        assert_eq!(shown_rows(&rows, "", Some((1, false))), [1, 0, 2]);
        assert_eq!(shown_rows(&rows, "", Some((0, true))), [2, 0, 1]);
    }

    #[test]
    fn a_search_finds_nodes_under_others() {
        let leaf = |l: &str| TreeNode {
            label: l.into(),
            children: vec![],
        };
        let root = TreeNode {
            label: "config.json".into(),
            children: vec![TreeNode {
                label: "server".into(),
                children: vec![leaf("port: 8080")],
            }],
        };
        assert!(matches_tree(&root, "8080"));
        assert!(!matches_tree(&root, "9090"));
    }
}
