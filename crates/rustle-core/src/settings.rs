use crate::i18n::{Language, LanguagePreference};
use crate::metrics::terminal_font;
use crate::theme::ThemeMode;

pub const FONT_SIZE_MIN: f32 = 8.0;
pub const FONT_SIZE_MAX: f32 = 32.0;
pub const LINE_HEIGHT_MIN: f32 = 1.0;
pub const LINE_HEIGHT_MAX: f32 = 2.0;
pub const MIN_REDACT_CHARS: usize = 2;
pub const DARK_THEME: &str = "Rustle Dark";
pub const LIGHT_THEME: &str = "Rustle Light";

const LIMITS_TABLE: &str = "limits";
const MODE_CHOICES: [&str; 3] = ["system", "dark", "light"];
const LANGUAGE_CHOICES: [&str; 3] = ["system", "en", "es"];
const CURSOR_CHOICES: [&str; 3] = ["block", "bar", "underline"];
const CHANNEL_CHOICES: [&str; 3] = ["auto", "stable", "prerelease"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum UpdateChannel {
    #[default]
    Auto,
    Stable,
    Prerelease,
}

impl UpdateChannel {
    pub const ALL: [UpdateChannel; 3] = [
        UpdateChannel::Auto,
        UpdateChannel::Stable,
        UpdateChannel::Prerelease,
    ];

    /// Names the channel as the settings file writes it.
    ///
    /// # Returns
    /// `auto`, `stable` or `prerelease`.
    pub fn id(self) -> &'static str {
        match self {
            UpdateChannel::Auto => "auto",
            UpdateChannel::Stable => "stable",
            UpdateChannel::Prerelease => "prerelease",
        }
    }

    /// Reads a channel from its settings file name.
    ///
    /// # Arguments
    /// * `id` - `auto`, `stable` or `prerelease`.
    ///
    /// # Returns
    /// The channel, or `None` for any other text.
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|channel| channel.id() == id)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CursorStyle {
    #[default]
    Block,
    Bar,
    Underline,
}

impl CursorStyle {
    pub const ALL: [CursorStyle; 3] =
        [CursorStyle::Block, CursorStyle::Bar, CursorStyle::Underline];

