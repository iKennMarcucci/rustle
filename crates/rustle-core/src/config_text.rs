use crate::config::{ConfigFile, FileIssue, FileProblem, ImportNote, StoreError};
use crate::i18n::{Language, text};
use crate::keymap::{KeymapProblem, ShortcutError, Taken, find_command};
use crate::metrics::terminal_font;
use crate::platform::Platform;
use crate::settings::{SettingIssue, SettingProblem, ValueKind};
use crate::theme::{Appearance, FallbackReason, ThemeFallback, ThemeProblem};

/// Names a configuration file as the user finds it in the config folder.
///
/// # Arguments
/// * `file` - The file.
///
/// # Returns
/// A path such as `config.toml` or `themes/nord.toml`.
pub fn file_name(file: &ConfigFile) -> String {
    match file {
        ConfigFile::Settings => "config.toml".into(),
        ConfigFile::Keymap(Platform::MacOs) => "keymap.toml".into(),
        ConfigFile::Keymap(Platform::Windows) => "keymap.windows.toml".into(),
        ConfigFile::Theme(slug) => format!("themes/{slug}.toml"),
        ConfigFile::WindowState => "state.toml".into(),
        ConfigFile::UpdateMemory => "update.toml".into(),
    }
}

/// Explains a problem found in a configuration file, with its place.
///
/// # Arguments
/// * `platform` - The system the text is shown on.
/// * `language` - The display language.
/// * `problem` - The problem.
///
/// # Returns
/// Text such as `config.toml, line 4: font.size must be between 8 and 32`.
pub fn file_problem(platform: Platform, language: Language, problem: &FileProblem) -> String {
    let place = match (problem.line, language) {
        (Some(line), Language::En) => format!("{}, line {line}", file_name(&problem.file)),
        (Some(line), Language::Es) => format!("{}, línea {line}", file_name(&problem.file)),
        (None, _) => file_name(&problem.file),
    };
    format!(
        "{place}: {}",
        file_issue(platform, language, &problem.issue)
    )
}

/// Explains what is wrong in a configuration file.
///
/// # Arguments
/// * `platform` - The system the text is shown on.
/// * `language` - The display language.
/// * `issue` - The issue.
///
/// # Returns
/// The explanation without the file's name.
pub fn file_issue(platform: Platform, language: Language, issue: &FileIssue) -> String {
    match (issue, language) {
        (FileIssue::Unreadable(reason), Language::En) => format!("can't be read ({reason})"),
        (FileIssue::Unreadable(reason), Language::Es) => format!("no se puede leer ({reason})"),
        (FileIssue::Unparsable(reason), Language::En) => {
            format!("isn't valid TOML ({reason}); Rustle won't change it until it is fixed")
        }
        (FileIssue::Unparsable(reason), Language::Es) => {
            format!("no es TOML válido ({reason}); Rustle no lo cambiará hasta que se corrija")
        }
        (FileIssue::UnknownKey(key), Language::En) => {
            format!("“{key}” isn't a setting; it is ignored")
        }
        (FileIssue::UnknownKey(key), Language::Es) => {
            format!("“{key}” no es un ajuste; se ignora")
        }
        (FileIssue::MissingValue(key), Language::En) => format!("“{key}” is missing"),
        (FileIssue::MissingValue(key), Language::Es) => format!("falta “{key}”"),
        (FileIssue::BadValue { key, text }, Language::En) => {
            format!("“{text}” isn't a valid value for “{key}”")
        }
        (FileIssue::BadValue { key, text }, Language::Es) => {
            format!("“{text}” no es un valor válido para “{key}”")
        }
        (FileIssue::Setting(problem), _) => setting_problem(language, problem),
        (FileIssue::Keymap(problem), _) => keymap_problem(platform, language, problem),
        (FileIssue::Theme(problem), _) => theme_problem(language, problem),
    }
}

