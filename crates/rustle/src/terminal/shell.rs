use std::fs;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{BackgroundExecutor, Task};
use rustle_core::platform::Platform;
use rustle_core::shell::{NONCE_BYTES, encode_hex};
use rustle_pty::{PtyCallbacks, PtyHandle, SpawnSpec};
use rustle_shell::{INTEGRATION_FILES, ShellKind, ShellProfile, history_tail, parse_history};

use crate::platform::{
    create_private_file, create_private_folder, random_bytes, session_environment,
};

const SHELL_DIR: &str = "shell";
const RUN_DIR: &str = "run";
const LEFTOVER_AGE: Duration = Duration::from_secs(60);
const HISTORY_TAIL: u64 = 4 * 1024 * 1024;
const TITLE_SEPARATOR: &str = " - ";
const POWERSHELL_FOR_TESTS: [&str; 3] = ["-NoProfile", "-NoExit", "-Command"];
const TEST_HISTORY: &str = "powershell-history.txt";
const FOLDER_VARIABLE: &str = "PWD";

/// Lists what tells programs that they run inside Rustle.
///
/// # Arguments
/// * `platform` - The system.
/// * `folder` - The folder the shell starts in.
///
/// # Returns
/// Names and values.
pub fn terminal_variables(platform: Platform, folder: &Path) -> Vec<(String, String)> {
    let place = match platform {
        Platform::MacOs => (FOLDER_VARIABLE, folder.to_string_lossy().into_owned()),
        Platform::Windows => ("CHERE_INVOKING", "1".to_string()),
    };
    [
        ("TERM", "xterm-256color".to_string()),
        ("COLORTERM", "truecolor".to_string()),
        ("TERM_PROGRAM", "Rustle".to_string()),
        ("TERM_PROGRAM_VERSION", crate::version::VERSION.to_string()),
        place,
    ]
    .map(|(name, value)| (name.to_string(), value))
    .into()
}

/// Starts a shell in its folder, or where the spec says when that is gone, on a thread that may wait for a server.
///
/// # Arguments
/// * `executor` - The threads for work in the background.
/// * `spec` - How the shell starts.
/// * `folder` - The folder it should start in.
/// * `is_folder` - Looks whether a folder is there.
/// * `callbacks` - What to call with its output and at its end.
///
/// # Returns
/// The shell, or the system's error when it cannot start.
pub fn start_shell(
    executor: &BackgroundExecutor,
    mut spec: SpawnSpec,
    folder: Option<PathBuf>,
    is_folder: fn(&Path) -> bool,
    callbacks: PtyCallbacks,
) -> Task<io::Result<PtyHandle>> {
    executor.spawn(async move {
        if let Some(folder) = folder.filter(|folder| is_folder(folder)) {
            let mut variables = spec.env.iter_mut();
            if let Some((_, place)) = variables.find(|(name, _)| name == FOLDER_VARIABLE) {
                *place = folder.to_string_lossy().into_owned();
            }
            spec.cwd = folder;
        }
        if let Some(mut fresh) = session_environment() {
            fresh.append(&mut spec.env);
            spec.env = fresh;
            spec.clear_env = true;
        }
        PtyHandle::spawn(spec, callbacks)
    })
}

/// Keeps a shell away from the user's own startup files and history, as tests on a real PC ask with `RUSTLE_TEST_SHELL=1`.
///
/// # Arguments
/// * `shell` - The shell, whose arguments change.
/// * `variables` - Its variables, which may get another home folder.
/// * `home` - A folder of the test for shells that keep their files there.
pub fn shield_user_files(
    shell: &mut ShellProfile,
    variables: &mut Vec<(String, String)>,
    home: &Path,
) {
    match shell.id.as_str() {
        "pwsh" | "powershell" => {
            let history = home
                .join(TEST_HISTORY)
                .to_string_lossy()
                .replace('\'', "''");
            let command = format!("Set-PSReadLineOption -HistorySavePath '{history}'");
            shell.args.extend(POWERSHELL_FOR_TESTS.map(str::to_string));
            shell.args.push(command);
        }
        "cmd" => shell.args.push("/d".to_string()),
        _ => variables.push(("HOME".to_string(), home.to_string_lossy().into_owned())),
    }
}

