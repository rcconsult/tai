//! Whether the desktop is dark, asked of the OS (ADR 0017), for tai and
//! tai-gui. egui's own answer isn't used: winit has none on Linux, and on
//! macOS it misses changes made while the window had a look of its own.
//!
//! - macOS: the app's effective appearance, as Ghostty matches it
//!   (`macos/Sources/App/AppDelegate.swift` at 108cacb1). It covers the
//!   Auto appearance too.
//! - Windows: the registry's `AppsUseLightTheme`.
//! - Linux: the freedesktop Settings portal's `color-scheme`, over D-Bus on
//!   a thread of its own, since a cold portal can take over 20 s to answer.

#[cfg(any(windows, target_os = "macos"))]
pub use polled::Desktop;
#[cfg(all(unix, not(target_os = "macos")))]
pub use portal::Desktop;

/// macOS and Windows: a property read, repeated.
#[cfg(any(windows, target_os = "macos"))]
mod polled {
    use std::time::{Duration, Instant};

    pub struct Desktop {
        dark: bool,
        asked: Instant,
    }

    impl Desktop {
        /// `on_change` is for Linux: here the caller has to keep asking.
        pub fn new(_on_change: impl Fn() + Send + 'static) -> Self {
            Self {
                dark: ask(),
                asked: Instant::now(),
            }
        }

        /// Asks again if the last answer is `max_age` old. Always Some here;
        /// on Linux the answer may still be to come.
        pub fn is_dark(&mut self, max_age: Duration) -> Option<bool> {
            if self.asked.elapsed() >= max_age {
                self.dark = ask();
                self.asked = Instant::now();
            }
            Some(self.dark)
        }
    }

    /// Dark when there's no answer, as tai was before it asked.
    #[cfg(target_os = "macos")]
    #[allow(unsafe_code)]
    fn ask() -> bool {
        use objc2::MainThreadMarker;
        use objc2_app_kit::{NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSApplication};
        use objc2_foundation::NSArray;
        let Some(mtm) = MainThreadMarker::new() else {
            return true;
        };
        // SAFETY: AppKit's constant strings, valid for the whole run.
        let (aqua, dark) = unsafe { (NSAppearanceNameAqua, NSAppearanceNameDarkAqua) };
        NSApplication::sharedApplication(mtm)
            .effectiveAppearance()
            .bestMatchFromAppearancesWithNames(&NSArray::from_slice(&[aqua, dark]))
            .is_none_or(|name| *name == *dark)
    }

    /// Light when the value is missing, which is Windows' own default.
    #[cfg(windows)]
    #[allow(unsafe_code)]
    fn ask() -> bool {
        use windows_sys::{
            Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW},
            w,
        };
        let mut light: u32 = 1;
        let mut size = size_of::<u32>() as u32;
        // SAFETY: both names are NUL-terminated, and `light` has room for
        // the DWORD that `size` and the type flag limit the answer to.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
                w!("AppsUseLightTheme"),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                (&raw mut light).cast(),
                &raw mut size,
            )
        };
        status == 0 && light == 0
    }
}

/// Linux: the Settings portal, which also signals each change.
#[cfg(all(unix, not(target_os = "macos")))]
mod portal {
    use std::{
        sync::{Arc, Mutex, PoisonError, mpsc},
        time::Duration,
    };

    use futures_util::StreamExt;
    use zbus::{Connection, OwnedVariant, Proxy, Variant};

    const NAMESPACE: &str = "org.freedesktop.appearance";
    const KEY: &str = "color-scheme";
    /// How long the start waits for the first answer, so a light desktop
    /// doesn't begin with a dark frame. A later answer still counts.
    const FIRST_ANSWER: Duration = Duration::from_millis(300);

    pub struct Desktop {
        /// None until the portal answers or fails.
        dark: Arc<Mutex<Option<bool>>>,
    }

    impl Desktop {
        /// `on_change` runs on the portal's thread after each change.
        pub fn new(on_change: impl Fn() + Send + 'static) -> Self {
            let dark = Arc::new(Mutex::new(None));
            let (answered, first) = mpsc::channel();
            let shared = Arc::clone(&dark);
            let spawned = std::thread::Builder::new()
                .name("appearance".into())
                .spawn(move || {
                    let mut report = |is_dark| {
                        let before = shared
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .replace(is_dark);
                        let _ = answered.send(());
                        if before != Some(is_dark) {
                            on_change();
                        }
                    };
                    if let Err(e) = zbus::block_on(watch(&mut report)) {
                        tracing::info!("no light or dark setting from the desktop's portal: {e}");
                        report(true);
                    }
                });
            match spawned {
                // An error is a timeout: the answer is still to come.
                Ok(_) => drop(first.recv_timeout(FIRST_ANSWER)),
                Err(e) => tracing::warn!("the appearance thread didn't start: {e}"),
            }
            Self { dark }
        }

        /// None while the portal hasn't answered: not dark yet, so whoever
        /// asks keeps the look there is. The portal tells of each change,
        /// so no answer is ever old.
        pub fn is_dark(&mut self, _max_age: Duration) -> Option<bool> {
            *self.dark.lock().unwrap_or_else(PoisonError::into_inner)
        }
    }

    /// Report the setting, dark if the portal gives none, then each change
    /// of it, until the bus goes.
    async fn watch(mut report: impl FnMut(bool)) -> zbus::Result<()> {
        let bus = Connection::session().await?;
        let settings = Proxy::new(
            &bus,
            "org.freedesktop.portal.Desktop",
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.portal.Settings",
        )
        .await?;
        // Subscribed before asking, so no change falls between the two.
        let mut changes = settings.receive_signal("SettingChanged").await?;
        // ReadOne came with version 2 of the interface; version 1 has only
        // Read, whose answer is wrapped twice.
        let mut answer: zbus::Result<OwnedVariant> =
            settings.call("ReadOne", &(NAMESPACE, KEY)).await;
        if answer.is_err() {
            answer = settings.call("Read", &(NAMESPACE, KEY)).await;
        }
        match answer {
            Ok(value) => report(is_dark(&value).unwrap_or(true)),
            // A portal without the setting now may still gain it.
            Err(e) => {
                tracing::info!("the desktop's portal gave no light or dark setting: {e}");
                report(true);
            }
        }
        while let Some(change) = changes.next().await {
            let body = change.body();
            let Ok((namespace, key, value)) = body.deserialize::<(String, String, Variant)>()
            else {
                continue;
            };
            if namespace == NAMESPACE
                && key == KEY
                && let Some(dark) = is_dark(&value)
            {
                report(dark);
            }
        }
        Ok(())
    }

    /// 1 is dark; 2 is light, and so is 0, "no preference", as Ghostty
    /// reads libadwaita's (`src/apprt/gtk/class/application.zig` at
    /// 108cacb1).
    fn is_dark(value: &Variant) -> Option<bool> {
        match value {
            Variant::Variant(inner) => is_dark(inner),
            Variant::U32(scheme) => Some(*scheme == 1),
            _ => None,
        }
    }

    #[cfg(test)]
    mod tests {
        use zbus::Variant;

        use super::is_dark;

        #[test]
        fn the_portals_answer_is_read_through_its_wrapping() {
            for (scheme, dark) in [(0u32, false), (1, true), (2, false)] {
                assert_eq!(is_dark(&Variant::U32(scheme)), Some(dark));
                let twice =
                    Variant::Variant(Box::new(Variant::Variant(Box::new(Variant::U32(scheme)))));
                assert_eq!(is_dark(&twice), Some(dark));
            }
            assert_eq!(is_dark(&Variant::from("dark")), None);
        }
    }
}
