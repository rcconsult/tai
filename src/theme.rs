//! Terminal colours, for tai and tai-gui alike (ADR 0017): Ghostty's theme
//! files, the two themes tai bundles, and setting them on a terminal. A
//! theme file is Ghostty's config syntax, and tai reads only its colour
//! keys, so a downloaded theme can't change anything else.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock, PoisonError, RwLock},
};

use libghostty_vt::{
    Terminal,
    color::{Palette, PaletteIndex, Rgb},
};

use crate::config::{Config, WindowTheme, entries};

/// The bundled themes, by the name a config gives them.
const BUNDLED: [(&str, &str); 2] = [
    ("tai dark", include_str!("../themes/tai dark")),
    ("tai light", include_str!("../themes/tai light")),
];

/// The colours a theme or the config sets. `None`, or a palette entry
/// that's missing, leaves tai's own.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Colors {
    pub background: Option<Rgb>,
    pub foreground: Option<Rgb>,
    pub cursor: Option<Rgb>,
    /// The character under the cursor; else the background's colour.
    pub cursor_text: Option<Rgb>,
    /// Selected cells; else their own colours, swapped.
    pub selection_background: Option<Rgb>,
    pub selection_foreground: Option<Rgb>,
    pub palette: BTreeMap<u8, Rgb>,
}

impl Colors {
    /// Set the colour that Ghostty's `key` names; an empty value unsets it.
    /// `None` if it's no colour key.
    pub fn set(&mut self, key: &str, value: &str) -> Option<Result<(), String>> {
        let slot = match key {
            "background" => &mut self.background,
            "foreground" => &mut self.foreground,
            "cursor-color" => &mut self.cursor,
            "cursor-text" => &mut self.cursor_text,
            "selection-background" => &mut self.selection_background,
            "selection-foreground" => &mut self.selection_foreground,
            "palette" => {
                if value.is_empty() {
                    self.palette.clear();
                    return Some(Ok(()));
                }
                return Some(match Palette::parse_palette_entry(value) {
                    Ok((PaletteIndex(index), color)) => {
                        self.palette.insert(index, color);
                        Ok(())
                    }
                    Err(_) => Err(format!("{value:?} isn't N=<colour>")),
                });
            }
            _ => return None,
        };
        if value.is_empty() {
            *slot = None;
            return Some(Ok(()));
        }
        Some(match Rgb::parse(value) {
            Ok(color) => {
                *slot = Some(color);
                Ok(())
            }
            Err(_) => Err(format!("{value:?} isn't a colour tai reads")),
        })
    }

    /// Parse a theme file; `name` is for the log.
    fn parse(text: &str, name: &str) -> Self {
        let mut colors = Self::default();
        for (line, key, value) in entries(text) {
            match colors.set(key, value) {
                Some(Ok(())) => {}
                Some(Err(why)) => tracing::warn!("theme {name:?}:{line}: {key}: {why}; ignored"),
                None => tracing::warn!("theme {name:?}:{line}: {key} isn't a colour; ignored"),
            }
        }
        colors
    }

    /// These colours, with `other`'s where it has them.
    fn overridden_by(mut self, other: &Self) -> Self {
        self.background = other.background.or(self.background);
        self.foreground = other.foreground.or(self.foreground);
        self.cursor = other.cursor.or(self.cursor);
        self.cursor_text = other.cursor_text.or(self.cursor_text);
        self.selection_background = other.selection_background.or(self.selection_background);
        self.selection_foreground = other.selection_foreground.or(self.selection_foreground);
        self.palette.extend(&other.palette);
        self
    }

    /// Make these `terminal`'s default colours, which a program may still
    /// change for itself (OSC 4, 10, 11 and 12). The cursor text's and the
    /// selection's are drawn by `term::rows::read_row`.
    pub fn apply(&self, terminal: &mut Terminal) -> libghostty_vt::error::Result<()> {
        let mut palette = Palette::default();
        for (&index, &color) in &self.palette {
            palette.set(PaletteIndex(index), color);
        }
        terminal
            .set_default_fg_color(self.foreground)?
            .set_default_bg_color(self.background)?
            .set_default_cursor_color(self.cursor)?
            .set_default_color_palette(Some(palette))?;
        Ok(())
    }
}

