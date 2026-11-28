//! A PDF in a viewer tab: its pages drawn by hayro, a pure-Rust PDF
//! rasterizer (MIT/Apache), the owner's choice (2026-11-28) over sending
//! every PDF to the system's viewer. hayro has no GPU or native library
//! needs, so it builds the same on every platform.
//!
//! A thread of the tab's own opens the file and renders pages on request,
//! so a long PDF never stalls the window; the tab asks for the pages in
//! view and a few around them, and keeps only those as textures. A page
//! hayro fails on (it lacks encryption, among others) shows why, and the
//! tab offers the system's viewer.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, Sender, channel},
    },
};

use eframe::egui;

/// Pixels per PDF point a page is rendered at: sharp at 100 % on a 2x
/// screen, and at 200 % zoom on a 1x one.
const RENDER_SCALE: f32 = 2.0;
/// The most pixels a page is rendered to, and the longest side: a page can
/// declare any size, and at `RENDER_SCALE` a huge one would take gigabytes
/// and pass the GPU's texture limit (often 8192). An A4 page at 2x is about
/// 2 MP. A page over the limit is rendered smaller, never refused.
const MAX_PIXELS: f32 = 16_000_000.0;
const MAX_SIDE: f32 = 4096.0;

/// Pages kept as textures on each side of those in view.
const AROUND: usize = 2;
/// The space between pages, in points.
const GAP: f32 = 8.0;

/// What the render thread reports.
#[derive(Default)]
struct Shared {
    /// Each page's size in PDF points, once the file is open; or why it
    /// didn't open.
    sizes: Option<Result<Vec<egui::Vec2>, String>>,
    /// Pages rendered and not yet taken by the tab.
    done: Vec<(usize, Result<egui::ColorImage, String>)>,
}

pub struct PdfView {
    shared: Arc<Mutex<Shared>>,
    /// Pages to render; dropping it ends the thread.
    ask: Sender<usize>,
    sizes: Option<Result<Vec<egui::Vec2>, String>>,
    textures: HashMap<usize, egui::TextureHandle>,
    failed: HashMap<usize, String>,
    asked: HashSet<usize>,
}

impl PdfView {
    pub fn open(path: &Path, ctx: &egui::Context) -> Self {
        let shared = Arc::new(Mutex::new(Shared::default()));
        let (ask, asks) = channel();
        let (path, filled, repaint) = (path.to_path_buf(), Arc::clone(&shared), ctx.clone());
        let spawned = std::thread::Builder::new()
            .name("pdf".into())
            .spawn(move || render_thread(&path, &filled, &asks, &repaint));
        if let Err(e) = spawned
            && let Ok(mut s) = shared.lock()
        {
            s.sizes = Some(Err(format!("couldn't start a thread: {e}")));
        }
        Self {
            shared,
            ask,
            sizes: None,
            textures: HashMap::new(),
            failed: HashMap::new(),
            asked: HashSet::new(),
        }
    }

    /// The pages, fitted to the tab's width.
    pub fn ui(&mut self, ui: &mut egui::Ui, file: &Path) {
        self.collect(ui.ctx(), file);
        let sizes = match &self.sizes {
            None => {
                ui.spinner();
                return;
            }
            Some(Err(why)) => {
                ui.colored_label(ui.visuals().error_fg_color, why.as_str());
                return;
            }
            Some(Ok(sizes)) => sizes.clone(),
        };
        if sizes.is_empty() {
            ui.weak("This PDF has no pages.");
            return;
        }
        ui.weak(match sizes.len() {
            1 => "1 page".to_string(),
            n => format!("{n} pages"),
        });
        let width = (ui.available_width() - 16.0).max(100.0);
        // Each page's top and height at the tab's width.
        let mut tops = Vec::with_capacity(sizes.len());
        let mut y = 0.0;
        for size in &sizes {
            let height = width * size.y / size.x.max(1.0);
            tops.push((y, height));
            y += height + GAP;
        }
        let mut wanted = HashSet::new();
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show_viewport(ui, |ui, viewport| {
                ui.set_height(y);
                let origin = ui.min_rect().min;
                for (n, &(top, height)) in tops.iter().enumerate() {
                    if top + height < viewport.min.y || top > viewport.max.y {
                        continue;
                    }
                    for near in n.saturating_sub(AROUND)..=(n + AROUND).min(sizes.len() - 1) {
                        wanted.insert(near);
                    }
                    let rect = egui::Rect::from_min_size(
                        origin + egui::vec2(0.0, top),
                        egui::vec2(width, height),
                    );
                    if let Some(texture) = self.textures.get(&n) {
                        egui::Image::new(texture).paint_at(ui, rect);
                    } else {
                        ui.painter()
                            .rect_filled(rect, 0.0, egui::Color32::from_gray(235));
                        let text = self.failed.get(&n).map_or_else(
                            || format!("Page {}…", n + 1),
                            |why| format!("Page {}: {why}", n + 1),
                        );
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            text,
                            egui::FontId::proportional(14.0),
                            egui::Color32::DARK_GRAY,
                        );
                    }
                }
            });
        for &n in &wanted {
            if !self.textures.contains_key(&n)
                && !self.failed.contains_key(&n)
                && self.asked.insert(n)
            {
                _ = self.ask.send(n);
            }
        }
        // Pages far from view give their memory back; they're asked for
        // again when scrolled to.
        self.textures.retain(|n, _| wanted.contains(n));
        self.asked
            .retain(|n| wanted.contains(n) || !self.textures.contains_key(n));
    }

    fn collect(&mut self, ctx: &egui::Context, file: &Path) {
        let Ok(mut shared) = self.shared.lock() else {
            return;
        };
        if self.sizes.is_none() {
            self.sizes = shared.sizes.take();
        }
        for (n, page) in shared.done.drain(..) {
            self.asked.remove(&n);
            match page {
                Ok(image) => {
                    let name = format!("pdf:{}:{n}", file.display());
                    self.textures.insert(
                        n,
                        ctx.load_texture(name, image, egui::TextureOptions::LINEAR),
                    );
                }
                Err(why) => {
                    self.failed.insert(n, why);
                }
            }
        }
    }
}