/// Explains why a setting's value was not used.
///
/// # Arguments
/// * `language` - The display language.
/// * `problem` - The setting and what is wrong with it.
///
/// # Returns
/// Text such as `font.size must be between 8 and 32; the default is used`.
pub fn setting_problem(language: Language, problem: &SettingProblem) -> String {
    let key = problem.key.path();
    let reason = setting_issue(language, &problem.issue);
    let outcome = match (problem.key.is_limit(), language) {
        (true, Language::En) => "this limit isn't applied until it is fixed",
        (true, Language::Es) => "este límite no se aplica hasta que se corrija",
        (false, Language::En) => "the default is used",
        (false, Language::Es) => "se usa el valor predeterminado",
    };
    format!("{key} {reason}; {outcome}")
}

/// Explains what a setting's value must be.
///
/// # Arguments
/// * `language` - The display language.
/// * `issue` - What is wrong.
///
/// # Returns
/// A phrase such as `must be between 8 and 32`.
pub fn setting_issue(language: Language, issue: &SettingIssue) -> String {
    match (issue, language) {
        (SettingIssue::WrongType(kind), Language::En) => {
            format!("must be {}", kind_name(language, *kind))
        }
        (SettingIssue::WrongType(kind), Language::Es) => {
            format!("debe ser {}", kind_name(language, *kind))
        }
        (SettingIssue::OutOfRange { min, max }, Language::En) => {
            format!(
                "must be between {} and {}",
                number(language, *min),
                number(language, *max)
            )
        }
        (SettingIssue::OutOfRange { min, max }, Language::Es) => {
            format!(
                "debe estar entre {} y {}",
                number(language, *min),
                number(language, *max)
            )
        }
        (SettingIssue::UnknownChoice(choices), Language::En) => {
            format!("must be one of: {}", choices.join(", "))
        }
        (SettingIssue::UnknownChoice(choices), Language::Es) => {
            format!("debe ser uno de: {}", choices.join(", "))
        }
        (SettingIssue::EmptyText, Language::En) => "can't be empty".into(),
        (SettingIssue::EmptyText, Language::Es) => "no puede estar vacío".into(),
        (SettingIssue::BadEntry(entry), Language::En) => {
            format!("can't hold “{entry}”: entries need two characters on one line")
        }
        (SettingIssue::BadEntry(entry), Language::Es) => {
            format!("no admite “{entry}”: cada entrada necesita dos caracteres en una línea")
        }
    }
}

/// Names the kind of value a setting expects.
///
/// # Arguments
/// * `language` - The display language.
/// * `kind` - The kind.
///
/// # Returns
/// A phrase such as `a whole number`.
fn kind_name(language: Language, kind: ValueKind) -> &'static str {
    match (kind, language) {
        (ValueKind::Bool, Language::En) => "true or false",
        (ValueKind::Bool, Language::Es) => "true o false",
        (ValueKind::Integer, Language::En) => "a whole number",
        (ValueKind::Integer, Language::Es) => "un número entero",
        (ValueKind::Number, Language::En) => "a number",
        (ValueKind::Number, Language::Es) => "un número",
        (ValueKind::Text, Language::En) => "text in quotes",
        (ValueKind::Text, Language::Es) => "un texto entre comillas",
        (ValueKind::List, Language::En) => "a list of texts",
        (ValueKind::List, Language::Es) => "una lista de textos",
    }
}

/// Writes a limit without a needless decimal, with the language's decimal mark.
///
/// # Arguments
/// * `language` - The display language.
/// * `value` - The number.
///
/// # Returns
/// Text such as `8`, `1.5` or `1,5`.
fn number(language: Language, value: f64) -> String {
    let text = if value.fract() == 0.0 {
        format!("{value:.0}")
    } else {
        format!("{value}")
    };
    match language {
        Language::En => text,
        Language::Es => text.replace('.', ","),
    }
}