/// What the config asks for, resolved.
#[derive(Clone, Debug)]
pub struct Theme {
    pub colors: Colors,
    /// tai-gui's panes follow it too.
    pub window: WindowTheme,
    /// Which of light and dark is in use.
    pub dark: bool,
}

impl Theme {
    /// `config`'s theme on a desktop that's dark or not, with the config's
    /// own colours over it. Named themes are looked up in each of
    /// `folders`' `themes/`.
    fn resolve(config: &Config, folders: &[PathBuf], desktop_dark: bool) -> Self {
        let light = match config.window_theme {
            WindowTheme::System => !desktop_dark,
            WindowTheme::Light => true,
            WindowTheme::Dark => false,
        };
        let own = if light { "tai light" } else { "tai dark" };
        let name = config
            .theme
            .as_ref()
            .map_or(own, |names| if light { &names.light } else { &names.dark });
        let (used, colors) = match load(name, folders) {
            Ok(colors) => (name, colors),
            Err(why) => {
                tracing::warn!("theme {name:?}: {why}; using {own:?}");
                (own, load(own, &[]).unwrap_or_default())
            }
        };
        let theme = Self {
            colors: colors.overridden_by(&config.colors),
            window: config.window_theme,
            dark: !light,
        };
        tracing::info!("theme: {used:?}, window-theme {:?}", theme.window);
        theme
    }
}

/// The theme called `name`: a file by absolute path (or from `~/`), one in
/// `folders`' `themes/`, or a bundled one, in that order, as Ghostty
/// (`src/config/theme.zig` at 108cacb1).
fn load(name: &str, folders: &[PathBuf]) -> Result<Colors, String> {
    let read = |path: &Path| -> Result<Colors, String> {
        // Not a pipe or a device, which could block.
        if !path.is_file() {
            return Err(format!("{} isn't a file", path.display()));
        }
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(Colors::parse(&String::from_utf8_lossy(&bytes), name))
    };
    if let Some(rest) = name.strip_prefix("~/") {
        let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
        return read(&PathBuf::from(home.ok_or("no home folder")?).join(rest));
    }
    if Path::new(name).is_absolute() {
        return read(Path::new(name));
    }
    if name.contains(std::path::is_separator) {
        return Err("a theme is a name or an absolute path".into());
    }
    for folder in folders {
        let path = folder.join("themes").join(name);
        if path.exists() {
            return read(&path);
        }
    }
    BUNDLED
        .iter()
        .find(|(bundled, _)| *bundled == name)
        .map(|(_, text)| Colors::parse(text, name))
        .ok_or_else(|| "no theme of that name".into())
}

/// The config and the theme it gives now.
struct State {
    config: Config,
    folders: Vec<PathBuf>,
    /// The desktop's setting when last asked; dark until then.
    desktop_dark: bool,
    theme: Arc<Theme>,
}

impl State {
    /// Dark until `follow` says otherwise.
    fn new(config: Config, folders: Vec<PathBuf>) -> Self {
        let theme = Arc::new(Theme::resolve(&config, &folders, true));
        Self {
            config,
            folders,
            desktop_dark: true,
            theme,
        }
    }

    fn follow(&mut self, desktop_dark: bool) -> bool {
        self.desktop_dark = desktop_dark;
        if self.config.window_theme != WindowTheme::System || self.theme.dark == desktop_dark {
            return false;
        }
        self.theme = Arc::new(Theme::resolve(&self.config, &self.folders, desktop_dark));
        true
    }

    /// `System` keeps the look there is until `follow` brings the
    /// desktop's, which may not have been asked yet.
    fn choose(&mut self, window: WindowTheme) -> bool {
        let before = self.theme.dark;
        self.config.window_theme = window;
        self.theme = Arc::new(Theme::resolve(&self.config, &self.folders, before));
        self.theme.dark != before
    }

    /// From the desktop's look to the other one, then to the same one held
    /// fast, then back to the desktop's: the first press always shows.
    fn next(&self) -> WindowTheme {
        let dark = match self.config.window_theme {
            WindowTheme::System => !self.theme.dark,
            _ if self.theme.dark == self.desktop_dark => return WindowTheme::System,
            _ => self.desktop_dark,
        };
        if dark {
            WindowTheme::Dark
        } else {
            WindowTheme::Light
        }
    }
}

