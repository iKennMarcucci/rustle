use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Instant, SystemTime};

use rustle_core::i18n::Language;
use rustle_jobs::{BaseEnvironment, StepShell};
use rustle_windows::fresh_environment;

use super::super::ShellEnvironment;
use crate::jobs::environment::EnvCache;

const HELPER: &str = "rustle-helper.exe";
const ONLY_HERE: &str = "CARGO_PKG_NAME";
const TRIES: usize = 3;

struct Unreadable;

impl BaseEnvironment for Unreadable {
    fn stamps(&self) -> Vec<Option<SystemTime>> {
        Vec::new()
    }

    fn read(&self) -> Option<Vec<(String, String)>> {
        None
    }
}

struct Home(PathBuf);

impl Home {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("rustle-shell-env-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn source(&self, shell: StepShell) -> ShellEnvironment {
        let mut variables = fresh_environment().unwrap();
        let home = self.0.to_string_lossy().into_owned();
        variables.push(("HOME".to_string(), home));
        ShellEnvironment {
            shell,
            program: rustle_windows::shells()
                .into_iter()
                .find(|found| found.id == shell.id())
                .unwrap_or_else(|| panic!("{} is not installed", shell.name(Language::En)))
                .program,
            helper: std::env::current_exe()
                .unwrap()
                .ancestors()
                .map(|folder| folder.join(HELPER))
                .find(|file| file.is_file())
                .expect("run `cargo build -p rustle-helper` first"),
            home: self.0.clone(),
            variables,
        }
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn value<'a>(variables: &'a [(String, String)], name: &str) -> &'a str {
    variables
        .iter()
        .find(|(found, _)| found.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
        .unwrap_or_default()
}

/// Reads a shell's variables, again when a machine busy with other tests was too slow for it.
///
/// # Arguments
/// * `source` - The shell.
///
/// # Returns
/// The variables.
fn read(source: &ShellEnvironment) -> Vec<(String, String)> {
    let mut waited = Vec::new();
    for _ in 0..TRIES {
        let started = Instant::now();
        if let Some(variables) = source.read() {
            return variables;
        }
        waited.push(started.elapsed());
    }
    panic!("{:?} gave nothing in {waited:?}", source.shell);
}

#[test]
fn powershell_hands_over_the_variables_it_ends_up_with() {
    let home = Home::new("powershell");
    for shell in [StepShell::PowerShell, StepShell::WindowsPowerShell] {
        let source = home.source(shell);
        assert_eq!(source.shell(), Some(shell));
        assert!(source.stamps().len() > 4);
        let variables = read(&source);
        assert!(
            value(&variables, "PSModulePath").contains("PowerShell"),
            "{shell:?}"
        );
        assert!(
            value(&variables, "Path")
                .to_lowercase()
                .contains("system32")
        );
        assert_ne!(value(&variables, "SystemRoot"), "");
    }
}

#[test]
fn git_bash_hands_over_what_its_startup_files_set() {
    let home = Home::new("bash");
    fs::write(
        home.0.join(".bash_profile"),
        "echo Bienvenido\nexport FROM_PROFILE='ñ € \"a\" =b'\nexport PATH=\"$HOME/tools ñ:$PATH\"\n",
    )
    .unwrap();
    let variables = read(&home.source(StepShell::GitBash));
    assert_eq!(value(&variables, "FROM_PROFILE"), "ñ € \"a\" =b");
    let tools = home.0.join("tools ñ").to_string_lossy().to_lowercase();
    let path = value(&variables, "Path").to_lowercase();
    assert!(path.starts_with(&tools), "{path}");
    assert!(path.contains("system32"), "{path}");
}

#[test]
fn what_only_rustle_has_is_not_handed_over() {
    assert!(std::env::var_os(ONLY_HERE).is_some());
    let home = Home::new("own");
    for shell in [
        StepShell::PowerShell,
        StepShell::WindowsPowerShell,
        StepShell::GitBash,
    ] {
        let source = home.source(shell);
        assert_eq!(value(&source.variables, ONLY_HERE), "");
        let variables = read(&source);
        assert_eq!(value(&variables, ONLY_HERE), "", "{shell:?}");
    }
}

#[test]
fn a_helper_that_is_gone_gives_nothing() {
    let home = Home::new("gone");
    for shell in [StepShell::WindowsPowerShell, StepShell::GitBash] {
        let mut source = home.source(shell);
        source.helper = home.0.join("no's helper.exe");
        assert_eq!(source.read(), None, "{shell:?}");
    }
}

#[test]
fn a_step_without_a_base_environment_does_not_learn_what_started_rustle() {
    const VARIABLE: &str = "NoDefaultCurrentDirectoryInExePath";
    if std::env::var_os(VARIABLE).is_none() {
        let inside = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "platform::shell_env::tests::windows_tests::a_step_without_a_base_environment_does_not_learn_what_started_rustle",
            ])
            .env(VARIABLE, "1")
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&inside.stdout);
        assert!(
            inside.status.success() && said.contains("1 passed"),
            "{said}"
        );
        return;
    }
    let env = EnvCache::default().get(&Unreadable, Instant::now());
    assert!(!env.captured);
    assert_eq!(value(&env.vars, VARIABLE), "");
    assert_eq!(value(&env.vars, ONLY_HERE), "rustle");
}