/// Explains why a keymap entry was skipped.
///
/// # Arguments
/// * `platform` - The system the text is shown on.
/// * `language` - The display language.
/// * `problem` - The entry's problem.
///
/// # Returns
/// The explanation.
pub fn keymap_problem(platform: Platform, language: Language, problem: &KeymapProblem) -> String {
    match (problem, language) {
        (KeymapProblem::UnknownCommand(id), Language::En) => {
            format!("“{id}” isn't a command; it is ignored")
        }
        (KeymapProblem::UnknownCommand(id), Language::Es) => {
            format!("“{id}” no es un comando; se ignora")
        }
        (
            KeymapProblem::BadShortcut {
                command,
                text,
                error,
            },
            _,
        ) => {
            format!(
                "{command}: “{text}” {}",
                shortcut_error(platform, language, error)
            )
        }
        (
            KeymapProblem::Taken {
                command,
                shortcut,
                taken,
            },
            _,
        ) => {
            format!(
                "{command}: {} {}",
                shortcut.label(platform),
                taken_by(platform, language, taken)
            )
        }
    }
}

/// Explains why a shortcut text cannot be used.
///
/// # Arguments
/// * `platform` - The system the text is shown on.
/// * `language` - The display language.
/// * `error` - The parse error.
///
/// # Returns
/// A phrase that follows the shortcut text.
pub fn shortcut_error(platform: Platform, language: Language, error: &ShortcutError) -> String {
    let modifiers = match platform {
        Platform::MacOs => ("⌘, ⌃ or ⌥", "⌘, ⌃ u ⌥"),
        Platform::Windows => ("Ctrl or Alt", "Ctrl o Alt"),
    };
    match (error, language) {
        (ShortcutError::Empty, Language::En) => "has no key".into(),
        (ShortcutError::Empty, Language::Es) => "no tiene tecla".into(),
        (ShortcutError::UnknownModifier(name), Language::En) => {
            format!("uses “{name}”, which isn't a modifier")
        }
        (ShortcutError::UnknownModifier(name), Language::Es) => {
            format!("usa “{name}”, que no es un modificador")
        }
        (ShortcutError::UnknownKey(name), Language::En) => {
            format!("uses “{name}”, which isn't a key")
        }
        (ShortcutError::UnknownKey(name), Language::Es) => {
            format!("usa “{name}”, que no es una tecla")
        }
        (ShortcutError::NeedsModifier, Language::En) => format!("needs {}", modifiers.0),
        (ShortcutError::NeedsModifier, Language::Es) => format!("necesita {}", modifiers.1),
    }
}

/// Says who already answers to a shortcut.
///
/// # Arguments
/// * `platform` - The system the text is shown on.
/// * `language` - The display language.
/// * `taken` - The owner.
///
/// # Returns
/// A phrase such as `is used by Split Right`.
pub fn taken_by(platform: Platform, language: Language, taken: &Taken) -> String {
    let system = match platform {
        Platform::MacOs => "macOS",
        Platform::Windows => "Windows",
    };
    match (taken, language) {
        (Taken::Command(id), _) => {
            let label = find_command(platform, id)
                .map_or(*id, |command| text(platform, language, command.label));
            match language {
                Language::En => format!("is used by {label}"),
                Language::Es => format!("lo usa {label}"),
            }
        }
        (Taken::Fixed, Language::En) => "is used for editing text or by the terminal".into(),
        (Taken::Fixed, Language::Es) => "se usa para editar texto o en la terminal".into(),
        (Taken::Reserved, Language::En) => format!("is reserved by {system}"),
        (Taken::Reserved, Language::Es) => format!("está reservado por {system}"),
    }
}