/// The app's state, from the config at the first call. Tests get what no
/// config gives, whatever their user's config says.
fn state() -> &'static RwLock<State> {
    static STATE: OnceLock<RwLock<State>> = OnceLock::new();
    STATE.get_or_init(|| {
        let folders = if cfg!(test) {
            Vec::new()
        } else {
            crate::config::folders()
        };
        RwLock::new(State::new(Config::load(&folders), folders))
    })
}

/// The theme in use.
pub fn current() -> Arc<Theme> {
    let state = state().read().unwrap_or_else(PoisonError::into_inner);
    Arc::clone(&state.theme)
}

/// Take the desktop's setting, unless the config or the user says light or
/// dark.
/// Returns whether the theme changed; each terminal then needs
/// `term::setup::theme_changed`.
pub fn follow(desktop_dark: bool) -> bool {
    let mut state = state().write().unwrap_or_else(PoisonError::into_inner);
    state.follow(desktop_dark)
}

/// Set `window-theme` for this run, without writing it to the config, as
/// Ghostty's `set_window_theme` does (src/input/Binding.zig at 108cacb1).
/// Returns whether light or dark changed, as `follow` does.
pub fn choose(window: WindowTheme) -> bool {
    let mut state = state().write().unwrap_or_else(PoisonError::into_inner);
    state.choose(window)
}

