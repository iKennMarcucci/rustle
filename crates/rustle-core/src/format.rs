use std::path::Path;

use crate::i18n::Language;
use crate::platform::Platform;
use crate::secret::SecretError;

const KIB: f64 = 1024.0;
const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
const MINUTE_MS: i64 = 60_000;
const HOUR_MS: i64 = 60 * MINUTE_MS;
const DAY_MS: i64 = 24 * HOUR_MS;
const NOTICE_PATH: usize = 120;
const LAST_WINDOWS_CODE: i32 = -0x1_0000;
const WINDOWS_CODES: [(u32, &str, &str); 5] = [
    (0xC000_013A, "interrupted", "interrumpido"),
    (
        0xC000_0005,
        "invalid memory access",
        "acceso no válido a memoria",
    ),
    (0xC000_00FD, "stack overflow", "desbordamiento de pila"),
    (0xC000_0135, "missing DLL", "falta una DLL"),
    (0xC000_0409, "crashed", "fallo interno"),
];

/// Formats a byte count with one decimal above a kilobyte.
///
/// # Arguments
/// * `language` - Picks the decimal separator.
/// * `bytes` - The size.
///
/// # Returns
/// Text such as `512 B`, `12 KB` or `1.5 MB` (`1,5 MB` in Spanish).
pub fn size(language: Language, bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / KIB;
    let mut unit = 0;
    while value >= KIB - 0.5 && unit + 1 < UNITS.len() {
        value /= KIB;
        unit += 1;
    }
    let text = if value >= 100.0 || value.fract() < 0.05 || value.fract() >= 0.95 {
        format!("{value:.0}")
    } else {
        format!("{value:.1}")
    };
    let text = match language {
        Language::En => text,
        Language::Es => text.replace('.', ","),
    };
    format!("{text} {}", UNITS[unit])
}

/// Describes how long ago something happened.
///
/// # Arguments
/// * `language` - The display language.
/// * `now_ms` - The current time in Unix milliseconds.
/// * `then_ms` - The moment in Unix milliseconds.
///
/// # Returns
/// Text such as `just now`, `5 min ago`, `3 h ago` or `2 d ago`.
pub fn ago(language: Language, now_ms: i64, then_ms: i64) -> String {
    let elapsed = now_ms.saturating_sub(then_ms).max(0);
    let amount = if elapsed < MINUTE_MS {
        None
    } else if elapsed < HOUR_MS {
        Some(format!("{} min", elapsed / MINUTE_MS))
    } else if elapsed < DAY_MS {
        Some(format!("{} h", elapsed / HOUR_MS))
    } else {
        Some(format!("{} d", elapsed / DAY_MS))
    };
    match (language, amount) {
        (Language::En, None) => "just now".to_string(),
        (Language::Es, None) => "ahora".to_string(),
        (Language::En, Some(amount)) => format!("{amount} ago"),
        (Language::Es, Some(amount)) => format!("hace {amount}"),
    }
}

/// Counts commands in words.
///
/// # Arguments
/// * `language` - The display language.
/// * `count` - How many.
///
/// # Returns
/// Text such as `1 command` or `14 comandos`.
pub fn commands(language: Language, count: u64) -> String {
    match (language, count) {
        (Language::En, 1) => "1 command".to_string(),
        (Language::En, _) => format!("{count} commands"),
        (Language::Es, 1) => "1 comando".to_string(),
        (Language::Es, _) => format!("{count} comandos"),
    }
}

/// Counts job steps in words.
///
/// # Arguments
/// * `language` - The display language.
/// * `count` - How many.
///
/// # Returns
/// Text such as `1 step` or `3 pasos`.
pub fn steps(language: Language, count: usize) -> String {
    match (language, count) {
        (Language::En, 1) => "1 step".to_string(),
        (Language::En, _) => format!("{count} steps"),
        (Language::Es, 1) => "1 paso".to_string(),
        (Language::Es, _) => format!("{count} pasos"),
    }
}

/// Names a step by its position.
///
/// # Arguments
/// * `language` - The display language.
/// * `number` - The position, counted from 1.
///
/// # Returns
/// Text such as `Step 2` or `Paso 2`.
pub fn step_title(language: Language, number: usize) -> String {
    match language {
        Language::En => format!("Step {number}"),
        Language::Es => format!("Paso {number}"),
    }
}

/// Names the copy a duplicated job starts as.
///
/// # Arguments
/// * `language` - The display language.
/// * `name` - The original job's name.
///
/// # Returns
/// Text such as `Deploy copy` or `Deploy (copia)`.
pub fn job_copy(language: Language, name: &str) -> String {
    match language {
        Language::En => format!("{name} copy"),
        Language::Es => format!("{name} (copia)"),
    }
}

/// Names the copy a duplicated host starts as.
///
/// # Arguments
/// * `language` - The display language.
/// * `name` - The original host's name.
///
/// # Returns
/// Text such as `Web copy` or `Web (copia)`.
pub fn host_copy(language: Language, name: &str) -> String {
    job_copy(language, name)
}

/// Says which saved host a host connects through.
///
/// # Arguments
/// * `language` - The display language.
/// * `name` - The jump host's name.
///
/// # Returns
/// Text such as `via Bastion`.
pub fn host_via(language: Language, name: &str) -> String {
    match language {
        Language::En => format!("via {name}"),
        Language::Es => format!("vía {name}"),
    }
}

/// Explains what deleting a host removes and which hosts lose their jump host.
///
/// # Arguments
/// * `language` - The display language.
/// * `name` - The host's name.
/// * `secret` - Whether the host has a secret saved in the Keychain.
/// * `dependents` - Names of the hosts that jump through it.
///
/// # Returns
/// One or two sentences.
pub fn delete_host_body(
    language: Language,
    name: &str,
    secret: bool,
    dependents: &[String],
) -> String {
    let removed = match (language, secret) {
        (Language::En, true) => format!("“{name}” and its saved secret will be deleted."),
        (Language::En, false) => format!("“{name}” will be deleted."),
        (Language::Es, true) => format!("Se borrará «{name}» y su secreto guardado."),
        (Language::Es, false) => format!("Se borrará «{name}»."),
    };
    let list = dependents.join(", ");
    let rerouted = match (language, dependents.len()) {
        (_, 0) => return removed,
        (Language::En, 1) => format!("{list} uses it as jump host and will connect directly."),
        (Language::En, _) => format!("{list} use it as jump host and will connect directly."),
        (Language::Es, 1) => {
            format!("{list} lo usa como host de salto y se conectará directamente.")
        }
        (Language::Es, _) => {
            format!("{list} lo usan como host de salto y se conectarán directamente.")
        }
    };
    format!("{removed} {rerouted}")
}

/// Names the label a host's Keychain item carries.
///
/// # Arguments
/// * `name` - The host's name.
///
/// # Returns
/// Text such as `Rustle — Bastion`.
pub fn keychain_label(name: &str) -> String {
    format!("Rustle — {name}")
}

/// Names a job secret's item so Keychain Access shows what it is.
///
/// # Arguments
/// * `job` - The job's name.
/// * `variable` - The secret variable.
///
/// # Returns
/// Text such as `Rustle — Deploy · TOKEN`.
pub fn job_keychain_label(job: &str, variable: &str) -> String {
    format!("Rustle — {job} · {variable}")
}

