use crate::platform::Platform;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Language {
    En,
    Es,
}

impl Language {
    pub const ALL: [Language; 2] = [Language::En, Language::Es];

    /// Picks the first supported language from the system's ordered preferences.
    ///
    /// # Arguments
    /// * `preferred` - BCP 47 tags such as `es-CO` or `en-US`, most preferred first.
    ///
    /// # Returns
    /// The first supported language, or English.
    pub fn from_preferred(preferred: &[String]) -> Self {
        preferred
            .iter()
            .find_map(|tag| Self::from_tag(tag))
            .unwrap_or(Language::En)
    }

    /// Maps a BCP 47 tag to a supported language by its primary subtag.
    ///
    /// # Arguments
    /// * `tag` - A language tag such as `es-419`.
    ///
    /// # Returns
    /// The language, or `None` when unsupported.
    pub fn from_tag(tag: &str) -> Option<Self> {
        let primary = tag.split(['-', '_']).next()?.to_ascii_lowercase();
        match primary.as_str() {
            "en" => Some(Language::En),
            "es" => Some(Language::Es),
            _ => None,
        }
    }

    /// Returns the language name written in that language.
    ///
    /// # Returns
    /// "English" or "Español".
    pub fn native_name(self) -> &'static str {
        match self {
            Language::En => "English",
            Language::Es => "Español",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum LanguagePreference {
    #[default]
    System,
    Fixed(Language),
}

impl LanguagePreference {
    /// Resolves the preference against the system language list.
    ///
    /// # Arguments
    /// * `preferred` - The system's ordered language tags.
    ///
    /// # Returns
    /// The language to display.
    pub fn resolve(self, preferred: &[String]) -> Language {
        match self {
            LanguagePreference::System => Language::from_preferred(preferred),
            LanguagePreference::Fixed(language) => language,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Text {
    AppName,
    TabSessions,
    TabJobs,
    TabControl,
    TabAlias,
    SessionsEmptyTitle,
    SessionsEmptyBody,
    JobsEmptyTitle,
    JobsEmptyBody,
    ControlEmptyTitle,
    ControlEmptyBody,
    AliasEmptyTitle,
    AliasEmptyBody,
    NewSession,
    NewIncognitoSession,
    HistoryUnavailable,
    OtherCopyUnreachable,
    PurgeWhileOpen,
    ForeignConsole,
    LimitedShell,
    CmdLineTooLong,
    CmdLinesLeft,
    NewJob,
    NewHost,
    NewAlias,
    Search,
    PaneWelcomeTitle,
    PaneWelcomeBody,
    ToggleSidebar,
    MenuApp,
    MenuFile,
    MenuEdit,
    MenuView,
    MenuWindow,
    Quit,
    CloseWindow,
    Minimize,
    MaximizeWindow,
    RestoreWindow,
    AppMenu,
    OpenAppMenu,
    FullScreen,
    AltGrWarning,
    AdministratorMark,
    Appearance,
    AppearanceSystem,
    AppearanceDark,
    AppearanceLight,
    LanguageMenu,
    LanguageSystem,
    ClickSound,
    ComponentGallery,
    Cut,
    Copy,
    Paste,
    SelectAll,
    Undo,
    Redo,
    Buttons,
    Inputs,
    Lists,
    Overlays,
    Typography,
    Colors,
    Primary,
    Secondary,
    Ghost,
    Danger,
    Disabled,
    Small,
    Cancel,
    Delete,
    Rename,
    Duplicate,
    Name,
    NamePlaceholder,
    Command,
    CommandPlaceholder,
    EnableFeature,
    ShowMenu,
    ShowModal,
    ShowToast,
    ModalTitle,
    ModalBody,
    ToastSaved,
    ToastFailed,
    TooltipHint,
    ScrollHint,
    Running,
    Stopped,
    Failed,
    Connected,
    Close,
    ComingSoon,
    Layout,
    ShowSidebar,
    HideSidebar,
    CloseSession,
    ClearBuffer,
    ZoomIn,
    ZoomOut,
    ActualSize,
    FrameStats,
    SessionEnded,
    ExitCode,
    Restart,
    SpawnFailed,
    OpenLink,
    CopyLink,
    CopyCommand,
    CopyOutput,
    MenuTerminal,
    SearchHistory,
    NoMatches,
    SuggestionsOn,
    SuggestionsOff,
    SplitRight,
    SplitDown,
    ClosePane,
    SelectPaneLeft,
    SelectPaneRight,
    SelectPaneAbove,
    SelectPaneBelow,
    OpenSessions,
    SessionHistory,
    Pin,
    Unpin,
    Incognito,
    IncognitoOn,
    IncognitoOff,
    IncognitoTitle,
    IncognitoBody,
    TurnOn,
    SessionOptions,
    DeleteAll,
    DeleteSessionTitle,
    DeleteSessionBody,
    DeleteAllTitle,
    DeleteFailed,
    StorageUsed,
    NewSessionOptions,
    OpenSession,
    OpenFailed,
    ResetAllData,
    ResetTitle,
    ResetBody,
    ResetConfirm,
    NothingToRemove,
    RustleAliases,
    ShellAliases,
    EditAlias,
    Description,
    AliasNamePlaceholder,
    AliasCommandPlaceholder,
    DescriptionPlaceholder,
    Save,
    Back,
    Edit,
    TypeInTerminal,
    AliasOptions,
    DeleteAliasTitle,
    DeleteAliasBody,
    DiscardTitle,
    DiscardBody,
    Discard,
    Copied,
    AliasSaveFailed,
    AliasReadFailed,
    AliasesOutdated,
    Retry,
    AliasEmptyName,
    AliasNameTooLong,
    AliasReservedWord,
    AliasDuplicate,
    AliasEmptyCommand,
    AliasCommandTooLong,
    AliasOneLine,
    AliasDescriptionTooLong,
    OtherTerminals,
    SetUp,
    RcTitle,
    RcBody,
    Apply,
    NotNow,
    RcAddedByYou,
    RcCreatesFile,
    CopyLine,
    RcEditFailed,
    RcUpdated,
    AliasShells,
    AliasNoShell,
    RcReadOnly,
    RcIsLink,
    RcUnanswered,
    RcOtherEncoding,
    RcByHand,
    PolicyBlocked,
    PolicyCommand,
    PolicyOrganization,
    AliasesStillWork,
    JobOptions,
    RunJob,
    EditJob,
    DeleteJobTitle,
    DeleteJobBody,
    NeverRun,
    JobSteps,
    JobShell,
    JobProgramsHint,
    AddStep,
    IfItFails,
    PolicyStop,
    PolicyContinue,
    PolicyRetry,
    RetryTimes,
    MoveUp,
    MoveDown,
    RemoveStep,
    JobVariables,
    JobVariablesHint,
    DefaultValue,
    SecretVariable,
    SecretHint,
    JobFolder,
    JobFolderPlaceholder,
    JobEnvironment,
    AddEnvVar,
    RemoveEnvVar,
    EnvNamePlaceholder,
    EnvValuePlaceholder,
    JobRunIn,
    ModeVisible,
    ModeBackground,
    SummaryVisible,
    SummaryBackground,
    JobNamePlaceholder,
    StepPlaceholder,
    JobSaveFailed,
    JobDeleteFailed,
    JobsReadFailed,
    JobRuns,
    NoRunsYet,
    JobSchedule,
    WithFailures,
    Paused,
    RunAgain,
    PauseRun,
    ResumeRun,
    StopRun,
    OpenRun,
    RunStarting,
    RunStopping,
    Succeeded,
    RunStopped,
    CouldNotStart,
    Interrupted,
    Skipped,
    PlayBody,
    SecretNotSaved,
    ShortSecret,
    StopJobTitle,
    StopAndClose,
    KeepRunning,
    QuitRunningTitle,
    StopAndQuit,
    DeleteRunningJobBody,
    EnvNotCaptured,
    RunStartFailed,
    RunHistory,
    ClearRuns,
    ClearRunsTitle,
    DeleteRunTitle,
    DeleteRunBody,
    RunDeleteFailed,
    RunLogFailed,
    RunOptions,
    TriggerManual,
    TriggerScheduled,
    SkipClosed,
    SkipAsleep,
    SkipBusy,
    OutputNotKept,
    OutputMissing,
    StepNotRun,
    ScheduleOff,
    ScheduleEvery,
    ScheduleCron,
    UnitMinutes,
    UnitHours,
    UnitDays,
    CronHint,
    NextRun,
    CronPlaceholder,
    Connect,
    Disconnect,
    Dismiss,
    EditHost,
    HostOptions,
    AuthAgent,
    AuthKey,
    AuthPassword,
    Passphrase,
    SecretStoredMark,
    HostsReadFailed,
    HostSaveFailed,
    HostDeleteFailed,
    HostSecretSaveFailed,
    HostSecretRemoveFailed,
    DeleteHostTitle,
    HostNamePlaceholder,
    HostAddress,
    HostAddressPlaceholder,
    HostUser,
    HostPort,
    Authentication,
    IdentityFile,
    IdentityPlaceholder,
    IdentityMissing,
    ChooseFile,
    ChooseKeyPrompt,
    AgentHint,
    AgentOff,
    SecretSavedPlaceholder,
    SecretOptionalPlaceholder,
    SecretKeychainHint,
    RemoveSaved,
    KeepSaved,
    SecretWillBeRemoved,
    SecretStale,
    CopyHasNoSecret,
    JumpHost,
    JumpNone,
    SaveOutput,
    SaveOutputOffHint,
    SaveOutputOnHint,
    WaitingForKeychain,
    Connecting,
    WaitingForYou,
    Disconnected,
    ConnectionFailed,
    ConnectionEnded,
    SshNotStarted,
    SshMissing,
    Reconnect,
    HostsSection,
    HostDeleted,
    DisconnectTitle,
    DisconnectAndClose,
    DisconnectDeleteTitle,
    DisconnectAndDelete,
    ConnectionsClosed,
    QuitBusyTitle,
    SaveInKeychain,
    ReplaceSaved,
    AnswerNotAccepted,
    SavedNotAccepted,
    SavedMissing,
    HostKeyTitle,
    TrustAndConnect,
    SshAsks,
    Allow,
    ShowAnswer,
    NothingSaved,
    Continue,
    ConfigSection,
    CopyToRustle,
    CopyAlias,
    RemoteOutputNotKept,
    RememberInKeychain,
    SecretKeptHint,
    SecretValuePlaceholder,
    JobSecretSaveFailed,
    JobSecretRemoveFailed,
    Settings,
    SettingsWindowTitle,
    SystemOption,
    SectionGeneral,
    SectionData,
    LanguageDescription,
    ClickSoundDescription,
    CommandPrompt,
    DefaultShell,
    DefaultShellDescription,
    ShellBlocksDescription,
    CmdExitCodes,
    CmdExitCodesDescription,
    AppearanceMode,
    AppearanceModeDescription,
    SettingsFolder,
    SettingsFolderDescription,
    RevealInFinder,
    ResetDescription,
    ResetButton,
    ResetAllDataLabel,
    SettingsProblemsTitle,
    RevealFile,
    ReadAgain,
    SectionFont,
    FontFamily,
    FontFamilyDescription,
    FontSizeLabel,
    LineHeight,
    LineHeightDescription,
    Ligatures,
    LigaturesDescription,
    FontPreview,
    SearchFonts,
    NotInstalled,
    CompactBlocks,
    CompactBlocksDescription,
    TerminalCursor,
    TerminalCursorDescription,
    EditorCursor,
    EditorCursorDescription,
    CursorBlock,
    CursorBar,
    CursorUnderline,
    CursorBlink,
    CursorBlinkDescription,
    SectionThemes,
    DarkTheme,
    DarkThemeDescription,
    LightTheme,
    LightThemeDescription,
    NewTheme,
    NewThemeName,
    ImportWarpTheme,
    ImportPrompt,
    BuiltInTheme,
    ThemeInUse,
    ThemeCopy,
    EditTheme,
    ThemePreviewNote,
    ThemeBackground,
    ThemeForeground,
    ThemeAccent,
    TerminalColors,
    TerminalColorsDescription,
    StatusColors,
    StatusColorsDescription,
    ShowAdvanced,
    StatusSuccess,
    StatusWarning,
    StatusError,
    StatusInfo,
    Hue,
    Saturation,
    Lightness,
    HexColor,
    DeleteThemeTitle,
    DeleteThemeBody,
    ThemeProblemsTitle,
    ImportFailedTitle,
    ImportNotesTitle,
    ThemeFileTooBig,
    SectionKeyboard,
    SearchCommands,
    NoCommandsFound,
    AddShortcut,
    ResetShortcut,
    ResetAllShortcuts,
    ResetAllShortcutsTitle,
    ResetAllShortcutsBody,
    ResetAllShortcutsConfirm,
    PressShortcut,
    RecordingHelp,
    ShortcutNeedsModifier,
    ReplaceShortcut,
    NoShortcut,
    KeymapProblemsTitle,
    SectionLimits,
    SectionPrivacy,
    LimitsSessionsTitle,
    LimitsSessionsNote,
    LimitsJobsTitle,
    LimitsJobsNote,
    SessionDaysLabel,
    SessionDaysDescription,
    SessionCountLabel,
    SessionCountDescription,
    SessionSizeLabel,
    SessionSizeDescription,
    TotalSizeLabel,
    TotalSizeDescription,
    JobRunsLabel,
    JobRunsDescription,
    JobDaysLabel,
    JobDaysDescription,
    RunSizeLabel,
    RunSizeDescription,
    UnitMegabytes,
    LowerLimitTitle,
    LowerLimitConfirm,
    PrivacyIntro,
    RedactTitle,
    RedactHint,
    RedactPlaceholder,
    RedactAdd,
    RedactRemove,
    RedactEmpty,
    RedactTooShort,
    RedactDuplicate,
    JobStoreUnavailable,
    HostStoreUnavailable,
    JobGone,
    RunGone,
    HostGone,
    MenuServices,
    UpdatesSection,
    CheckForUpdates,
    UpdateNow,
    RestartToUpdate,
    CheckNow,
    SkipVersion,
    WhatsNew,
    UpToDate,
    UpdateChecking,
    UpdateVerifying,
    UpdateCheckLabel,
    UpdateCheckDescription,
    UpdateChannelLabel,
    UpdateChannelDescription,
    ChannelAuto,
    ChannelStable,
    ChannelPrerelease,
    UpdateVersionLabel,
    UpdateManualTitle,
    UpdateManualHint,
    ReasonNotBundled,
    ReasonTranslocated,
    ReasonReadOnly,
    ReasonNotWritable,
    ReasonNotOfficial,
    ProblemOffline,
    ProblemRateLimited,
    ProblemFeedUnreadable,
    ProblemDownloadFailed,
    ProblemSizeMismatch,
    ProblemChecksumMismatch,
    ProblemBadSignature,
    ProblemWrongApp,
    ProblemWrongVersion,
    ProblemNotNewer,
    ProblemNoSpace,
    ProblemStageFailed,
    ProblemInstallFailed,
    ProblemFilesInUse,
    BuiltinRulesTitle,
    BuiltinRulesDescription,
    RuleAws,
    RuleGithub,
    RuleSlack,
    RuleJwt,
    RuleBearer,
    RuleUrlPassword,
    RulePrivateKey,
    RuleAssignment,
    CategoryApp,
    CategorySessions,
    CategoryPanes,
    CategorySidebar,
    CategoryTerminal,
    CategoryView,
    CategoryWindow,
    ShowSessionsTab,
    ShowJobsTab,
    ShowControlTab,
    ShowAliasTab,
    ScrollPageUp,
    ScrollPageDown,
    ScrollToTop,
    ScrollToBottom,
}

/// Returns the user-facing string for a key in a language, in the words of a system.
///
/// # Arguments
/// * `platform` - The system the text is shown on.
/// * `language` - The display language.
/// * `key` - The text key.
///
/// # Returns
/// The translated string.
pub fn text(platform: Platform, language: Language, key: Text) -> &'static str {
    let own = match platform {
        Platform::MacOs => None,
        Platform::Windows => windows(language, key),
    };
    own.unwrap_or_else(|| match language {
        Language::En => english(key),
        Language::Es => spanish(key),
    })
}

/// Returns what Windows says instead of a catalog entry that names something of macOS.
///
/// # Arguments
/// * `language` - The display language.
/// * `key` - The text key.
///
/// # Returns
/// The string, or `None` when both systems share the entry.
fn windows(language: Language, key: Text) -> Option<&'static str> {
    let (en, es) = match key {
        Text::MenuView => ("View", "Ver"),
        Text::ToggleSidebar => ("Toggle Sidebar", "Alternar barra lateral"),
        Text::IncognitoBody => (
            "Rustle deletes what it saved for this session and stops saving it. Windows may keep restore points that still contain it, usually for about 3 days and up to 60 days with System Restore. Your shell may still keep its own history of commands.",
            "Rustle borra lo que guardó de esta sesión y deja de guardarla. Windows puede conservar puntos de restauración que aún lo contengan, normalmente unos 3 días y hasta 60 días con Restaurar sistema. Tu shell puede seguir guardando su propio historial de comandos.",
        ),
        Text::DeleteSessionBody => (
            "Rustle removes its commands and output from this PC. Windows may keep restore points that still contain them, usually for about 3 days and up to 60 days with System Restore. Your shell's own history of commands is not deleted.",
            "Rustle borra de este equipo sus comandos y su salida. Windows puede conservar puntos de restauración que aún los contengan, normalmente unos 3 días y hasta 60 días con Restaurar sistema. El historial de comandos propio de tu shell no se borra.",
        ),
        Text::ResetBody => (
            "Rustle closes every session and removes your session history, jobs and their runs, SSH hosts, saved passwords and secrets, aliases, settings, themes, logs and downloaded updates from this PC. It also takes its line out of your shell's startup files, and quits. Windows may keep restore points that still contain them, usually for about 3 days and up to 60 days with System Restore.",
            "Rustle cierra todas las sesiones y borra de este equipo tu historial de sesiones, tus tareas y sus ejecuciones, tus hosts SSH, las contraseñas y los secretos guardados, tus alias, tus ajustes, tus temas, los registros y las actualizaciones descargadas. También quita su línea de los archivos de inicio de tu shell y se cierra. Windows puede conservar puntos de restauración que aún los contengan, normalmente unos 3 días y hasta 60 días con Restaurar sistema.",
        ),
        Text::RcBody => (
            "Rustle adds this line at the end of your shell's startup file, so Windows Terminal and other apps load your aliases too. Turn a file off to take the line out.",
            "Rustle agrega esta línea al final del archivo de inicio de tu shell, así Windows Terminal y otras apps también cargan tus alias. Desactiva un archivo para quitar la línea.",
        ),
        Text::AliasSaveFailed => (
            "Rustle couldn't save aliases.toml",
            "Rustle no pudo guardar aliases.toml",
        ),
        Text::AliasReadFailed => (
            "Rustle couldn't read your aliases",
            "Rustle no pudo leer tus alias",
        ),
        Text::DeleteAliasBody => (
            "Rustle removes it from your aliases. Open sessions in Rustle stop using it at their next command, other terminals in a new shell.",
            "Rustle lo quita de tus alias. Las sesiones abiertas de Rustle dejan de usarlo en su siguiente comando; las demás terminales, al abrir un shell nuevo.",
        ),
        Text::DeleteRunBody => (
            "Rustle removes this run and its output from this PC.",
            "Rustle borra de este equipo esta ejecución y su salida.",
        ),
        Text::SkipAsleep => ("The PC was asleep", "El equipo estaba suspendido"),
        Text::SecretStoredMark => (
            "Saved in Credential Manager",
            "Guardado en el Administrador de credenciales",
        ),
        Text::HostSecretRemoveFailed => (
            "The host was saved, but its old secret is still in Credential Manager",
            "El host se guardó, pero su secreto anterior sigue en el Administrador de credenciales",
        ),
        Text::SecretSavedPlaceholder => (
            "Saved in Credential Manager — leave empty to keep it",
            "Ya está guardado — déjalo vacío para conservarlo",
        ),
        Text::SecretKeychainHint => (
            "Saved in Windows Credential Manager. Encrypted for your Windows user; other programs you run can read it.",
            "Se guarda en el Administrador de credenciales de Windows. Está cifrado para tu usuario; otros programas que ejecutes pueden leerlo.",
        ),
        Text::WaitingForKeychain => (
            "Waiting for Credential Manager…",
            "Esperando al Administrador de credenciales…",
        ),
        Text::SaveInKeychain => (
            "Save in Credential Manager",
            "Guardar en el Administrador de credenciales",
        ),
        Text::SavedMissing => (
            "The saved secret is no longer in Credential Manager",
            "El secreto guardado ya no está en el Administrador de credenciales",
        ),
        Text::RememberInKeychain => (
            "Remember in Credential Manager",
            "Recordar en el Administrador de credenciales",
        ),
        Text::SecretKeptHint => (
            "Saved in Windows Credential Manager. Encrypted for your Windows user; other programs you run can read it. Runs use it without asking.",
            "Se guarda en el Administrador de credenciales de Windows. Está cifrado para tu usuario; otros programas que ejecutes pueden leerlo. Las ejecuciones lo usan sin preguntar.",
        ),
        Text::JobVariablesHint => (
            "Asked for each time the job runs. To write {{name}} as it is, use {{{{name}}}}.",
            "Se piden cada vez que la tarea se ejecuta. Para escribir {{name}} tal cual, usa {{{{name}}}}.",
        ),
        Text::JobSecretRemoveFailed => (
            "The job was saved, but its old secret is still in Credential Manager",
            "La tarea se guardó, pero su secreto anterior sigue en el Administrador de credenciales",
        ),
        Text::ClickSoundDescription => (
            "A soft click on buttons, tabs and lists",
            "Un clic suave en botones, pestañas y listas",
        ),
        Text::AppearanceModeDescription => (
            "System follows Windows; Dark and Light stay as chosen",
            "Sistema sigue a Windows; Oscura y Clara se quedan como se eligen",
        ),
        Text::RevealInFinder => (
            "Show in File Explorer",
            "Mostrar en el Explorador de archivos",
        ),
        Text::RevealFile => ("Show File", "Mostrar archivo"),
        Text::FontFamilyDescription => (
            "Monospaced fonts installed on this PC; JetBrains Mono comes with Rustle",
            "Fuentes monoespaciadas instaladas en este equipo; JetBrains Mono viene con Rustle",
        ),
        Text::CursorBlinkDescription => (
            "Stays still while Windows' animation effects are off",
            "Queda fijo mientras los efectos de animación de Windows estén desactivados",
        ),
        Text::DeleteThemeBody => (
            "Its file is removed from this PC. If it is in use, Rustle goes back to the built-in theme.",
            "Se borra su archivo de este equipo. Si está en uso, Rustle vuelve al tema incluido.",
        ),
        Text::RecordingHelp => (
            "Esc cancels · Backspace removes it",
            "Esc cancela · Retroceso lo quita",
        ),
        Text::ShortcutNeedsModifier => (
            "Use Ctrl or Alt, or a function key",
            "Usa Ctrl o Alt, o una tecla de función",
        ),
        Text::ReasonTranslocated => (
            "Rustle is running from a temporary folder. Move it to a folder of its own and open it again.",
            "Rustle se ejecuta desde una carpeta temporal. Muévelo a una carpeta propia y vuelve a abrirlo.",
        ),
        Text::ReasonReadOnly => (
            "The disk Rustle runs from can't swap its files safely. Copy Rustle to this PC first.",
            "El disco donde está Rustle no permite cambiar sus archivos de forma segura. Copia Rustle antes a este equipo.",
        ),
        Text::UpdateManualHint => (
            "Close Rustle and run this command in Windows PowerShell:",
            "Cierra Rustle y ejecuta este comando en Windows PowerShell:",
        ),
        Text::ReasonNotOfficial => (
            "This copy wasn't built by Rustle's release process, so it doesn't update itself.",
            "Esta copia no salió del proceso de publicación de Rustle, así que no se actualiza sola.",
        ),
        Text::ReasonNotBundled => (
            "Some of Rustle's files are missing from its folder.",
            "Faltan archivos en la carpeta de Rustle.",
        ),
        _ => return None,
    };
    Some(match language {
        Language::En => en,
        Language::Es => es,
    })
}

/// Returns the English catalog entry for a key.
///
/// # Arguments
/// * `key` - The text key.
///
/// # Returns
/// The English string.
fn english(key: Text) -> &'static str {
    match key {
        Text::AppName => "Rustle",
        Text::TabSessions => "Sessions",
        Text::TabJobs => "Jobs",
        Text::TabControl => "Control",
        Text::TabAlias => "Alias",
        Text::SessionsEmptyTitle => "No sessions yet",
        Text::SessionsEmptyBody => "Open a terminal session to start working.",
        Text::JobsEmptyTitle => "No jobs yet",
        Text::JobsEmptyBody => "Save commands you run often and launch them with one click.",
        Text::ControlEmptyTitle => "No hosts yet",
        Text::ControlEmptyBody => "Add an SSH host to connect to it from here.",
        Text::AliasEmptyTitle => "No aliases yet",
        Text::AliasEmptyBody => "Create shortcuts for long commands.",
        Text::NewSession => "New session",
        Text::NewIncognitoSession => "New Incognito Session",
        Text::HistoryUnavailable => "Session history is unavailable, so sessions won't be saved",
        Text::OtherCopyUnreachable => {
            "Rustle is already open, but this copy cannot reach it. It may be running as administrator. Close it and try again."
        }
        Text::PurgeWhileOpen => "Rustle is open. Close it and run this again; nothing was removed.",
        Text::ForeignConsole => {
            "The console program that comes with Rustle is missing or was blocked, so Windows' own is used: sessions are plain terminals and text may look wrong after resizing"
        }
        Text::LimitedShell => {
            "This computer restricts PowerShell, so the session is a plain terminal without blocks"
        }
        Text::CmdLineTooLong => {
            "Command Prompt takes about 8,000 characters in a line, so nothing was run"
        }
        Text::CmdLinesLeft => {
            "The lines that were waiting did not run. They will be in the editor when it comes back"
        }
        Text::NewJob => "New job",
        Text::NewHost => "New host",
        Text::NewAlias => "New alias",
        Text::Search => "Search",
        Text::PaneWelcomeTitle => "Welcome to Rustle",
        Text::PaneWelcomeBody => "Open a session to start working.",
        Text::ToggleSidebar => "Toggle Sidebar",
        Text::MenuApp => "Rustle",
        Text::MenuFile => "File",
        Text::MenuEdit => "Edit",
        Text::MenuView => "View",
        Text::MenuWindow => "Window",
        Text::Quit => "Quit Rustle",
        Text::CloseWindow => "Close Window",
        Text::Minimize => "Minimize",
        Text::MaximizeWindow => "Maximize",
        Text::RestoreWindow => "Restore",
        Text::AppMenu => "Menu",
        Text::OpenAppMenu => "Open Menu",
        Text::FullScreen => "Full Screen",
        Text::AdministratorMark => "Administrator",
        Text::AltGrWarning => "types a character on some keyboards; use another one",
        Text::Appearance => "Appearance",
        Text::AppearanceSystem => "Use System Setting",
        Text::AppearanceDark => "Dark",
        Text::AppearanceLight => "Light",
        Text::LanguageMenu => "Language",
        Text::LanguageSystem => "Use System Language",
        Text::ClickSound => "Click Sound",
        Text::ComponentGallery => "Component Gallery",
        Text::Cut => "Cut",
        Text::Copy => "Copy",
        Text::Paste => "Paste",
        Text::SelectAll => "Select All",
        Text::Undo => "Undo",
        Text::Redo => "Redo",
        Text::Buttons => "Buttons",
        Text::Inputs => "Inputs",
        Text::Lists => "Lists",
        Text::Overlays => "Overlays",
        Text::Typography => "Typography",
        Text::Colors => "Colors",
        Text::Primary => "Primary",
        Text::Secondary => "Secondary",
        Text::Ghost => "Ghost",
        Text::Danger => "Danger",
        Text::Disabled => "Disabled",
        Text::Small => "Small",
        Text::Cancel => "Cancel",
        Text::Delete => "Delete",
        Text::Rename => "Rename",
        Text::Duplicate => "Duplicate",
        Text::Name => "Name",
        Text::NamePlaceholder => "e.g. Production API",
        Text::Command => "Command",
        Text::CommandPlaceholder => "e.g. npm run dev",
        Text::EnableFeature => "Enable notifications",
        Text::ShowMenu => "Show menu",
        Text::ShowModal => "Show dialog",
        Text::ShowToast => "Show toast",
        Text::ModalTitle => "Delete this job?",
        Text::ModalBody => "The job and its history will be removed. This cannot be undone.",
        Text::ToastSaved => "Changes saved",
        Text::ToastFailed => "Could not connect to the host",
        Text::TooltipHint => "Hover to see a tooltip",
        Text::ScrollHint => "Scroll to see the scrollbar",
        Text::Running => "Running",
        Text::Stopped => "Stopped",
        Text::Failed => "Failed",
        Text::Connected => "Connected",
        Text::Close => "Close",
        Text::ComingSoon => "Coming in a later version",
        Text::Layout => "Layout",
        Text::ShowSidebar => "Show sidebar",
        Text::HideSidebar => "Hide sidebar",
        Text::CloseSession => "Close Session",
        Text::ClearBuffer => "Clear Buffer",
        Text::ZoomIn => "Bigger",
        Text::ZoomOut => "Smaller",
        Text::ActualSize => "Default Size",
        Text::FrameStats => "Frame Stats",
        Text::SessionEnded => "Session ended",
        Text::ExitCode => "exit code",
        Text::Restart => "Restart",
        Text::SpawnFailed => "Couldn't start the shell",
        Text::OpenLink => "Open Link",
        Text::CopyLink => "Copy Link",
        Text::CopyCommand => "Copy Command",
        Text::CopyOutput => "Copy Output",
        Text::MenuTerminal => "Terminal",
        Text::SearchHistory => "Search history",
        Text::NoMatches => "No matches",
        Text::SuggestionsOn => "Suggestions on (click to turn off)",
        Text::SuggestionsOff => "Suggestions off (click to turn on)",
        Text::SplitRight => "Split Right",
        Text::SplitDown => "Split Down",
        Text::ClosePane => "Close Pane",
        Text::SelectPaneLeft => "Select Pane on the Left",
        Text::SelectPaneRight => "Select Pane on the Right",
        Text::SelectPaneAbove => "Select Pane Above",
        Text::SelectPaneBelow => "Select Pane Below",
        Text::OpenSessions => "Open",
        Text::SessionHistory => "History",
        Text::Pin => "Pin",
        Text::Unpin => "Unpin",
        Text::Incognito => "Incognito",
        Text::IncognitoOn => "Turn On Incognito",
        Text::IncognitoOff => "Turn Off Incognito",
        Text::IncognitoTitle => "Turn on incognito?",
        Text::IncognitoBody => {
            "Rustle deletes what it saved for this session and stops saving it. macOS may keep local Time Machine snapshots for up to about 24 hours. Your shell may still keep its own history of commands."
        }
        Text::TurnOn => "Turn On",
        Text::SessionOptions => "Session Options",
        Text::DeleteAll => "Delete All…",
        Text::DeleteSessionTitle => "Delete this session?",
        Text::DeleteSessionBody => {
            "Rustle removes its commands and output from this Mac. macOS may keep local Time Machine snapshots for up to about 24 hours. Your shell's own history of commands is not deleted."
        }
        Text::DeleteAllTitle => "Delete all history?",
        Text::DeleteFailed => "Rustle could not delete everything; try again",
        Text::StorageUsed => "Storage",
        Text::NewSessionOptions => "New Session Options",
        Text::OpenSession => "Open",
        Text::OpenFailed => "Rustle could not open this session",
        Text::ResetAllData => "Reset and Remove All Data…",
        Text::ResetTitle => "Remove all of Rustle's data?",
        Text::ResetBody => {
            "Rustle closes every session and removes your session history, jobs and their runs, SSH hosts, saved passwords and secrets, aliases, settings, themes, logs and downloaded updates from this Mac. It also takes its line out of your shell's startup files, and quits. macOS may keep local Time Machine snapshots for up to about 24 hours."
        }
        Text::ResetConfirm => "Remove and Quit",
        Text::NothingToRemove => "Nothing to remove",
        Text::RustleAliases => "Rustle aliases",
        Text::ShellAliases => "From your shell",
        Text::EditAlias => "Edit alias",
        Text::Description => "Description (optional)",
        Text::AliasNamePlaceholder => "e.g. gs",
        Text::AliasCommandPlaceholder => "e.g. git status",
        Text::DescriptionPlaceholder => "What it does",
        Text::Save => "Save",
        Text::Back => "Back",
        Text::Edit => "Edit",
        Text::TypeInTerminal => "Type in terminal",
        Text::AliasOptions => "Alias options",
        Text::DeleteAliasTitle => "Delete this alias?",
        Text::DeleteAliasBody => {
            "Rustle removes it from aliases.sh. Open sessions in Rustle stop using it at their next command, other terminals in a new shell."
        }
        Text::DiscardTitle => "Discard changes?",
        Text::DiscardBody => "What you changed in this form is lost.",
        Text::Discard => "Discard",
        Text::Copied => "Copied",
        Text::AliasSaveFailed => "Rustle couldn't save aliases.sh",
        Text::AliasReadFailed => "Rustle couldn't read aliases.sh",
        Text::AliasesOutdated => "A shell still has the old aliases",
        Text::Retry => "Retry",
        Text::AliasEmptyName => "Give it a name",
        Text::AliasNameTooLong => "Use at most 64 characters",
        Text::AliasReservedWord => "This is a shell keyword",
        Text::AliasDuplicate => "Another Rustle alias has this name",
        Text::AliasEmptyCommand => "Write the command it runs",
        Text::AliasCommandTooLong => "Use at most 4096 bytes",
        Text::AliasOneLine => "Use a single line",
        Text::AliasDescriptionTooLong => "Use at most 200 bytes",
        Text::OtherTerminals => "Other terminals",
        Text::SetUp => "Set up…",
        Text::RcTitle => "Use your aliases in other terminals",
        Text::RcBody => {
            "Rustle adds this line at the end of your shell's startup file, so Terminal, iTerm and other apps load aliases.sh too. Turn a file off to take the line out."
        }
        Text::Apply => "Apply",
        Text::NotNow => "Not now",
        Text::RcAddedByYou => "Added by you; Rustle leaves it alone",
        Text::RcCreatesFile => "The file will be created",
        Text::CopyLine => "Copy line",
        Text::RcEditFailed => {
            "Rustle couldn't change this file. Copy the line and paste it at the end yourself."
        }
        Text::RcUpdated => "Startup files updated",
        Text::AliasShells => "Works in",
        Text::AliasNoShell => "Choose at least one shell",
        Text::RcReadOnly => "The file is read-only, so Rustle leaves it alone",
        Text::RcIsLink => "The file is a link, so Rustle leaves it alone",
        Text::RcUnanswered => "The folder of this file does not answer",
        Text::RcOtherEncoding => {
            "Rustle can't keep the encoding of this file, so it leaves it alone"
        }
        Text::RcByHand => "Add the line yourself:",
        Text::PolicyBlocked => "Blocked by Windows policy",
        Text::PolicyCommand => {
            "PowerShell does not run your profile here. To allow it, run this yourself:"
        }
        Text::PolicyOrganization => {
            "PowerShell does not run your profile here, and only your organization can change that."
        }
        Text::AliasesStillWork => "Your aliases work in Rustle's own terminals either way.",
        Text::JobOptions => "Job options",
        Text::RunJob => "Run",
        Text::EditJob => "Edit job",
        Text::DeleteJobTitle => "Delete this job?",
        Text::DeleteJobBody => "The job, its run history and the secrets saved for it are removed.",
        Text::NeverRun => "Never run",
        Text::JobSteps => "Steps",
        Text::JobShell => "Shell",
        Text::JobProgramsHint => {
            "When a step ends, the programs it left in its console close within about 5 seconds. The ones with a window of their own stay open, such as those opened with start or Start-Process. Stop also closes those of the step that is running."
        }
        Text::AddStep => "Add step",
        Text::IfItFails => "If it fails",
        Text::PolicyStop => "Stop",
        Text::PolicyContinue => "Continue",
        Text::PolicyRetry => "Retry",
        Text::RetryTimes => "times",
        Text::MoveUp => "Move up",
        Text::MoveDown => "Move down",
        Text::RemoveStep => "Remove step",
        Text::JobVariables => "Variables",
        Text::JobVariablesHint => "Asked for each time the job runs.",
        Text::DefaultValue => "Default",
        Text::SecretVariable => "Secret",
        Text::SecretHint => "Asked every time and never saved.",
        Text::JobFolder => "Folder",
        Text::JobFolderPlaceholder => "Home folder",
        Text::JobEnvironment => "Environment",
        Text::AddEnvVar => "Add variable",
        Text::RemoveEnvVar => "Remove variable",
        Text::EnvNamePlaceholder => "NAME",
        Text::EnvValuePlaceholder => "value",
        Text::JobRunIn => "Run in",
        Text::ModeVisible => "A session",
        Text::ModeBackground => "Background",
        Text::SummaryVisible => "Opens a session",
        Text::SummaryBackground => "Runs in the background",
        Text::JobNamePlaceholder => "Deploy staging",
        Text::StepPlaceholder => "npm run build",
        Text::JobSaveFailed => "Could not save the job",
        Text::JobDeleteFailed => "Could not delete the job",
        Text::JobsReadFailed => "Could not read the jobs",
        Text::JobRuns => "Runs",
        Text::NoRunsYet => "No runs yet",
        Text::JobSchedule => "Schedule",
        Text::WithFailures => "Finished with failures",
        Text::Paused => "Paused",
        Text::RunAgain => "Run again",
        Text::PauseRun => "Pause",
        Text::ResumeRun => "Resume",
        Text::StopRun => "Stop",
        Text::OpenRun => "Open",
        Text::RunStarting => "Starting…",
        Text::RunStopping => "Stopping…",
        Text::Succeeded => "Succeeded",
        Text::RunStopped => "Stopped",
        Text::CouldNotStart => "Couldn't start",
        Text::Interrupted => "Interrupted",
        Text::Skipped => "Skipped",
        Text::PlayBody => "Fill in the values for this run.",
        Text::SecretNotSaved => "Secret · not saved",
        Text::ShortSecret => "Shorter than 4 characters, so the log won't hide it",
        Text::StopJobTitle => "Stop the job?",
        Text::StopAndClose => "Stop and close",
        Text::KeepRunning => "Keep running",
        Text::QuitRunningTitle => "Stop running jobs?",
        Text::StopAndQuit => "Stop and quit",
        Text::DeleteRunningJobBody => {
            "This job is running. Rustle stops it, then deletes the job, its run history and the secrets saved for it."
        }
        Text::EnvNotCaptured => {
            "Rustle couldn't read your shell's environment, so this run uses Rustle's own."
        }
        Text::RunStartFailed => "Could not start the job",
        Text::RunHistory => "History",
        Text::ClearRuns => "Clear…",
        Text::ClearRunsTitle => "Clear this job's history?",
        Text::DeleteRunTitle => "Delete this run?",
        Text::DeleteRunBody => "Rustle removes this run and its output from this Mac.",
        Text::RunDeleteFailed => "Couldn't delete from the run history",
        Text::RunLogFailed => "Couldn't open this run's log",
        Text::RunOptions => "Run options",
        Text::TriggerManual => "Manual",
        Text::TriggerScheduled => "Scheduled",
        Text::SkipClosed => "Rustle was closed",
        Text::SkipAsleep => "The Mac was asleep",
        Text::SkipBusy => "The previous run was still going",
        Text::OutputNotKept => "Earlier output was not kept: this run reached its size limit",
        Text::OutputMissing => "No output was kept for this step",
        Text::StepNotRun => "This step did not run",
        Text::ScheduleOff => "Off",
        Text::ScheduleEvery => "Every",
        Text::ScheduleCron => "Cron",
        Text::UnitMinutes => "minutes",
        Text::UnitHours => "hours",
        Text::UnitDays => "days",
        Text::CronHint => {
            "minute · hour · day · month · weekday, e.g. 0 9 * * 1-5 runs weekdays at 09:00"
        }
        Text::NextRun => "Next run",
        Text::CronPlaceholder => "0 9 * * 1-5",
        Text::Connect => "Connect",
        Text::Disconnect => "Disconnect",
        Text::Dismiss => "Dismiss",
        Text::EditHost => "Edit host",
        Text::HostOptions => "Host options",
        Text::AuthAgent => "Agent",
        Text::AuthKey => "Key",
        Text::AuthPassword => "Password",
        Text::Passphrase => "Passphrase",
        Text::SecretStoredMark => "Saved in your Keychain",
        Text::HostsReadFailed => "Couldn't read the hosts",
        Text::HostSaveFailed => "Couldn't save the host",
        Text::HostDeleteFailed => "Couldn't delete the host",
        Text::HostSecretSaveFailed => "The host was saved, but not its secret",
        Text::HostSecretRemoveFailed => {
            "The host was saved, but its old secret is still in the Keychain"
        }
        Text::DeleteHostTitle => "Delete this host?",
        Text::HostNamePlaceholder => "Production server",
        Text::HostAddress => "Host",
        Text::HostAddressPlaceholder => "example.com, 192.168.1.10 or an alias",
        Text::HostUser => "User",
        Text::HostPort => "Port",
        Text::Authentication => "Authentication",
        Text::IdentityFile => "Identity file",
        Text::IdentityPlaceholder => "~/.ssh/id_ed25519",
        Text::IdentityMissing => "There is no file at this path yet",
        Text::ChooseFile => "Choose…",
        Text::ChooseKeyPrompt => "Choose",
        Text::AgentHint => "Uses your SSH agent, your default keys and ~/.ssh/config",
        Text::AgentOff => {
            "The SSH agent of Windows is off, so ssh uses your default keys and ~/.ssh/config. Keys in Pageant are not used"
        }
        Text::SecretSavedPlaceholder => "Saved in your Keychain — leave empty to keep it",
        Text::SecretOptionalPlaceholder => "Optional — ssh asks for it when you connect",
        Text::SecretKeychainHint => "Stored only in your macOS Keychain",
        Text::RemoveSaved => "Remove",
        Text::KeepSaved => "Keep",
        Text::SecretWillBeRemoved => "The saved secret will be removed when you save",
        Text::SecretStale => "The saved secret no longer applies and will be removed when you save",
        Text::CopyHasNoSecret => "The copy has no saved secret",
        Text::JumpHost => "Jump host",
        Text::JumpNone => "None",
        Text::SaveOutput => "Save output",
        Text::SaveOutputOffHint => "Off: nothing about these sessions is kept",
        Text::SaveOutputOnHint => "On: these sessions are kept in your history",
        Text::WaitingForKeychain => "Waiting for the Keychain…",
        Text::Connecting => "Connecting…",
        Text::WaitingForYou => "Waiting for you",
        Text::Disconnected => "Disconnected",
        Text::ConnectionFailed => "Connection failed",
        Text::ConnectionEnded => "Ended",
        Text::SshNotStarted => "ssh could not start",
        Text::SshMissing => {
            "The SSH client of Windows is not installed. Add it in Settings → System → Optional features → OpenSSH Client"
        }
        Text::Reconnect => "Reconnect",
        Text::HostsSection => "Hosts",
        Text::HostDeleted => "This host was deleted",
        Text::DisconnectTitle => "Disconnect and close?",
        Text::DisconnectAndClose => "Disconnect and close",
        Text::DisconnectDeleteTitle => "Disconnect and delete?",
        Text::DisconnectAndDelete => "Disconnect and delete",
        Text::ConnectionsClosed => "Its open connections are closed.",
        Text::QuitBusyTitle => "Stop what is running?",
        Text::SaveInKeychain => "Save in Keychain",
        Text::ReplaceSaved => "Replace the saved one",
        Text::AnswerNotAccepted => "Not accepted — try again",
        Text::SavedNotAccepted => "The saved one was not accepted",
        Text::SavedMissing => "The saved secret is no longer in the Keychain",
        Text::HostKeyTitle => "Trust this host?",
        Text::TrustAndConnect => "Trust and connect",
        Text::SshAsks => "ssh asks",
        Text::Allow => "Allow",
        Text::ShowAnswer => "Show",
        Text::NothingSaved => "This answer is never saved",
        Text::Continue => "Continue",
        Text::ConfigSection => "From ~/.ssh/config",
        Text::CopyToRustle => "Copy to Rustle",
        Text::CopyAlias => "Copy Alias",
        Text::RemoteOutputNotKept => "Remote output is not kept",
        Text::RememberInKeychain => "Remember in Keychain",
        Text::SecretKeptHint => "Kept in your Keychain; runs use it without asking.",
        Text::SecretValuePlaceholder => "Secret value",
        Text::JobSecretSaveFailed => "The job was saved, but not its secret",
        Text::JobSecretRemoveFailed => {
            "The job was saved, but its old secret is still in the Keychain"
        }
        Text::Settings => "Settings…",
        Text::SettingsWindowTitle => "Settings",
        Text::SystemOption => "System",
        Text::SectionGeneral => "General",
        Text::SectionData => "Data",
        Text::LanguageDescription => "The language of Rustle's windows and menus",
        Text::ClickSoundDescription => {
            "A soft click on buttons, tabs and lists; silent while macOS sound effects are off"
        }
        Text::CommandPrompt => "Command Prompt",
        Text::DefaultShell => "Default shell",
        Text::DefaultShellDescription => {
            "New sessions open with it. The arrow beside + opens the others"
        }
        Text::ShellBlocksDescription => {
            "Each command in its own block, typed in Rustle's editor. Off, new sessions are plain terminals"
        }
        Text::CmdExitCodes => "Exit codes in Command Prompt",
        Text::CmdExitCodesDescription => {
            "Rustle sends a hidden line after each command to learn if it failed. Off, blocks have no code"
        }
        Text::AppearanceMode => "Mode",
        Text::AppearanceModeDescription => "System follows macOS; Dark and Light stay as chosen",
        Text::SettingsFolder => "Settings Folder",
        Text::SettingsFolderDescription => {
            "Holds config.toml; changes made there are read when Rustle comes to the front"
        }
        Text::RevealInFinder => "Reveal in Finder",
        Text::ResetDescription => {
            "Removes your session history, jobs, SSH hosts, saved passwords and secrets, aliases, settings, themes and logs, then quits; asks first"
        }
        Text::ResetButton => "Reset…",
        Text::ResetAllDataLabel => "Reset and Remove All Data",
        Text::SettingsProblemsTitle => "Some settings couldn't be used",
        Text::RevealFile => "Reveal File",
        Text::ReadAgain => "Read Again",
        Text::SectionFont => "Font",
        Text::FontFamily => "Family",
        Text::FontFamilyDescription => {
            "Monospaced fonts installed on this Mac; JetBrains Mono comes with Rustle"
        }
        Text::FontSizeLabel => "Size",
        Text::LineHeight => "Line Height",
        Text::LineHeightDescription => "Space between terminal lines, as a multiple of the size",
        Text::Ligatures => "Ligatures",
        Text::LigaturesDescription => "Joins pairs such as -> and != when the font has them",
        Text::FontPreview => "Preview",
        Text::SearchFonts => "Search fonts",
        Text::NotInstalled => "not installed",
        Text::CompactBlocks => "Compact Blocks",
        Text::CompactBlocksDescription => "No blank line between commands",
        Text::TerminalCursor => "Terminal Cursor",
        Text::TerminalCursorDescription => "Programs such as vim can still choose their own",
        Text::EditorCursor => "Command Editor Cursor",
        Text::EditorCursorDescription => "The caret where you type commands",
        Text::CursorBlock => "Block",
        Text::CursorBar => "Bar",
        Text::CursorUnderline => "Underline",
        Text::CursorBlink => "Blinking Cursor",
        Text::CursorBlinkDescription => "Stays still while Reduce Motion is on",
        Text::SectionThemes => "Themes",
        Text::DarkTheme => "Dark Theme",
        Text::DarkThemeDescription => "Used while the mode is dark",
        Text::LightTheme => "Light Theme",
        Text::LightThemeDescription => "Used while the mode is light",
        Text::NewTheme => "New Theme",
        Text::NewThemeName => "My Theme",
        Text::ImportWarpTheme => "Import Warp Theme…",
        Text::ImportPrompt => "Import",
        Text::BuiltInTheme => "Built-in",
        Text::ThemeInUse => "In Use",
        Text::ThemeCopy => "copy",
        Text::EditTheme => "Edit Theme",
        Text::ThemePreviewNote => {
            "Rustle shows this theme while you edit it; Cancel puts the previous one back"
        }
        Text::ThemeBackground => "Background",
        Text::ThemeForeground => "Text",
        Text::ThemeAccent => "Accent",
        Text::TerminalColors => "Terminal Colors",
        Text::TerminalColorsDescription => "Normal on the first row, bright on the second",
        Text::StatusColors => "Status Colors",
        Text::StatusColorsDescription => "Success, warning, error and information",
        Text::ShowAdvanced => "Advanced",
        Text::StatusSuccess => "Success",
        Text::StatusWarning => "Warning",
        Text::StatusError => "Error",
        Text::StatusInfo => "Information",
        Text::Hue => "Hue",
        Text::Saturation => "Saturation",
        Text::Lightness => "Lightness",
        Text::HexColor => "Hex Code",
        Text::DeleteThemeTitle => "Delete this theme?",
        Text::DeleteThemeBody => {
            "Its file is removed from this Mac. If it is in use, Rustle goes back to the built-in theme."
        }
        Text::ThemeProblemsTitle => "Some theme files can't be used",
        Text::ImportFailedTitle => "Couldn't import the theme",
        Text::ImportNotesTitle => "Imported with changes",
        Text::ThemeFileTooBig => "The file is larger than 1 MB",
        Text::SectionKeyboard => "Keyboard",
        Text::SearchCommands => "Search commands",
        Text::NoCommandsFound => "No command matches",
        Text::AddShortcut => "Add Shortcut",
        Text::ResetShortcut => "Reset to Default",
        Text::ResetAllShortcuts => "Reset All…",
        Text::ResetAllShortcutsTitle => "Reset every shortcut?",
        Text::ResetAllShortcutsBody => "Every command goes back to its default shortcuts.",
        Text::ResetAllShortcutsConfirm => "Reset All",
        Text::PressShortcut => "Press the new shortcut",
        Text::RecordingHelp => "Esc cancels · ⌫ removes it",
        Text::ShortcutNeedsModifier => "Use ⌘, ⌃ or ⌥, or a function key",
        Text::ReplaceShortcut => "Replace",
        Text::NoShortcut => "None",
        Text::KeymapProblemsTitle => "Some shortcuts can't be used",
        Text::SectionLimits => "Limits",
        Text::SectionPrivacy => "Privacy",
        Text::LimitsSessionsTitle => "Session History",
        Text::LimitsSessionsNote => "Open and pinned sessions are never removed.",
        Text::LimitsJobsTitle => "Job Runs",
        Text::LimitsJobsNote => "A run still going is never removed.",
        Text::SessionDaysLabel => "Keep Sessions For",
        Text::SessionDaysDescription => "Closed sessions unused this long are removed · 1–365 days",
        Text::SessionCountLabel => "Most Sessions",
        Text::SessionCountDescription => "Past this, the least recently used go first · 1–5000",
        Text::SessionSizeLabel => "Size per Session",
        Text::SessionSizeDescription => {
            "Longer sessions lose their oldest commands and output · 1–100 MB"
        }
        Text::TotalSizeLabel => "Total Size",
        Text::TotalSizeDescription => {
            "Past this, the least recently used sessions go first · 16–8192 MB"
        }
        Text::JobRunsLabel => "Runs per Job",
        Text::JobRunsDescription => "Past this, each job’s oldest runs go first · 1–200",
        Text::JobDaysLabel => "Keep Runs For",
        Text::JobDaysDescription => "Runs older than this are removed · 1–365 days",
        Text::RunSizeLabel => "Output per Run",
        Text::RunSizeDescription => "Applies to new runs · 1–100 MB",
        Text::UnitMegabytes => "MB",
        Text::LowerLimitTitle => "Lower the limit?",
        Text::LowerLimitConfirm => "Remove Now",
        Text::PrivacyIntro => {
            "Rustle hides these texts in the sessions and job runs it stores from now on. What is already stored is not rewritten."
        }
        Text::RedactTitle => "Hidden Texts",
        Text::RedactHint => {
            "End with * to hide a prefix and the rest of its token, such as sk_live_*. Don’t type a whole secret: entries are kept in config.toml as plain text."
        }
        Text::RedactPlaceholder => "Text or prefix*",
        Text::RedactAdd => "Add",
        Text::RedactRemove => "Remove",
        Text::RedactEmpty => "No hidden texts yet",
        Text::RedactTooShort => "Use at least two characters on one line",
        Text::RedactDuplicate => "Already in the list",
        Text::JobStoreUnavailable => "Can't open the job store",
        Text::HostStoreUnavailable => "Can't open the host store",
        Text::JobGone => "The job no longer exists",
        Text::RunGone => "The run no longer exists",
        Text::HostGone => "The host no longer exists",
        Text::MenuServices => "Services",
        Text::UpdatesSection => "Updates",
        Text::CheckForUpdates => "Check for Updates…",
        Text::UpdateNow => "Update",
        Text::RestartToUpdate => "Restart to Update",
        Text::CheckNow => "Check Now",
        Text::SkipVersion => "Skip This Version",
        Text::WhatsNew => "What's New",
        Text::UpToDate => "Rustle is up to date",
        Text::UpdateChecking => "Checking for updates…",
        Text::UpdateVerifying => "Verifying the download…",
        Text::UpdateCheckLabel => "Check Automatically",
        Text::UpdateCheckDescription => {
            "At launch and once a day. Rustle sends GitHub only its version number."
        }
        Text::UpdateChannelLabel => "Channel",
        Text::UpdateChannelDescription => {
            "Pre-releases arrive first and may still have rough edges."
        }
        Text::ChannelAuto => "Like This Version",
        Text::ChannelStable => "Stable",
        Text::ChannelPrerelease => "Pre-release",
        Text::UpdateVersionLabel => "Installed Version",
        Text::UpdateManualTitle => "This copy can't update itself",
        Text::UpdateManualHint => "Install updates with this command in a terminal:",
        Text::ReasonNotBundled => "Rustle isn't running as an installed app (development build).",
        Text::ReasonTranslocated => {
            "macOS is running Rustle from a temporary copy. Move Rustle to Applications and open it again."
        }
        Text::ReasonReadOnly => {
            "Rustle is running from a read-only disk. Copy it to Applications first."
        }
        Text::ReasonNotWritable => "Rustle can't write to the folder it's installed in.",
        Text::ReasonNotOfficial => "This build isn't signed with Rustle's certificate.",
        Text::ProblemOffline => "The connection to GitHub failed",
        Text::ProblemRateLimited => "GitHub asked Rustle to wait; it will try again later",
        Text::ProblemFeedUnreadable => "The list of releases could not be read",
        Text::ProblemDownloadFailed => "The download failed",
        Text::ProblemSizeMismatch => "The download is incomplete",
        Text::ProblemChecksumMismatch => "The download is damaged",
        Text::ProblemBadSignature => "The download isn't signed by Rustle",
        Text::ProblemWrongApp => "The download doesn't contain Rustle",
        Text::ProblemWrongVersion => "The download isn't the version announced",
        Text::ProblemNotNewer => "The download isn't newer than this version",
        Text::ProblemNoSpace => "There isn't enough disk space",
        Text::ProblemStageFailed => "The update could not be prepared",
        Text::ProblemInstallFailed => "The update could not be installed",
        Text::ProblemFilesInUse => "Another program is using its files",
        Text::BuiltinRulesTitle => "Always Hidden",
        Text::BuiltinRulesDescription => "Built in; they can’t be turned off.",
        Text::RuleAws => "AWS access keys",
        Text::RuleGithub => "GitHub tokens",
        Text::RuleSlack => "Slack tokens",
        Text::RuleJwt => "JSON Web Tokens",
        Text::RuleBearer => "Bearer tokens",
        Text::RuleUrlPassword => "Passwords in URLs",
        Text::RulePrivateKey => "Private keys",
        Text::RuleAssignment => "Values after password=, token=, api_key= and the like",
        Text::CategoryApp => "App",
        Text::CategorySessions => "Sessions",
        Text::CategoryPanes => "Panes",
        Text::CategorySidebar => "Sidebar",
        Text::CategoryTerminal => "Terminal",
        Text::CategoryView => "View",
        Text::CategoryWindow => "Window",
        Text::ShowSessionsTab => "Show Sessions",
        Text::ShowJobsTab => "Show Jobs",
        Text::ShowControlTab => "Show Control",
        Text::ShowAliasTab => "Show Alias",
        Text::ScrollPageUp => "Scroll Up a Page",
        Text::ScrollPageDown => "Scroll Down a Page",
        Text::ScrollToTop => "Scroll to Top",
        Text::ScrollToBottom => "Scroll to Bottom",
    }
}

/// Returns the Spanish catalog entry for a key.
///
/// # Arguments
/// * `key` - The text key.
///
/// # Returns
/// The Spanish string.
fn spanish(key: Text) -> &'static str {
    match key {
        Text::AppName => "Rustle",
        Text::TabSessions => "Sesiones",
        Text::TabJobs => "Tareas",
        Text::TabControl => "Control",
        Text::TabAlias => "Alias",
        Text::SessionsEmptyTitle => "Aún no hay sesiones",
        Text::SessionsEmptyBody => "Abre una sesión de terminal para empezar a trabajar.",
        Text::JobsEmptyTitle => "Aún no hay tareas",
        Text::JobsEmptyBody => "Guarda los comandos que usas a menudo y lánzalos con un clic.",
        Text::ControlEmptyTitle => "Aún no hay hosts",
        Text::ControlEmptyBody => "Agrega un host SSH para conectarte desde aquí.",
        Text::AliasEmptyTitle => "Aún no hay alias",
        Text::AliasEmptyBody => "Crea atajos para comandos largos.",
        Text::NewSession => "Nueva sesión",
        Text::NewIncognitoSession => "Nueva sesión incógnito",
        Text::HistoryUnavailable => {
            "El historial de sesiones no está disponible, así que las sesiones no se guardarán"
        }
        Text::OtherCopyUnreachable => {
            "Rustle ya está abierto, pero esta copia no puede comunicarse con él. Puede que se ejecute como administrador. Ciérralo y vuelve a intentarlo."
        }
        Text::PurgeWhileOpen => "Rustle está abierto. Ciérralo y repite; no se ha borrado nada.",
        Text::ForeignConsole => {
            "El programa de consola que trae Rustle falta o fue bloqueado, así que se usa el de Windows: las sesiones son terminales sencillas y el texto puede verse mal al cambiar el tamaño"
        }
        Text::LimitedShell => {
            "Este equipo restringe PowerShell, así que la sesión es una terminal sencilla, sin bloques"
        }
        Text::CmdLineTooLong => {
            "Símbolo del sistema admite unos 8000 caracteres por línea, así que no se ejecutó nada"
        }
        Text::CmdLinesLeft => {
            "Las líneas que esperaban no se ejecutaron. Estarán en el editor cuando vuelva"
        }
        Text::NewJob => "Nueva tarea",
        Text::NewHost => "Nuevo host",
        Text::NewAlias => "Nuevo alias",
        Text::Search => "Buscar",
        Text::PaneWelcomeTitle => "Te damos la bienvenida a Rustle",
        Text::PaneWelcomeBody => "Abre una sesión para empezar a trabajar.",
        Text::ToggleSidebar => "Mostrar u ocultar barra lateral",
        Text::MenuApp => "Rustle",
        Text::MenuFile => "Archivo",
        Text::MenuEdit => "Edición",
        Text::MenuView => "Visualización",
        Text::MenuWindow => "Ventana",
        Text::Quit => "Salir de Rustle",
        Text::CloseWindow => "Cerrar ventana",
        Text::Minimize => "Minimizar",
        Text::MaximizeWindow => "Maximizar",
        Text::RestoreWindow => "Restaurar",
        Text::AppMenu => "Menú",
        Text::OpenAppMenu => "Abrir el menú",
        Text::FullScreen => "Pantalla completa",
        Text::AdministratorMark => "Administrador",
        Text::AltGrWarning => "escribe un carácter en algunos teclados; usa otro",
        Text::Appearance => "Apariencia",
        Text::AppearanceSystem => "Usar ajuste del sistema",
        Text::AppearanceDark => "Oscura",
        Text::AppearanceLight => "Clara",
        Text::LanguageMenu => "Idioma",
        Text::LanguageSystem => "Usar idioma del sistema",
        Text::ClickSound => "Sonido de clic",
        Text::ComponentGallery => "Galería de componentes",
        Text::Cut => "Cortar",
        Text::Copy => "Copiar",
        Text::Paste => "Pegar",
        Text::SelectAll => "Seleccionar todo",
        Text::Undo => "Deshacer",
        Text::Redo => "Rehacer",
        Text::Buttons => "Botones",
        Text::Inputs => "Campos",
        Text::Lists => "Listas",
        Text::Overlays => "Superposiciones",
        Text::Typography => "Tipografía",
        Text::Colors => "Colores",
        Text::Primary => "Principal",
        Text::Secondary => "Secundario",
        Text::Ghost => "Fantasma",
        Text::Danger => "Peligro",
        Text::Disabled => "Desactivado",
        Text::Small => "Pequeño",
        Text::Cancel => "Cancelar",
        Text::Delete => "Eliminar",
        Text::Rename => "Renombrar",
        Text::Duplicate => "Duplicar",
        Text::Name => "Nombre",
        Text::NamePlaceholder => "p. ej. API de producción",
        Text::Command => "Comando",
        Text::CommandPlaceholder => "p. ej. npm run dev",
        Text::EnableFeature => "Activar notificaciones",
        Text::ShowMenu => "Mostrar menú",
        Text::ShowModal => "Mostrar diálogo",
        Text::ShowToast => "Mostrar aviso",
        Text::ModalTitle => "¿Eliminar esta tarea?",
        Text::ModalBody => "Se eliminarán la tarea y su historial. No se puede deshacer.",
        Text::ToastSaved => "Cambios guardados",
        Text::ToastFailed => "No se pudo conectar con el host",
        Text::TooltipHint => "Pasa el cursor para ver un tooltip",
        Text::ScrollHint => "Desplázate para ver la barra de desplazamiento",
        Text::Running => "En ejecución",
        Text::Stopped => "Detenido",
        Text::Failed => "Falló",
        Text::Connected => "Conectado",
        Text::Close => "Cerrar",
        Text::ComingSoon => "Llegará en una próxima versión",
        Text::Layout => "Distribución",
        Text::ShowSidebar => "Mostrar barra lateral",
        Text::HideSidebar => "Ocultar barra lateral",
        Text::CloseSession => "Cerrar esta sesión",
        Text::ClearBuffer => "Limpiar búfer",
        Text::ZoomIn => "Aumentar",
        Text::ZoomOut => "Reducir",
        Text::ActualSize => "Tamaño predeterminado",
        Text::FrameStats => "Estadísticas de fotogramas",
        Text::SessionEnded => "Sesión terminada",
        Text::ExitCode => "código de salida",
        Text::Restart => "Reiniciar",
        Text::SpawnFailed => "No se pudo iniciar el shell",
        Text::OpenLink => "Abrir enlace",
        Text::CopyLink => "Copiar enlace",
        Text::CopyCommand => "Copiar comando",
        Text::CopyOutput => "Copiar salida",
        Text::MenuTerminal => "Terminal",
        Text::SearchHistory => "Buscar en el historial",
        Text::NoMatches => "Sin resultados",
        Text::SuggestionsOn => "Sugerencias activadas (clic para desactivar)",
        Text::SuggestionsOff => "Sugerencias desactivadas (clic para activar)",
        Text::SplitRight => "Dividir a la derecha",
        Text::SplitDown => "Dividir hacia abajo",
        Text::ClosePane => "Cerrar panel",
        Text::SelectPaneLeft => "Seleccionar panel de la izquierda",
        Text::SelectPaneRight => "Seleccionar panel de la derecha",
        Text::SelectPaneAbove => "Seleccionar panel de arriba",
        Text::SelectPaneBelow => "Seleccionar panel de abajo",
        Text::OpenSessions => "Abiertas",
        Text::SessionHistory => "Historial",
        Text::Pin => "Fijar",
        Text::Unpin => "Desfijar",
        Text::Incognito => "Incógnito",
        Text::IncognitoOn => "Activar incógnito",
        Text::IncognitoOff => "Desactivar incógnito",
        Text::IncognitoTitle => "¿Activar incógnito?",
        Text::IncognitoBody => {
            "Rustle borra lo que guardó de esta sesión y deja de guardarla. macOS puede conservar instantáneas locales de Time Machine hasta unas 24 horas. Tu shell puede seguir guardando su propio historial de comandos."
        }
        Text::TurnOn => "Activar",
        Text::SessionOptions => "Opciones de la sesión",
        Text::DeleteAll => "Borrar todo…",
        Text::DeleteSessionTitle => "¿Borrar esta sesión?",
        Text::DeleteSessionBody => {
            "Rustle borra de este Mac sus comandos y su salida. macOS puede conservar instantáneas locales de Time Machine hasta unas 24 horas. El historial de comandos propio de tu shell no se borra."
        }
        Text::DeleteAllTitle => "¿Borrar todo el historial?",
        Text::DeleteFailed => "Rustle no pudo borrarlo todo; inténtalo de nuevo",
        Text::StorageUsed => "Almacenamiento",
        Text::NewSessionOptions => "Opciones de nueva sesión",
        Text::OpenSession => "Abrir",
        Text::OpenFailed => "Rustle no pudo abrir esta sesión",
        Text::ResetAllData => "Restablecer y borrar todos los datos…",
        Text::ResetTitle => "¿Borrar todos los datos de Rustle?",
        Text::ResetBody => {
            "Rustle cierra todas las sesiones y borra de este Mac tu historial de sesiones, tus tareas y sus ejecuciones, tus hosts SSH, las contraseñas y los secretos guardados, tus alias, tus ajustes, tus temas, los registros y las actualizaciones descargadas. También quita su línea de los archivos de inicio de tu shell y se cierra. macOS puede conservar instantáneas locales de Time Machine hasta unas 24 horas."
        }
        Text::ResetConfirm => "Borrar y salir",
        Text::NothingToRemove => "No hay nada que borrar",
        Text::RustleAliases => "Alias de Rustle",
        Text::ShellAliases => "De tu shell",
        Text::EditAlias => "Editar alias",
        Text::Description => "Descripción (opcional)",
        Text::AliasNamePlaceholder => "p. ej. gs",
        Text::AliasCommandPlaceholder => "p. ej. git status",
        Text::DescriptionPlaceholder => "Qué hace",
        Text::Save => "Guardar",
        Text::Back => "Volver",
        Text::Edit => "Editar",
        Text::TypeInTerminal => "Escribir en la terminal",
        Text::AliasOptions => "Opciones del alias",
        Text::DeleteAliasTitle => "¿Borrar este alias?",
        Text::DeleteAliasBody => {
            "Rustle lo quita de aliases.sh. Las sesiones abiertas de Rustle dejan de usarlo en su siguiente comando; las demás terminales, al abrir un shell nuevo."
        }
        Text::DiscardTitle => "¿Descartar los cambios?",
        Text::DiscardBody => "Se pierde lo que cambiaste en este formulario.",
        Text::Discard => "Descartar",
        Text::Copied => "Copiado",
        Text::AliasSaveFailed => "Rustle no pudo guardar aliases.sh",
        Text::AliasReadFailed => "Rustle no pudo leer aliases.sh",
        Text::AliasesOutdated => "Un shell sigue con los alias de antes",
        Text::Retry => "Reintentar",
        Text::AliasEmptyName => "Ponle un nombre",
        Text::AliasNameTooLong => "Usa como máximo 64 caracteres",
        Text::AliasReservedWord => "Es una palabra reservada del shell",
        Text::AliasDuplicate => "Ya hay un alias de Rustle con este nombre",
        Text::AliasEmptyCommand => "Escribe el comando que ejecuta",
        Text::AliasCommandTooLong => "Usa como máximo 4096 bytes",
        Text::AliasOneLine => "Usa una sola línea",
        Text::AliasDescriptionTooLong => "Usa como máximo 200 bytes",
        Text::OtherTerminals => "Otras terminales",
        Text::SetUp => "Configurar…",
        Text::RcTitle => "Usa tus alias en otras terminales",
        Text::RcBody => {
            "Rustle añade esta línea al final del archivo de inicio de tu shell, para que Terminal, iTerm y otras apps también carguen aliases.sh. Desactiva un archivo para quitar la línea."
        }
        Text::Apply => "Aplicar",
        Text::NotNow => "Ahora no",
        Text::RcAddedByYou => "Añadida por ti; Rustle no la toca",
        Text::RcCreatesFile => "Se creará el archivo",
        Text::CopyLine => "Copiar línea",
        Text::RcEditFailed => {
            "Rustle no pudo cambiar este archivo. Copia la línea y pégala al final tú mismo."
        }
        Text::RcUpdated => "Archivos de inicio actualizados",
        Text::AliasShells => "Funciona en",
        Text::AliasNoShell => "Elige al menos un shell",
        Text::RcReadOnly => "El archivo es de solo lectura y Rustle no lo toca",
        Text::RcIsLink => "El archivo es un enlace y Rustle no lo toca",
        Text::RcUnanswered => "La carpeta de este archivo no responde",
        Text::RcOtherEncoding => {
            "Rustle no puede conservar la codificación de este archivo y no lo toca"
        }
        Text::RcByHand => "Añade tú la línea:",
        Text::PolicyBlocked => "Bloqueado por la política de Windows",
        Text::PolicyCommand => {
            "PowerShell no ejecuta tu perfil en este equipo. Para permitirlo, ejecuta tú esto:"
        }
        Text::PolicyOrganization => {
            "PowerShell no ejecuta tu perfil en este equipo y solo tu organización puede cambiarlo."
        }
        Text::AliasesStillWork => "Tus alias funcionan igual en las terminales de Rustle.",
        Text::JobOptions => "Opciones de la tarea",
        Text::RunJob => "Ejecutar",
        Text::EditJob => "Editar tarea",
        Text::DeleteJobTitle => "¿Borrar esta tarea?",
        Text::DeleteJobBody => {
            "Se borran la tarea, su historial de ejecuciones y los secretos guardados para ella."
        }
        Text::NeverRun => "Nunca se ejecutó",
        Text::JobSteps => "Pasos",
        Text::JobShell => "Shell",
        Text::JobProgramsHint => {
            "Cuando un paso termina, los programas que dejó en su consola se cierran en unos 5 segundos. Los que tienen su propia ventana siguen abiertos, como los que abres con start o Start-Process. Detener cierra también los del paso en curso."
        }
        Text::AddStep => "Añadir paso",
        Text::IfItFails => "Si falla",
        Text::PolicyStop => "Detener",
        Text::PolicyContinue => "Continuar",
        Text::PolicyRetry => "Reintentar",
        Text::RetryTimes => "veces",
        Text::MoveUp => "Subir",
        Text::MoveDown => "Bajar",
        Text::RemoveStep => "Quitar paso",
        Text::JobVariables => "Variables",
        Text::JobVariablesHint => "Se piden cada vez que la tarea se ejecuta.",
        Text::DefaultValue => "Valor por defecto",
        Text::SecretVariable => "Secreto",
        Text::SecretHint => "Se pide cada vez y nunca se guarda.",
        Text::JobFolder => "Carpeta",
        Text::JobFolderPlaceholder => "Carpeta personal",
        Text::JobEnvironment => "Entorno",
        Text::AddEnvVar => "Añadir variable",
        Text::RemoveEnvVar => "Quitar variable",
        Text::EnvNamePlaceholder => "NOMBRE",
        Text::EnvValuePlaceholder => "valor",
        Text::JobRunIn => "Ejecutar en",
        Text::ModeVisible => "Una sesión",
        Text::ModeBackground => "Segundo plano",
        Text::SummaryVisible => "Abre una sesión",
        Text::SummaryBackground => "En segundo plano",
        Text::JobNamePlaceholder => "Desplegar staging",
        Text::StepPlaceholder => "npm run build",
        Text::JobSaveFailed => "No se pudo guardar la tarea",
        Text::JobDeleteFailed => "No se pudo borrar la tarea",
        Text::JobsReadFailed => "No se pudieron leer las tareas",
        Text::JobRuns => "Ejecuciones",
        Text::NoRunsYet => "Aún no hay ejecuciones",
        Text::JobSchedule => "Programación",
        Text::WithFailures => "Terminó con fallos",
        Text::Paused => "En pausa",
        Text::RunAgain => "Ejecutar de nuevo",
        Text::PauseRun => "Pausar",
        Text::ResumeRun => "Reanudar",
        Text::StopRun => "Detener",
        Text::OpenRun => "Abrir",
        Text::RunStarting => "Iniciando…",
        Text::RunStopping => "Deteniendo…",
        Text::Succeeded => "Completada",
        Text::RunStopped => "Detenida",
        Text::CouldNotStart => "No pudo empezar",
        Text::Interrupted => "Interrumpida",
        Text::Skipped => "Omitida",
        Text::PlayBody => "Completa los valores de esta ejecución.",
        Text::SecretNotSaved => "Secreto · no se guarda",
        Text::ShortSecret => "Con menos de 4 caracteres no se oculta en el registro",
        Text::StopJobTitle => "¿Detener la tarea?",
        Text::StopAndClose => "Detener y cerrar",
        Text::KeepRunning => "Seguir en segundo plano",
        Text::QuitRunningTitle => "¿Detener las tareas en marcha?",
        Text::StopAndQuit => "Detener y salir",
        Text::DeleteRunningJobBody => {
            "Esta tarea está en marcha. Rustle la detiene y después borra la tarea, su historial de ejecuciones y los secretos guardados para ella."
        }
        Text::EnvNotCaptured => {
            "Rustle no pudo leer el entorno de tu shell; esta ejecución usa el de Rustle."
        }
        Text::RunStartFailed => "No se pudo iniciar la tarea",
        Text::RunHistory => "Historial",
        Text::ClearRuns => "Borrar…",
        Text::ClearRunsTitle => "¿Borrar el historial de esta tarea?",
        Text::DeleteRunTitle => "¿Borrar esta ejecución?",
        Text::DeleteRunBody => "Rustle borra de este Mac esta ejecución y su salida.",
        Text::RunDeleteFailed => "No se pudo borrar del historial de ejecuciones",
        Text::RunLogFailed => "No se pudo abrir el registro de esta ejecución",
        Text::RunOptions => "Opciones de la ejecución",
        Text::TriggerManual => "Manual",
        Text::TriggerScheduled => "Programada",
        Text::SkipClosed => "Rustle estaba cerrado",
        Text::SkipAsleep => "El Mac estaba en reposo",
        Text::SkipBusy => "La ejecución anterior seguía en marcha",
        Text::OutputNotKept => {
            "La salida anterior no se guardó: esta ejecución llegó a su límite de tamaño"
        }
        Text::OutputMissing => "No se guardó la salida de este paso",
        Text::StepNotRun => "Este paso no se ejecutó",
        Text::ScheduleOff => "No",
        Text::ScheduleEvery => "Cada",
        Text::ScheduleCron => "Cron",
        Text::UnitMinutes => "minutos",
        Text::UnitHours => "horas",
        Text::UnitDays => "días",
        Text::CronHint => {
            "minuto · hora · día · mes · día de la semana; p. ej. 0 9 * * 1-5 corre de lunes a viernes a las 09:00"
        }
        Text::NextRun => "Próxima ejecución",
        Text::CronPlaceholder => "0 9 * * 1-5",
        Text::Connect => "Conectar",
        Text::Disconnect => "Desconectar",
        Text::Dismiss => "Descartar",
        Text::EditHost => "Editar host",
        Text::HostOptions => "Opciones del host",
        Text::AuthAgent => "Agente",
        Text::AuthKey => "Llave",
        Text::AuthPassword => "Contraseña",
        Text::Passphrase => "Frase de contraseña",
        Text::SecretStoredMark => "Guardado en tu Llavero",
        Text::HostsReadFailed => "No se pudieron leer los hosts",
        Text::HostSaveFailed => "No se pudo guardar el host",
        Text::HostDeleteFailed => "No se pudo borrar el host",
        Text::HostSecretSaveFailed => "El host se guardó, pero no su secreto",
        Text::HostSecretRemoveFailed => {
            "El host se guardó, pero su secreto anterior sigue en el Llavero"
        }
        Text::DeleteHostTitle => "¿Borrar este host?",
        Text::HostNamePlaceholder => "Servidor de producción",
        Text::HostAddress => "Host",
        Text::HostAddressPlaceholder => "example.com, 192.168.1.10 o un alias",
        Text::HostUser => "Usuario",
        Text::HostPort => "Puerto",
        Text::Authentication => "Autenticación",
        Text::IdentityFile => "Archivo de identidad",
        Text::IdentityPlaceholder => "~/.ssh/id_ed25519",
        Text::IdentityMissing => "Aún no hay un archivo en esta ruta",
        Text::ChooseFile => "Elegir…",
        Text::ChooseKeyPrompt => "Elegir",
        Text::AgentHint => "Usa tu agente SSH, tus llaves por defecto y ~/.ssh/config",
        Text::AgentOff => {
            "El agente SSH de Windows está apagado, así que ssh usa tus llaves por defecto y ~/.ssh/config. No se usan las llaves de Pageant"
        }
        Text::SecretSavedPlaceholder => "Guardado en tu Llavero — déjalo vacío para conservarlo",
        Text::SecretOptionalPlaceholder => "Opcional — ssh lo pide al conectar",
        Text::SecretKeychainHint => "Se guarda solo en el Llavero de macOS",
        Text::RemoveSaved => "Quitar",
        Text::KeepSaved => "Conservar",
        Text::SecretWillBeRemoved => "El secreto guardado se quitará al guardar",
        Text::SecretStale => "El secreto guardado ya no aplica y se quitará al guardar",
        Text::CopyHasNoSecret => "La copia no tiene secreto guardado",
        Text::JumpHost => "Host de salto",
        Text::JumpNone => "Ninguno",
        Text::SaveOutput => "Guardar la salida",
        Text::SaveOutputOffHint => "Apagado: no se guarda nada de estas sesiones",
        Text::SaveOutputOnHint => "Encendido: estas sesiones se guardan en tu historial",
        Text::WaitingForKeychain => "Esperando al Llavero…",
        Text::Connecting => "Conectando…",
        Text::WaitingForYou => "Esperando tu respuesta",
        Text::Disconnected => "Desconectado",
        Text::ConnectionFailed => "La conexión falló",
        Text::ConnectionEnded => "Terminó",
        Text::SshNotStarted => "ssh no pudo iniciar",
        Text::SshMissing => {
            "El cliente SSH de Windows no está instalado. Agrégalo en Configuración → Sistema → Características opcionales → Cliente OpenSSH"
        }
        Text::Reconnect => "Reconectar",
        Text::HostsSection => "Hosts",
        Text::HostDeleted => "Este host fue borrado",
        Text::DisconnectTitle => "¿Desconectar y cerrar?",
        Text::DisconnectAndClose => "Desconectar y cerrar",
        Text::DisconnectDeleteTitle => "¿Desconectar y borrar?",
        Text::DisconnectAndDelete => "Desconectar y borrar",
        Text::ConnectionsClosed => "Sus conexiones abiertas se cierran.",
        Text::QuitBusyTitle => "¿Detener lo que está en marcha?",
        Text::SaveInKeychain => "Guardar en el Llavero",
        Text::ReplaceSaved => "Reemplazar la guardada",
        Text::AnswerNotAccepted => "No fue aceptada — inténtalo de nuevo",
        Text::SavedNotAccepted => "La guardada no fue aceptada",
        Text::SavedMissing => "El secreto guardado ya no está en el Llavero",
        Text::HostKeyTitle => "¿Confiar en este host?",
        Text::TrustAndConnect => "Confiar y conectar",
        Text::SshAsks => "ssh pregunta",
        Text::Allow => "Permitir",
        Text::ShowAnswer => "Mostrar",
        Text::NothingSaved => "Esta respuesta nunca se guarda",
        Text::Continue => "Continuar",
        Text::ConfigSection => "De ~/.ssh/config",
        Text::CopyToRustle => "Copiar a Rustle",
        Text::CopyAlias => "Copiar alias",
        Text::RemoteOutputNotKept => "La salida remota no se guarda",
        Text::RememberInKeychain => "Recordar en el Llavero",
        Text::SecretKeptHint => "Se guarda en tu Llavero; las ejecuciones lo usan sin preguntar.",
        Text::SecretValuePlaceholder => "Valor del secreto",
        Text::JobSecretSaveFailed => "La tarea se guardó, pero no su secreto",
        Text::JobSecretRemoveFailed => {
            "La tarea se guardó, pero su secreto anterior sigue en el Llavero"
        }
        Text::Settings => "Ajustes…",
        Text::SettingsWindowTitle => "Ajustes",
        Text::SystemOption => "Sistema",
        Text::SectionGeneral => "General",
        Text::SectionData => "Datos",
        Text::LanguageDescription => "El idioma de las ventanas y los menús de Rustle",
        Text::ClickSoundDescription => {
            "Un clic suave en botones, pestañas y listas; calla mientras los efectos de sonido de macOS estén desactivados"
        }
        Text::CommandPrompt => "Símbolo del sistema",
        Text::DefaultShell => "Shell predeterminado",
        Text::DefaultShellDescription => {
            "Las sesiones nuevas se abren con él. La flecha junto a + abre los demás"
        }
        Text::ShellBlocksDescription => {
            "Cada comando en su propio bloque, escrito en el editor de Rustle. Desactivado, las sesiones nuevas son terminales sencillas"
        }
        Text::CmdExitCodes => "Códigos de salida en Símbolo del sistema",
        Text::CmdExitCodesDescription => {
            "Rustle envía una línea oculta tras cada comando para saber si falló. Desactivado, los bloques no llevan código"
        }
        Text::AppearanceMode => "Modo",
        Text::AppearanceModeDescription => {
            "Sistema sigue a macOS; Oscura y Clara se quedan como se eligen"
        }
        Text::SettingsFolder => "Carpeta de ajustes",
        Text::SettingsFolderDescription => {
            "Guarda config.toml; lo que se cambie ahí se lee cuando Rustle pasa al frente"
        }
        Text::RevealInFinder => "Mostrar en Finder",
        Text::ResetDescription => {
            "Borra tu historial de sesiones, tareas, hosts SSH, contraseñas y secretos guardados, alias, ajustes, temas y registros, y luego se cierra; pregunta antes"
        }
        Text::ResetButton => "Restablecer…",
        Text::ResetAllDataLabel => "Restablecer y borrar todos los datos",
        Text::SettingsProblemsTitle => "Algunos ajustes no se pudieron usar",
        Text::RevealFile => "Mostrar archivo",
        Text::ReadAgain => "Volver a leer",
        Text::SectionFont => "Fuente",
        Text::FontFamily => "Familia",
        Text::FontFamilyDescription => {
            "Fuentes monoespaciadas instaladas en este Mac; JetBrains Mono viene con Rustle"
        }
        Text::FontSizeLabel => "Tamaño",
        Text::LineHeight => "Interlineado",
        Text::LineHeightDescription => {
            "Espacio entre líneas de la terminal, como múltiplo del tamaño"
        }
        Text::Ligatures => "Ligaduras",
        Text::LigaturesDescription => "Une pares como -> y != cuando la fuente los tiene",
        Text::FontPreview => "Vista previa",
        Text::SearchFonts => "Buscar fuentes",
        Text::NotInstalled => "no instalada",
        Text::CompactBlocks => "Bloques compactos",
        Text::CompactBlocksDescription => "Sin línea en blanco entre comandos",
        Text::TerminalCursor => "Cursor de la terminal",
        Text::TerminalCursorDescription => "Programas como vim aún pueden elegir el suyo",
        Text::EditorCursor => "Cursor del editor de comandos",
        Text::EditorCursorDescription => "El cursor donde escribes los comandos",
        Text::CursorBlock => "Bloque",
        Text::CursorBar => "Barra",
        Text::CursorUnderline => "Subrayado",
        Text::CursorBlink => "Cursor parpadeante",
        Text::CursorBlinkDescription => "Queda fijo mientras Reducir movimiento esté activado",
        Text::SectionThemes => "Temas",
        Text::DarkTheme => "Tema oscuro",
        Text::DarkThemeDescription => "Se usa mientras el modo es oscuro",
        Text::LightTheme => "Tema claro",
        Text::LightThemeDescription => "Se usa mientras el modo es claro",
        Text::NewTheme => "Nuevo tema",
        Text::NewThemeName => "Mi tema",
        Text::ImportWarpTheme => "Importar tema de Warp…",
        Text::ImportPrompt => "Importar",
        Text::BuiltInTheme => "Incluido",
        Text::ThemeInUse => "En uso",
        Text::ThemeCopy => "copia",
        Text::EditTheme => "Editar tema",
        Text::ThemePreviewNote => {
            "Rustle muestra este tema mientras lo editas; Cancelar vuelve al anterior"
        }
        Text::ThemeBackground => "Fondo",
        Text::ThemeForeground => "Texto",
        Text::ThemeAccent => "Acento",
        Text::TerminalColors => "Colores de la terminal",
        Text::TerminalColorsDescription => "Normales en la primera fila, brillantes en la segunda",
        Text::StatusColors => "Colores de estado",
        Text::StatusColorsDescription => "Éxito, aviso, error e información",
        Text::ShowAdvanced => "Avanzado",
        Text::StatusSuccess => "Éxito",
        Text::StatusWarning => "Aviso",
        Text::StatusError => "Error",
        Text::StatusInfo => "Información",
        Text::Hue => "Tono",
        Text::Saturation => "Saturación",
        Text::Lightness => "Luminosidad",
        Text::HexColor => "Código hex",
        Text::DeleteThemeTitle => "¿Eliminar este tema?",
        Text::DeleteThemeBody => {
            "Se borra su archivo de este Mac. Si está en uso, Rustle vuelve al tema incluido."
        }
        Text::ThemeProblemsTitle => "Algunos archivos de tema no se pueden usar",
        Text::ImportFailedTitle => "No se pudo importar el tema",
        Text::ImportNotesTitle => "Importado con cambios",
        Text::ThemeFileTooBig => "El archivo pesa más de 1 MB",
        Text::SectionKeyboard => "Teclado",
        Text::SearchCommands => "Buscar comandos",
        Text::NoCommandsFound => "Ningún comando coincide",
        Text::AddShortcut => "Añadir atajo",
        Text::ResetShortcut => "Restablecer",
        Text::ResetAllShortcuts => "Restablecer todo…",
        Text::ResetAllShortcutsTitle => "¿Restablecer todos los atajos?",
        Text::ResetAllShortcutsBody => "Todos los comandos vuelven a sus atajos predeterminados.",
        Text::ResetAllShortcutsConfirm => "Restablecer todo",
        Text::PressShortcut => "Pulsa el nuevo atajo",
        Text::RecordingHelp => "Esc cancela · ⌫ lo quita",
        Text::ShortcutNeedsModifier => "Usa ⌘, ⌃ u ⌥, o una tecla de función",
        Text::ReplaceShortcut => "Reemplazar",
        Text::NoShortcut => "Ninguno",
        Text::KeymapProblemsTitle => "Algunos atajos no se pueden usar",
        Text::SectionLimits => "Límites",
        Text::SectionPrivacy => "Privacidad",
        Text::LimitsSessionsTitle => "Historial de sesiones",
        Text::LimitsSessionsNote => "Las sesiones abiertas o fijadas nunca se borran.",
        Text::LimitsJobsTitle => "Ejecuciones de tareas",
        Text::LimitsJobsNote => "Una ejecución en marcha nunca se borra.",
        Text::SessionDaysLabel => "Conservar sesiones",
        Text::SessionDaysDescription => {
            "Se borran las sesiones cerradas sin usar ese tiempo · 1–365 días"
        }
        Text::SessionCountLabel => "Máximo de sesiones",
        Text::SessionCountDescription => {
            "Al pasarlo, se borran primero las que llevan más tiempo sin usarse · 1–5000"
        }
        Text::SessionSizeLabel => "Tamaño por sesión",
        Text::SessionSizeDescription => {
            "Las sesiones más largas pierden sus comandos más antiguos, con su salida · 1–100 MB"
        }
        Text::TotalSizeLabel => "Tamaño total",
        Text::TotalSizeDescription => {
            "Al pasarlo, se borran primero las sesiones que llevan más tiempo sin usarse · 16–8192 MB"
        }
        Text::JobRunsLabel => "Ejecuciones por tarea",
        Text::JobRunsDescription => {
            "Al pasarlo, se borran primero las más antiguas de cada tarea · 1–200"
        }
        Text::JobDaysLabel => "Conservar ejecuciones",
        Text::JobDaysDescription => "Se borran las ejecuciones más antiguas · 1–365 días",
        Text::RunSizeLabel => "Salida por ejecución",
        Text::RunSizeDescription => "Se aplica a las ejecuciones nuevas · 1–100 MB",
        Text::UnitMegabytes => "MB",
        Text::LowerLimitTitle => "¿Bajar el límite?",
        Text::LowerLimitConfirm => "Borrar ahora",
        Text::PrivacyIntro => {
            "Rustle oculta estos textos en las sesiones y ejecuciones que guarde desde ahora. Lo ya guardado no se reescribe."
        }
        Text::RedactTitle => "Textos ocultos",
        Text::RedactHint => {
            "Termina con * para ocultar un prefijo y el resto de su token, como sk_live_*. No escribas un secreto entero: las entradas se guardan en config.toml como texto."
        }
        Text::RedactPlaceholder => "Texto o prefijo*",
        Text::RedactAdd => "Añadir",
        Text::RedactRemove => "Quitar",
        Text::RedactEmpty => "Aún no hay textos ocultos",
        Text::RedactTooShort => "Usa al menos dos caracteres en una línea",
        Text::RedactDuplicate => "Ya está en la lista",
        Text::JobStoreUnavailable => "No se puede abrir el almacén de tareas",
        Text::HostStoreUnavailable => "No se puede abrir el almacén de hosts",
        Text::JobGone => "La tarea ya no existe",
        Text::RunGone => "La ejecución ya no existe",
        Text::HostGone => "El host ya no existe",
        Text::MenuServices => "Servicios",
        Text::UpdatesSection => "Actualizaciones",
        Text::CheckForUpdates => "Buscar actualizaciones…",
        Text::UpdateNow => "Actualizar",
        Text::RestartToUpdate => "Reiniciar para actualizar",
        Text::CheckNow => "Buscar ahora",
        Text::SkipVersion => "Omitir esta versión",
        Text::WhatsNew => "Novedades",
        Text::UpToDate => "Rustle está al día",
        Text::UpdateChecking => "Buscando actualizaciones…",
        Text::UpdateVerifying => "Verificando la descarga…",
        Text::UpdateCheckLabel => "Buscar automáticamente",
        Text::UpdateCheckDescription => {
            "Al abrir y una vez al día. Rustle solo envía a GitHub su número de versión."
        }
        Text::UpdateChannelLabel => "Canal",
        Text::UpdateChannelDescription => {
            "Las versiones preliminares llegan antes y aún pueden tener fallos."
        }
        Text::ChannelAuto => "Como esta versión",
        Text::ChannelStable => "Estable",
        Text::ChannelPrerelease => "Preliminar",
        Text::UpdateVersionLabel => "Versión instalada",
        Text::UpdateManualTitle => "Esta copia no puede actualizarse sola",
        Text::UpdateManualHint => "Instala las actualizaciones con este comando en una terminal:",
        Text::ReasonNotBundled => {
            "Rustle no se está ejecutando como app instalada (build de desarrollo)."
        }
        Text::ReasonTranslocated => {
            "macOS ejecuta Rustle desde una copia temporal. Mueve Rustle a Aplicaciones y vuelve a abrirlo."
        }
        Text::ReasonReadOnly => {
            "Rustle se ejecuta desde un disco de solo lectura. Cópialo antes a Aplicaciones."
        }
        Text::ReasonNotWritable => "Rustle no puede escribir en la carpeta donde está instalado.",
        Text::ReasonNotOfficial => "Esta build no está firmada con el certificado de Rustle.",
        Text::ProblemOffline => "La conexión con GitHub falló",
        Text::ProblemRateLimited => "GitHub pidió esperar; Rustle lo intentará más tarde",
        Text::ProblemFeedUnreadable => "No se pudo leer la lista de versiones",
        Text::ProblemDownloadFailed => "La descarga falló",
        Text::ProblemSizeMismatch => "La descarga está incompleta",
        Text::ProblemChecksumMismatch => "La descarga está dañada",
        Text::ProblemBadSignature => "La descarga no está firmada por Rustle",
        Text::ProblemWrongApp => "La descarga no contiene Rustle",
        Text::ProblemWrongVersion => "La descarga no es la versión anunciada",
        Text::ProblemNotNewer => "La descarga no es más nueva que esta versión",
        Text::ProblemNoSpace => "No hay suficiente espacio en disco",
        Text::ProblemStageFailed => "No se pudo preparar la actualización",
        Text::ProblemInstallFailed => "No se pudo instalar la actualización",
        Text::ProblemFilesInUse => "Otro programa está usando sus archivos",
        Text::BuiltinRulesTitle => "Siempre ocultos",
        Text::BuiltinRulesDescription => "Incluidos; no se pueden desactivar.",
        Text::RuleAws => "Claves de acceso de AWS",
        Text::RuleGithub => "Tokens de GitHub",
        Text::RuleSlack => "Tokens de Slack",
        Text::RuleJwt => "Tokens JWT",
        Text::RuleBearer => "Tokens Bearer",
        Text::RuleUrlPassword => "Contraseñas en URLs",
        Text::RulePrivateKey => "Claves privadas",
        Text::RuleAssignment => "Valores tras password=, token=, api_key= y similares",
        Text::CategoryApp => "App",
        Text::CategorySessions => "Sesiones",
        Text::CategoryPanes => "Paneles",
        Text::CategorySidebar => "Barra lateral",
        Text::CategoryTerminal => "Terminal",
        Text::CategoryView => "Visualización",
        Text::CategoryWindow => "Ventana",
        Text::ShowSessionsTab => "Mostrar Sesiones",
        Text::ShowJobsTab => "Mostrar Tareas",
        Text::ShowControlTab => "Mostrar Control",
        Text::ShowAliasTab => "Mostrar Alias",
        Text::ScrollPageUp => "Subir una página",
        Text::ScrollPageDown => "Bajar una página",
        Text::ScrollToTop => "Ir al principio",
        Text::ScrollToBottom => "Ir al final",
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    const SOURCE: &str = include_str!("i18n.rs");
    const INSTALLER: &str = include_str!("../../../packaging/windows/rustle.iss");

    const GOES_EN: [&str; 8] = [
        "session history",
        "jobs",
        "SSH hosts",
        "saved passwords and secrets",
        "aliases",
        "settings",
        "themes",
        "logs",
    ];

    const GOES_ES: [&str; 9] = [
        "historial de sesiones",
        "tareas",
        "hosts SSH",
        "contraseñas",
        "secretos guardados",
        "alias",
        "ajustes",
        "temas",
        "registros",
    ];

    const SAME_IN_BOTH: [&str; 19] = [
        "AppName",
        "TabControl",
        "TabAlias",
        "MenuApp",
        "MenuTerminal",
        "JobShell",
        "JobVariables",
        "StepPlaceholder",
        "TriggerManual",
        "ScheduleCron",
        "CronPlaceholder",
        "HostAddress",
        "IdentityPlaceholder",
        "HostsSection",
        "SectionGeneral",
        "StatusError",
        "UnitMegabytes",
        "CategoryApp",
        "CategoryTerminal",
    ];

    const WINDOWS_TEXTS: [Text; 36] = [
        Text::MenuView,
        Text::ToggleSidebar,
        Text::IncognitoBody,
        Text::DeleteSessionBody,
        Text::ResetBody,
        Text::RcBody,
        Text::AliasSaveFailed,
        Text::AliasReadFailed,
        Text::DeleteAliasBody,
        Text::DeleteRunBody,
        Text::JobVariablesHint,
        Text::SkipAsleep,
        Text::SecretStoredMark,
        Text::HostSecretRemoveFailed,
        Text::SecretSavedPlaceholder,
        Text::SecretKeychainHint,
        Text::WaitingForKeychain,
        Text::SaveInKeychain,
        Text::SavedMissing,
        Text::RememberInKeychain,
        Text::SecretKeptHint,
        Text::JobSecretRemoveFailed,
        Text::ClickSoundDescription,
        Text::AppearanceModeDescription,
        Text::RevealInFinder,
        Text::RevealFile,
        Text::FontFamilyDescription,
        Text::CursorBlinkDescription,
        Text::DeleteThemeBody,
        Text::RecordingHelp,
        Text::ShortcutNeedsModifier,
        Text::ReasonTranslocated,
        Text::ReasonReadOnly,
        Text::UpdateManualHint,
        Text::ReasonNotOfficial,
        Text::ReasonNotBundled,
    ];

    fn names_macos(shown: &str) -> bool {
        let words = [
            "aliases.sh",
            "Keychain",
            "Llavero",
            "Finder",
            "macOS",
            "Time Machine",
            "iTerm",
            "Applications",
            "Aplicaciones",
            "Reduce Motion",
            "Reducir movimiento",
        ];
        shown.contains(['⌘', '⌥', '⌃', '⇧', '↩', '⎋', '⇥', '⌫', '⌦'])
            || words.iter().any(|word| shown.contains(word))
            || shown
                .split(|letter: char| !letter.is_alphanumeric())
                .any(|word| word == "Mac")
    }

    fn between<'a>(start: &str, end: &str) -> &'a str {
        let from = SOURCE.find(start).unwrap();
        let to = from + SOURCE[from..].find(end).unwrap();
        &SOURCE[from..to]
    }

    fn variants() -> Vec<&'static str> {
        between("pub enum Text {", "\n}")
            .lines()
            .filter_map(|line| line.trim().strip_suffix(','))
            .collect()
    }

    fn catalog(start: &str, end: &str) -> HashMap<&'static str, &'static str> {
        between(start, end)
            .split("Text::")
            .skip(1)
            .filter_map(|arm| {
                let (name, rest) = arm.split_once(" =>")?;
                let literal = &rest[rest.find('"')? + 1..];
                let close = literal
                    .char_indices()
                    .find(|&(at, ch)| ch == '"' && !literal[..at].ends_with('\\'))?
                    .0;
                Some((name, &literal[..close]))
            })
            .collect()
    }

    #[test]
    fn every_text_is_translated_unless_it_reads_the_same_in_both() {
        let keys = variants();
        let english = catalog("fn english(", "fn spanish(");
        let spanish = catalog("fn spanish(", "mod tests {");
        assert!(keys.len() > 400, "{}", keys.len());
        assert_eq!(english.len(), keys.len());
        assert_eq!(spanish.len(), keys.len());
        assert_eq!(
            english["Cancel"],
            text(Platform::MacOs, Language::En, Text::Cancel)
        );
        assert_eq!(
            spanish["Cancel"],
            text(Platform::MacOs, Language::Es, Text::Cancel)
        );
        let same: Vec<&str> = keys
            .iter()
            .copied()
            .filter(|key| english[key] == spanish[key])
            .collect();
        assert_eq!(same, SAME_IN_BOTH);
    }

    #[test]
    fn picks_first_supported_language() {
        let tags = |list: &[&str]| list.iter().map(|tag| tag.to_string()).collect::<Vec<_>>();
        assert_eq!(
            Language::from_preferred(&tags(&["es-CO", "en-US"])),
            Language::Es
        );
        assert_eq!(
            Language::from_preferred(&tags(&["fr-FR", "en-GB"])),
            Language::En
        );
        assert_eq!(Language::from_preferred(&tags(&["pt-BR"])), Language::En);
        assert_eq!(Language::from_preferred(&[]), Language::En);
        assert_eq!(Language::from_tag("ES_419"), Some(Language::Es));
    }

    #[test]
    fn preference_resolution() {
        let system = vec!["es-ES".to_string()];
        assert_eq!(LanguagePreference::System.resolve(&system), Language::Es);
        assert_eq!(
            LanguagePreference::Fixed(Language::En).resolve(&system),
            Language::En
        );
    }

    #[test]
    fn catalogs_have_no_empty_entries() {
        for language in Language::ALL {
            assert!(!text(Platform::MacOs, language, Text::TabSessions).is_empty());
            assert!(!text(Platform::MacOs, language, Text::Connected).is_empty());
        }
        assert_ne!(
            text(Platform::MacOs, Language::En, Text::Cancel),
            text(Platform::MacOs, Language::Es, Text::Cancel)
        );
    }
    #[test]
    fn no_windows_text_names_anything_of_macos() {
        let overrides = between("fn windows(", "_ => return None");
        for (language, base) in [
            (Language::En, catalog("fn english(", "fn spanish(")),
            (Language::Es, catalog("fn spanish(", "mod tests {")),
        ] {
            for key in variants() {
                let own = overrides.contains(&format!("Text::{key} =>"));
                assert!(
                    own || !names_macos(base[key]),
                    "{key} needs a Windows text: {}",
                    base[key]
                );
            }
            for key in WINDOWS_TEXTS {
                let shown = text(Platform::Windows, language, key);
                assert!(!shown.is_empty() && !names_macos(shown), "{key:?}: {shown}");
            }
        }
        assert_eq!(overrides.matches("Text::").count(), WINDOWS_TEXTS.len());
    }

    #[test]
    fn macos_texts_come_from_the_catalog_alone() {
        for key in WINDOWS_TEXTS {
            assert_eq!(text(Platform::MacOs, Language::En, key), english(key));
            assert_eq!(text(Platform::MacOs, Language::Es, key), spanish(key));
            assert!(
                Language::ALL.into_iter().any(|language| {
                    text(Platform::Windows, language, key) != text(Platform::MacOs, language, key)
                }),
                "{key:?} says the same on both"
            );
        }
        assert_eq!(
            text(Platform::MacOs, Language::Es, Text::RevealInFinder),
            "Mostrar en Finder"
        );
    }

    #[test]
    fn windows_says_who_else_can_read_a_secret_and_what_a_deletion_leaves() {
        let en = |key| text(Platform::Windows, Language::En, key);
        let es = |key| text(Platform::Windows, Language::Es, key);
        assert_eq!(
            en(Text::SecretKeychainHint),
            "Saved in Windows Credential Manager. Encrypted for your Windows user; other programs you run can read it."
        );
        assert_eq!(
            es(Text::SecretKeychainHint),
            "Se guarda en el Administrador de credenciales de Windows. Está cifrado para tu usuario; otros programas que ejecutes pueden leerlo."
        );
        for key in [
            Text::DeleteSessionBody,
            Text::IncognitoBody,
            Text::ResetBody,
        ] {
            assert!(en(key).contains("up to 60 days with System Restore"));
            assert!(es(key).contains("hasta 60 días con Restaurar sistema"));
        }
    }

    #[test]
    fn a_deletion_ends_with_what_the_shell_itself_keeps() {
        let deleted = [
            "Your shell's own history of commands is not deleted.",
            "El historial de comandos propio de tu shell no se borra.",
        ];
        let incognito = [
            "Your shell may still keep its own history of commands.",
            "Tu shell puede seguir guardando su propio historial de comandos.",
        ];
        for platform in Platform::ALL {
            for (at, language) in [Language::En, Language::Es].into_iter().enumerate() {
                let session = text(platform, language, Text::DeleteSessionBody);
                let all = crate::format::delete_all_body(platform, language, 2, 10);
                assert!(session.ends_with(deleted[at]), "{session}");
                assert!(all.ends_with(deleted[at]), "{all}");
                let shown = text(platform, language, Text::IncognitoBody);
                assert!(shown.ends_with(incognito[at]), "{shown}");
            }
        }
    }

    #[test]
    fn a_run_that_was_cut_names_no_size_because_the_limit_is_a_setting() {
        for (platform, language) in Platform::ALL
            .into_iter()
            .flat_map(|platform| Language::ALL.map(|language| (platform, language)))
        {
            let shown = text(platform, language, Text::OutputNotKept);
            assert!(!shown.contains(|letter: char| letter.is_ascii_digit()));
        }
    }

    #[test]
    fn spanish_has_one_word_for_the_terminal_the_shell_and_the_computer() {
        let others = [
            "el terminal",
            "del terminal",
            "al terminal",
            "un terminal",
            "la shell",
            "una shell",
            "este pc",
            "cerrar sesión",
        ];
        let shared = catalog("fn spanish(", "mod tests {").into_values();
        let own = WINDOWS_TEXTS.map(|key| text(Platform::Windows, Language::Es, key));
        for shown in shared.chain(own) {
            let lower = shown.to_lowercase();
            assert!(!others.iter().any(|other| lower.contains(other)), "{shown}");
        }
    }

    #[test]
    fn deleting_everything_names_all_that_goes_in_the_app_and_in_the_uninstaller() {
        let asked = |start: &str| {
            INSTALLER
                .lines()
                .find_map(|line| line.strip_prefix(start))
                .unwrap()
        };
        for platform in [Platform::MacOs, Platform::Windows] {
            let shown = |language| text(platform, language, Text::ResetBody);
            assert!(shown(Language::En).contains("logs and downloaded updates from"));
            assert!(
                shown(Language::Es).contains("los registros y las actualizaciones descargadas")
            );
        }
        for (language, uninstaller, goes) in [
            (Language::En, asked("english.DeleteData="), &GOES_EN[..]),
            (Language::Es, asked("spanish.DeleteData="), &GOES_ES[..]),
        ] {
            for shown in [
                text(Platform::MacOs, language, Text::ResetBody),
                text(Platform::Windows, language, Text::ResetBody),
                text(Platform::MacOs, language, Text::ResetDescription),
                text(Platform::Windows, language, Text::ResetDescription),
                uninstaller,
            ] {
                for named in goes {
                    assert!(shown.contains(named), "{named} is missing: {shown}");
                }
            }
        }
    }
}
