use crate::color::Rgba;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Appearance {
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ThemeMode {
    #[default]
    System,
    Dark,
    Light,
}

impl ThemeMode {
    /// Resolves the mode against the appearance reported by the system.
    ///
    /// # Arguments
    /// * `system` - The current system appearance.
    ///
    /// # Returns
    /// The appearance to render with.
    pub fn resolve(self, system: Appearance) -> Appearance {
        match self {
            ThemeMode::System => system,
            ThemeMode::Dark => Appearance::Dark,
            ThemeMode::Light => Appearance::Light,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StatusColors {
    pub success: Rgba,
    pub warn: Rgba,
    pub error: Rgba,
    pub info: Rgba,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ThemeBase {
    pub name: String,
    pub appearance: Appearance,
    pub background: Rgba,
    pub foreground: Rgba,
    pub accent: Rgba,
    pub ansi: [Rgba; 16],
    pub status: StatusColors,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OverlayColors {
    pub hover: Rgba,
    pub press: Rgba,
    pub selected: Rgba,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BorderColors {
    pub subtle: Rgba,
    pub normal: Rgba,
    pub strong: Rgba,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextColors {
    pub primary: Rgba,
    pub secondary: Rgba,
    pub tertiary: Rgba,
    pub disabled: Rgba,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BlockColors {
    pub failed_fill: Rgba,
    pub failed_rail: Rgba,
    pub selected_border: Rgba,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    pub name: String,
    pub appearance: Appearance,
    pub background: Rgba,
    pub foreground: Rgba,
    pub accent: Rgba,
    pub accent_fill: Rgba,
    pub on_accent: Rgba,
    pub surface: [Rgba; 4],
    pub overlay: OverlayColors,
    pub border: BorderColors,
    pub text: TextColors,
    pub block: BlockColors,
    pub link: Rgba,
    pub lint_error: Rgba,
    pub status: StatusColors,
    pub selection: Rgba,
    pub scrim: Rgba,
    pub focus_ring: Rgba,
    pub ansi: [Rgba; 16],
}

const SURFACE_MIX: [f32; 4] = [0.04, 0.08, 0.12, 0.18];
const MIN_LIGHT_CONTRAST: f32 = 4.5;
const LIGHT_BLACK_CONTRAST: f32 = 15.0;

const DARK_ANSI: [u32; 16] = [
    0x5C6370, 0xF0727A, 0x8BD5A0, 0xE9C77B, 0x7AB2F5, 0xC792EA, 0x6CD3D0, 0xD8DCE2, 0x8A919C,
    0xFF9AA0, 0xB2E8C1, 0xF5DDA5, 0xA6CBFA, 0xDDB6F3, 0x9BE6E3, 0xFFFFFF,
];

const DARK_STATUS: StatusColors = StatusColors {
    success: Rgba::from_hex(0x3FB37F),
    warn: Rgba::from_hex(0xD9A23A),
    error: Rgba::from_hex(0xE0574A),
    info: Rgba::from_hex(0x5AA7F0),
};

impl Theme {
    /// Derives every themed role from the base colors.
    ///
    /// # Arguments
    /// * `base` - Background, foreground, accent, ANSI palette and status colors.
    ///
    /// # Returns
    /// The complete theme.
    pub fn derive(base: &ThemeBase) -> Self {
        let fg = base.foreground;
        let bg = base.background;
        let red = base.ansi[1];
        let accent_fill = base
            .accent
            .with_min_contrast(Rgba::WHITE, MIN_LIGHT_CONTRAST);
        Self {
            name: base.name.clone(),
            appearance: base.appearance,
            background: bg,
            foreground: fg,
            accent: base.accent,
            accent_fill,
            on_accent: readable_on(accent_fill),
            surface: SURFACE_MIX.map(|amount| bg.mix(fg, amount)),
            overlay: OverlayColors {
                hover: fg.with_alpha(0.06),
                press: fg.with_alpha(0.12),
                selected: base.accent.with_alpha(0.22),
            },
            border: BorderColors {
                subtle: fg.with_alpha(0.08),
                normal: fg.with_alpha(0.14),
                strong: fg.with_alpha(0.24),
            },
            text: TextColors {
                primary: fg.with_alpha(0.92),
                secondary: fg.with_alpha(0.64),
                tertiary: fg.with_alpha(0.44),
                disabled: fg.with_alpha(0.28),
            },
            block: BlockColors {
                failed_fill: red.with_alpha(0.09),
                failed_rail: red,
                selected_border: base.accent,
            },
            link: base.accent,
            lint_error: base.status.error,
            status: base.status,
            selection: base.accent.with_alpha(0.32),
            scrim: Rgba::BLACK.with_alpha(match base.appearance {
                Appearance::Dark => 0.55,
                Appearance::Light => 0.25,
            }),
            focus_ring: base.accent.with_alpha(0.6),
            ansi: base.ansi,
        }
    }

    /// Returns the built-in Rustle theme for an appearance.
    ///
    /// # Arguments
    /// * `appearance` - Dark or light.
    ///
    /// # Returns
    /// Rustle Dark or Rustle Light.
    pub fn builtin(appearance: Appearance) -> Self {
        match appearance {
            Appearance::Dark => Self::derive(&dark_base()),
            Appearance::Light => Self::derive(&light_base()),
        }
    }
}

/// Builds the base colors of Rustle Dark.
///
/// # Returns
/// The dark theme base.
pub fn dark_base() -> ThemeBase {
    ThemeBase {
        name: "Rustle Dark".into(),
        appearance: Appearance::Dark,
        background: Rgba::from_hex(0x0A0C0F),
        foreground: Rgba::from_hex(0xE8EAED),
        accent: Rgba::from_hex(0x1597C1),
        ansi: DARK_ANSI.map(Rgba::from_hex),
        status: DARK_STATUS,
    }
}

/// Builds the base colors of Rustle Light, deriving readable ANSI and status colors.
///
/// # Returns
/// The light theme base.
pub fn light_base() -> ThemeBase {
    let background = Rgba::from_hex(0xFBFBFA);
    let readable = |color: Rgba| color.with_min_contrast(background, MIN_LIGHT_CONTRAST);
    let mut ansi = DARK_ANSI.map(|hex| readable(Rgba::from_hex(hex)));
    ansi[0] = Rgba::from_hex(DARK_ANSI[0]).with_min_contrast(background, LIGHT_BLACK_CONTRAST);
    ThemeBase {
        name: "Rustle Light".into(),
        appearance: Appearance::Light,
        background,
        foreground: Rgba::from_hex(0x16181C),
        accent: Rgba::from_hex(0x0E7FA6),
        ansi,
        status: StatusColors {
            success: readable(DARK_STATUS.success),
            warn: readable(DARK_STATUS.warn),
            error: readable(DARK_STATUS.error),
            info: readable(DARK_STATUS.info),
        },
    }
}

pub const ANSI_NAMES: [&str; 16] = [
    "black",
    "red",
    "green",
    "yellow",
    "blue",
    "magenta",
    "cyan",
    "white",
    "bright_black",
    "bright_red",
    "bright_green",
    "bright_yellow",
    "bright_blue",
    "bright_magenta",
    "bright_cyan",
    "bright_white",
];
pub const MAX_NAME_CHARS: usize = 64;
pub const BRAND: Rgba = Rgba::from_hex(0xE0532A);
pub const MIN_TEXT_CONTRAST: f32 = MIN_LIGHT_CONTRAST;

#[derive(Debug, Clone, PartialEq)]
pub enum ThemeProblem {
    EmptyName,
    LongName,
    ReservedName,
    DuplicateName,
    LowContrast(f32),
}

impl ThemeProblem {
    /// Tells whether the problem stops the theme from being saved.
    ///
    /// # Returns
    /// False only for the contrast warning.
    pub fn blocks_saving(&self) -> bool {
        !matches!(self, ThemeProblem::LowContrast(_))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FallbackReason {
    Missing,
    WrongAppearance,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeFallback {
    pub name: String,
    pub appearance: Appearance,
    pub reason: FallbackReason,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ThemeSet {
    user: Vec<ThemeBase>,
}

impl ThemeBase {
    /// Checks the theme's name against the others and its text contrast.
    ///
    /// # Arguments
    /// * `others` - Names of the other user themes, without this one.
    ///
    /// # Returns
    /// Every problem found; see `ThemeProblem::blocks_saving`.
    pub fn problems(&self, others: &[&str]) -> Vec<ThemeProblem> {
        let mut problems = Vec::new();
        let name = self.name.trim();
        if name.is_empty() {
            problems.push(ThemeProblem::EmptyName);
        } else if name.chars().count() > MAX_NAME_CHARS || name.chars().any(char::is_control) {
            problems.push(ThemeProblem::LongName);
        } else if is_reserved(name) {
            problems.push(ThemeProblem::ReservedName);
        } else if others.iter().any(|other| same_name(other, name)) {
            problems.push(ThemeProblem::DuplicateName);
        }
        let ratio = self.foreground.contrast(self.background);
        if ratio < MIN_TEXT_CONTRAST {
            problems.push(ThemeProblem::LowContrast(ratio));
        }
        problems
    }
}

/// Gives the status colors a theme file may leave out.
///
/// # Arguments
/// * `appearance` - The theme's appearance.
///
/// # Returns
/// The built-in theme's status colors for that appearance.
pub fn default_status(appearance: Appearance) -> StatusColors {
    match appearance {
        Appearance::Dark => DARK_STATUS,
        Appearance::Light => light_base().status,
    }
}

impl ThemeSet {
    /// Creates a set over the user's themes; built-in names among them are dropped.
    ///
    /// # Arguments
    /// * `user` - The themes read from the themes folder.
    ///
    /// # Returns
    /// The set.
    pub fn new(user: Vec<ThemeBase>) -> Self {
        let mut kept: Vec<ThemeBase> = Vec::new();
        for theme in user {
            let clash = is_reserved(&theme.name)
                || kept.iter().any(|other| same_name(&other.name, &theme.name));
            if !clash {
                kept.push(theme);
            }
        }
        kept.sort_by_key(|theme| theme.name.to_lowercase());
        Self { user: kept }
    }

    /// Lists the user's themes.
    ///
    /// # Returns
    /// The themes, sorted by name.
    pub fn user(&self) -> &[ThemeBase] {
        &self.user
    }

    /// Lists the themes of one appearance, built-in first.
    ///
    /// # Arguments
    /// * `appearance` - Dark or light.
    ///
    /// # Returns
    /// The built-in theme followed by the user's themes of that appearance.
    pub fn of(&self, appearance: Appearance) -> Vec<ThemeBase> {
        let builtin = match appearance {
            Appearance::Dark => dark_base(),
            Appearance::Light => light_base(),
        };
        std::iter::once(builtin)
            .chain(
                self.user
                    .iter()
                    .filter(|theme| theme.appearance == appearance)
                    .cloned(),
            )
            .collect()
    }

    /// Finds a theme by name, built-in ones included, ignoring case.
    ///
    /// # Arguments
    /// * `name` - The theme name.
    ///
    /// # Returns
    /// The theme, or `None` when there is none by that name.
    pub fn find(&self, name: &str) -> Option<ThemeBase> {
        [dark_base(), light_base()]
            .into_iter()
            .chain(self.user.iter().cloned())
            .find(|theme| same_name(&theme.name, name))
    }

    /// Picks the theme named for an appearance, or the built-in one when it cannot be used.
    ///
    /// # Arguments
    /// * `appearance` - The appearance being resolved.
    /// * `name` - The theme named in the settings for it.
    ///
    /// # Returns
    /// The theme to use, and the reason when it is the fallback.
    pub fn resolve(
        &self,
        appearance: Appearance,
        name: &str,
    ) -> (ThemeBase, Option<ThemeFallback>) {
        let fallback = |reason| {
            let builtin = self.of(appearance).swap_remove(0);
            let fallback = ThemeFallback {
                name: name.to_string(),
                appearance,
                reason,
            };
            (builtin, Some(fallback))
        };
        match self.find(name) {
            Some(theme) if theme.appearance == appearance => (theme, None),
            Some(_) => fallback(FallbackReason::WrongAppearance),
            None => fallback(FallbackReason::Missing),
        }
    }
}

/// Turns a theme name into a file name stem.
///
/// # Arguments
/// * `name` - The theme name.
///
/// # Returns
/// Lower-case ASCII letters and digits joined by `-`, or `theme` when none are left.
pub fn slug(name: &str) -> String {
    let mut slug = String::new();
    for character in name.chars() {
        if character.is_ascii_alphanumeric() {
            slug.push(character.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_end_matches('-');
    if slug.is_empty() {
        "theme".into()
    } else {
        slug.into()
    }
}

/// Turns a theme name into a file name stem no other theme uses.
///
/// # Arguments
/// * `name` - The theme name.
/// * `taken` - The stems already in use.
///
/// # Returns
/// The slug, with `-2`, `-3`… added on a collision.
pub fn unique_slug(name: &str, taken: &[String]) -> String {
    let base = slug(name);
    let mut candidate = base.clone();
    let mut number = 2;
    while taken
        .iter()
        .any(|stem| stem.eq_ignore_ascii_case(&candidate))
    {
        candidate = format!("{base}-{number}");
        number += 1;
    }
    candidate
}

/// Finds a theme name close to a wanted one that no theme uses yet.
///
/// # Arguments
/// * `wanted` - The name to start from, such as "Nord copy".
/// * `taken` - The names in use, built-in ones included or not.
///
/// # Returns
/// The wanted name, or it with " 2", " 3"… added, within the name length limit.
pub fn free_name(wanted: &str, taken: &[&str]) -> String {
    let stem: String = wanted.trim().chars().take(MAX_NAME_CHARS - 4).collect();
    let stem = stem.trim_end().to_string();
    let used = |name: &str| is_reserved(name) || taken.iter().any(|other| same_name(other, name));
    let mut candidate = stem.clone();
    let mut number = 2;
    while candidate.is_empty() || used(&candidate) {
        candidate = format!("{stem} {number}");
        number += 1;
    }
    candidate
}

/// Tells whether a name belongs to a built-in theme.
///
/// # Arguments
/// * `name` - A theme name.
///
/// # Returns
/// True for the names of the built-in themes, whatever the case.
pub fn is_reserved(name: &str) -> bool {
    same_name(name, "Rustle Dark") || same_name(name, "Rustle Light")
}

/// Compares two theme names.
///
/// # Arguments
/// * `left` - A theme name.
/// * `right` - Another theme name.
///
/// # Returns
/// True when they are the same name, ignoring case and surrounding spaces.
pub fn same_name(left: &str, right: &str) -> bool {
    left.trim().to_lowercase() == right.trim().to_lowercase()
}

/// Picks white text when it is readable on a fill color, else the better of black and white.
///
/// # Arguments
/// * `fill` - The opaque fill color.
///
/// # Returns
/// Black or white, whichever contrasts more.
fn readable_on(fill: Rgba) -> Rgba {
    if fill.contrast(Rgba::WHITE) >= MIN_LIGHT_CONTRAST
        || fill.contrast(Rgba::WHITE) >= fill.contrast(Rgba::BLACK)
    {
        Rgba::WHITE
    } else {
        Rgba::BLACK
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_tokens_match_the_spec() {
        let theme = Theme::builtin(Appearance::Dark);
        assert_eq!(theme.background.to_hex(), "#0A0C0F");
        assert_eq!(theme.accent.to_hex(), "#1597C1");
        assert_eq!(
            theme.surface[0],
            theme.background.mix(theme.foreground, 0.04)
        );
        assert!((theme.text.secondary.a - 0.64).abs() < 1e-6);
        assert!((theme.scrim.a - 0.55).abs() < 1e-6);
        assert_eq!(theme.block.failed_rail.to_hex(), "#F0727A");
    }

    #[test]
    fn light_ansi_and_status_are_readable() {
        let theme = Theme::builtin(Appearance::Light);
        for (index, color) in theme.ansi.iter().enumerate() {
            assert!(
                color.contrast(theme.background) >= MIN_LIGHT_CONTRAST,
                "ansi {index} {} too light",
                color.to_hex()
            );
        }
        let status = theme.status;
        for color in [status.success, status.warn, status.error, status.info] {
            assert!(color.contrast(theme.background) >= MIN_LIGHT_CONTRAST);
        }
        assert!((theme.scrim.a - 0.25).abs() < 1e-6);
    }

    #[test]
    fn light_black_reads_on_every_chromatic_ansi() {
        let ansi = Theme::builtin(Appearance::Light).ansi;
        for index in (1..=6).chain(9..=14) {
            assert!(
                ansi[0].contrast(ansi[index]) >= 3.0,
                "black on ansi {index} {}",
                ansi[index].to_hex()
            );
        }
    }

    #[test]
    fn text_on_accent_is_readable() {
        for appearance in [Appearance::Dark, Appearance::Light] {
            let theme = Theme::builtin(appearance);
            assert_eq!(theme.on_accent, Rgba::WHITE);
            assert!(theme.on_accent.contrast(theme.accent_fill) >= MIN_LIGHT_CONTRAST);
        }
    }

    fn user_theme(name: &str, appearance: Appearance) -> ThemeBase {
        let mut base = match appearance {
            Appearance::Dark => dark_base(),
            Appearance::Light => light_base(),
        };
        base.name = name.into();
        base
    }

    #[test]
    fn theme_names_must_be_present_short_free_and_not_built_in() {
        let problems =
            |name: &str, others: &[&str]| user_theme(name, Appearance::Dark).problems(others);
        assert!(problems("Solarized", &["Nord"]).is_empty());
        assert_eq!(problems("  ", &[]), vec![ThemeProblem::EmptyName]);
        assert_eq!(problems(&"x".repeat(65), &[]), vec![ThemeProblem::LongName]);
        assert!(problems(&"x".repeat(64), &[]).is_empty());
        assert_eq!(
            problems("rustle dark", &[]),
            vec![ThemeProblem::ReservedName]
        );
        assert_eq!(
            problems("Rustle Light ", &[]),
            vec![ThemeProblem::ReservedName]
        );
        assert_eq!(
            problems("NORD", &["Nord"]),
            vec![ThemeProblem::DuplicateName]
        );
        assert!(ThemeProblem::DuplicateName.blocks_saving());
    }

    #[test]
    fn low_text_contrast_is_a_warning_that_does_not_block() {
        let mut theme = user_theme("Murky", Appearance::Dark);
        theme.foreground = Rgba::from_hex(0x333333);
        let problems = theme.problems(&[]);
        assert_eq!(problems.len(), 1);
        assert!(matches!(problems[0], ThemeProblem::LowContrast(ratio) if ratio < 4.5));
        assert!(!problems[0].blocks_saving());
    }

    #[test]
    fn slugs_are_ascii_and_unique() {
        assert_eq!(slug("Solarized Dark"), "solarized-dark");
        assert_eq!(slug("  Tokyo -- Night!! "), "tokyo-night");
        assert_eq!(slug("Café Noir"), "caf-noir");
        assert_eq!(slug("日本"), "theme");
        let taken = vec!["nord".to_string(), "nord-2".to_string()];
        assert_eq!(unique_slug("Nord", &taken), "nord-3");
        assert_eq!(unique_slug("NORD", &["Nord".to_string()]), "nord-2");
        assert_eq!(unique_slug("Ayu", &taken), "ayu");
    }

    #[test]
    fn theme_set_keeps_one_theme_per_name_and_lists_built_in_first() {
        let set = ThemeSet::new(vec![
            user_theme("Zenburn", Appearance::Dark),
            user_theme("ayu", Appearance::Light),
            user_theme("ZENBURN", Appearance::Dark),
            user_theme("Rustle Dark", Appearance::Dark),
        ]);
        let names = |appearance| -> Vec<String> {
            set.of(appearance)
                .into_iter()
                .map(|theme| theme.name)
                .collect()
        };
        assert_eq!(names(Appearance::Dark), vec!["Rustle Dark", "Zenburn"]);
        assert_eq!(names(Appearance::Light), vec!["Rustle Light", "ayu"]);
        assert_eq!(set.user().len(), 2);
        assert_eq!(
            set.find("AYU").map(|theme| theme.appearance),
            Some(Appearance::Light)
        );
        assert_eq!(set.find("rustle light"), Some(light_base()));
    }

    #[test]
    fn a_missing_or_mismatched_theme_falls_back_to_the_built_in_one() {
        let set = ThemeSet::new(vec![user_theme("Ayu", Appearance::Light)]);
        assert_eq!(
            set.resolve(Appearance::Light, "ayu"),
            (set.find("Ayu").unwrap(), None)
        );
        assert_eq!(
            set.resolve(Appearance::Dark, "Rustle Dark"),
            (dark_base(), None)
        );
        let (theme, fallback) = set.resolve(Appearance::Dark, "Ayu");
        assert_eq!(theme, dark_base());
        assert_eq!(
            fallback.map(|fallback| fallback.reason),
            Some(FallbackReason::WrongAppearance)
        );
        let (theme, fallback) = set.resolve(Appearance::Light, "Gone");
        assert_eq!(theme, light_base());
        assert_eq!(
            fallback,
            Some(ThemeFallback {
                name: "Gone".into(),
                appearance: Appearance::Light,
                reason: FallbackReason::Missing
            })
        );
    }

    #[test]
    fn default_status_matches_the_built_in_themes() {
        assert_eq!(default_status(Appearance::Dark), dark_base().status);
        assert_eq!(default_status(Appearance::Light), light_base().status);
        assert_eq!(ANSI_NAMES.len(), 16);
    }

    #[test]
    fn mode_resolution() {
        assert_eq!(
            ThemeMode::System.resolve(Appearance::Light),
            Appearance::Light
        );
        assert_eq!(ThemeMode::Dark.resolve(Appearance::Light), Appearance::Dark);
        assert_eq!(
            ThemeMode::Light.resolve(Appearance::Dark),
            Appearance::Light
        );
    }

    #[test]
    fn a_free_name_skips_names_in_use_and_built_in_ones() {
        assert_eq!(free_name("Nord copy", &[]), "Nord copy");
        assert_eq!(free_name("Nord copy", &["nord COPY"]), "Nord copy 2");
        assert_eq!(
            free_name("Nord copy", &["Nord copy", "Nord copy 2"]),
            "Nord copy 3"
        );
        assert_eq!(free_name("Rustle Dark", &[]), "Rustle Dark 2");
        let long = "x".repeat(80);
        let named = free_name(&long, &[]);
        assert!(named.chars().count() <= MAX_NAME_CHARS);
        assert!(free_name(&long, &[named.as_str()]).ends_with(" 2"));
    }
}