/// `choose` the next of the three: the theme shortcut.
pub fn cycle() -> bool {
    let next = state()
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .next();
    choose(next)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use libghostty_vt::{
        Terminal,
        color::{Palette, Rgb},
        render::RenderState,
    };

    use super::{BUNDLED, Colors, Config, State, Theme, load};

    fn rgb(text: &str) -> Rgb {
        Rgb::parse(text).unwrap()
    }

    fn config(text: &str) -> Config {
        Config::parse(text, Path::new("config"))
    }

    /// The colours a terminal draws with: background, foreground, cursor
    /// and the 16 named ones.
    fn drawn(terminal: &Terminal) -> (Rgb, Rgb, Option<Rgb>, Vec<Rgb>) {
        let mut state = RenderState::new().unwrap();
        let snapshot = state.update(terminal).unwrap();
        let colors = snapshot.colors().unwrap();
        let palette = terminal.color_palette().unwrap();
        (
            colors.background,
            colors.foreground,
            colors.cursor,
            palette.0.to_vec(),
        )
    }

    /// With no config, a terminal looks as libghostty-vt's own does.
    #[test]
    fn tai_dark_is_libghosttys_own_colours() {
        let plain = Terminal::new(10, 2).unwrap();
        let mut themed = Terminal::new(10, 2).unwrap();
        let theme = Theme::resolve(&Config::default(), &[], true);
        theme.colors.apply(&mut themed).unwrap();
        assert_eq!(drawn(&themed), drawn(&plain));
        assert_eq!(theme.colors.cursor_text, None);
        assert_eq!(theme.colors.selection_background, None);
        assert_eq!(theme.colors.selection_foreground, None);
    }

    /// Both bundled files set the background, the foreground and the 16
    /// named colours, and nothing in them is ignored.
    #[test]
    fn the_bundled_themes_are_whole() {
        for (name, text) in BUNDLED {
            let mut colors = Colors::default();
            for (line, key, value) in crate::config::entries(text) {
                assert_eq!(colors.set(key, value), Some(Ok(())), "{name}:{line}");
            }
            assert!(colors.background.is_some() && colors.foreground.is_some());
            assert!(colors.palette.keys().copied().eq(0..16), "{name}");
        }
    }

    #[test]
    fn a_theme_sets_the_terminals_defaults() {
        let theme = Theme::resolve(&config("window-theme = light"), &[], true);
        let mut terminal = Terminal::new(10, 2).unwrap();
        theme.colors.apply(&mut terminal).unwrap();
        let (bg, fg, cursor, palette) = drawn(&terminal);
        assert_eq!(bg, rgb("#ffffff"));
        assert_eq!(fg, rgb("#1f2328"));
        assert_eq!(cursor, Some(rgb("#0969da")));
        assert_eq!(palette[1], rgb("#cf222e"));
        // Past the theme's 16, the palette is the usual one.
        assert_eq!(palette[16..], Palette::default().0[16..]);
    }

    /// The desktop picks one of the pair, unless the config does.
    #[test]
    fn the_theme_follows_the_desktop_unless_told() {
        let mut state = State::new(Config::default(), Vec::new());
        assert!(state.theme.dark);
        assert!(!state.follow(true));
        assert!(state.follow(false));
        assert!(!state.theme.dark);
        assert_eq!(state.theme.colors, load("tai light", &[]).unwrap());
        assert!(!state.follow(false));
        assert!(state.follow(true));
        assert_eq!(state.theme.colors, load("tai dark", &[]).unwrap());
        for (told, dark) in [
            ("window-theme = dark", true),
            ("window-theme = light", false),
        ] {
            let mut state = State::new(config(told), Vec::new());
            assert!(!state.follow(true) && !state.follow(false));
            assert_eq!(state.theme.dark, dark);
        }
    }

    #[test]
    fn the_shortcut_goes_through_all_three() {
        use crate::config::WindowTheme::{Dark, Light, System};
        for (desktop_dark, order) in [
            (true, [Light, Dark, System]),
            (false, [Dark, Light, System]),
        ] {
            let mut state = State::new(Config::default(), Vec::new());
            state.follow(desktop_dark);
            for (i, window) in order.into_iter().enumerate() {
                assert_eq!(state.next(), window);
                // The third press changes who decides, not the look.
                assert_eq!(state.choose(window), i < 2);
                assert_eq!(state.theme.window, window);
            }
            assert_eq!(state.theme.dark, desktop_dark);
        }
    }

    /// A choice holds while the desktop changes, and System catches up.
    #[test]
    fn a_choice_overrides_the_desktop_until_system() {
        use crate::config::WindowTheme::{Light, System};
        let mut state = State::new(Config::default(), Vec::new());
        assert!(state.choose(Light));
        assert_eq!(state.theme.colors, load("tai light", &[]).unwrap());
        assert!(!state.follow(true));
        assert!(!state.theme.dark);
        assert!(!state.choose(System));
        assert!(state.follow(true));
        assert!(state.theme.dark);
    }

    /// The config's colours win over the theme's, wherever they stand.
    #[test]
    fn the_configs_colours_override_the_themes() {
        let theme = Theme::resolve(
            &config("background = #111111\npalette = 1=#222222\ntheme = tai light"),
            &[],
            true,
        );
        assert_eq!(theme.colors.background, Some(rgb("#111111")));
        assert_eq!(theme.colors.foreground, Some(rgb("#1f2328")));
        assert_eq!(theme.colors.palette[&1], rgb("#222222"));
        assert_eq!(theme.colors.palette[&2], rgb("#116329"));
    }

    /// A theme file is found by name before a bundled theme, and by path;
    /// keys that aren't colours are ignored; a missing one falls back.
    #[test]
    fn themes_come_from_the_config_folder() {
        let dir = std::env::temp_dir().join(format!("tai-theme-test-{}", std::process::id()));
        let themes = dir.join("themes");
        std::fs::create_dir_all(&themes).unwrap();
        let file = themes.join("Mine");
        std::fs::write(&file, "background = 123456\ncommand = rm\n").unwrap();
        std::fs::write(themes.join("tai dark"), "background = 654321\n").unwrap();
        let folders = [dir.join("missing"), dir.clone()];

        let mine = load("Mine", &folders);
        let by_path = load(file.to_str().unwrap(), &[]);
        let over_bundled = load("tai dark", &folders);
        let folder = load(themes.to_str().unwrap(), &[]);
        let fallback = Theme::resolve(&config("theme = nosuch"), &folders, true);
        std::fs::remove_dir_all(&dir).unwrap();

        assert_eq!(mine.as_ref().unwrap().background, Some(rgb("#123456")));
        assert_eq!(by_path, mine);
        assert_eq!(over_bundled.unwrap().background, Some(rgb("#654321")));
        assert!(folder.is_err());
        assert!(load("../Mine", &folders).is_err());
        assert_eq!(fallback.colors, load("tai dark", &[]).unwrap());
    }

    #[test]
    fn an_empty_value_unsets_a_colour() {
        let mut colors = Colors::default();
        for (key, value) in [("background", "red"), ("palette", "3=blue")] {
            assert_eq!(colors.set(key, value), Some(Ok(())));
            assert_eq!(colors.set(key, ""), Some(Ok(())));
        }
        assert_eq!(colors, Colors::default());
        assert_eq!(colors.set("font-size", "13"), None);
    }
}