/// Says why a job secret could not be read from the Keychain.
///
/// # Arguments
/// * `platform` - The system the text is shown on.
/// * `language` - The display language.
/// * `variable` - The secret variable.
/// * `error` - The Keychain's error, or `None` when nothing is stored.
///
/// # Returns
/// Text such as `Keychain: access denied · TOKEN`.
pub fn keychain_read_problem(
    platform: Platform,
    language: Language,
    variable: &str,
    error: Option<SecretError>,
) -> String {
    let reason = match (error, language) {
        (None, Language::En) => "secret missing".to_string(),
        (None, Language::Es) => "falta el secreto".to_string(),
        (Some(SecretError::Denied), Language::En) => "access denied".to_string(),
        (Some(SecretError::Denied), Language::Es) => "acceso denegado".to_string(),
        (Some(SecretError::Unavailable), Language::En) => "not available".to_string(),
        (Some(SecretError::Unavailable), Language::Es) => "no disponible".to_string(),
        (Some(SecretError::Invalid), Language::En) => "secret damaged".to_string(),
        (Some(SecretError::Invalid), Language::Es) => "secreto dañado".to_string(),
        (Some(SecretError::Failed(code)), Language::En) => format!("failed ({code})"),
        (Some(SecretError::Failed(code)), Language::Es) => format!("falló ({code})"),
    };
    keychain_failure(platform, language, &format!("{reason} · {variable}"))
}

/// Says which step of a run is going.
///
/// # Arguments
/// * `language` - The display language.
/// * `step` - The step, counted from 1.
/// * `total` - How many steps the run has.
///
/// # Returns
/// Text such as `Step 2/5` or `Paso 2/5`.
pub fn step_progress(language: Language, step: usize, total: usize) -> String {
    match language {
        Language::En => format!("Step {step}/{total}"),
        Language::Es => format!("Paso {step}/{total}"),
    }
}

/// Says that a run is paused and where.
///
/// # Arguments
/// * `language` - The display language.
/// * `step` - The step, counted from 1.
/// * `total` - How many steps the run has.
///
/// # Returns
/// Text such as `Paused · step 2/5` or `En pausa · paso 2/5`.
pub fn paused_at(language: Language, step: usize, total: usize) -> String {
    match language {
        Language::En => format!("Paused · step {step}/{total}"),
        Language::Es => format!("En pausa · paso {step}/{total}"),
    }
}

/// Says when a failed step runs again.
///
/// # Arguments
/// * `language` - The display language.
/// * `seconds` - Whole seconds left, at least 1.
///
/// # Returns
/// Text such as `Retrying in 1 s` or `Reintento en 1 s`.
pub fn retrying_in(language: Language, seconds: u64) -> String {
    let seconds = seconds.max(1);
    match language {
        Language::En => format!("Retrying in {seconds} s"),
        Language::Es => format!("Reintento en {seconds} s"),
    }
}

/// Says at which step a run failed.
///
/// # Arguments
/// * `language` - The display language.
/// * `step` - The step, counted from 1.
///
/// # Returns
/// Text such as `Failed at step 3` or `Falló en el paso 3`.
pub fn failed_at(language: Language, step: usize) -> String {
    match language {
        Language::En => format!("Failed at step {step}"),
        Language::Es => format!("Falló en el paso {step}"),
    }
}

/// Announces that a job's run succeeded.
///
/// # Arguments
/// * `language` - The display language.
/// * `name` - The job's name.
///
/// # Returns
/// Text such as `Deploy finished` or `Deploy terminó`.
pub fn job_finished(language: Language, name: &str) -> String {
    match language {
        Language::En => format!("{name} finished"),
        Language::Es => format!("{name} terminó"),
    }
}

/// Announces that a job's run ended after steps that were allowed to fail did.
///
/// # Arguments
/// * `language` - The display language.
/// * `name` - The job's name.
///
/// # Returns
/// Text such as `Deploy finished with failures` or `Deploy terminó con fallos`.
pub fn job_finished_with_failures(language: Language, name: &str) -> String {
    match language {
        Language::En => format!("{name} finished with failures"),
        Language::Es => format!("{name} terminó con fallos"),
    }
}

/// Announces that a job's run failed.
///
/// # Arguments
/// * `language` - The display language.
/// * `name` - The job's name.
/// * `step` - The failed step, counted from 1.
///
/// # Returns
/// Text such as `Deploy failed at step 3` or `Deploy falló en el paso 3`.
pub fn job_failed_at(language: Language, name: &str, step: usize) -> String {
    match language {
        Language::En => format!("{name} failed at step {step}"),
        Language::Es => format!("{name} falló en el paso {step}"),
    }
}

/// Announces that a job's run was stopped.
///
/// # Arguments
/// * `language` - The display language.
/// * `name` - The job's name.
///
/// # Returns
/// Text such as `Deploy stopped` or `Deploy se detuvo`.
pub fn job_stopped(language: Language, name: &str) -> String {
    match language {
        Language::En => format!("{name} stopped"),
        Language::Es => format!("{name} se detuvo"),
    }
}

/// Announces that a job's run could not start a step.
///
/// # Arguments
/// * `language` - The display language.
/// * `name` - The job's name.
///
/// # Returns
/// Text such as `Deploy couldn't start` or `Deploy no pudo empezar`.
pub fn job_not_started(language: Language, name: &str) -> String {
    match language {
        Language::En => format!("{name} couldn't start"),
        Language::Es => format!("{name} no pudo empezar"),
    }
}

/// Explains what quitting does to running jobs.
///
/// # Arguments
/// * `language` - The display language.
/// * `count` - How many jobs are running.
///
/// # Returns
/// Text such as `2 jobs are running. Rustle stops them before quitting.`.
pub fn running_jobs(language: Language, count: usize) -> String {
    match (language, count) {
        (Language::En, 1) => "1 job is running. Rustle stops it before quitting.".to_string(),
        (Language::En, _) => {
            format!("{count} jobs are running. Rustle stops them before quitting.")
        }
        (Language::Es, 1) => "Hay 1 tarea en marcha. Rustle la detiene antes de salir.".to_string(),
        (Language::Es, _) => {
            format!("Hay {count} tareas en marcha. Rustle las detiene antes de salir.")
        }
    }
}

/// Says what quitting stops: running jobs, open SSH connections or both.
///
/// # Arguments
/// * `language` - The display language.
/// * `runs` - How many jobs run.
/// * `connections` - How many SSH connections are open.
///
/// # Returns
/// Text such as `2 jobs running, 1 SSH connection open. Rustle stops them before quitting.`.
pub fn running_work(language: Language, runs: usize, connections: usize) -> String {
    if connections == 0 {
        return running_jobs(language, runs);
    }
    let (open, adjective) = match (language, connections) {
        (Language::En, 1) => ("1 SSH connection".to_string(), "is open"),
        (Language::En, _) => (format!("{connections} SSH connections"), "are open"),
        (Language::Es, 1) => ("1 conexión SSH".to_string(), "abierta"),
        (Language::Es, _) => (format!("{connections} conexiones SSH"), "abiertas"),
    };
    match (language, runs, connections) {
        (Language::En, 0, 1) => format!("{open} {adjective}. Rustle closes it before quitting."),
        (Language::En, 0, _) => format!("{open} {adjective}. Rustle closes them before quitting."),
        (Language::En, 1, _) => {
            format!("1 job running, {open} open. Rustle stops them before quitting.")
        }
        (Language::En, _, _) => {
            format!("{runs} jobs running, {open} open. Rustle stops them before quitting.")
        }
        (Language::Es, 0, 1) => format!("Hay {open} {adjective}. Rustle la cierra antes de salir."),
        (Language::Es, 0, _) => {
            format!("Hay {open} {adjective}. Rustle las cierra antes de salir.")
        }
        (Language::Es, 1, _) => {
            format!("1 tarea en marcha y {open} {adjective}. Rustle las detiene antes de salir.")
        }
        (Language::Es, _, _) => format!(
            "{runs} tareas en marcha y {open} {adjective}. Rustle las detiene antes de salir."
        ),
    }
}

