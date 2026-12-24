use rustle_core::config::FileIssue;
use rustle_core::settings::{SettingChange, SettingIssue, SettingKey, SettingProblem, Settings};

use crate::doc::{Located, parse, parse_mut, set_value, setting_value, table_at, toml_value, walk};

/// Reads settings from the text of `config.toml`.
///
/// # Arguments
/// * `text` - The file's text.
///
/// # Returns
/// The settings, with the default for every missing or unusable value, and what was wrong.
///
/// # Errors
/// Returns the line and reason when the text is not valid TOML.
pub fn read_settings(text: &str) -> Result<(Settings, Vec<Located>), Located> {
    let document = parse(text)?;
    let mut settings = Settings::default();
    let mut problems = Vec::new();
    walk(
        text,
        document.as_table(),
        "",
        &is_settings_table,
        &mut |path, line, item| {
            let Some(key) = SettingKey::from_path(&path) else {
                problems.push((line, FileIssue::UnknownKey(path)));
                return;
            };
            let read = match setting_value(item) {
                Some(value) => SettingChange::read(key, &value),
                None => Err(SettingProblem {
                    key,
                    issue: SettingIssue::WrongType(key.kind()),
                }),
            };
            match read {
                Ok(change) => settings.apply(change),
                Err(problem) => problems.push((line, FileIssue::Setting(problem))),
            }
        },
    );
    Ok((settings, problems))
}

/// Writes one setting into the text of `config.toml`, keeping everything else as it was.
///
/// # Arguments
/// * `text` - The file's text, or `None` when there is no file yet.
/// * `change` - The new value.
///
/// # Returns
/// The new text.
///
/// # Errors
/// Returns the line and reason when the current text is not valid TOML.
pub fn write_setting(text: Option<&str>, change: &SettingChange) -> Result<String, Located> {
    let mut document = parse_mut(text)?;
    let key = change.key();
    let table = table_at(document.as_table_mut(), key.table())
        .ok_or((None, FileIssue::UnknownKey(key.path())))?;
    set_value(table, key.name(), toml_value(&change.value()));
    Ok(document.to_string())
}

/// Tells whether a path names a table that holds settings.
///
/// # Arguments
/// * `path` - A dotted table path.
///
/// # Returns
/// True for `general`, `font`, `limits.sessions` and the other setting tables.
fn is_settings_table(path: &str) -> bool {
    SettingKey::ALL.iter().any(|key| {
        let table = key.table();
        (1..=table.len()).any(|depth| table[..depth].join(".") == path)
    })
}

#[cfg(test)]
mod tests {
    use rustle_core::i18n::{Language, LanguagePreference};
    use rustle_core::settings::{CursorStyle, SettingIssue, ValueKind};
    use rustle_core::theme::ThemeMode;

    use super::*;

    const COMMENTED: &str = "# Rustle settings\n\n[font]\n# the size I like\nsize = 13 # points\nfamily = \"Menlo\"\n\n[appearance]\nmode = \"dark\" # always\nmystery = 1\n";

    #[test]
    fn an_empty_file_gives_the_defaults() {
        assert_eq!(read_settings(""), Ok((Settings::default(), Vec::new())));
        assert_eq!(
            read_settings("# only a comment\n"),
            Ok((Settings::default(), Vec::new()))
        );
    }

    #[test]
    fn values_are_read_and_unknown_keys_reported_with_their_line() {
        let (settings, problems) = read_settings(COMMENTED).unwrap();
        assert_eq!(settings.font.size, 13.0);
        assert_eq!(settings.font.family, "Menlo");
        assert_eq!(settings.appearance.mode, ThemeMode::Dark);
        assert_eq!(
            problems,
            vec![(Some(10), FileIssue::UnknownKey("appearance.mystery".into()))]
        );
    }

