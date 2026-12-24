use gpui::{App, Global, Hsla, WindowAppearance};
use rustle_core::color::Rgba;
use rustle_core::i18n::{Language, LanguagePreference, Text, text};
use rustle_core::platform::Platform;
use rustle_core::ports::{SystemPreferences, UiSoundPlayer};
use rustle_core::sound::ClickFeedback;
use rustle_core::theme::{Appearance, Theme, ThemeBase, ThemeMode};

pub trait ToHsla {
    /// Converts a core color into a GPUI color.
    ///
    /// # Returns
    /// The equivalent `Hsla`.
    fn hsla(self) -> Hsla;
}

impl ToHsla for Rgba {
    fn hsla(self) -> Hsla {
        gpui::Rgba {
            r: self.r,
            g: self.g,
            b: self.b,
            a: self.a,
        }
        .into()
    }
}

pub struct UiConfig {
    pub platform: Platform,
    pub theme_mode: ThemeMode,
    pub dark_theme: ThemeBase,
    pub light_theme: ThemeBase,
    pub language_preference: LanguagePreference,
    pub click_muted: bool,
    pub preferences: Box<dyn SystemPreferences>,
    pub player: Option<Box<dyn UiSoundPlayer>>,
}

pub struct UiState {
    platform: Platform,
    theme: Theme,
    dark: ThemeBase,
    light: ThemeBase,
    preview: Option<ThemeBase>,
    theme_mode: ThemeMode,
    system_appearance: Appearance,
    language: Language,
    language_preference: LanguagePreference,
    system_languages: Vec<String>,
}

impl Global for UiState {}

pub struct SoundState {
    feedback: ClickFeedback,
    preferences: Box<dyn SystemPreferences>,
    player: Option<Box<dyn UiSoundPlayer>>,
}

impl Global for SoundState {}

impl UiState {
    /// Builds the UI state from the configuration and the current system appearance.
    ///
    /// # Arguments
    /// * `config` - Initial modes.
    /// * `system_languages` - The system's ordered language tags.
    /// * `system_appearance` - The appearance macOS reports now.
    ///
    /// # Returns
    /// The resolved state.
    fn new(
        config: &UiConfig,
        system_languages: Vec<String>,
        system_appearance: Appearance,
    ) -> Self {
        let mut state = Self {
            platform: config.platform,
            theme: Theme::builtin(Appearance::Dark),
            dark: config.dark_theme.clone(),
            light: config.light_theme.clone(),
            preview: None,
            theme_mode: config.theme_mode,
            system_appearance,
            language: config.language_preference.resolve(&system_languages),
            language_preference: config.language_preference,
            system_languages,
        };
        state.refresh_theme();
        state
    }

    /// Picks the theme to paint with: the one being previewed, else the one of the resolved appearance.
    ///
    /// # Returns
    /// The theme's base colors.
    fn shown_base(&self) -> &ThemeBase {
        if let Some(preview) = &self.preview {
            return preview;
        }
        match self.theme_mode.resolve(self.system_appearance) {
            Appearance::Dark => &self.dark,
            Appearance::Light => &self.light,
        }
    }

    /// Rebuilds the theme after a mode, appearance, theme or preview change.
    fn refresh_theme(&mut self) {
        self.theme = Theme::derive(self.shown_base());
    }
}

/// Installs the UI and sound globals.
///
/// # Arguments
/// * `cx` - Application context.
/// * `config` - Preferences, adapters and initial modes.
/// * `system_appearance` - The appearance macOS reports now.
pub fn install(cx: &mut App, config: UiConfig, system_appearance: Appearance) {
    let languages = config.preferences.preferred_languages();
    cx.set_global(UiState::new(&config, languages, system_appearance));
    cx.set_global(SoundState {
        feedback: ClickFeedback::new(config.click_muted),
        preferences: config.preferences,
        player: config.player,
    });
}

pub trait UiExt {
    /// Returns the system whose keys, buttons and words the interface follows.
    ///
    /// # Returns
    /// macOS or Windows.
    fn platform(&self) -> Platform;

    /// Returns the active theme.
    ///
    /// # Returns
    /// The theme every component paints with.
    fn theme(&self) -> &Theme;

    /// Translates a text key into the active language.
    ///
    /// # Arguments
    /// * `key` - The text key.
    ///
    /// # Returns
    /// The translated string.
    fn tr(&self, key: Text) -> &'static str;

    /// Returns the active display language.
    ///
    /// # Returns
    /// English or Spanish.
    fn language(&self) -> Language;

    /// Returns the user's language preference.
    ///
    /// # Returns
    /// System or a fixed language.
    fn language_preference(&self) -> LanguagePreference;

    /// Returns the user's theme mode.
    ///
    /// # Returns
    /// System, dark or light.
    fn theme_mode(&self) -> ThemeMode;

    /// Tells whether the user muted the click sound.
    ///
    /// # Returns
    /// True when muted.
    fn click_muted(&self) -> bool;
}

impl UiExt for App {
    fn platform(&self) -> Platform {
        self.global::<UiState>().platform
    }

    fn theme(&self) -> &Theme {
        &self.global::<UiState>().theme
    }