/// Says that closing a host session ends its connection.
///
/// # Arguments
/// * `language` - The display language.
/// * `name` - The host's name.
///
/// # Returns
/// Text such as `This ends the SSH connection to Web.`.
pub fn ends_connection(language: Language, name: &str) -> String {
    match language {
        Language::En => format!("This ends the SSH connection to {name}."),
        Language::Es => format!("Esto termina la conexión SSH con {name}."),
    }
}

/// Says that a connection waits for an answer in a session that is not in front.
///
/// # Arguments
/// * `language` - The display language.
/// * `name` - The host's name.
///
/// # Returns
/// Text such as `Web is waiting for you`.
pub fn waiting_for_you(language: Language, name: &str) -> String {
    match language {
        Language::En => format!("{name} is waiting for you"),
        Language::Es => format!("{name} espera tu respuesta"),
    }
}

/// Titles the dialog that asks for a host's password or key passphrase.
///
/// # Arguments
/// * `language` - The display language.
/// * `passphrase` - True for a key passphrase, false for a password.
/// * `name` - The host's name.
///
/// # Returns
/// Text such as `Password for Web` or `Frase de contraseña de Web`.
pub fn secret_title(language: Language, passphrase: bool, name: &str) -> String {
    match (language, passphrase) {
        (Language::En, false) => format!("Password for {name}"),
        (Language::En, true) => format!("Passphrase for {name}"),
        (Language::Es, false) => format!("Contraseña de {name}"),
        (Language::Es, true) => format!("Frase de contraseña de {name}"),
    }
}

/// Says that a secret typed at connect was saved in the Keychain.
///
/// # Arguments
/// * `platform` - The system the text is shown on.
/// * `language` - The display language.
/// * `name` - The host's name.
///
/// # Returns
/// Text such as `Saved the secret for Web in your Keychain`.
pub fn secret_saved(platform: Platform, language: Language, name: &str) -> String {
    match (platform, language) {
        (Platform::MacOs, Language::En) => format!("Saved the secret for {name} in your Keychain"),
        (Platform::MacOs, Language::Es) => format!("Secreto de {name} guardado en tu Llavero"),
        (Platform::Windows, Language::En) => {
            format!("Saved the secret for {name} in Credential Manager")
        }
        (Platform::Windows, Language::Es) => {
            format!("Secreto de {name} guardado en el Administrador de credenciales")
        }
    }
}

/// Says that a secret typed at connect could not be saved.
///
/// # Arguments
/// * `language` - The display language.
/// * `name` - The host's name.
/// * `reason` - The Keychain's reason.
///
/// # Returns
/// Text such as `Could not save the secret for Web: access denied`.
pub fn secret_not_saved(language: Language, name: &str, reason: &str) -> String {
    match language {
        Language::En => format!("Could not save the secret for {name}: {reason}"),
        Language::Es => format!("No se pudo guardar el secreto de {name}: {reason}"),
    }
}

/// Says that a host seems to refuse its saved secret.
///
/// # Arguments
/// * `language` - The display language.
/// * `name` - The host's name.
///
/// # Returns
/// Text such as `Web did not accept its saved secret; you will be asked next time`.
pub fn secret_refused(language: Language, name: &str) -> String {
    match language {
        Language::En => {
            format!("{name} did not accept its saved secret; you will be asked next time")
        }
        Language::Es => {
            format!("{name} no aceptó su secreto guardado; la próxima vez se te preguntará")
        }
    }
}

/// Says that a connection to a host failed.
///
/// # Arguments
/// * `language` - The display language.
/// * `name` - The host's name.
///
/// # Returns
/// Text such as `Could not connect to Web`.
pub fn connection_failed(language: Language, name: &str) -> String {
    match language {
        Language::En => format!("Could not connect to {name}"),
        Language::Es => format!("No se pudo conectar a {name}"),
    }
}

/// Explains why ssh will not use a key file and what to do about it.
///
/// # Arguments
/// * `language` - The display language.
/// * `accounts` - Who else may open the file.
///
/// # Returns
/// Two short sentences.
pub fn key_exposed(language: Language, accounts: &str) -> String {
    match language {
        Language::En => format!(
            "ssh refuses this key because others can open it: {accounts}. In its Properties → Security, leave only your user."
        ),
        Language::Es => format!(
            "ssh rechaza esta llave porque otros pueden abrirla: {accounts}. En Propiedades → Seguridad, deja solo tu usuario."
        ),
    }
}

/// Prefixes a Keychain failure so the reader knows where it comes from.
///
/// # Arguments
/// * `platform` - The system the text is shown on.
/// * `language` - The display language.
/// * `message` - The failure's message.
///
/// # Returns
/// Text such as `Keychain: access denied`.
pub fn keychain_failure(platform: Platform, language: Language, message: &str) -> String {
    let source = match (platform, language) {
        (Platform::MacOs, Language::En) => "Keychain",
        (Platform::MacOs, Language::Es) => "Llavero",
        (Platform::Windows, Language::En) => "Credential Manager",
        (Platform::Windows, Language::Es) => "Administrador de credenciales",
    };
    format!("{source}: {message}")
}

/// Says that a job is still running.
///
/// # Arguments
/// * `language` - The display language.
/// * `name` - The job's name.
///
/// # Returns
/// Text such as `Deploy is still running.` or `Deploy sigue en marcha.`.
pub fn still_running(language: Language, name: &str) -> String {
    match language {
        Language::En => format!("{name} is still running."),
        Language::Es => format!("{name} sigue en marcha."),
    }
}

/// Titles the dialog that asks for a run's values.
///
/// # Arguments
/// * `language` - The display language.
/// * `name` - The job's name.
///
/// # Returns
/// Text such as `Run Deploy` or `Ejecutar Deploy`.
pub fn play_title(language: Language, name: &str) -> String {
    match language {
        Language::En => format!("Run {name}"),
        Language::Es => format!("Ejecutar {name}"),
    }
}

/// Shows a duration as a clock.
///
/// # Arguments
/// * `millis` - The duration in milliseconds.
///
/// # Returns
/// Text such as `00:34` or `1:02:03`.
pub fn clock(millis: u128) -> String {
    let seconds = millis / 1000;
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

/// Describes how much of the storage limit is in use.
///
/// # Arguments
/// * `language` - The display language.
/// * `used` - Bytes in use.
/// * `limit` - The limit in bytes.
///
/// # Returns
/// Text such as `12 MB of 512 MB`.
pub fn storage(language: Language, used: u64, limit: u64) -> String {
    let (used, limit) = (size(language, used), size(language, limit));
    match language {
        Language::En => format!("{used} of {limit}"),
        Language::Es => format!("{used} de {limit}"),
    }
}

/// Reports a finished deletion.
///
/// # Arguments
/// * `language` - The display language.
/// * `sessions` - How many sessions were deleted.
/// * `bytes` - The space freed.
///
/// # Returns
/// Text such as `Deleted 3 sessions, 4.5 MB freed`.
pub fn deleted(language: Language, sessions: usize, bytes: u64) -> String {
    let freed = size(language, bytes);
    match (language, sessions) {
        (Language::En, 1) => format!("Deleted 1 session, {freed} freed"),
        (Language::En, _) => format!("Deleted {sessions} sessions, {freed} freed"),
        (Language::Es, 1) => format!("Se borró 1 sesión y se liberaron {freed}"),
        (Language::Es, _) => format!("Se borraron {sessions} sesiones y se liberaron {freed}"),
    }
}

/// Names the computer Rustle runs on.
///
/// # Arguments
/// * `platform` - The system the text is shown on.
/// * `language` - The display language.
///
/// # Returns
/// Text such as `this Mac`.
fn this_computer(platform: Platform, language: Language) -> &'static str {
    match (platform, language) {
        (Platform::MacOs, Language::En) => "this Mac",
        (Platform::MacOs, Language::Es) => "este Mac",
        (Platform::Windows, Language::En) => "this PC",
        (Platform::Windows, Language::Es) => "este equipo",
    }
}