    /// Names the style as the settings file writes it.
    ///
    /// # Returns
    /// `block`, `bar` or `underline`.
    pub fn id(self) -> &'static str {
        match self {
            CursorStyle::Block => "block",
            CursorStyle::Bar => "bar",
            CursorStyle::Underline => "underline",
        }
    }

    /// Reads a style from its settings file name.
    ///
    /// # Arguments
    /// * `id` - `block`, `bar` or `underline`.
    ///
    /// # Returns
    /// The style, or `None` for any other text.
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|style| style.id() == id)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct GeneralSettings {
    pub language: LanguagePreference,
    pub click_sound: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellSettings {
    pub default: String,
    pub classic: Vec<String>,
    pub cmd_exit_codes: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AppearanceSettings {
    pub mode: ThemeMode,
    pub dark_theme: String,
    pub light_theme: String,
    pub compact_blocks: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FontSettings {
    pub family: String,
    pub size: f32,
    pub line_height: f32,
    pub ligatures: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CursorSettings {
    pub terminal: CursorStyle,
    pub editor: CursorStyle,
    pub blink: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionLimits {
    pub days: u32,
    pub count: u32,
    pub session_mb: u32,
    pub total_mb: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JobLimits {
    pub runs_per_job: u32,
    pub days: u32,
    pub run_mb: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LimitSettings {
    pub sessions: SessionLimits,
    pub jobs: JobLimits,
}

impl LimitSettings {
    /// Gives the limits to apply while the chosen value of some is not known.
    ///
    /// # Arguments
    /// * `unknown` - The limits whose value is not known.
    ///
    /// # Returns
    /// The limits, unknown ones out of reach, or at their highest for the size of one session or run.
    pub fn without(self, unknown: &[SettingKey]) -> Self {
        let open = |key, value| {
            if unknown.contains(&key) {
                u32::MAX
            } else {
                value
            }
        };
        let highest = |key: SettingKey, value| match key.range() {
            Some((_, max)) if unknown.contains(&key) => max as u32,
            _ => value,
        };
        let Self { sessions, jobs } = self;
        Self {
            sessions: SessionLimits {
                days: open(SettingKey::SessionDays, sessions.days),
                count: open(SettingKey::SessionCount, sessions.count),
                session_mb: highest(SettingKey::SessionMegabytes, sessions.session_mb),
                total_mb: open(SettingKey::TotalMegabytes, sessions.total_mb),
            },
            jobs: JobLimits {
                runs_per_job: open(SettingKey::JobRuns, jobs.runs_per_job),
                days: open(SettingKey::JobDays, jobs.days),
                run_mb: highest(SettingKey::RunMegabytes, jobs.run_mb),
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PrivacySettings {
    pub redact: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpdateSettings {
    pub check: bool,
    pub channel: UpdateChannel,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub general: GeneralSettings,
    pub shell: ShellSettings,
    pub appearance: AppearanceSettings,
    pub font: FontSettings,
    pub cursor: CursorSettings,
    pub limits: LimitSettings,
    pub privacy: PrivacySettings,
    pub updates: UpdateSettings,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            general: GeneralSettings {
                language: LanguagePreference::System,
                click_sound: true,
            },
            shell: ShellSettings {
                default: String::new(),
                classic: Vec::new(),
                cmd_exit_codes: true,
            },
            appearance: AppearanceSettings {
                mode: ThemeMode::System,
                dark_theme: DARK_THEME.into(),
                light_theme: LIGHT_THEME.into(),
                compact_blocks: false,
            },
            font: FontSettings {
                family: terminal_font::FAMILY.into(),
                size: terminal_font::SIZE,
                line_height: terminal_font::LINE_HEIGHT,
                ligatures: false,
            },
            cursor: CursorSettings {
                terminal: CursorStyle::Block,
                editor: CursorStyle::Bar,
                blink: false,
            },
            limits: LimitSettings {
                sessions: SessionLimits {
                    days: 30,
                    count: 200,
                    session_mb: 10,
                    total_mb: 512,
                },
                jobs: JobLimits {
                    runs_per_job: 20,
                    days: 30,
                    run_mb: 10,
                },
            },
            privacy: PrivacySettings::default(),
            updates: UpdateSettings {
                check: true,
                channel: UpdateChannel::Auto,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SettingKey {
    Language,
    ClickSound,
    DefaultShell,
    ClassicShells,
    CmdExitCodes,
    Mode,
    DarkTheme,
    LightTheme,
    CompactBlocks,
    FontFamily,
    FontSize,
    LineHeight,
    Ligatures,
    TerminalCursor,
    EditorCursor,
    CursorBlink,
    SessionDays,
    SessionCount,
    SessionMegabytes,
    TotalMegabytes,
    JobRuns,
    JobDays,
    RunMegabytes,
    Redact,
    UpdateCheck,
    UpdateChannel,
}

impl SettingKey {
    pub const ALL: [SettingKey; 26] = [
        SettingKey::Language,
        SettingKey::ClickSound,
        SettingKey::DefaultShell,
        SettingKey::ClassicShells,
        SettingKey::CmdExitCodes,
        SettingKey::Mode,
        SettingKey::DarkTheme,
        SettingKey::LightTheme,
        SettingKey::CompactBlocks,
        SettingKey::FontFamily,
        SettingKey::FontSize,
        SettingKey::LineHeight,
        SettingKey::Ligatures,
        SettingKey::TerminalCursor,
        SettingKey::EditorCursor,
        SettingKey::CursorBlink,
        SettingKey::SessionDays,
        SettingKey::SessionCount,
        SettingKey::SessionMegabytes,
        SettingKey::TotalMegabytes,
        SettingKey::JobRuns,
        SettingKey::JobDays,
        SettingKey::RunMegabytes,
        SettingKey::Redact,
        SettingKey::UpdateCheck,
        SettingKey::UpdateChannel,
    ];

    /// Names the tables that hold the key, outermost first.
    ///
    /// # Returns
    /// Table names such as `["limits", "sessions"]`.
    pub fn table(self) -> &'static [&'static str] {
        match self {
            SettingKey::Language | SettingKey::ClickSound => &["general"],
            SettingKey::DefaultShell | SettingKey::ClassicShells | SettingKey::CmdExitCodes => {
                &["shell"]
            }
            SettingKey::Mode
            | SettingKey::DarkTheme
            | SettingKey::LightTheme
            | SettingKey::CompactBlocks => &["appearance"],
            SettingKey::FontFamily
            | SettingKey::FontSize
            | SettingKey::LineHeight
            | SettingKey::Ligatures => &["font"],
            SettingKey::TerminalCursor | SettingKey::EditorCursor | SettingKey::CursorBlink => {
                &["cursor"]
            }
            SettingKey::SessionDays
            | SettingKey::SessionCount
            | SettingKey::SessionMegabytes
            | SettingKey::TotalMegabytes => &[LIMITS_TABLE, "sessions"],
            SettingKey::JobRuns | SettingKey::JobDays | SettingKey::RunMegabytes => {
                &[LIMITS_TABLE, "jobs"]
            }
            SettingKey::Redact => &["privacy"],
            SettingKey::UpdateCheck | SettingKey::UpdateChannel => &["updates"],
        }
    }

    /// Names the key inside its table.
    ///
    /// # Returns
    /// The key name such as `size`.
    pub fn name(self) -> &'static str {
        match self {
            SettingKey::Language => "language",
            SettingKey::ClickSound => "click_sound",
            SettingKey::DefaultShell => "default",
            SettingKey::ClassicShells => "classic",
            SettingKey::CmdExitCodes => "cmd_exit_codes",
            SettingKey::Mode => "mode",
            SettingKey::DarkTheme => "dark_theme",
            SettingKey::LightTheme => "light_theme",
            SettingKey::CompactBlocks => "compact_blocks",
            SettingKey::FontFamily => "family",
            SettingKey::FontSize => "size",
            SettingKey::LineHeight => "line_height",
            SettingKey::Ligatures => "ligatures",
            SettingKey::TerminalCursor => "terminal",
            SettingKey::EditorCursor => "editor",
            SettingKey::CursorBlink => "blink",
            SettingKey::SessionDays | SettingKey::JobDays => "days",
            SettingKey::SessionCount => "count",
            SettingKey::SessionMegabytes => "session_mb",
            SettingKey::TotalMegabytes => "total_mb",
            SettingKey::JobRuns => "runs_per_job",
            SettingKey::RunMegabytes => "run_mb",
            SettingKey::Redact => "redact",
            SettingKey::UpdateCheck => "check",
            SettingKey::UpdateChannel => "channel",
        }
    }

    /// Writes the dotted path of the key.
    ///
    /// # Returns
    /// A path such as `limits.sessions.days`.
    pub fn path(self) -> String {
        let mut parts = self.table().to_vec();
        parts.push(self.name());
        parts.join(".")
    }

    /// Finds the key at a dotted path.
    ///
    /// # Arguments
    /// * `path` - A path such as `font.size`.
    ///
    /// # Returns
    /// The key, or `None` when no setting lives there.
    pub fn from_path(path: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|key| key.path() == path)
    }

    /// Tells whether the key limits what is stored.
    ///
    /// # Returns
    /// True for the keys under `limits`.
    pub fn is_limit(self) -> bool {
        self.table().first() == Some(&LIMITS_TABLE)
    }

    /// Names the kind of value the key holds.
    ///
    /// # Returns
    /// The kind its default value has.
    pub fn kind(self) -> ValueKind {
        match Settings::default().get(self).value() {
            SettingValue::Bool(_) => ValueKind::Bool,
            SettingValue::Integer(_) => ValueKind::Integer,
            SettingValue::Float(_) => ValueKind::Number,
            SettingValue::Text(_) => ValueKind::Text,
            SettingValue::List(_) => ValueKind::List,
        }
    }

    /// Gives the inclusive range of a numeric key.
    ///
    /// # Returns
    /// `(min, max)`, or `None` for keys that are not numbers.
    pub fn range(self) -> Option<(f64, f64)> {
        let range = match self {
            SettingKey::FontSize => (FONT_SIZE_MIN as f64, FONT_SIZE_MAX as f64),
            SettingKey::LineHeight => (LINE_HEIGHT_MIN as f64, LINE_HEIGHT_MAX as f64),
            SettingKey::SessionDays | SettingKey::JobDays => (1.0, 365.0),
            SettingKey::SessionCount => (1.0, 5000.0),
            SettingKey::SessionMegabytes | SettingKey::RunMegabytes => (1.0, 100.0),
            SettingKey::TotalMegabytes => (16.0, 8192.0),
            SettingKey::JobRuns => (1.0, 200.0),
            _ => return None,
        };
        Some(range)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum SettingValue {
    Bool(bool),
    Integer(i64),
    Float(f64),
    Text(String),
    List(Vec<String>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueKind {
    Bool,
    Integer,
    Number,
    Text,
    List,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SettingIssue {
    WrongType(ValueKind),
    OutOfRange { min: f64, max: f64 },
    UnknownChoice(&'static [&'static str]),
    EmptyText,
    BadEntry(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct SettingProblem {
    pub key: SettingKey,
    pub issue: SettingIssue,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SettingChange {
    Language(LanguagePreference),
    ClickSound(bool),
    DefaultShell(String),
    ClassicShells(Vec<String>),
    CmdExitCodes(bool),
    Mode(ThemeMode),
    DarkTheme(String),
    LightTheme(String),
    CompactBlocks(bool),
    FontFamily(String),
    FontSize(f32),
    LineHeight(f32),
    Ligatures(bool),
    TerminalCursor(CursorStyle),
    EditorCursor(CursorStyle),
    CursorBlink(bool),
    SessionDays(u32),
    SessionCount(u32),
    SessionMegabytes(u32),
    TotalMegabytes(u32),
    JobRuns(u32),
    JobDays(u32),
    RunMegabytes(u32),
    Redact(Vec<String>),
    UpdateCheck(bool),
    UpdateChannel(UpdateChannel),
}

impl SettingChange {
    /// Names the setting the change is for.
    ///
    /// # Returns
    /// The key.
    pub fn key(&self) -> SettingKey {
        match self {
            SettingChange::Language(_) => SettingKey::Language,
            SettingChange::ClickSound(_) => SettingKey::ClickSound,
            SettingChange::DefaultShell(_) => SettingKey::DefaultShell,
            SettingChange::ClassicShells(_) => SettingKey::ClassicShells,
            SettingChange::CmdExitCodes(_) => SettingKey::CmdExitCodes,
            SettingChange::Mode(_) => SettingKey::Mode,
            SettingChange::DarkTheme(_) => SettingKey::DarkTheme,
            SettingChange::LightTheme(_) => SettingKey::LightTheme,
            SettingChange::CompactBlocks(_) => SettingKey::CompactBlocks,
            SettingChange::FontFamily(_) => SettingKey::FontFamily,
            SettingChange::FontSize(_) => SettingKey::FontSize,
            SettingChange::LineHeight(_) => SettingKey::LineHeight,
            SettingChange::Ligatures(_) => SettingKey::Ligatures,
            SettingChange::TerminalCursor(_) => SettingKey::TerminalCursor,
            SettingChange::EditorCursor(_) => SettingKey::EditorCursor,
            SettingChange::CursorBlink(_) => SettingKey::CursorBlink,
            SettingChange::SessionDays(_) => SettingKey::SessionDays,
            SettingChange::SessionCount(_) => SettingKey::SessionCount,
            SettingChange::SessionMegabytes(_) => SettingKey::SessionMegabytes,
            SettingChange::TotalMegabytes(_) => SettingKey::TotalMegabytes,
            SettingChange::JobRuns(_) => SettingKey::JobRuns,
            SettingChange::JobDays(_) => SettingKey::JobDays,
            SettingChange::RunMegabytes(_) => SettingKey::RunMegabytes,
            SettingChange::Redact(_) => SettingKey::Redact,
            SettingChange::UpdateCheck(_) => SettingKey::UpdateCheck,
            SettingChange::UpdateChannel(_) => SettingKey::UpdateChannel,
        }
    }

    /// Converts the change to the plain value a settings file holds.
    ///
    /// # Returns
    /// The value to write.
    pub fn value(&self) -> SettingValue {
        match self {
            SettingChange::Language(preference) => {
                SettingValue::Text(language_id(*preference).into())
            }
            SettingChange::Mode(mode) => SettingValue::Text(mode_id(*mode).into()),
            SettingChange::TerminalCursor(style) | SettingChange::EditorCursor(style) => {
                SettingValue::Text(style.id().into())
            }
            SettingChange::DefaultShell(text)
            | SettingChange::DarkTheme(text)
            | SettingChange::LightTheme(text)
            | SettingChange::FontFamily(text) => SettingValue::Text(text.clone()),
            SettingChange::UpdateChannel(channel) => SettingValue::Text(channel.id().into()),
            SettingChange::ClickSound(on)
            | SettingChange::CmdExitCodes(on)
            | SettingChange::CompactBlocks(on)
            | SettingChange::Ligatures(on)
            | SettingChange::CursorBlink(on)
            | SettingChange::UpdateCheck(on) => SettingValue::Bool(*on),
            SettingChange::FontSize(number) | SettingChange::LineHeight(number) => {
                SettingValue::Float(round_hundredths(*number))
            }
            SettingChange::SessionDays(count)
            | SettingChange::SessionCount(count)
            | SettingChange::SessionMegabytes(count)
            | SettingChange::TotalMegabytes(count)
            | SettingChange::JobRuns(count)
            | SettingChange::JobDays(count)
            | SettingChange::RunMegabytes(count) => SettingValue::Integer(i64::from(*count)),
            SettingChange::ClassicShells(entries) | SettingChange::Redact(entries) => {
                SettingValue::List(entries.clone())
            }
        }
    }

    /// Reads and checks a value found in a settings file.
    ///
    /// # Arguments
    /// * `key` - The setting it was found under.
    /// * `value` - The plain value.
    ///
    /// # Returns
    /// The change to apply.
    ///
    /// # Errors
    /// Returns the problem when the value has the wrong type or is not allowed.
    pub fn read(key: SettingKey, value: &SettingValue) -> Result<Self, SettingProblem> {
        let problem = |issue| SettingProblem { key, issue };
        let change = match key {
            SettingKey::Language => {
                let text = expect_text(value).map_err(problem)?;
                Self::Language(
                    language_from_id(text)
                        .ok_or(problem(SettingIssue::UnknownChoice(&LANGUAGE_CHOICES)))?,
                )
            }
            SettingKey::Mode => {
                let text = expect_text(value).map_err(problem)?;
                Self::Mode(
                    mode_from_id(text)
                        .ok_or(problem(SettingIssue::UnknownChoice(&MODE_CHOICES)))?,
                )
            }
            SettingKey::TerminalCursor | SettingKey::EditorCursor => {
                let text = expect_text(value).map_err(problem)?;
                let style = CursorStyle::from_id(text)
                    .ok_or(problem(SettingIssue::UnknownChoice(&CURSOR_CHOICES)))?;
                if key == SettingKey::TerminalCursor {
                    Self::TerminalCursor(style)
                } else {
                    Self::EditorCursor(style)
                }
            }
            SettingKey::DefaultShell => {
                Self::DefaultShell(expect_text(value).map_err(problem)?.into())
            }
            SettingKey::ClassicShells => Self::ClassicShells(expect_list(value).map_err(problem)?),
            SettingKey::DarkTheme => Self::DarkTheme(expect_text(value).map_err(problem)?.into()),
            SettingKey::LightTheme => Self::LightTheme(expect_text(value).map_err(problem)?.into()),
            SettingKey::FontFamily => Self::FontFamily(expect_text(value).map_err(problem)?.into()),
            SettingKey::ClickSound => Self::ClickSound(expect_bool(value).map_err(problem)?),
            SettingKey::CmdExitCodes => Self::CmdExitCodes(expect_bool(value).map_err(problem)?),
            SettingKey::CompactBlocks => Self::CompactBlocks(expect_bool(value).map_err(problem)?),
            SettingKey::Ligatures => Self::Ligatures(expect_bool(value).map_err(problem)?),
            SettingKey::CursorBlink => Self::CursorBlink(expect_bool(value).map_err(problem)?),
            SettingKey::FontSize => Self::FontSize(expect_number(value).map_err(problem)? as f32),
            SettingKey::LineHeight => {
                Self::LineHeight(expect_number(value).map_err(problem)? as f32)
            }
            SettingKey::SessionDays => Self::SessionDays(expect_count(key, value)?),
            SettingKey::SessionCount => Self::SessionCount(expect_count(key, value)?),
            SettingKey::SessionMegabytes => Self::SessionMegabytes(expect_count(key, value)?),
            SettingKey::TotalMegabytes => Self::TotalMegabytes(expect_count(key, value)?),
            SettingKey::JobRuns => Self::JobRuns(expect_count(key, value)?),
            SettingKey::JobDays => Self::JobDays(expect_count(key, value)?),
            SettingKey::RunMegabytes => Self::RunMegabytes(expect_count(key, value)?),
            SettingKey::Redact => Self::Redact(expect_list(value).map_err(problem)?),
            SettingKey::UpdateCheck => Self::UpdateCheck(expect_bool(value).map_err(problem)?),
            SettingKey::UpdateChannel => {
                let text = expect_text(value).map_err(problem)?;
                Self::UpdateChannel(
                    UpdateChannel::from_id(text)
                        .ok_or(problem(SettingIssue::UnknownChoice(&CHANNEL_CHOICES)))?,
                )
            }
        };
        match change.problem() {
            Some(found) => Err(found),
            None => Ok(change),
        }
    }

    /// Checks the change against the setting's rules.
    ///
    /// # Returns
    /// The first rule it breaks, or `None`.
    pub fn problem(&self) -> Option<SettingProblem> {
        let key = self.key();
        let issue = match self {
            SettingChange::DarkTheme(text)
            | SettingChange::LightTheme(text)
            | SettingChange::FontFamily(text) => {
                text.trim().is_empty().then_some(SettingIssue::EmptyText)
            }
            SettingChange::FontSize(number) | SettingChange::LineHeight(number) => {
                outside(key, f64::from(*number))
            }
            SettingChange::SessionDays(count)
            | SettingChange::SessionCount(count)
            | SettingChange::SessionMegabytes(count)
            | SettingChange::TotalMegabytes(count)
            | SettingChange::JobRuns(count)
            | SettingChange::JobDays(count)
            | SettingChange::RunMegabytes(count) => outside(key, f64::from(*count)),
            SettingChange::Redact(entries) => entries
                .iter()
                .find(|entry| redact_entry_problem(entry))
                .map(|entry| SettingIssue::BadEntry(entry.clone())),
            _ => None,
        };
        issue.map(|issue| SettingProblem { key, issue })
    }
}

impl Settings {
    /// Applies one change, leaving every other setting as it was.
    ///
    /// # Arguments
    /// * `change` - The new value of one setting.
    pub fn apply(&mut self, change: SettingChange) {
        match change {
            SettingChange::Language(value) => self.general.language = value,
            SettingChange::ClickSound(value) => self.general.click_sound = value,
            SettingChange::DefaultShell(value) => self.shell.default = value,
            SettingChange::ClassicShells(value) => self.shell.classic = value,
            SettingChange::CmdExitCodes(value) => self.shell.cmd_exit_codes = value,
            SettingChange::Mode(value) => self.appearance.mode = value,
            SettingChange::DarkTheme(value) => self.appearance.dark_theme = value,
            SettingChange::LightTheme(value) => self.appearance.light_theme = value,
            SettingChange::CompactBlocks(value) => self.appearance.compact_blocks = value,
            SettingChange::FontFamily(value) => self.font.family = value,
            SettingChange::FontSize(value) => self.font.size = value,
            SettingChange::LineHeight(value) => self.font.line_height = value,
            SettingChange::Ligatures(value) => self.font.ligatures = value,
            SettingChange::TerminalCursor(value) => self.cursor.terminal = value,
            SettingChange::EditorCursor(value) => self.cursor.editor = value,
            SettingChange::CursorBlink(value) => self.cursor.blink = value,
            SettingChange::SessionDays(value) => self.limits.sessions.days = value,
            SettingChange::SessionCount(value) => self.limits.sessions.count = value,
            SettingChange::SessionMegabytes(value) => self.limits.sessions.session_mb = value,
            SettingChange::TotalMegabytes(value) => self.limits.sessions.total_mb = value,
            SettingChange::JobRuns(value) => self.limits.jobs.runs_per_job = value,
            SettingChange::JobDays(value) => self.limits.jobs.days = value,
            SettingChange::RunMegabytes(value) => self.limits.jobs.run_mb = value,
            SettingChange::Redact(value) => self.privacy.redact = value,
            SettingChange::UpdateCheck(value) => self.updates.check = value,
            SettingChange::UpdateChannel(value) => self.updates.channel = value,
        }
    }

    /// Reads the current value of one setting as a change.
    ///
    /// # Arguments
    /// * `key` - The setting.
    ///
    /// # Returns
    /// A change that would set the value it has now.
    pub fn get(&self, key: SettingKey) -> SettingChange {
        match key {
            SettingKey::Language => SettingChange::Language(self.general.language),
            SettingKey::ClickSound => SettingChange::ClickSound(self.general.click_sound),
            SettingKey::DefaultShell => SettingChange::DefaultShell(self.shell.default.clone()),
            SettingKey::ClassicShells => SettingChange::ClassicShells(self.shell.classic.clone()),
            SettingKey::CmdExitCodes => SettingChange::CmdExitCodes(self.shell.cmd_exit_codes),
            SettingKey::Mode => SettingChange::Mode(self.appearance.mode),
            SettingKey::DarkTheme => SettingChange::DarkTheme(self.appearance.dark_theme.clone()),
            SettingKey::LightTheme => {
                SettingChange::LightTheme(self.appearance.light_theme.clone())
            }
            SettingKey::CompactBlocks => {
                SettingChange::CompactBlocks(self.appearance.compact_blocks)
            }
            SettingKey::FontFamily => SettingChange::FontFamily(self.font.family.clone()),
            SettingKey::FontSize => SettingChange::FontSize(self.font.size),
            SettingKey::LineHeight => SettingChange::LineHeight(self.font.line_height),
            SettingKey::Ligatures => SettingChange::Ligatures(self.font.ligatures),
            SettingKey::TerminalCursor => SettingChange::TerminalCursor(self.cursor.terminal),
            SettingKey::EditorCursor => SettingChange::EditorCursor(self.cursor.editor),
            SettingKey::CursorBlink => SettingChange::CursorBlink(self.cursor.blink),
            SettingKey::SessionDays => SettingChange::SessionDays(self.limits.sessions.days),
            SettingKey::SessionCount => SettingChange::SessionCount(self.limits.sessions.count),
            SettingKey::SessionMegabytes => {
                SettingChange::SessionMegabytes(self.limits.sessions.session_mb)
            }
            SettingKey::TotalMegabytes => {
                SettingChange::TotalMegabytes(self.limits.sessions.total_mb)
            }
            SettingKey::JobRuns => SettingChange::JobRuns(self.limits.jobs.runs_per_job),
            SettingKey::JobDays => SettingChange::JobDays(self.limits.jobs.days),
            SettingKey::RunMegabytes => SettingChange::RunMegabytes(self.limits.jobs.run_mb),
            SettingKey::Redact => SettingChange::Redact(self.privacy.redact.clone()),
            SettingKey::UpdateCheck => SettingChange::UpdateCheck(self.updates.check),
            SettingKey::UpdateChannel => SettingChange::UpdateChannel(self.updates.channel),
        }
    }

    /// Checks every setting against its rules.
    ///
    /// # Returns
    /// One problem per broken setting.
    pub fn problems(&self) -> Vec<SettingProblem> {
        SettingKey::ALL
            .into_iter()
            .filter_map(|key| self.get(key).problem())
            .collect()
    }

    /// Lists the settings whose values differ from another set.
    ///
    /// # Arguments
    /// * `other` - The settings to compare with.
    ///
    /// # Returns
    /// The keys that differ, in declaration order.
    pub fn differences(&self, other: &Settings) -> Vec<SettingKey> {
        SettingKey::ALL
            .into_iter()
            .filter(|key| self.get(*key) != other.get(*key))
            .collect()
    }
}

/// Tells whether a redaction entry is unusable: too short or spanning lines.
///
/// # Arguments
/// * `entry` - The entry; a trailing `*` marks a prefix.
///
/// # Returns
/// True when the entry must be refused.
pub fn redact_entry_problem(entry: &str) -> bool {
    let text = entry.strip_suffix('*').unwrap_or(entry);
    text.chars().count() < MIN_REDACT_CHARS || text.chars().any(char::is_control)
}

/// Names a language preference as the settings file writes it.
///
/// # Arguments
/// * `preference` - System or a fixed language.
///
/// # Returns
/// `system`, `en` or `es`.
pub fn language_id(preference: LanguagePreference) -> &'static str {
    match preference {
        LanguagePreference::System => "system",
        LanguagePreference::Fixed(Language::En) => "en",
        LanguagePreference::Fixed(Language::Es) => "es",
    }
}

/// Reads a language preference from its settings file name.
///
/// # Arguments
/// * `id` - `system`, `en` or `es`.
///
/// # Returns
/// The preference, or `None` for any other text.
fn language_from_id(id: &str) -> Option<LanguagePreference> {
    match id {
        "system" => Some(LanguagePreference::System),
        "en" => Some(LanguagePreference::Fixed(Language::En)),
        "es" => Some(LanguagePreference::Fixed(Language::Es)),
        _ => None,
    }
}

/// Names a theme mode as the settings file writes it.
///
/// # Arguments
/// * `mode` - System, dark or light.
///
/// # Returns
/// `system`, `dark` or `light`.
pub fn mode_id(mode: ThemeMode) -> &'static str {
    match mode {
        ThemeMode::System => "system",
        ThemeMode::Dark => "dark",
        ThemeMode::Light => "light",
    }
}

/// Reads a theme mode from its settings file name.
///
/// # Arguments
/// * `id` - `system`, `dark` or `light`.
///
/// # Returns
/// The mode, or `None` for any other text.
fn mode_from_id(id: &str) -> Option<ThemeMode> {
    match id {
        "system" => Some(ThemeMode::System),
        "dark" => Some(ThemeMode::Dark),
        "light" => Some(ThemeMode::Light),
        _ => None,
    }
}

/// Reads a text value.
///
/// # Arguments
/// * `value` - A plain value.
///
/// # Returns
/// The text it holds.
///
/// # Errors
/// Returns `WrongType` for any other kind of value.
fn expect_text(value: &SettingValue) -> Result<&str, SettingIssue> {
    match value {
        SettingValue::Text(text) => Ok(text),
        _ => Err(SettingIssue::WrongType(ValueKind::Text)),
    }
}

/// Reads a boolean value.
///
/// # Arguments
/// * `value` - A plain value.
///
/// # Returns
/// The boolean it holds.
///
/// # Errors
/// Returns `WrongType` for any other kind of value.
fn expect_bool(value: &SettingValue) -> Result<bool, SettingIssue> {
    match value {
        SettingValue::Bool(on) => Ok(*on),
        _ => Err(SettingIssue::WrongType(ValueKind::Bool)),
    }
}

/// Reads a number, whole or not.
///
/// # Arguments
/// * `value` - A plain value.
///
/// # Returns
/// The number it holds, whole or not.
///
/// # Errors
/// Returns `WrongType` for any other kind of value.
fn expect_number(value: &SettingValue) -> Result<f64, SettingIssue> {
    match value {
        SettingValue::Integer(number) => Ok(*number as f64),
        SettingValue::Float(number) if number.is_finite() => Ok(*number),
        _ => Err(SettingIssue::WrongType(ValueKind::Number)),
    }
}

/// Reads a whole number inside the key's range.
///
/// # Arguments
/// * `key` - The setting, for its range.
/// * `value` - A plain value.
///
/// # Returns
/// The whole number it holds, inside the key's range.
///
/// # Errors
/// Returns `WrongType` for anything but an integer and `OutOfRange` outside the range.
fn expect_count(key: SettingKey, value: &SettingValue) -> Result<u32, SettingProblem> {
    let problem = |issue| SettingProblem { key, issue };
    let SettingValue::Integer(number) = value else {
        return Err(problem(SettingIssue::WrongType(ValueKind::Integer)));
    };
    if let Some(issue) = outside(key, *number as f64) {
        return Err(problem(issue));
    }
    u32::try_from(*number).map_err(|_| problem(SettingIssue::WrongType(ValueKind::Integer)))
}

/// Reads a list of texts.
///
/// # Arguments
/// * `value` - A plain value.
///
/// # Returns
/// The texts of a list, without duplicates, in their first order.
///
/// # Errors
/// Returns `WrongType` for any other kind of value.
fn expect_list(value: &SettingValue) -> Result<Vec<String>, SettingIssue> {
    let SettingValue::List(entries) = value else {
        return Err(SettingIssue::WrongType(ValueKind::List));
    };
    let mut unique: Vec<String> = Vec::new();
    for entry in entries {
        if !unique.contains(entry) {
            unique.push(entry.clone());
        }
    }
    Ok(unique)
}

/// Checks a number against the key's range.
///
/// # Arguments
/// * `key` - A numeric setting.
/// * `number` - The value.
///
/// # Returns
/// `OutOfRange` when the number is outside the key's range, `None` otherwise.
fn outside(key: SettingKey, number: f64) -> Option<SettingIssue> {
    let (min, max) = key.range()?;
    (!(min..=max).contains(&number)).then_some(SettingIssue::OutOfRange { min, max })
}

/// Rounds a decimal setting for writing.
///
/// # Arguments
/// * `number` - A setting value.
///
/// # Returns
/// The value rounded to two decimals, so `1.15` stays `1.15` in the file.
fn round_hundredths(number: f32) -> f64 {
    (f64::from(number) * 100.0).round() / 100.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_what_rustle_used_before_settings() {
        let settings = Settings::default();
        assert_eq!(settings.general.language, LanguagePreference::System);
        assert!(settings.general.click_sound);
        assert_eq!(settings.appearance.mode, ThemeMode::System);
        assert_eq!(settings.font.family, "JetBrains Mono");
        assert_eq!(settings.font.size, 13.0);
        assert_eq!(settings.font.line_height, 1.25);
        assert!(!settings.font.ligatures);
        assert_eq!(settings.cursor.terminal, CursorStyle::Block);
        assert_eq!(settings.cursor.editor, CursorStyle::Bar);
        assert!(!settings.cursor.blink);
        assert_eq!(
            settings.limits.sessions,
            SessionLimits {
                days: 30,
                count: 200,
                session_mb: 10,
                total_mb: 512
            }
        );
        assert_eq!(
            settings.limits.jobs,
            JobLimits {
                runs_per_job: 20,
                days: 30,
                run_mb: 10
            }
        );
        assert!(settings.privacy.redact.is_empty());
    }

    #[test]
    fn an_unknown_limit_is_out_of_reach_and_leaves_the_others() {
        let limits = Settings::default().limits;
        assert_eq!(limits.without(&[]), limits);
        let mut expected = limits;
        expected.sessions.days = u32::MAX;
        expected.jobs.run_mb = 100;
        assert_eq!(
            limits.without(&[SettingKey::SessionDays, SettingKey::RunMegabytes]),
            expected
        );
        let all: Vec<SettingKey> = SettingKey::ALL
            .into_iter()
            .filter(|key| key.is_limit())
            .collect();
        assert_eq!(all.len(), 7);
        assert_eq!(
            limits.without(&all),
            LimitSettings {
                sessions: SessionLimits {
                    days: u32::MAX,
                    count: u32::MAX,
                    session_mb: 100,
                    total_mb: u32::MAX
                },
                jobs: JobLimits {
                    runs_per_job: u32::MAX,
                    days: u32::MAX,
                    run_mb: 100
                }
            }
        );
    }

    #[test]
    fn every_key_has_a_unique_path_that_reads_back() {
        let mut paths: Vec<String> = SettingKey::ALL.iter().map(|key| key.path()).collect();
        for key in SettingKey::ALL {
            assert_eq!(SettingKey::from_path(&key.path()), Some(key));
        }
        assert_eq!(SettingKey::FontSize.path(), "font.size");
        assert_eq!(SettingKey::JobDays.path(), "limits.jobs.days");
        paths.sort();
        paths.dedup();
        assert_eq!(paths.len(), SettingKey::ALL.len());
        assert_eq!(SettingKey::from_path("font.colour"), None);
    }

    #[test]
    fn every_current_value_writes_and_reads_back_the_same() {
        let mut settings = Settings::default();
        settings.privacy.redact = vec!["sk_live_*".into(), "hunter22".into()];
        settings.appearance.mode = ThemeMode::Light;
        settings.general.language = LanguagePreference::Fixed(Language::Es);
        for key in SettingKey::ALL {
            let change = settings.get(key);
            assert_eq!(change.key(), key);
            assert_eq!(SettingChange::read(key, &change.value()), Ok(change));
        }
    }

    #[test]
    fn apply_touches_only_its_own_key() {
        for key in SettingKey::ALL {
            let mut changed = Settings::default();
            let change = match key {
                SettingKey::FontSize => SettingChange::FontSize(20.0),
                SettingKey::Redact => SettingChange::Redact(vec!["abc".into()]),
                _ => SettingChange::read(key, &alternative(key)).unwrap(),
            };
            changed.apply(change);
            assert_eq!(
                changed.differences(&Settings::default()),
                vec![key],
                "{key:?}"
            );
        }
    }

    fn alternative(key: SettingKey) -> SettingValue {
        match Settings::default().get(key).value() {
            SettingValue::Bool(on) => SettingValue::Bool(!on),
            SettingValue::Integer(_) => SettingValue::Integer(key.range().unwrap().0 as i64),
            SettingValue::Float(_) => SettingValue::Float(key.range().unwrap().1),
            SettingValue::Text(text) => SettingValue::Text(match key {
                SettingKey::Language => "es".into(),
                SettingKey::Mode => "dark".into(),
                SettingKey::TerminalCursor | SettingKey::EditorCursor => "underline".into(),
                SettingKey::UpdateChannel => "prerelease".into(),
                _ => format!("{text} 2"),
            }),
            SettingValue::List(_) => SettingValue::List(vec!["abc".into()]),
        }
    }

    #[test]
    fn range_edges_are_inclusive() {
        let read = |key, number: i64| SettingChange::read(key, &SettingValue::Integer(number));
        assert!(read(SettingKey::SessionDays, 1).is_ok());
        assert!(read(SettingKey::SessionDays, 365).is_ok());
        assert_eq!(
            read(SettingKey::SessionDays, 0),
            Err(SettingProblem {
                key: SettingKey::SessionDays,
                issue: SettingIssue::OutOfRange {
                    min: 1.0,
                    max: 365.0
                }
            })
        );
        assert!(read(SettingKey::TotalMegabytes, 16).is_ok());
        assert!(read(SettingKey::TotalMegabytes, 15).is_err());
        assert!(read(SettingKey::TotalMegabytes, 8193).is_err());
        assert!(read(SettingKey::SessionCount, -1).is_err());
        let size =
            |number: f64| SettingChange::read(SettingKey::FontSize, &SettingValue::Float(number));
        assert_eq!(size(8.0), Ok(SettingChange::FontSize(8.0)));
        assert_eq!(size(32.0), Ok(SettingChange::FontSize(32.0)));
        assert!(size(7.99).is_err());
        assert!(size(f64::NAN).is_err());
        assert_eq!(
            SettingChange::read(SettingKey::FontSize, &SettingValue::Integer(14)),
            Ok(SettingChange::FontSize(14.0))
        );
        let height =
            |number: f64| SettingChange::read(SettingKey::LineHeight, &SettingValue::Float(number));
        assert!(height(1.0).is_ok());
        assert!(height(2.0).is_ok());
        assert!(height(2.01).is_err());
    }

    #[test]
    fn wrong_types_and_unknown_choices_name_what_was_expected() {
        let issue = |key, value| SettingChange::read(key, &value).unwrap_err().issue;
        assert_eq!(
            issue(SettingKey::ClickSound, SettingValue::Text("yes".into())),
            SettingIssue::WrongType(ValueKind::Bool)
        );
        assert_eq!(
            issue(SettingKey::SessionDays, SettingValue::Float(3.0)),
            SettingIssue::WrongType(ValueKind::Integer)
        );
        assert_eq!(
            issue(SettingKey::FontSize, SettingValue::Text("13".into())),
            SettingIssue::WrongType(ValueKind::Number)
        );
        assert_eq!(
            issue(SettingKey::Redact, SettingValue::Text("abc".into())),
            SettingIssue::WrongType(ValueKind::List)
        );
        assert_eq!(
            issue(SettingKey::Mode, SettingValue::Text("Dark".into())),
            SettingIssue::UnknownChoice(&MODE_CHOICES)
        );
        assert_eq!(
            issue(SettingKey::Language, SettingValue::Text("fr".into())),
            SettingIssue::UnknownChoice(&LANGUAGE_CHOICES)
        );
        assert_eq!(
            issue(SettingKey::EditorCursor, SettingValue::Text("beam".into())),
            SettingIssue::UnknownChoice(&CURSOR_CHOICES)
        );
        assert_eq!(
            issue(SettingKey::FontFamily, SettingValue::Text("  ".into())),
            SettingIssue::EmptyText
        );
    }

    #[test]
    fn redaction_entries_need_two_characters_on_one_line() {
        assert!(!redact_entry_problem("ab"));
        assert!(!redact_entry_problem("sk_*"));
        assert!(!redact_entry_problem("ñé"));
        assert!(redact_entry_problem("a"));
        assert!(redact_entry_problem("a*"));
        assert!(redact_entry_problem("*"));
        assert!(redact_entry_problem(""));
        assert!(redact_entry_problem("two\nlines"));
        let list = SettingValue::List(vec!["abc".into(), "abc".into(), "def*".into()]);
        assert_eq!(
            SettingChange::read(SettingKey::Redact, &list),
            Ok(SettingChange::Redact(vec!["abc".into(), "def*".into()]))
        );
        let bad = SettingValue::List(vec!["abc".into(), "x".into()]);
        assert_eq!(
            SettingChange::read(SettingKey::Redact, &bad)
                .unwrap_err()
                .issue,
            SettingIssue::BadEntry("x".into())
        );
    }

    #[test]
    fn each_key_knows_the_kind_of_value_it_holds() {
        assert_eq!(SettingKey::ClickSound.kind(), ValueKind::Bool);
        assert_eq!(SettingKey::SessionDays.kind(), ValueKind::Integer);
        assert_eq!(SettingKey::FontSize.kind(), ValueKind::Number);
        assert_eq!(SettingKey::Mode.kind(), ValueKind::Text);
        assert_eq!(SettingKey::Redact.kind(), ValueKind::List);
    }

    #[test]
    fn decimals_are_written_rounded_to_hundredths() {
        assert_eq!(
            SettingChange::LineHeight(1.15).value(),
            SettingValue::Float(1.15)
        );
        assert_eq!(
            SettingChange::FontSize(13.0).value(),
            SettingValue::Float(13.0)
        );
    }
}