/// Explains what is wrong with a theme.
///
/// # Arguments
/// * `language` - The display language.
/// * `problem` - The problem.
///
/// # Returns
/// The explanation.
pub fn theme_problem(language: Language, problem: &ThemeProblem) -> String {
    match (problem, language) {
        (ThemeProblem::EmptyName, Language::En) => "The theme needs a name".into(),
        (ThemeProblem::EmptyName, Language::Es) => "El tema necesita un nombre".into(),
        (ThemeProblem::LongName, Language::En) => "Use up to 64 characters on one line".into(),
        (ThemeProblem::LongName, Language::Es) => "Usa hasta 64 caracteres en una línea".into(),
        (ThemeProblem::ReservedName, Language::En) => {
            "That name belongs to a built-in theme".into()
        }
        (ThemeProblem::ReservedName, Language::Es) => "Ese nombre es de un tema incluido".into(),
        (ThemeProblem::DuplicateName, Language::En) => "Another theme has that name".into(),
        (ThemeProblem::DuplicateName, Language::Es) => "Otro tema tiene ese nombre".into(),
        (ThemeProblem::LowContrast(ratio), Language::En) => {
            format!("Text on the background is hard to read ({ratio:.1}:1; aim for 4.5:1)")
        }
        (ThemeProblem::LowContrast(ratio), Language::Es) => {
            let ratio = format!("{ratio:.1}").replace('.', ",");
            format!("El texto sobre el fondo se lee mal ({ratio}:1; lo ideal es 4,5:1)")
        }
    }
}

/// Explains why the built-in theme is shown instead of the one chosen.
///
/// # Arguments
/// * `language` - The display language.
/// * `fallback` - The theme asked for and why it was not used.
///
/// # Returns
/// The explanation.
pub fn theme_fallback(language: Language, fallback: &ThemeFallback) -> String {
    let name = &fallback.name;
    let builtin = match fallback.appearance {
        Appearance::Dark => "Rustle Dark",
        Appearance::Light => "Rustle Light",
    };
    match (fallback.reason, fallback.appearance, language) {
        (FallbackReason::Missing, _, Language::En) => {
            format!("There is no theme “{name}”; {builtin} is used")
        }
        (FallbackReason::Missing, _, Language::Es) => {
            format!("No hay ningún tema “{name}”; se usa {builtin}")
        }
        (FallbackReason::WrongAppearance, Appearance::Dark, Language::En) => {
            format!("“{name}” is a light theme; {builtin} is used for dark")
        }
        (FallbackReason::WrongAppearance, Appearance::Dark, Language::Es) => {
            format!("“{name}” es un tema claro; para el oscuro se usa {builtin}")
        }
        (FallbackReason::WrongAppearance, Appearance::Light, Language::En) => {
            format!("“{name}” is a dark theme; {builtin} is used for light")
        }
        (FallbackReason::WrongAppearance, Appearance::Light, Language::Es) => {
            format!("“{name}” es un tema oscuro; para el claro se usa {builtin}")
        }
    }
}

/// Explains how an imported Warp theme differs from the file.
///
/// # Arguments
/// * `language` - The display language.
/// * `line` - The line the note is about, when known.
/// * `note` - The note.
///
/// # Returns
/// The explanation, starting with the line when known.
pub fn import_note(language: Language, line: Option<usize>, note: &ImportNote) -> String {
    let body = match (note, language) {
        (ImportNote::GradientAccent, Language::En) => {
            "The accent is a gradient; its first color is used".to_string()
        }
        (ImportNote::GradientAccent, Language::Es) => {
            "El acento es un degradado; se usa su primer color".to_string()
        }
        (ImportNote::GradientBackground, Language::En) => {
            "The background is a gradient; its first color is used".to_string()
        }
        (ImportNote::GradientBackground, Language::Es) => {
            "El fondo es un degradado; se usa su primer color".to_string()
        }
        (ImportNote::BackgroundImage, Language::En) => {
            "Background images aren't supported; it is left out".to_string()
        }
        (ImportNote::BackgroundImage, Language::Es) => {
            "Las imágenes de fondo no se admiten; se omite".to_string()
        }
        (ImportNote::AppearanceGuessed(Appearance::Dark), Language::En) => {
            "The file doesn't say dark or light; it looks dark".to_string()
        }
        (ImportNote::AppearanceGuessed(Appearance::Dark), Language::Es) => {
            "El archivo no dice si es oscuro o claro; parece oscuro".to_string()
        }
        (ImportNote::AppearanceGuessed(Appearance::Light), Language::En) => {
            "The file doesn't say dark or light; it looks light".to_string()
        }
        (ImportNote::AppearanceGuessed(Appearance::Light), Language::Es) => {
            "El archivo no dice si es oscuro o claro; parece claro".to_string()
        }
        (ImportNote::SkippedKey(key), Language::En) => {
            format!("“{key}” isn't used by Rustle; it is skipped")
        }
        (ImportNote::SkippedKey(key), Language::Es) => format!("Rustle no usa “{key}”; se omite"),
    };
    with_line(language, line, body)
}