/// Says which copies of deleted data the system may still hold.
///
/// # Arguments
/// * `platform` - The system the text is shown on.
/// * `language` - The display language.
///
/// # Returns
/// One sentence.
fn kept_copies(platform: Platform, language: Language) -> &'static str {
    match (platform, language) {
        (Platform::MacOs, Language::En) => {
            "macOS may keep local Time Machine snapshots for up to about 24 hours."
        }
        (Platform::MacOs, Language::Es) => {
            "macOS puede conservar instantáneas locales de Time Machine hasta unas 24 horas."
        }
        (Platform::Windows, Language::En) => {
            "Windows may keep restore points that still contain them, usually for about 3 days and up to 60 days with System Restore."
        }
        (Platform::Windows, Language::Es) => {
            "Windows puede conservar puntos de restauración que aún los contengan, normalmente unos 3 días y hasta 60 días con Restaurar sistema."
        }
    }
}

/// Explains what deleting all history removes.
///
/// # Arguments
/// * `platform` - The system the text is shown on.
/// * `language` - The display language.
/// * `sessions` - How many closed sessions there are.
/// * `bytes` - Their size.
///
/// # Returns
/// The confirmation text.
pub fn delete_all_body(
    platform: Platform,
    language: Language,
    sessions: usize,
    bytes: u64,
) -> String {
    let total = size(language, bytes);
    let here = this_computer(platform, language);
    let copies = kept_copies(platform, language);
    match language {
        Language::En => format!(
            "Rustle removes the commands and output of {} ({total}) from {here}. Open sessions stay; closed ones go even if pinned. {copies} Your shell's own history of commands is not deleted.",
            if sessions == 1 {
                "1 closed session".to_string()
            } else {
                format!("{sessions} closed sessions")
            }
        ),
        Language::Es => format!(
            "Rustle borra de {here} los comandos y la salida de {} ({total}). Las sesiones abiertas se mantienen; las cerradas se borran aunque estén fijadas. {copies} El historial de comandos propio de tu shell no se borra.",
            if sessions == 1 {
                "1 sesión cerrada".to_string()
            } else {
                format!("{sessions} sesiones cerradas")
            }
        ),
    }
}

/// Explains what clearing a job's run history removes.
///
/// # Arguments
/// * `platform` - The system the text is shown on.
/// * `language` - The display language.
/// * `runs` - How many finished runs there are.
/// * `bytes` - Their size.
/// * `running` - True when a run of the job is in progress.
///
/// # Returns
/// The confirmation text.
pub fn clear_runs_body(
    platform: Platform,
    language: Language,
    runs: usize,
    bytes: u64,
    running: bool,
) -> String {
    let total = size(language, bytes);
    let here = this_computer(platform, language);
    let body = match (language, runs) {
        (Language::En, 1) => format!("Rustle removes 1 run and its output ({total}) from {here}."),
        (Language::En, _) => {
            format!("Rustle removes {runs} runs and their output ({total}) from {here}.")
        }
        (Language::Es, 1) => format!("Rustle borra de {here} 1 ejecución y su salida ({total})."),
        (Language::Es, _) => {
            format!("Rustle borra de {here} {runs} ejecuciones y su salida ({total}).")
        }
    };
    if !running {
        return body;
    }
    match language {
        Language::En => format!("{body} The run in progress stays."),
        Language::Es => format!("{body} La ejecución en marcha se mantiene."),
    }
}

/// Names a log entry for scheduled runs that did not happen.
///
/// # Arguments
/// * `language` - The display language.
/// * `count` - How many fires were skipped.
///
/// # Returns
/// Text such as `Skipped` or `Skipped ×3`.
pub fn skipped_times(language: Language, count: u32) -> String {
    let word = match language {
        Language::En => "Skipped",
        Language::Es => "Omitida",
    };
    match count {
        0 | 1 => word.to_string(),
        _ => format!("{word} ×{count}"),
    }
}

/// Explains a character an alias name cannot hold.
///
/// # Arguments
/// * `language` - The display language.
/// * `character` - The character.
///
/// # Returns
/// The message, with the allowed characters.
pub fn alias_bad_character(language: Language, character: char) -> String {
    if character.is_whitespace() {
        return match language {
            Language::En => {
                "A name can't have spaces; use letters, digits and _ - . + : @ , %".to_string()
            }
            Language::Es => {
                "Un nombre no puede tener espacios; usa letras, números y _ - . + : @ , %"
                    .to_string()
            }
        };
    }
    match language {
        Language::En => {
            format!("“{character}” can't be in a name; use letters, digits and _ - . + : @ , %")
        }
        Language::Es => {
            format!("“{character}” no puede ir en un nombre; usa letras, números y _ - . + : @ , %")
        }
    }
}

/// Explains a character an alias name cannot start with.
///
/// # Arguments
/// * `language` - The display language.
/// * `character` - The first character.
///
/// # Returns
/// The message.
pub fn alias_bad_start(language: Language, character: char) -> String {
    match language {
        Language::En => format!("A name can't start with “{character}”"),
        Language::Es => format!("Un nombre no puede empezar por “{character}”"),
    }
}

/// Warns that an alias hides a command of the same name.
///
/// # Arguments
/// * `language` - The display language.
/// * `name` - The command.
///
/// # Returns
/// The hint.
pub fn alias_hides_command(language: Language, name: &str) -> String {
    match language {
        Language::En => format!("Hides the command “{name}” in your shell"),
        Language::Es => format!("Oculta el comando “{name}” de tu shell"),
    }
}

/// Warns that an alias replaces one the shell already defines.
///
/// # Arguments
/// * `language` - The display language.
/// * `name` - The shell's alias.
///
/// # Returns
/// The hint.
pub fn alias_replaces_shell_alias(language: Language, name: &str) -> String {
    match language {
        Language::En => format!("Replaces your shell's alias “{name}”"),
        Language::Es => format!("Reemplaza el alias “{name}” de tu shell"),
    }
}

/// Counts part of a few things.
///
/// # Arguments
/// * `language` - The display language.
/// * `part` - How many.
/// * `total` - Of how many.
///
/// # Returns
/// Such as `1 of 3`.
pub fn part_of(language: Language, part: usize, total: usize) -> String {
    match language {
        Language::En => format!("{part} of {total}"),
        Language::Es => format!("{part} de {total}"),
    }
}

/// Explains that a shell cannot run a command by an alias's name.
///
/// # Arguments
/// * `language` - The display language.
/// * `shell` - The shell's name.
///
/// # Returns
/// The message.
pub fn alias_unusable(language: Language, shell: &str) -> String {
    match language {
        Language::En => format!("{shell} can't run a command with this name"),
        Language::Es => format!("{shell} no puede ejecutar un comando con este nombre"),
    }
}

/// Explains that none of the shells an alias is for is installed.
///
/// # Arguments
/// * `language` - The display language.
/// * `shells` - The names of the shells.
///
/// # Returns
/// The message.
pub fn alias_shell_missing(language: Language, shells: &str) -> String {
    match language {
        Language::En => format!("This alias needs {shells}, which is not installed"),
        Language::Es => format!("Este alias necesita {shells}, que no está instalado"),
    }
}

/// Explains that a shell would wait for the rest of an alias's command.
///
/// # Arguments
/// * `language` - The display language.
/// * `shell` - The shell's name.
///
/// # Returns
/// The message.
pub fn alias_unfinished(language: Language, shell: &str) -> String {
    match language {
        Language::En => format!("In {shell} this command is not complete"),
        Language::Es => format!("En {shell} este comando no está completo"),
    }
}