/// Says a title the way people know the shell, since Windows shells use the path of their own program.
///
/// # Arguments
/// * `title` - The title a program set.
/// * `shell` - The pane's shell.
/// * `name` - What the shell is called in the display language.
///
/// # Returns
/// The title, with the shell's name in place of such a path.
pub fn readable_title(title: &str, shell: &ShellProfile, name: &str) -> String {
    let (program, rest) = match title.split_once(TITLE_SEPARATOR) {
        Some((program, rest)) => (program, Some(rest)),
        None => (title, None),
    };
    let own = shell.program.to_string_lossy();
    let own = own.rsplit('\\').next().unwrap_or_default();
    let is_own = program
        .rsplit_once('\\')
        .is_some_and(|(_, name)| name.eq_ignore_ascii_case(own));
    match rest {
        _ if !is_own => title.to_string(),
        Some(rest) => format!("{name}{TITLE_SEPARATOR}{rest}"),
        None => name.to_string(),
    }
}

/// Writes the shell integration scripts under the state root, replacing only those that changed.
///
/// # Arguments
/// * `root` - The state root.
///
/// # Returns
/// The folder holding the scripts.
///
/// # Errors
/// Returns the I/O error when a folder or file cannot be written.
pub fn install_integration(root: &Path) -> io::Result<PathBuf> {
    let folder = root.join(SHELL_DIR);
    for file in INTEGRATION_FILES {
        let path = folder.join(file.path);
        if fs::read(&path).is_ok_and(|current| current == file.contents.as_bytes()) {
            continue;
        }
        let parent = path
            .parent()
            .ok_or_else(|| io::Error::other("integration file has no folder"))?;
        fs::create_dir_all(parent)?;
        let mut temporary = path.clone().into_os_string();
        temporary.push(".tmp");
        fs::write(&temporary, file.contents)?;
        fs::rename(&temporary, &path)?;
    }
    Ok(folder)
}

/// Reads a fresh marker nonce from the system random source.
///
/// # Returns
/// 32 lowercase hex characters.
///
/// # Errors
/// Returns the I/O error when the source cannot be read.
pub fn nonce() -> io::Result<String> {
    random_bytes::<NONCE_BYTES>().map(|bytes| encode_hex(&bytes))
}

/// Picks a name nobody can guess for a submission that travels in a file.
///
/// # Arguments
/// * `root` - The state root.
///
/// # Returns
/// The path of a file, still missing, inside the private run folder.
///
/// # Errors
/// Returns the I/O error when the folder cannot be made or no name can be drawn.
pub fn run_path(root: &Path) -> io::Result<PathBuf> {
    let folder = root.join(RUN_DIR);
    create_private_folder(&folder)?;
    Ok(folder.join(nonce()?))
}

/// Saves a submission where only the user can read it, for the shell to run and delete.
///
/// # Arguments
/// * `path` - The file, from [`run_path`]; one the shell never read is replaced.
/// * `text` - The submitted text.
///
/// # Errors
/// Returns the I/O error when the file cannot be written.
pub fn write_run_file(path: &Path, text: &str) -> io::Result<()> {
    if path.exists() {
        fs::remove_file(path)?;
    }
    create_private_file(path)?.write_all(text.as_bytes())
}

/// Deletes submissions that no shell read, sparing those another copy of Rustle may have just written.
///
/// # Arguments
/// * `root` - The state root.
pub fn clear_run_files(root: &Path) {
    let old = |file: &fs::DirEntry| {
        let modified = file.metadata().and_then(|metadata| metadata.modified());
        modified.is_ok_and(|modified| modified.elapsed().is_ok_and(|age| age > LEFTOVER_AGE))
    };
    for file in fs::read_dir(root.join(RUN_DIR))
        .into_iter()
        .flatten()
        .flatten()
    {
        if old(&file) {
            fs::remove_file(file.path()).ok();
        }
    }
}