/// Starts a text with the line it is about, when known.
///
/// # Arguments
/// * `language` - The display language.
/// * `line` - The line, when known.
/// * `body` - The text.
///
/// # Returns
/// "Line 4: …" or the text alone.
pub fn with_line(language: Language, line: Option<usize>, body: String) -> String {
    match (line, language) {
        (Some(line), Language::En) => format!("Line {line}: {body}"),
        (Some(line), Language::Es) => format!("Línea {line}: {body}"),
        (None, _) => body,
    }
}

/// Sums up the problems found in the configuration files for one notice.
///
/// # Arguments
/// * `platform` - The system the text is shown on.
/// * `language` - The display language.
/// * `problems` - The problems, first one shown in full.
///
/// # Returns
/// The first problem and how many more there are, or `None` when there is none.
pub fn problems_summary(
    platform: Platform,
    language: Language,
    problems: &[FileProblem],
) -> Option<String> {
    let first = file_problem(platform, language, problems.first()?);
    Some(match problems.len() - 1 {
        0 => first,
        more => format!("{first} ({})", and_more(language, more)),
    })
}

/// Says how many more items a shortened list leaves out.
///
/// # Arguments
/// * `language` - The display language.
/// * `count` - How many are left out.
///
/// # Returns
/// "and N more" in the display language.
pub fn and_more(language: Language, count: usize) -> String {
    match language {
        Language::En => format!("and {count} more"),
        Language::Es => format!("y {count} más"),
    }
}

/// Explains why a setting changed in the app could not be saved.
///
/// # Arguments
/// * `language` - The display language.
/// * `error` - What the file store answered.
///
/// # Returns
/// Text that also says the previous value is back.
pub fn store_error(language: Language, error: &StoreError) -> String {
    match (error, language) {
        (StoreError::Broken(file), Language::En) => format!(
            "Not saved: {} has an error; fix it to change settings",
            file_name(file)
        ),
        (StoreError::Broken(file), Language::Es) => format!(
            "No se guardó: {} tiene un error; corrígelo para cambiar los ajustes",
            file_name(file)
        ),
        (StoreError::Io(reason), Language::En) => {
            format!("Not saved: the settings couldn't be written ({reason})")
        }
        (StoreError::Io(reason), Language::Es) => {
            format!("No se guardó: no se pudieron escribir los ajustes ({reason})")
        }
    }
}

/// Says that the terminal font named in the settings is not installed.
///
/// # Arguments
/// * `language` - The UI language.
/// * `family` - The family the settings name.
///
/// # Returns
/// Text naming the family and the bundled one used instead.
pub fn missing_font(language: Language, family: &str) -> String {
    match language {
        Language::En => format!(
            "The font “{family}” isn't installed; the terminal uses {}",
            terminal_font::FAMILY
        ),
        Language::Es => format!(
            "La fuente «{family}» no está instalada; la terminal usa {}",
            terminal_font::FAMILY
        ),
    }
}

const ANSI_NAMES_EN: [&str; 8] = [
    "Black", "Red", "Green", "Yellow", "Blue", "Magenta", "Cyan", "White",
];
const ANSI_NAMES_ES: [&str; 8] = [
    "Negro", "Rojo", "Verde", "Amarillo", "Azul", "Magenta", "Cian", "Blanco",
];