/// Reports a startup file the purge took Rustle's line out of.
///
/// # Arguments
/// * `language` - The display language.
/// * `path` - The startup file.
///
/// # Returns
/// The line.
pub fn rc_line_removed(language: Language, path: &str) -> String {
    match language {
        Language::En => format!("Removed Rustle's line from {path}"),
        Language::Es => format!("Se quitó la línea de Rustle de {path}"),
    }
}

/// Reports a startup file whose own line the purge left alone.
///
/// # Arguments
/// * `language` - The display language.
/// * `path` - The startup file.
///
/// # Returns
/// The line.
pub fn rc_line_kept(language: Language, path: &str) -> String {
    match language {
        Language::En => format!("Left your own line in {path}"),
        Language::Es => format!("Se dejó tu propia línea en {path}"),
    }
}

/// Reports a startup file the purge could not edit.
///
/// # Arguments
/// * `language` - The display language.
/// * `path` - The startup file.
/// * `reason` - The system's error.
///
/// # Returns
/// The line.
pub fn rc_line_not_removed(language: Language, path: &str, reason: &str) -> String {
    match language {
        Language::En => format!("Couldn't remove Rustle's line from {path}: {reason}"),
        Language::Es => format!("No se pudo quitar la línea de Rustle de {path}: {reason}"),
    }
}

/// Explains why the app could not start.
///
/// # Arguments
/// * `language` - The display language.
/// * `reason` - What failed, as the system says it.
/// * `folder` - Where the details are.
///
/// # Returns
/// Three short paragraphs.
pub fn start_failed(language: Language, reason: &str, folder: &Path) -> String {
    let folder = folder.display();
    match language {
        Language::En => format!(
            "Rustle could not start.\n\n{reason}\n\nIf this is about graphics, updating the graphics driver usually fixes it. The details are in {folder}"
        ),
        Language::Es => format!(
            "Rustle no pudo iniciarse.\n\n{reason}\n\nSi se trata de los gráficos, actualizar el controlador de la tarjeta gráfica suele resolverlo. Los detalles están en {folder}"
        ),
    }
}

/// Names the entry that leads to a program's download page.
///
/// # Arguments
/// * `language` - The display language.
/// * `name` - The program.
///
/// # Returns
/// Text such as `Install Git Bash…`.
pub fn install(language: Language, name: &str) -> String {
    match language {
        Language::En => format!("Install {name}…"),
        Language::Es => format!("Instalar {name}…"),
    }
}

/// Names the setting that turns the blocks of a shell on and off.
///
/// # Arguments
/// * `language` - The display language.
/// * `name` - The shell.
///
/// # Returns
/// Text such as `Blocks in PowerShell`.
pub fn shell_blocks(language: Language, name: &str) -> String {
    match language {
        Language::En => format!("Blocks in {name}"),
        Language::Es => format!("Bloques en {name}"),
    }
}

/// Writes an exit code as people know it: the codes Windows itself ends a program with are hexadecimal.
///
/// # Arguments
/// * `language` - The display language.
/// * `code` - The exit code.
///
/// # Returns
/// Text such as `3`, `-1` or `0xC000013A interrupted`.
pub fn exit_code(language: Language, code: i32) -> String {
    if code > LAST_WINDOWS_CODE {
        return code.to_string();
    }
    let number = u32::from_ne_bytes(code.to_ne_bytes());
    let name = WINDOWS_CODES
        .iter()
        .find(|(known, ..)| *known == number)
        .map(|(_, english, spanish)| match language {
            Language::En => format!(" {english}"),
            Language::Es => format!(" {spanish}"),
        });
    format!("0x{number:08X}{}", name.unwrap_or_default())
}

/// Tells that a session reopened with another shell.
///
/// # Arguments
/// * `language` - The display language.
/// * `name` - The shell it runs now.
///
/// # Returns
/// The notice.
pub fn shell_replaced(language: Language, name: &str) -> String {
    match language {
        Language::En => {
            format!("The shell this session used is not installed any more. It opened with {name}.")
        }
        Language::Es => {
            format!("El shell que usaba esta sesión ya no está instalado. Se abrió con {name}.")
        }
    }
}

/// Tells that Rustle was asked to open something that is not a folder it can start a session in.
///
/// # Arguments
/// * `language` - The display language.
/// * `asked` - The folder or the arguments; the middle of a long text is left out.
///
/// # Returns
/// The notice.
pub fn not_a_folder(language: Language, asked: &str) -> String {
    let asked = without_middle(asked, NOTICE_PATH);
    match language {
        Language::En => format!("Couldn't open “{asked}”. It isn't a folder Rustle can use."),
        Language::Es => {
            format!("No se pudo abrir «{asked}». No es una carpeta que Rustle pueda usar.")
        }
    }
}

/// Leaves out the middle of a long text.
///
/// # Arguments
/// * `text` - The text.
/// * `most` - How many characters may stay.
///
/// # Returns
/// The text, with `…` in the middle when it was longer.
fn without_middle(text: &str, most: usize) -> String {
    let letters: Vec<char> = text.chars().collect();
    if letters.len() <= most {
        return text.to_string();
    }
    let (start, end) = (&letters[..most / 2], &letters[letters.len() - most / 2..]);
    start.iter().chain(&['…']).chain(end).collect()
}

/// Reports a path the purge removed.
///
/// # Arguments
/// * `language` - The display language.
/// * `path` - The path.
/// * `bytes` - Its size.
///
/// # Returns
/// Text such as `Removed /x (2 KB)`.
pub fn removed(language: Language, path: &str, bytes: u64) -> String {
    let freed = size(language, bytes);
    match language {
        Language::En => format!("Removed {path} ({freed})"),
        Language::Es => format!("Borrado {path} ({freed})"),
    }
}

/// Reports a path the purge could not remove.
///
/// # Arguments
/// * `language` - The display language.
/// * `path` - The path.
/// * `reason` - The system's error.
///
/// # Returns
/// Text such as `Could not remove /x: Permission denied`.
pub fn not_removed(language: Language, path: &str, reason: &str) -> String {
    match language {
        Language::En => format!("Could not remove {path}: {reason}"),
        Language::Es => format!("No se pudo borrar {path}: {reason}"),
    }
}

/// Reports how many Keychain items a purge removed.
///
/// # Arguments
/// * `platform` - The system the text is shown on.
/// * `language` - The display language.
/// * `count` - How many items went.
///
/// # Returns
/// Text such as `Removed 2 Keychain items`.
pub fn keychain_removed(platform: Platform, language: Language, count: usize) -> String {
    match (platform, language, count) {
        (Platform::MacOs, Language::En, 1) => "Removed 1 Keychain item".to_string(),
        (Platform::MacOs, Language::En, _) => format!("Removed {count} Keychain items"),
        (Platform::MacOs, Language::Es, 1) => "Se quitó 1 elemento del Llavero".to_string(),
        (Platform::MacOs, Language::Es, _) => format!("Se quitaron {count} elementos del Llavero"),
        (Platform::Windows, Language::En, _) => {
            format!("Removed saved secrets from Windows Credential Manager: {count}")
        }
        (Platform::Windows, Language::Es, _) => {
            format!("Secretos quitados del Administrador de credenciales de Windows: {count}")
        }
    }
}

