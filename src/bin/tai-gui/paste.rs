//! Paste keys egui-winit keeps from the app (`on_keyboard_input` at
//! 0.36.2): what the chat box and the terminal panes make of them.

use eframe::egui;

/// The keys egui-winit treats as paste (`is_paste_command`): Cmd/Ctrl+V,
/// Shift+Insert on Windows, and Paste.
pub const PASTE_KEYS: [egui::Key; 3] = [egui::Key::V, egui::Key::Insert, egui::Key::Paste];

/// Spots a paste whose clipboard held no text. egui-winit takes a paste
/// key's press and sends `Event::Paste` only with text (egui-winit lib.rs
/// `on_keyboard_input` at 0.36.2), but lets the key's release through. So
/// a paste key released without its press having arrived was a paste, and
/// one with no `Event::Paste` since brought no text: an image, perhaps.
/// The release's own modifiers can't tell, since Ctrl may come up first
/// (found on Linux).
#[derive(Default)]
pub struct PasteWatch {
    /// Paste keys whose press arrived, so plain typing.
    pressed: Vec<egui::Key>,
    /// Text was pasted since the last paste key came up.
    text: bool,
}

impl PasteWatch {
    /// Follow this frame's events; the paste key that came up when a paste
    /// brought no text.
    pub fn image_paste(&mut self, events: &[egui::Event]) -> Option<egui::Key> {
        let mut image = None;
        for event in events {
            match event {
                egui::Event::Paste(_) => self.text = true,
                egui::Event::Key { key, pressed, .. } if PASTE_KEYS.contains(key) => {
                    if *pressed {
                        if !self.pressed.contains(key) {
                            self.pressed.push(*key);
                        }
                    } else {
                        let taken = !self.pressed.contains(key);
                        self.pressed.retain(|k| k != key);
                        if taken && !self.text {
                            image = Some(*key);
                        }
                        self.text = false;
                    }
                }
                _ => {}
            }
        }
        image
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui;

    fn key(key: egui::Key, pressed: bool, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        }
    }

    /// A paste key released without its press is a paste; it brought no
    /// text unless `Event::Paste` came, whether Ctrl came up first or not.
    #[test]
    fn a_paste_without_text_is_spotted_whatever_comes_up_first() {
        use egui::{Key, Modifiers};
        let mut watch = super::PasteWatch::default();
        // Ctrl+V, V up first: the release has Ctrl.
        assert_eq!(
            watch.image_paste(&[key(Key::V, false, Modifiers::CTRL)]),
            Some(Key::V)
        );
        // Ctrl up first: the release has no modifiers.
        assert_eq!(
            watch.image_paste(&[key(Key::V, false, Modifiers::NONE)]),
            Some(Key::V)
        );
        // Text was pasted: not an image, even in a later frame.
        assert!(
            watch
                .image_paste(&[egui::Event::Paste("t".into())])
                .is_none()
        );
        assert!(
            watch
                .image_paste(&[key(Key::V, false, Modifiers::NONE)])
                .is_none()
        );
        // Typing v: its press arrives.
        assert!(
            watch
                .image_paste(&[
                    key(Key::V, true, Modifiers::NONE),
                    egui::Event::Text("v".into()),
                ])
                .is_none()
        );
        assert!(
            watch
                .image_paste(&[key(Key::V, false, Modifiers::NONE)])
                .is_none()
        );
    }
}