/// Names one of the sixteen terminal colors.
///
/// # Arguments
/// * `language` - The display language.
/// * `index` - The ANSI index, 0 to 15; 8 and up are the bright ones.
///
/// # Returns
/// The name, such as "Bright Red" or "Rojo brillante".
pub fn ansi_name(language: Language, index: usize) -> String {
    let slot = index % 8;
    let bright = index >= 8;
    match (language, bright) {
        (Language::En, false) => ANSI_NAMES_EN[slot].into(),
        (Language::En, true) => format!("Bright {}", ANSI_NAMES_EN[slot]),
        (Language::Es, false) => ANSI_NAMES_ES[slot].into(),
        (Language::Es, true) => format!("{} brillante", ANSI_NAMES_ES[slot]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keymap::Shortcut;
    use crate::settings::SettingKey;

    fn every_issue() -> Vec<FileIssue> {
        let setting = |issue| {
            FileIssue::Setting(SettingProblem {
                key: SettingKey::FontSize,
                issue,
            })
        };
        let shortcut = Shortcut::parse("cmd-d").unwrap();
        let mut issues = vec![
            FileIssue::Unreadable("permission denied".into()),
            FileIssue::Unparsable("expected `=`".into()),
            FileIssue::UnknownKey("font.colour".into()),
            FileIssue::MissingValue("background".into()),
            FileIssue::BadValue {
                key: "accent".into(),
                text: "#12".into(),
            },
            setting(SettingIssue::OutOfRange { min: 1.0, max: 2.5 }),
            setting(SettingIssue::UnknownChoice(&["a", "b"])),
            setting(SettingIssue::EmptyText),
            setting(SettingIssue::BadEntry("x".into())),
            FileIssue::Keymap(KeymapProblem::UnknownCommand("no.such".into())),
            FileIssue::Keymap(KeymapProblem::Taken {
                command: "session.new",
                shortcut: shortcut.clone(),
                taken: Taken::Command("pane.split_right"),
            }),
            FileIssue::Keymap(KeymapProblem::Taken {
                command: "session.new",
                shortcut: shortcut.clone(),
                taken: Taken::Fixed,
            }),
            FileIssue::Keymap(KeymapProblem::Taken {
                command: "session.new",
                shortcut,
                taken: Taken::Reserved,
            }),
            FileIssue::Theme(ThemeProblem::EmptyName),
            FileIssue::Theme(ThemeProblem::LongName),
            FileIssue::Theme(ThemeProblem::ReservedName),
            FileIssue::Theme(ThemeProblem::DuplicateName),
            FileIssue::Theme(ThemeProblem::LowContrast(2.25)),
        ];
        for kind in [
            ValueKind::Bool,
            ValueKind::Integer,
            ValueKind::Number,
            ValueKind::Text,
            ValueKind::List,
        ] {
            issues.push(setting(SettingIssue::WrongType(kind)));
        }
        for error in [
            ShortcutError::Empty,
            ShortcutError::UnknownModifier("hyper".into()),
            ShortcutError::UnknownKey("banana".into()),
            ShortcutError::NeedsModifier,
        ] {
            issues.push(FileIssue::Keymap(KeymapProblem::BadShortcut {
                command: "session.new".into(),
                text: "x".into(),
                error,
            }));
        }
        issues
    }

    #[test]
    fn a_missing_font_names_itself_and_the_bundled_one() {
        let english = missing_font(Language::En, "Fira Code");
        assert!(english.contains("Fira Code") && english.contains(terminal_font::FAMILY));
        let spanish = missing_font(Language::Es, "Fira Code");
        assert!(spanish.contains("«Fira Code»") && spanish.contains(terminal_font::FAMILY));
        assert!(spanish.contains("la terminal"));
    }

    #[test]
    fn every_problem_reads_differently_in_english_and_spanish() {
        for issue in every_issue() {
            let english = file_issue(Platform::MacOs, Language::En, &issue);
            let spanish = file_issue(Platform::MacOs, Language::Es, &issue);
            assert!(!english.is_empty() && !spanish.is_empty(), "{issue:?}");
            assert_ne!(english, spanish, "{issue:?}");
        }
    }

    #[test]
    fn problems_name_the_file_line_and_setting() {
        let problem = FileProblem {
            file: ConfigFile::Settings,
            line: Some(4),
            issue: FileIssue::Setting(SettingProblem {
                key: SettingKey::FontSize,
                issue: SettingIssue::OutOfRange {
                    min: 8.0,
                    max: 32.0,
                },
            }),
        };
        assert_eq!(
            file_problem(Platform::MacOs, Language::En, &problem),
            "config.toml, line 4: font.size must be between 8 and 32; the default is used"
        );
        assert!(
            file_problem(Platform::MacOs, Language::Es, &problem)
                .starts_with("config.toml, línea 4: font.size debe estar entre 8 y 32")
        );
        let limit = FileProblem {
            issue: FileIssue::Setting(SettingProblem {
                key: SettingKey::JobDays,
                issue: SettingIssue::OutOfRange {
                    min: 1.0,
                    max: 365.0,
                },
            }),
            ..problem
        };
        assert_eq!(
            file_problem(Platform::MacOs, Language::En, &limit),
            "config.toml, line 4: limits.jobs.days must be between 1 and 365; this limit isn't applied until it is fixed"
        );
        assert!(
            file_problem(Platform::MacOs, Language::Es, &limit)
                .ends_with("; este límite no se aplica hasta que se corrija")
        );
        let theme = FileProblem {
            file: ConfigFile::Theme("nord".into()),
            line: None,
            issue: FileIssue::MissingValue("background".into()),
        };
        assert_eq!(
            file_problem(Platform::MacOs, Language::En, &theme),
            "themes/nord.toml: “background” is missing"
        );
        assert_eq!(
            file_name(&ConfigFile::Keymap(Platform::MacOs)),
            "keymap.toml"
        );
        assert_eq!(file_name(&ConfigFile::WindowState), "state.toml");
    }

    #[test]
    fn spanish_numbers_use_a_decimal_comma() {
        let issue = SettingIssue::OutOfRange { min: 1.0, max: 2.5 };
        assert_eq!(
            setting_issue(Language::Es, &issue),
            "debe estar entre 1 y 2,5"
        );
        assert_eq!(
            setting_issue(Language::En, &issue),
            "must be between 1 and 2.5"
        );
        assert!(theme_problem(Language::Es, &ThemeProblem::LowContrast(2.31)).contains("(2,3:1;"));
        assert!(theme_problem(Language::En, &ThemeProblem::LowContrast(2.31)).contains("(2.3:1;"));
    }

    #[test]
    fn import_notes_read_in_both_languages_with_their_line() {
        let notes = [
            ImportNote::GradientAccent,
            ImportNote::GradientBackground,
            ImportNote::BackgroundImage,
            ImportNote::AppearanceGuessed(Appearance::Dark),
            ImportNote::AppearanceGuessed(Appearance::Light),
            ImportNote::SkippedKey("font".into()),
        ];
        for note in &notes {
            let english = import_note(Language::En, None, note);
            let spanish = import_note(Language::Es, None, note);
            assert!(!english.is_empty());
            assert_ne!(english, spanish);
        }
        assert_eq!(
            import_note(
                Language::Es,
                Some(7),
                &ImportNote::SkippedKey("font".into())
            ),
            "Línea 7: Rustle no usa “font”; se omite"
        );
    }

    #[test]
    fn a_taken_shortcut_names_the_command_in_the_language() {
        let taken = Taken::Command("pane.split_right");
        assert_eq!(
            taken_by(Platform::MacOs, Language::En, &taken),
            "is used by Split Right"
        );
        assert_eq!(
            taken_by(Platform::MacOs, Language::Es, &taken),
            "lo usa Dividir a la derecha"
        );
    }

    #[test]
    fn fallbacks_say_which_built_in_theme_is_used() {
        let fallback = |reason, appearance| ThemeFallback {
            name: "Nord".into(),
            appearance,
            reason,
        };
        assert_eq!(
            theme_fallback(
                Language::En,
                &fallback(FallbackReason::Missing, Appearance::Dark)
            ),
            "There is no theme “Nord”; Rustle Dark is used"
        );
        assert_eq!(
            theme_fallback(
                Language::Es,
                &fallback(FallbackReason::WrongAppearance, Appearance::Light)
            ),
            "“Nord” es un tema oscuro; para el claro se usa Rustle Light"
        );
    }

    #[test]
    fn a_summary_shows_the_first_problem_and_counts_the_rest() {
        let problem = |line| FileProblem {
            file: ConfigFile::Settings,
            line: Some(line),
            issue: FileIssue::UnknownKey("font.colour".into()),
        };
        assert_eq!(problems_summary(Platform::MacOs, Language::En, &[]), None);
        let one = problems_summary(Platform::MacOs, Language::En, &[problem(4)]).unwrap();
        assert!(one.starts_with("config.toml, line 4: "));
        assert!(!one.contains("more"));
        let three = [problem(4), problem(7), problem(9)];
        assert!(
            problems_summary(Platform::MacOs, Language::En, &three)
                .unwrap()
                .ends_with("(and 2 more)")
        );
        let spanish = problems_summary(Platform::MacOs, Language::Es, &three).unwrap();
        assert!(spanish.starts_with("config.toml, línea 4: "));
        assert!(spanish.ends_with("(y 2 más)"));
    }

    #[test]
    fn a_failed_save_names_the_file_in_both_languages() {
        let broken = StoreError::Broken(ConfigFile::Settings);
        let io = StoreError::Io("disk full".into());
        for error in [broken, io] {
            let english = store_error(Language::En, &error);
            let spanish = store_error(Language::Es, &error);
            assert_ne!(english, spanish);
            assert!(english.starts_with("Not saved"));
            assert!(spanish.starts_with("No se guardó"));
        }
        assert!(
            store_error(Language::En, &StoreError::Broken(ConfigFile::Settings))
                .contains("config.toml")
        );
        assert!(
            store_error(Language::Es, &StoreError::Io("disk full".into())).contains("disk full")
        );
    }

    #[test]
    fn terminal_colors_have_names_in_both_languages() {
        assert_eq!(ansi_name(Language::En, 1), "Red");
        assert_eq!(ansi_name(Language::En, 9), "Bright Red");
        assert_eq!(ansi_name(Language::Es, 6), "Cian");
        assert_eq!(ansi_name(Language::Es, 15), "Blanco brillante");
    }
    #[test]
    fn windows_explains_shortcuts_with_its_own_keys() {
        let shortcut = Shortcut::parse("ctrl-shift-d").unwrap();
        for language in Language::ALL {
            let shown = [
                shortcut_error(Platform::Windows, language, &ShortcutError::NeedsModifier),
                taken_by(Platform::Windows, language, &Taken::Reserved),
                taken_by(
                    Platform::Windows,
                    language,
                    &Taken::Command("window.full_screen"),
                ),
                keymap_problem(
                    Platform::Windows,
                    language,
                    &KeymapProblem::Taken {
                        command: "session.new",
                        shortcut: shortcut.clone(),
                        taken: Taken::Reserved,
                    },
                ),
            ];
            assert!(shown[0].contains("Ctrl"));
            assert!(shown[1].ends_with("Windows"));
            assert!(!shown[2].contains("window.full_screen"));
            assert!(shown[3].starts_with("session.new: Ctrl+Shift+D "));
            for text in shown {
                assert!(!text.contains("macOS") && !text.contains(['⌘', '⌃', '⌥', '⇧']));
            }
        }
        assert_eq!(
            shortcut_error(Platform::MacOs, Language::En, &ShortcutError::NeedsModifier),
            "needs ⌘, ⌃ or ⌥"
        );
        assert_eq!(
            taken_by(Platform::MacOs, Language::Es, &Taken::Reserved),
            "está reservado por macOS"
        );
        assert_eq!(
            file_name(&ConfigFile::Keymap(Platform::Windows)),
            "keymap.windows.toml"
        );
    }
}