/// Reports that a purge could not remove Rustle's Keychain items, and where to do it by hand.
///
/// # Arguments
/// * `platform` - The system the text is shown on.
/// * `language` - The display language.
/// * `reason` - Why.
///
/// # Returns
/// The line.
pub fn keychain_not_removed(platform: Platform, language: Language, reason: &str) -> String {
    match (platform, language) {
        (Platform::MacOs, Language::En) => format!(
            "Keychain items could not be removed: {reason} — remove them in Keychain Access, search for Rustle"
        ),
        (Platform::MacOs, Language::Es) => format!(
            "No se pudieron quitar los elementos del Llavero: {reason} — quítalos en Acceso a Llaveros buscando Rustle"
        ),
        (Platform::Windows, Language::En) => format!(
            "Saved secrets could not be removed: {reason} — remove them in Control Panel, Credential Manager, looking for Rustle"
        ),
        (Platform::Windows, Language::Es) => format!(
            "No se pudieron quitar los secretos guardados: {reason} — quítalos en Panel de control, Administrador de credenciales, buscando Rustle"
        ),
    }
}

/// Reports the total space a purge freed.
///
/// # Arguments
/// * `language` - The display language.
/// * `bytes` - The space freed.
///
/// # Returns
/// Text such as `Freed 3 MB`.
pub fn freed(language: Language, bytes: u64) -> String {
    let total = size(language, bytes);
    match language {
        Language::En => format!("Freed {total}"),
        Language::Es => format!("Se liberaron {total}"),
    }
}

/// Counts stored sessions with their size.
///
/// # Arguments
/// * `language` - The display language.
/// * `count` - How many sessions.
/// * `bytes` - Their size.
///
/// # Returns
/// Text such as `143 sessions · 212 MB` or `1 sesión · 4 KB`.
pub fn stored_sessions(language: Language, count: usize, bytes: u64) -> String {
    let total = size(language, bytes);
    match (language, count) {
        (Language::En, 1) => format!("1 session · {total}"),
        (Language::En, _) => format!("{count} sessions · {total}"),
        (Language::Es, 1) => format!("1 sesión · {total}"),
        (Language::Es, _) => format!("{count} sesiones · {total}"),
    }
}

/// Counts stored job runs with their size.
///
/// # Arguments
/// * `language` - The display language.
/// * `count` - How many runs.
/// * `bytes` - Their size.
///
/// # Returns
/// Text such as `57 runs · 3.1 MB` or `1 ejecución · 8 KB`.
pub fn stored_runs(language: Language, count: usize, bytes: u64) -> String {
    let total = size(language, bytes);
    match (language, count) {
        (Language::En, 1) => format!("1 run · {total}"),
        (Language::En, _) => format!("{count} runs · {total}"),
        (Language::Es, 1) => format!("1 ejecución · {total}"),
        (Language::Es, _) => format!("{count} ejecuciones · {total}"),
    }
}

/// Says what a lower session limit removes at once.
///
/// # Arguments
/// * `language` - The display language.
/// * `deleted` - Sessions deleted.
/// * `trimmed` - Sessions shortened.
/// * `bytes` - The space freed.
///
/// # Returns
/// Text such as `This removes 12 sessions (48 MB) now.`
pub fn session_removal(language: Language, deleted: usize, trimmed: usize, bytes: u64) -> String {
    let freed = size(language, bytes);
    let sessions = |count: usize| match (language, count) {
        (Language::En, 1) => "1 session".to_string(),
        (Language::En, _) => format!("{count} sessions"),
        (Language::Es, 1) => "1 sesión".to_string(),
        (Language::Es, _) => format!("{count} sesiones"),
    };
    match (language, deleted, trimmed) {
        (Language::En, _, 0) => format!("This removes {} ({freed}) now.", sessions(deleted)),
        (Language::Es, _, 0) => format!("Esto borra {} ({freed}) ahora.", sessions(deleted)),
        (Language::En, 0, _) => format!("This shortens {} ({freed}) now.", sessions(trimmed)),
        (Language::Es, 0, _) => format!("Esto acorta {} ({freed}) ahora.", sessions(trimmed)),
        (Language::En, _, _) => format!(
            "This removes {} and shortens {trimmed} ({freed}) now.",
            sessions(deleted)
        ),
        (Language::Es, _, _) => format!(
            "Esto borra {} y acorta {trimmed} ({freed}) ahora.",
            sessions(deleted)
        ),
    }
}

/// Says what a lower run limit removes at once.
///
/// # Arguments
/// * `language` - The display language.
/// * `runs` - Runs deleted.
/// * `bytes` - The space freed.
///
/// # Returns
/// Text such as `This removes 30 runs (5 MB) now.`
pub fn run_removal(language: Language, runs: usize, bytes: u64) -> String {
    let freed = size(language, bytes);
    match (language, runs) {
        (Language::En, 1) => format!("This removes 1 run ({freed}) now."),
        (Language::En, _) => format!("This removes {runs} runs ({freed}) now."),
        (Language::Es, 1) => format!("Esto borra 1 ejecución ({freed}) ahora."),
        (Language::Es, _) => format!("Esto borra {runs} ejecuciones ({freed}) ahora."),
    }
}

/// Says that a version of Rustle can be installed.
///
/// # Arguments
/// * `language` - The display language.
/// * `version` - The version.
///
/// # Returns
/// Text such as `Rustle 0.5.1 is available`.
pub fn update_available(language: Language, version: &str) -> String {
    match language {
        Language::En => format!("Rustle {version} is available"),
        Language::Es => format!("Rustle {version} está disponible"),
    }
}

/// Says that a downloaded version of Rustle waits to be installed.
///
/// # Arguments
/// * `language` - The display language.
/// * `version` - The version.
///
/// # Returns
/// Text such as `Rustle 0.5.1 is ready to install`.
pub fn update_ready(language: Language, version: &str) -> String {
    match language {
        Language::En => format!("Rustle {version} is ready to install"),
        Language::Es => format!("Rustle {version} está lista para instalarse"),
    }
}

/// Shows how far a download is.
///
/// # Arguments
/// * `language` - The display language.
/// * `received` - Bytes so far.
/// * `total` - Bytes expected.
///
/// # Returns
/// Text such as `Downloading… 42%` or `Descargando… 42 %`.
pub fn update_downloading(language: Language, received: u64, total: u64) -> String {
    let percent = download_percent(received, total);
    match language {
        Language::En => format!("Downloading… {percent}%"),
        Language::Es => format!("Descargando… {percent} %"),
    }
}

/// Works out the whole percent of a download, never past 100.
///
/// # Arguments
/// * `received` - Bytes so far.
/// * `total` - Bytes expected.
///
/// # Returns
/// 0 to 100.
pub fn download_percent(received: u64, total: u64) -> u64 {
    if total == 0 {
        0
    } else {
        let whole = u128::from(received.min(total)) * 100 / u128::from(total);
        u64::try_from(whole).unwrap_or(100)
    }
}

/// Says that Rustle is current and when it last looked.
///
/// # Arguments
/// * `language` - The display language.
/// * `ago` - When, as `ago` writes it.
///
/// # Returns
/// Text such as `Up to date · checked 5 min ago`.
pub fn update_checked(language: Language, ago: &str) -> String {
    match language {
        Language::En => format!("Up to date · checked {ago}"),
        Language::Es => format!("Al día · comprobado {ago}"),
    }
}

/// Explains why a check or an update did not work.
///
/// # Arguments
/// * `language` - The display language.
/// * `checking` - True when it was the check that failed, false for the download or install.
/// * `problem` - What went wrong.
///
/// # Returns
/// Text such as `Couldn't update Rustle: The download is damaged`.
pub fn update_problem(language: Language, checking: bool, problem: &str) -> String {
    match (language, checking) {
        (Language::En, true) => format!("Couldn't check for updates: {problem}"),
        (Language::En, false) => format!("Couldn't update Rustle: {problem}"),
        (Language::Es, true) => format!("No se pudo buscar actualizaciones: {problem}"),
        (Language::Es, false) => format!("No se pudo actualizar Rustle: {problem}"),
    }
}