    fn tr(&self, key: Text) -> &'static str {
        text(self.global::<UiState>().language, key)
    }

    fn language(&self) -> Language {
        self.global::<UiState>().language
    }

    fn language_preference(&self) -> LanguagePreference {
        self.global::<UiState>().language_preference
    }

    fn theme_mode(&self) -> ThemeMode {
        self.global::<UiState>().theme_mode
    }

    fn click_muted(&self) -> bool {
        self.global::<SoundState>().feedback.is_muted()
    }
}

/// Plays the UI click when the user and macOS allow it.
///
/// # Arguments
/// * `cx` - Application context holding the UI state.
pub fn play_click(cx: &mut App) {
    let state = cx.global_mut::<SoundState>();
    let system_sounds = state.preferences.ui_sounds_enabled();
    if state.feedback.should_click(system_sounds)
        && let Some(player) = &state.player
    {
        player.play_click();
    }
}

/// Sets the themes used for dark and light and redraws every window.
///
/// # Arguments
/// * `cx` - Application context.
/// * `dark` - The theme for the dark appearance.
/// * `light` - The theme for the light appearance.
pub fn set_themes(cx: &mut App, dark: ThemeBase, light: ThemeBase) {
    let state = cx.global_mut::<UiState>();
    state.dark = dark;
    state.light = light;
    state.refresh_theme();
    cx.refresh_windows();
}

/// Shows a theme on the whole app while it is edited, or goes back to the chosen ones.
///
/// # Arguments
/// * `cx` - Application context.
/// * `preview` - The theme to show, or `None` to stop previewing.
pub fn set_theme_preview(cx: &mut App, preview: Option<ThemeBase>) {
    let state = cx.global_mut::<UiState>();
    if state.preview == preview {
        return;
    }
    state.preview = preview;
    state.refresh_theme();
    cx.refresh_windows();
}

/// Changes the theme mode and redraws every window.
///
/// # Arguments
/// * `cx` - Application context.
/// * `mode` - System, dark or light.
pub fn set_theme_mode(cx: &mut App, mode: ThemeMode) {
    let state = cx.global_mut::<UiState>();
    state.theme_mode = mode;
    state.refresh_theme();
    cx.refresh_windows();
}

/// Records the appearance macOS reports and redraws when the theme changes.
///
/// # Arguments
/// * `cx` - Application context.
/// * `appearance` - The new system appearance.
pub fn set_system_appearance(cx: &mut App, appearance: Appearance) {
    let state = cx.global_mut::<UiState>();
    if state.system_appearance != appearance {
        state.system_appearance = appearance;
        state.refresh_theme();
        cx.refresh_windows();
    }
}

/// Changes the language preference and redraws every window.
///
/// # Arguments
/// * `cx` - Application context.
/// * `preference` - System or a fixed language.
pub fn set_language_preference(cx: &mut App, preference: LanguagePreference) {
    let state = cx.global_mut::<UiState>();
    state.language_preference = preference;
    state.language = preference.resolve(&state.system_languages);
    cx.refresh_windows();
}

/// Mutes or unmutes the click sound.
///
/// # Arguments
/// * `cx` - Application context.
/// * `muted` - The new state.
pub fn set_click_muted(cx: &mut App, muted: bool) {
    cx.global_mut::<SoundState>().feedback.set_muted(muted);
}

/// Maps a GPUI window appearance to a Rustle appearance.
///
/// # Arguments
/// * `appearance` - The appearance reported by the window.
///
/// # Returns
/// Dark or light.
pub fn appearance_of(appearance: WindowAppearance) -> Appearance {
    match appearance {
        WindowAppearance::Dark | WindowAppearance::VibrantDark => Appearance::Dark,
        WindowAppearance::Light | WindowAppearance::VibrantLight => Appearance::Light,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustle_core::color::Rgba;
    use rustle_core::theme::{dark_base, light_base};

    fn state(mode: ThemeMode, system: Appearance) -> UiState {
        let mut nord = dark_base();
        nord.name = "Nord".into();
        nord.background = Rgba::from_hex(0x2E3440);
        let mut paper = light_base();
        paper.name = "Paper".into();
        let mut state = UiState {
            platform: Platform::MacOs,
            theme: Theme::builtin(Appearance::Dark),
            dark: nord,
            light: paper,
            preview: None,
            theme_mode: mode,
            system_appearance: system,
            language: Language::En,
            language_preference: LanguagePreference::System,
            system_languages: Vec::new(),
        };
        state.refresh_theme();
        state
    }

    #[test]
    fn the_theme_of_the_resolved_appearance_is_painted() {
        assert_eq!(
            state(ThemeMode::System, Appearance::Dark).theme.name,
            "Nord"
        );
        assert_eq!(
            state(ThemeMode::System, Appearance::Light).theme.name,
            "Paper"
        );
        assert_eq!(
            state(ThemeMode::Light, Appearance::Dark).theme.name,
            "Paper"
        );
        assert_eq!(
            state(ThemeMode::Dark, Appearance::Light).theme.background,
            Rgba::from_hex(0x2E3440)
        );
    }

    #[test]
    fn a_preview_wins_until_it_is_cleared() {
        let mut ui = state(ThemeMode::Dark, Appearance::Dark);
        let mut draft = light_base();
        draft.name = "Draft".into();
        ui.preview = Some(draft);
        ui.refresh_theme();
        assert_eq!(ui.theme.name, "Draft");
        assert_eq!(ui.theme.appearance, Appearance::Light);
        ui.preview = None;
        ui.refresh_theme();
        assert_eq!(ui.theme.name, "Nord");
    }
}
