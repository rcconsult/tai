//! The Sessions window (View > Sessions…): ppxai's saved sessions
//! (`GET /sessions`), newest first, with a filter and a Load button per
//! session, which loads it into the shown workspace's chat. The owner chose
//! a window over a pane (2026-11-28); `/sessions` and `/load` still work as
//! typed commands.

use std::sync::{Arc, Mutex};

use eframe::egui;

use crate::ppxai::{Client, SavedSession};

type Slot = Arc<Mutex<Option<Result<Vec<SavedSession>, String>>>>;

/// Rows drawn at most: ppxai keeps every session (thousands on a busy
/// host), and the grid is drawn each frame.
const SHOWN: usize = 200;

pub struct SessionsWindow {
    loading: Option<Slot>,
    list: Option<Result<Vec<SavedSession>, String>>,
    filter: String,
}

impl SessionsWindow {
    /// The window, asking ppxai for the list through `client`.
    pub fn open(client: &Client, ctx: &egui::Context) -> Self {
        let slot: Slot = Arc::default();
        let (filled, asked, repaint) = (Arc::clone(&slot), client.clone(), ctx.clone());
        let spawned = std::thread::Builder::new()
            .name("sessions".into())
            .spawn(move || {
                let mut list = asked.sessions();
                if let Ok(list) = &mut list {
                    // Newest first; ISO 8601 sorts as text.
                    list.sort_by(|a, b| {
                        let at = |s: &SavedSession| s.saved_at.clone().or(s.created_at.clone());
                        at(b).cmp(&at(a))
                    });
                }
                if let Ok(mut slot) = filled.lock() {
                    *slot = Some(list);
                }
                repaint.request_repaint();
            });
        Self {
            list: spawned
                .is_err()
                .then(|| Err("couldn't start a thread".to_string())),
            loading: spawned.is_ok().then_some(slot),
            filter: String::new(),
        }
    }

    /// Draw the window. Returns whether it's still open, and the session
    /// whose Load was pressed; `can_load` is false while the chat can't
    /// take one (an answer is running).
    pub fn ui(&mut self, ctx: &egui::Context, can_load: bool) -> (bool, Option<String>) {
        if let Some(slot) = &self.loading
            && let Some(list) = slot.lock().ok().and_then(|mut s| s.take())
        {
            self.list = Some(list);
            self.loading = None;
        }
        let mut open = true;
        let mut load = None;
        egui::Window::new("Sessions")
            .open(&mut open)
            .default_size([560.0, 360.0])
            .collapsible(false)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Filter");
                    ui.text_edit_singleline(&mut self.filter);
                });
                ui.weak("Load replaces the conversation in the shown workspace's chat.");
                ui.separator();
                match &self.list {
                    None => {
                        ui.spinner();
                    }
                    Some(Err(why)) => {
                        ui.colored_label(ui.visuals().error_fg_color, why.as_str());
                    }
                    Some(Ok(list)) if list.is_empty() => {
                        ui.weak("No saved sessions.");
                    }
                    Some(Ok(list)) => {
                        let filter = self.filter.to_lowercase();
                        let shown: Vec<&SavedSession> =
                            list.iter().filter(|s| matches(s, &filter)).collect();
                        if shown.len() > SHOWN {
                            ui.weak(format!(
                                "The newest {SHOWN} of {}; filter to find older ones.",
                                shown.len()
                            ));
                        }
                        egui::ScrollArea::vertical().show(ui, |ui| {
                            egui::Grid::new("sessions-grid")
                                .striped(true)
                                .num_columns(5)
                                .show(ui, |ui| {
                                    ui.strong("Session");
                                    ui.strong("Messages");
                                    ui.strong("Model");
                                    ui.strong("Saved");
                                    ui.label("");
                                    ui.end_row();
                                    for s in shown.iter().take(SHOWN) {
                                        ui.label(&s.name);
                                        ui.label(s.messages.to_string());
                                        ui.label(format!("{}/{}", s.provider, s.model));
                                        ui.label(when(s));
                                        if ui
                                            .add_enabled(can_load, egui::Button::new("Load"))
                                            .clicked()
                                        {
                                            load = Some(s.name.clone());
                                        }
                                        ui.end_row();
                                    }
                                });
                        });
                    }
                }
            });
        (open && load.is_none(), load)
    }
}

fn matches(s: &SavedSession, filter: &str) -> bool {
    filter.is_empty()
        || [&s.name, &s.provider, &s.model]
            .iter()
            .any(|t| t.to_lowercase().contains(filter))
}

/// When it was saved, as `2026-11-28 10:00`.
fn when(s: &SavedSession) -> String {
    s.saved_at
        .as_deref()
        .or(s.created_at.as_deref())
        .map(|t| t.chars().take(16).collect::<String>().replace('T', " "))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::{matches, when};
    use crate::ppxai::SavedSession;

    #[test]
    fn filter_and_time() {
        let s = SavedSession {
            name: "tai-work".into(),
            messages: 3,
            provider: "openrouter".into(),
            model: "gpt-6-luna".into(),
            saved_at: Some("2026-11-28T10:05:33.123".into()),
            created_at: None,
        };
        assert!(matches(&s, ""));
        assert!(matches(&s, "luna"));
        assert!(!matches(&s, "gemini"));
        assert_eq!(when(&s), "2026-11-28 10:05");
    }
}