/// Reads the commands in the newest part of a shell's history file, never writing to it.
///
/// # Arguments
/// * `kind` - The shell that writes the file.
/// * `path` - The file named by the shell's `HISTFILE`.
///
/// # Returns
/// The commands, oldest first; empty when the file is missing, unreadable or not a regular file.
pub fn read_history(kind: ShellKind, path: &Path) -> Vec<String> {
    if !fs::metadata(path).is_ok_and(|metadata| metadata.is_file()) {
        return Vec::new();
    }
    let Ok(mut file) = fs::File::open(path) else {
        return Vec::new();
    };
    let length = file.metadata().map_or(0, |metadata| metadata.len());
    let start = length.saturating_sub(HISTORY_TAIL);
    let mut bytes = Vec::new();
    if file.seek(SeekFrom::Start(start)).is_err()
        || file.take(HISTORY_TAIL).read_to_end(&mut bytes).is_err()
    {
        return Vec::new();
    }
    let tail = if start > 0 {
        history_tail(kind, &bytes)
    } else {
        &bytes[..]
    };
    parse_history(kind, tail)
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    mod unix_tests;

    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::Instant;

    use futures::executor::block_on;
    use gpui::{PlatformDispatcher, Priority, RunnableVariant};
    use rustle_pty::{PtySize, Purpose};

    use super::*;
    use crate::platform::PLATFORM;

    const PATIENCE: Duration = Duration::from_secs(10);

    fn windows_shell(id: &str, name: &str, program: &str) -> ShellProfile {
        ShellProfile {
            id: id.to_string(),
            kind: ShellKind::Other,
            program: PathBuf::from(program),
            args: vec!["-NoLogo".to_string()],
            name: name.to_string(),
        }
    }

    #[test]
    fn a_shells_own_path_never_shows_as_a_title() {
        let cmd = windows_shell("cmd", "Command Prompt", r"C:\Windows\System32\cmd.exe");
        for (title, shown) in [
            (r"C:\WINDOWS\system32\CMD.EXE", "Command Prompt"),
            (
                r"C:\WINDOWS\system32\cmd.exe - ping localhost",
                "Command Prompt - ping localhost",
            ),
            (r"C:\tools\vim.exe", r"C:\tools\vim.exe"),
            ("cmd.exe", "cmd.exe"),
            ("my build - step 2", "my build - step 2"),
        ] {
            assert_eq!(readable_title(title, &cmd, "Command Prompt"), shown);
        }
        let zsh = ShellProfile::login(PathBuf::from("/bin/zsh"));
        assert_eq!(readable_title("/bin/zsh - x", &zsh, "zsh"), "/bin/zsh - x");
    }

    #[test]
    fn each_system_tells_programs_where_they_start_in_its_own_way() {
        let named = |platform| -> Vec<String> {
            terminal_variables(platform, Path::new("/tmp"))
                .into_iter()
                .map(|(name, _)| name)
                .collect()
        };
        assert!(named(Platform::MacOs).contains(&"PWD".to_string()));
        assert!(!named(Platform::Windows).contains(&"PWD".to_string()));
        assert!(named(Platform::Windows).contains(&"CHERE_INVOKING".to_string()));
    }

    fn say_where_it_starts(home: &Path, said: &Arc<Mutex<String>>) -> (SpawnSpec, PtyCallbacks) {
        let (program, args) = match PLATFORM {
            Platform::MacOs => ("/bin/pwd", Vec::new()),
            Platform::Windows => (r"C:\Windows\System32\cmd.exe", vec!["/d", "/c", "cd"]),
        };
        let spec = SpawnSpec {
            purpose: Purpose::Pane,
            program: PathBuf::from(program),
            argv0: None,
            args: args.into_iter().map(str::to_string).collect(),
            cwd: home.to_path_buf(),
            env: terminal_variables(PLATFORM, home),
            env_remove: Vec::new(),
            clear_env: false,
            size: PtySize {
                cols: 250,
                rows: 24,
                cell_width: 8,
                cell_height: 16,
            },
        };
        let said = Arc::clone(said);
        let callbacks = PtyCallbacks {
            output: Box::new(move |bytes, _| {
                said.lock()
                    .unwrap()
                    .push_str(&String::from_utf8_lossy(bytes))
            }),
            closed: Box::new(|| {}),
            exited: Box::new(|_| {}),
        };
        (spec, callbacks)
    }

    struct Threads;

    impl PlatformDispatcher for Threads {
        fn is_main_thread(&self) -> bool {
            false
        }

        fn dispatch(&self, runnable: RunnableVariant, _: Priority) {
            thread::spawn(move || runnable.run());
        }

        fn dispatch_on_main_thread(&self, runnable: RunnableVariant, priority: Priority) {
            self.dispatch(runnable, priority);
        }

        fn dispatch_after(&self, wait: Duration, runnable: RunnableVariant) {
            thread::spawn(move || {
                thread::sleep(wait);
                runnable.run();
            });
        }

        fn spawn_realtime(&self, work: Box<dyn FnOnce() + Send>) {
            thread::spawn(work);
        }
    }

    #[test]
    fn who_starts_a_shell_does_not_wait_until_its_folder_is_found() {
        static FOUND: AtomicBool = AtomicBool::new(false);
        static ANSWERS: AtomicBool = AtomicBool::new(false);
        fn gone_after_a_while(_: &Path) -> bool {
            let asked = Instant::now();
            while !ANSWERS.load(Ordering::Relaxed) && asked.elapsed() < PATIENCE {
                thread::sleep(Duration::from_millis(1));
            }
            FOUND.store(true, Ordering::Relaxed);
            false
        }
        let executor = BackgroundExecutor::new(Arc::new(Threads));
        let root = std::env::temp_dir().join(format!("rustle-start-{}", std::process::id()));
        let (home, work) = (root.join("home"), root.join("work"));
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&work).unwrap();
        let start = |is_folder| {
            let said = Arc::default();
            let (spec, callbacks) = say_where_it_starts(&home, &said);
            let folder = Some(work.clone());
            (
                start_shell(&executor, spec, folder, is_folder, callbacks),
                said,
            )
        };
        let says = |said: &Mutex<String>, folder: &Path| {
            let asked = Instant::now();
            while !said.lock().unwrap().contains(&*folder.to_string_lossy()) {
                assert!(asked.elapsed() < PATIENCE, "{:?}", said.lock().unwrap());
                thread::sleep(Duration::from_millis(10));
            }
        };
        let (starts_at_home, said) = start(gone_after_a_while);
        assert!(!FOUND.load(Ordering::Relaxed), "the caller waited");
        ANSWERS.store(true, Ordering::Relaxed);
        let _shell = block_on(starts_at_home).unwrap();
        says(&said, &home);
        let (starts_at_work, said) = start(Path::is_dir);
        let _shell = block_on(starts_at_work).unwrap();
        says(&said, &work);
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn tests_on_a_real_pc_leave_the_users_shell_files_alone() {
        let home = Path::new("isolated");
        let shielded = |id: &str| {
            let mut shell = windows_shell(id, id, "x");
            let mut variables = Vec::new();
            shield_user_files(&mut shell, &mut variables, home);
            (shell.args, variables)
        };
        for id in ["pwsh", "powershell"] {
            let (args, variables) = shielded(id);
            assert_eq!(args[..2], ["-NoLogo", "-NoProfile"]);
            let history = args.last().unwrap();
            assert!(history.contains("-HistorySavePath 'isolated"), "{history}");
            assert!(variables.is_empty());
        }
        assert_eq!(shielded("cmd").0, ["-NoLogo", "/d"]);
        let (args, variables) = shielded("git-bash");
        assert_eq!(args, ["-NoLogo"]);
        assert_eq!(variables, [("HOME".to_string(), "isolated".to_string())]);
    }

    #[test]
    fn integration_files_are_written_once_and_nonces_differ() {
        let root = std::env::temp_dir().join(format!("rustle-install-{}", std::process::id()));
        let folder = install_integration(&root).unwrap();
        for file in INTEGRATION_FILES {
            assert_eq!(
                fs::read_to_string(folder.join(file.path)).unwrap(),
                file.contents
            );
        }
        let zshenv = folder.join(INTEGRATION_FILES[0].path);
        let written = fs::metadata(&zshenv).unwrap().modified().unwrap();
        install_integration(&root).unwrap();
        assert_eq!(fs::metadata(&zshenv).unwrap().modified().unwrap(), written);
        let first = nonce().unwrap();
        assert_eq!(first.len(), NONCE_BYTES * 2);
        assert_ne!(first, nonce().unwrap());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn history_tails_start_on_an_entry_and_odd_files_read_empty() {
        let root = std::env::temp_dir().join(format!("rustle-history-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let small = root.join("small");
        fs::write(&small, ": 1:0;ls\nfor a\\\ndone\n").unwrap();
        assert_eq!(
            read_history(ShellKind::Zsh, &small),
            vec!["ls", "for a\ndone"]
        );
        assert_eq!(
            history_tail(ShellKind::Zsh, b"art of one\\\nstill one\nnext\n"),
            b"next\n"
        );
        assert_eq!(history_tail(ShellKind::Zsh, b"no break"), b"");
        let large = root.join("large");
        let line = "echo 0123456789\n";
        let count = usize::try_from(HISTORY_TAIL).unwrap() / line.len() + 10;
        fs::write(&large, format!("first\n{}last\n", line.repeat(count))).unwrap();
        let entries = read_history(ShellKind::Bash, &large);
        assert_eq!(entries.last().map(String::as_str), Some("last"));
        assert!(!entries.iter().any(|entry| entry == "first"));
        assert!(
            entries
                .iter()
                .all(|entry| entry == "echo 0123456789" || entry == "last")
        );
        assert!(read_history(ShellKind::Bash, &root).is_empty());
        assert!(read_history(ShellKind::Bash, &root.join("missing")).is_empty());
        fs::remove_dir_all(&root).unwrap();
    }
}