/// Says which shortcuts change the text size too.
///
/// # Arguments
/// * `language` - The display language.
/// * `zoom_in` - The label of the shortcut that makes the text bigger, when it has one.
/// * `zoom_out` - The label of the one that makes it smaller, when it has one.
///
/// # Returns
/// The sentence, or `None` when neither command has a shortcut.
pub fn font_size_shortcuts(
    language: Language,
    zoom_in: Option<&str>,
    zoom_out: Option<&str>,
) -> Option<String> {
    let text = match (language, zoom_in, zoom_out) {
        (_, None, None) => return None,
        (Language::En, Some(bigger), Some(smaller)) => {
            format!("{bigger} and {smaller} change it too")
        }
        (Language::Es, Some(bigger), Some(smaller)) => {
            format!("{bigger} y {smaller} también lo cambian")
        }
        (Language::En, Some(only), None) | (Language::En, None, Some(only)) => {
            format!("{only} changes it too")
        }
        (Language::Es, Some(only), None) | (Language::Es, None, Some(only)) => {
            format!("{only} también lo cambia")
        }
    };
    Some(text)
}

#[cfg(test)]
mod tests {
    const MAC_WORDS: [&str; 5] = ["Keychain", "Llavero", "Mac", "macOS", "Time Machine"];

    #[test]
    fn update_texts_name_the_version_and_progress_in_both_languages() {
        assert_eq!(
            update_available(Language::En, "0.5.1"),
            "Rustle 0.5.1 is available"
        );
        assert_eq!(
            update_ready(Language::Es, "0.5.1"),
            "Rustle 0.5.1 está lista para instalarse"
        );
        assert_eq!(update_downloading(Language::En, 21, 50), "Downloading… 42%");
        assert_eq!(update_downloading(Language::Es, 99, 0), "Descargando… 0 %");
        assert_eq!(download_percent(80, 50), 100);
        assert_eq!(download_percent(u64::MAX / 200, u64::MAX / 100), 50);
        assert_eq!(
            update_checked(Language::Es, "hace 5 min"),
            "Al día · comprobado hace 5 min"
        );
        assert_eq!(
            update_problem(Language::En, true, "The connection to GitHub failed"),
            "Couldn't check for updates: The connection to GitHub failed"
        );
        assert_eq!(
            update_problem(Language::Es, false, "La descarga está dañada"),
            "No se pudo actualizar Rustle: La descarga está dañada"
        );
    }

    use super::*;

    #[test]
    fn the_font_size_sentence_names_the_shortcuts_there_are() {
        assert_eq!(
            font_size_shortcuts(Language::En, Some("⌘="), Some("⌘-")).as_deref(),
            Some("⌘= and ⌘- change it too")
        );
        assert_eq!(
            font_size_shortcuts(Language::Es, Some("Ctrl+="), Some("Ctrl+-")).as_deref(),
            Some("Ctrl+= y Ctrl+- también lo cambian")
        );
        assert_eq!(
            font_size_shortcuts(Language::En, None, Some("⌘-")).as_deref(),
            Some("⌘- changes it too")
        );
        assert_eq!(
            font_size_shortcuts(Language::Es, Some("⌘="), None).as_deref(),
            Some("⌘= también lo cambia")
        );
        assert_eq!(font_size_shortcuts(Language::En, None, None), None);
    }

    #[test]
    fn host_texts_name_the_jump_and_the_dependents() {
        assert_eq!(host_via(Language::En, "Bastion"), "via Bastion");
        assert_eq!(host_via(Language::Es, "Bastion"), "vía Bastion");
        assert_eq!(
            delete_host_body(Language::En, "Web", true, &[]),
            "“Web” and its saved secret will be deleted."
        );
        let one = delete_host_body(Language::En, "Gate", false, &["Web".into()]);
        assert_eq!(
            one,
            "“Gate” will be deleted. Web uses it as jump host and will connect directly."
        );
        let two = delete_host_body(Language::Es, "Gate", false, &["Web".into(), "Db".into()]);
        assert!(
            two.starts_with("Se borrará «Gate». Web, Db lo usan"),
            "{two}"
        );
        assert_eq!(keychain_label("Web"), "Rustle — Web");
    }

    #[test]
    fn job_secret_texts_name_the_variable_and_the_reason() {
        assert_eq!(
            job_keychain_label("Deploy", "TOKEN"),
            "Rustle — Deploy · TOKEN"
        );
        assert_eq!(
            keychain_read_problem(Platform::MacOs, Language::En, "TOKEN", None),
            "Keychain: secret missing · TOKEN"
        );
        assert_eq!(
            keychain_read_problem(
                Platform::MacOs,
                Language::En,
                "TOKEN",
                Some(SecretError::Denied)
            ),
            "Keychain: access denied · TOKEN"
        );
        assert_eq!(
            keychain_read_problem(
                Platform::MacOs,
                Language::Es,
                "TOKEN",
                Some(SecretError::Unavailable)
            ),
            "Llavero: no disponible · TOKEN"
        );
        assert_eq!(
            keychain_read_problem(
                Platform::MacOs,
                Language::Es,
                "TOKEN",
                Some(SecretError::Failed(-1))
            ),
            "Llavero: falló (-1) · TOKEN"
        );
    }

    #[test]
    fn quit_texts_count_jobs_and_connections() {
        assert_eq!(
            running_work(Language::En, 2, 0),
            running_jobs(Language::En, 2)
        );
        assert_eq!(
            running_work(Language::En, 0, 1),
            "1 SSH connection is open. Rustle closes it before quitting."
        );
        assert_eq!(
            running_work(Language::En, 2, 1),
            "2 jobs running, 1 SSH connection open. Rustle stops them before quitting."
        );
        assert_eq!(
            running_work(Language::Es, 0, 3),
            "Hay 3 conexiones SSH abiertas. Rustle las cierra antes de salir."
        );
        assert_eq!(
            secret_title(Language::Es, true, "Web"),
            "Frase de contraseña de Web"
        );
        assert_eq!(secret_title(Language::En, false, "Web"), "Password for Web");
    }

    #[test]
    fn run_history_texts_count_runs_and_skips() {
        assert_eq!(
            clear_runs_body(Platform::MacOs, Language::En, 1, 1536, false),
            "Rustle removes 1 run and its output (1.5 KB) from this Mac."
        );
        assert_eq!(
            clear_runs_body(Platform::MacOs, Language::Es, 4, 1536, true),
            "Rustle borra de este Mac 4 ejecuciones y su salida (1,5 KB). La ejecución en marcha se mantiene."
        );
        assert_eq!(skipped_times(Language::En, 1), "Skipped");
        assert_eq!(skipped_times(Language::Es, 3), "Omitida ×3");
    }

    #[test]
    fn sizes_use_the_language_decimal_separator() {
        assert_eq!(size(Language::En, 0), "0 B");
        assert_eq!(size(Language::En, 1023), "1023 B");
        assert_eq!(size(Language::En, 1024), "1 KB");
        assert_eq!(size(Language::En, 1536), "1.5 KB");
        assert_eq!(size(Language::Es, 1536), "1,5 KB");
        assert_eq!(size(Language::En, 512 * 1024 * 1024), "512 MB");
        assert_eq!(size(Language::En, 150 * 1024 + 300), "150 KB");
        assert_eq!(size(Language::En, 1024 * 1024 - 1), "1 MB");
        assert_eq!(size(Language::En, 3 * 1024_u64.pow(4)), "3 TB");
        assert_eq!(size(Language::En, 5000 * 1024_u64.pow(4)), "5000 TB");
    }