/// The scale a page of `width` × `height` points is rendered at:
/// `RENDER_SCALE`, or less to stay within `MAX_PIXELS` and `MAX_SIDE`.
fn render_scale(width: f32, height: f32) -> f32 {
    let (width, height) = (width.max(1.0), height.max(1.0));
    let by_area = (MAX_PIXELS / (width * height)).sqrt();
    let by_side = MAX_SIDE / width.max(height);
    RENDER_SCALE.min(by_area).min(by_side)
}

/// Open `path` and render the pages asked for, until the tab is closed.
fn render_thread(
    path: &PathBuf,
    shared: &Mutex<Shared>,
    asks: &Receiver<usize>,
    repaint: &egui::Context,
) {
    let report = |sizes| {
        if let Ok(mut s) = shared.lock() {
            s.sizes = Some(sizes);
        }
        repaint.request_repaint();
    };
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) => return report(Err(format!("{}: {e}", path.display()))),
    };
    let pdf = match hayro::hayro_syntax::Pdf::new(bytes) {
        Ok(pdf) => pdf,
        Err(e) => {
            return report(Err(format!(
                "hayro couldn't read this PDF ({e:?}); open it in the system's viewer"
            )));
        }
    };
    let pages = pdf.pages();
    report(Ok(pages
        .iter()
        .map(|p| {
            let (w, h) = p.render_dimensions();
            egui::vec2(w, h)
        })
        .collect()));
    let cache = hayro::RenderCache::new();
    let interpreter = hayro::hayro_interpret::InterpreterSettings::default();
    let settings = hayro::RenderSettings::default();
    while let Ok(n) = asks.recv() {
        let Some(page) = pages.get(n) else {
            continue;
        };
        let (width, height) = page.render_dimensions();
        let scale = render_scale(width, height);
        let pixmap = hayro::PixmapSettings {
            x_scale: scale,
            y_scale: scale,
            bg_color: hayro::vello_cpu::color::palette::css::WHITE,
        };
        // hayro is young: a page it panics on is that page's failure, not
        // the tab's.
        let rendered = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            hayro::render(page, &cache, &interpreter, &settings, &pixmap)
        }));
        let image = match rendered {
            Ok(p) => Ok(egui::ColorImage::from_rgba_premultiplied(
                [usize::from(p.width()), usize::from(p.height())],
                p.data_as_u8_slice(),
            )),
            Err(_) => Err("hayro couldn't draw it".to_string()),
        };
        if let Ok(mut s) = shared.lock() {
            s.done.push((n, image));
        }
        repaint.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_PIXELS, MAX_SIDE, RENDER_SCALE, render_scale};

    /// A4 renders at the full scale; a huge page is scaled down to stay
    /// within the pixel budget and the texture side.
    #[test]
    fn huge_pages_render_smaller() {
        assert_eq!(render_scale(595.0, 842.0), RENDER_SCALE);
        let (w, h) = (14_400.0, 14_400.0);
        let s = render_scale(w, h);
        assert!(w * s * h * s <= MAX_PIXELS + 1.0);
        assert!(w.max(h) * s <= MAX_SIDE + 0.5);
        let s = render_scale(100_000.0, 10.0);
        assert!(100_000.0 * s <= MAX_SIDE + 0.5);
    }
}