    #[test]
    fn a_bad_value_falls_back_to_its_default_alone() {
        let text = "[font]\nsize = 99\nligatures = true\n[general]\nlanguage = \"fr\"\nclick_sound = \"no\"\n[limits.sessions]\ndays = 7\ncount = 2023-01-01\n";
        let (settings, problems) = read_settings(text).unwrap();
        assert_eq!(settings.font.size, 13.0);
        assert!(settings.font.ligatures);
        assert_eq!(settings.general.language, LanguagePreference::System);
        assert!(settings.general.click_sound);
        assert_eq!(settings.limits.sessions.days, 7);
        assert_eq!(settings.limits.sessions.count, 200);
        let lines: Vec<Option<usize>> = problems.iter().map(|(line, _)| *line).collect();
        assert_eq!(lines, vec![Some(2), Some(5), Some(6), Some(9)]);
        assert!(matches!(
            &problems[3].1,
            FileIssue::Setting(SettingProblem {
                key: SettingKey::SessionCount,
                issue: SettingIssue::WrongType(ValueKind::Integer)
            })
        ));
    }

    #[test]
    fn dotted_and_inline_tables_are_read_too() {
        let text = "font.size = 15\ncursor = { terminal = \"underline\", blink = true }\nlimits.jobs.days = 3\n";
        let (settings, problems) = read_settings(text).unwrap();
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(settings.font.size, 15.0);
        assert_eq!(settings.cursor.terminal, CursorStyle::Underline);
        assert!(settings.cursor.blink);
        assert_eq!(settings.limits.jobs.days, 3);
    }

    #[test]
    fn broken_text_reports_its_line() {
        let error = read_settings("[font]\nsize = \n").unwrap_err();
        assert_eq!(error.0, Some(2));
        assert!(matches!(error.1, FileIssue::Unparsable(_)));
        assert!(write_setting(Some("[font\n"), &SettingChange::FontSize(14.0)).is_err());
    }

    #[test]
    fn writing_keeps_comments_order_and_unknown_keys() {
        let written = write_setting(Some(COMMENTED), &SettingChange::FontSize(16.0)).unwrap();
        assert_eq!(
            written,
            COMMENTED.replace("size = 13 # points", "size = 16 # points")
        );
        let written =
            write_setting(Some(&written), &SettingChange::Mode(ThemeMode::Light)).unwrap();
        assert!(written.contains("mode = \"light\" # always\nmystery = 1\n"));
        assert!(written.starts_with("# Rustle settings\n\n[font]\n# the size I like\n"));
    }

    #[test]
    fn writing_creates_missing_tables_and_files() {
        let written = write_setting(None, &SettingChange::SessionDays(7)).unwrap();
        assert_eq!(written, "[limits.sessions]\ndays = 7\n");
        let written = write_setting(
            Some(&written),
            &SettingChange::Language(LanguagePreference::Fixed(Language::Es)),
        )
        .unwrap();
        assert_eq!(
            written,
            "[limits.sessions]\ndays = 7\n\n[general]\nlanguage = \"es\"\n"
        );
        let written = write_setting(Some(&written), &SettingChange::JobRuns(5)).unwrap();
        assert!(
            written.contains("[limits.jobs]\nruns_per_job = 5\n"),
            "{written}"
        );
        let (settings, problems) = read_settings(&written).unwrap();
        assert!(problems.is_empty());
        assert_eq!(settings.limits.jobs.runs_per_job, 5);
    }

    #[test]
    fn written_values_read_back_for_every_key() {
        let mut text = String::new();
        let mut expected = Settings::default();
        expected.font.line_height = 1.15;
        expected.font.size = 14.0;
        expected.privacy.redact = vec!["sk_*".into(), "corp \"x\"".into()];
        expected.shell.classic = vec!["powershell".into()];
        expected.shell.cmd_exit_codes = false;
        expected.cursor.editor = CursorStyle::Block;
        for key in SettingKey::ALL {
            text = write_setting(Some(&text), &expected.get(key)).unwrap();
        }
        assert!(text.contains("size = 14\n"), "{text}");
        assert!(text.contains("line_height = 1.15\n"), "{text}");
        assert_eq!(read_settings(&text), Ok((expected, Vec::new())));
    }

    #[test]
    fn dotted_keys_stay_dotted_and_a_value_in_the_way_is_replaced() {
        let written =
            write_setting(Some("font.size = 15\n"), &SettingChange::FontSize(9.0)).unwrap();
        assert_eq!(written, "font.size = 9\n");
        let written = write_setting(Some("font = 3\n"), &SettingChange::FontSize(9.0)).unwrap();
        assert_eq!(read_settings(&written).unwrap().0.font.size, 9.0);
    }
}