    #[test]
    fn ages_round_down_to_the_largest_unit() {
        let now = 10 * DAY_MS;
        assert_eq!(ago(Language::En, now, now), "just now");
        assert_eq!(ago(Language::Es, now, now + 5_000), "ahora");
        assert_eq!(ago(Language::En, now, now - 5 * MINUTE_MS - 1), "5 min ago");
        assert_eq!(ago(Language::Es, now, now - 3 * HOUR_MS), "hace 3 h");
        assert_eq!(ago(Language::En, now, now - 2 * DAY_MS), "2 d ago");
    }

    #[test]
    fn counts_and_reports_agree_in_number() {
        assert_eq!(commands(Language::En, 1), "1 command");
        assert_eq!(commands(Language::Es, 0), "0 comandos");
        assert_eq!(
            storage(Language::Es, 1536 * 1024, 512 * 1024 * 1024),
            "1,5 MB de 512 MB"
        );
        assert_eq!(
            deleted(Language::En, 1, 2048),
            "Deleted 1 session, 2 KB freed"
        );
        assert_eq!(
            deleted(Language::Es, 3, 0),
            "Se borraron 3 sesiones y se liberaron 0 B"
        );
        assert!(
            delete_all_body(Platform::MacOs, Language::En, 1, 10)
                .contains("1 closed session (10 B)")
        );
        assert!(
            delete_all_body(Platform::MacOs, Language::Es, 4, 10).contains("4 sesiones cerradas")
        );
    }

    #[test]
    fn purge_lines_name_the_path_and_the_size() {
        assert_eq!(removed(Language::En, "/a", 2048), "Removed /a (2 KB)");
        assert_eq!(
            not_removed(Language::Es, "/b", "denied"),
            "No se pudo borrar /b: denied"
        );
        assert_eq!(freed(Language::Es, 1536), "Se liberaron 1,5 KB");
    }

    #[test]
    fn a_folder_that_cannot_be_opened_is_named_without_filling_the_window() {
        assert_eq!(
            not_a_folder(Language::En, r"C:\it's 100% ñ"),
            r"Couldn't open “C:\it's 100% ñ”. It isn't a folder Rustle can use."
        );
        assert_eq!(
            not_a_folder(Language::Es, ""),
            "No se pudo abrir «». No es una carpeta que Rustle pueda usar."
        );
        let whole = "ñ".repeat(NOTICE_PATH);
        assert!(not_a_folder(Language::En, &whole).contains(&whole));
        let long = format!(r"C:\{}\the end", "deep 😀".repeat(5000));
        let notice = not_a_folder(Language::En, &long);
        assert!(notice.contains(r"“C:\deep 😀") && notice.contains(r"\the end”"));
        assert!(notice.contains('…') && notice.chars().count() < 180);
    }

    #[test]
    fn alias_messages_name_the_character_or_the_spaces() {
        assert!(alias_bad_character(Language::En, '/').starts_with("“/”"));
        assert!(alias_bad_character(Language::En, ' ').contains("spaces"));
        assert!(alias_bad_character(Language::Es, '\t').contains("espacios"));
        assert_eq!(
            alias_bad_start(Language::En, '-'),
            "A name can't start with “-”"
        );
        assert!(alias_hides_command(Language::Es, "ls").contains("“ls”"));
        assert!(alias_replaces_shell_alias(Language::En, "ll").contains("“ll”"));
        assert!(alias_unusable(Language::Es, "PowerShell").starts_with("PowerShell no puede"));
        assert_eq!(part_of(Language::En, 1, 3), "1 of 3");
        assert_eq!(part_of(Language::Es, 0, 3), "0 de 3");
        assert!(alias_unfinished(Language::En, "Git Bash").contains("Git Bash"));
    }

    #[test]
    fn storage_limit_texts_count_in_both_languages() {
        let mb = 1024 * 1024;
        assert_eq!(
            stored_sessions(Language::En, 143, 212 * mb),
            "143 sessions · 212 MB"
        );
        assert_eq!(stored_sessions(Language::Es, 1, 4096), "1 sesión · 4 KB");
        assert_eq!(
            stored_runs(Language::Es, 57, 3 * mb + mb / 10),
            "57 ejecuciones · 3,1 MB"
        );
        assert_eq!(
            session_removal(Language::En, 12, 0, 48 * mb),
            "This removes 12 sessions (48 MB) now."
        );
        assert_eq!(
            session_removal(Language::Es, 0, 1, mb),
            "Esto acorta 1 sesión (1 MB) ahora."
        );
        assert_eq!(
            session_removal(Language::En, 2, 3, 60 * mb),
            "This removes 2 sessions and shortens 3 (60 MB) now."
        );
        assert_eq!(
            run_removal(Language::Es, 30, 5 * mb),
            "Esto borra 30 ejecuciones (5 MB) ahora."
        );
    }

    #[test]
    fn run_texts_count_steps_from_one_and_read_as_clocks() {
        assert_eq!(step_progress(Language::En, 2, 5), "Step 2/5");
        assert_eq!(paused_at(Language::Es, 1, 3), "En pausa · paso 1/3");
        assert_eq!(retrying_in(Language::En, 0), "Retrying in 1 s");
        assert_eq!(failed_at(Language::Es, 3), "Falló en el paso 3");
        assert_eq!(
            job_failed_at(Language::En, "Deploy", 2),
            "Deploy failed at step 2"
        );
        assert_eq!(job_stopped(Language::Es, "Backup"), "Backup se detuvo");
        assert!(running_jobs(Language::En, 1).starts_with("1 job is"));
        assert!(running_jobs(Language::Es, 3).contains("3 tareas"));
        assert_eq!(clock(0), "00:00");
        assert_eq!(clock(34_999), "00:34");
        assert_eq!(clock(3_723_000), "1:02:03");
    }
    #[test]
    fn windows_sentences_name_nothing_of_macos() {
        let mut shown = Vec::new();
        for language in Language::ALL {
            let on = |platform: Platform| {
                vec![
                    secret_saved(platform, language, "Web"),
                    keychain_failure(platform, language, "x"),
                    keychain_read_problem(platform, language, "TOKEN", None),
                    delete_all_body(platform, language, 2, 10),
                    clear_runs_body(platform, language, 1, 10, true),
                    clear_runs_body(platform, language, 3, 10, false),
                    keychain_removed(platform, language, 2),
                    keychain_not_removed(platform, language, "x"),
                ]
            };
            let mac = on(Platform::MacOs);
            assert!(
                mac.iter()
                    .all(|text| MAC_WORDS.iter().any(|word| text.contains(word)))
            );
            shown.extend(on(Platform::Windows));
            for error in [
                SecretError::Denied,
                SecretError::Unavailable,
                SecretError::Invalid,
                SecretError::Failed(5),
            ] {
                shown.push(error.message(Platform::Windows, language));
            }
        }
        for text in shown {
            assert!(!MAC_WORDS.iter().any(|word| text.contains(word)), "{text}");
        }
    }

    #[test]
    fn exit_codes_of_windows_are_hexadecimal_and_the_common_ones_have_a_name() {
        for (code, english, spanish) in [
            (3, "3", "3"),
            (-1, "-1", "-1"),
            (i32::MAX, "2147483647", "2147483647"),
            (
                -1_073_741_510,
                "0xC000013A interrupted",
                "0xC000013A interrumpido",
            ),
            (-2_147_024_891, "0x80070005", "0x80070005"),
        ] {
            assert_eq!(exit_code(Language::En, code), english);
            assert_eq!(exit_code(Language::Es, code), spanish);
        }
        assert_eq!(
            shell_blocks(Language::En, "PowerShell"),
            "Blocks in PowerShell"
        );
        assert_eq!(
            shell_blocks(Language::Es, "PowerShell"),
            "Bloques en PowerShell"
        );
    }
}
