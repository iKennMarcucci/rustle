#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used, unsafe_code)]

use std::fs::{self, OpenOptions};
use std::os::windows::io::AsRawHandle;
use std::path::PathBuf;
use std::process::{Command, Output};

use rustle_core::ports::SecretStore;
use rustle_core::secret::{KEYCHAIN_VARIABLE, Secret, SecretId};
use rustle_windows::{Launch, SecretVault, claim, decode_environment};
use windows_sys::Win32::System::Console::{
    AllocConsole, ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleMode, SetConsoleMode,
};

struct Isolated {
    root: PathBuf,
    prefix: String,
}

impl Isolated {
    fn new(tag: &str) -> Self {
        let name = format!("RustleTest-{tag}-{}", std::process::id());
        let root = std::env::temp_dir().join(&name);
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        Self {
            root,
            prefix: format!("{name}:"),
        }
    }

    fn run(&self, args: &[&str], variables: &[(&str, &str)]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_rustle-helper"))
            .args(args)
            .env("RUSTLE_DATA_ROOT", &self.root)
            .env(KEYCHAIN_VARIABLE, &self.prefix)
            .envs(variables.iter().copied())
            .output()
            .unwrap()
    }

    fn vault(&self) -> SecretVault {
        SecretVault::throwaway(&self.prefix)
    }
}

impl Drop for Isolated {
    fn drop(&mut self) {
        for service in rustle_core::secret::Service::ALL {
            let _ = self.vault().delete_all(service);
        }
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn the_environment_is_printed_between_markers_and_reads_back_whole() {
    let isolated = Isolated::new("env");
    let output = isolated.run(&["--print-env"], &[("RUSTLE_PRUEBA", "áé=ñ\n🚀")]);
    assert_eq!(output.status.code(), Some(0));
    let text = text(&output);
    assert!(text.starts_with("\u{1e}RUSTLE-ENV-BEGIN\u{1e}\n"));
    assert!(text.ends_with("\u{1e}RUSTLE-ENV-END\u{1e}\n"));
    assert!(text.is_ascii());
    let variables = decode_environment(&output.stdout).unwrap();
    let expected = ("RUSTLE_PRUEBA".to_string(), "áé=ñ\n🚀".to_string());
    assert!(variables.contains(&expected));
}

#[test]
fn a_purge_removes_folders_and_secrets_and_only_those() {
    let isolated = Isolated::new("purge");
    let state = isolated.root.join("state");
    fs::create_dir_all(state.join("sessions")).unwrap();
    fs::write(state.join("index.sqlite"), [7; 4096]).unwrap();
    let config = isolated.root.join(".config").join("rustle");
    fs::create_dir_all(&config).unwrap();
    fs::write(config.join("config.toml"), "").unwrap();
    fs::write(isolated.root.join("mine.txt"), "keep").unwrap();
    let id = SecretId::host("h");
    let secret = Secret::from_text("pw").unwrap();
    isolated.vault().set(&id, &secret, "Host").unwrap();
    let output = isolated.run(&["--purge-all-data"], &[]);
    let shown = text(&output);
    assert_eq!(output.status.code(), Some(0), "{shown}");
    assert!(shown.contains(&*state.to_string_lossy()), "{shown}");
    assert!(shown.contains("Credential Manager") || shown.contains("credenciales"));
    assert!(!state.exists() && !config.exists());
    assert!(isolated.root.join("mine.txt").exists());
    assert_eq!(isolated.vault().exists(&id), Ok(false));
    let again = isolated.run(&["--purge-all-data"], &[]);
    assert_eq!(again.status.code(), Some(0));
    assert_eq!(text(&again).lines().count(), 1);
    assert!(!state.exists());
}

#[test]
fn a_purge_touches_nothing_while_rustle_is_open() {
    let isolated = Isolated::new("open");
    let state = isolated.root.join("state");
    let open = claim(&state, || {}).unwrap();
    assert!(matches!(open, Launch::First(_)));
    fs::write(state.join("index.sqlite"), "x").unwrap();
    let output = isolated.run(&["--purge-all-data"], &[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(state.join("index.sqlite").exists());
    drop(open);
    let output = isolated.run(&["--purge-all-data"], &[]);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output));
    assert!(!state.exists());
}

#[test]
fn vt_output_comes_back_and_the_exit_code_stays() {
    let isolated = Isolated::new("vt");
    unsafe { AllocConsole() };
    let console = OpenOptions::new()
        .read(true)
        .write(true)
        .open("CONOUT$")
        .unwrap();
    let mode = || {
        let mut mode = 0;
        assert_ne!(
            unsafe { GetConsoleMode(console.as_raw_handle(), &mut mode) },
            0
        );
        mode
    };
    let turn_off = || unsafe {
        SetConsoleMode(
            console.as_raw_handle(),
            mode() & !ENABLE_VIRTUAL_TERMINAL_PROCESSING,
        )
    };
    turn_off();
    let output = isolated.run(&["--vt"], &[]);
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty());
    assert_ne!(mode() & ENABLE_VIRTUAL_TERMINAL_PROCESSING, 0);
    turn_off();
    let marks = [("RUSTLE_D", "<d;"), ("RUSTLE_E", ">")];
    for code in ["5", "-1073741510"] {
        let output = isolated.run(&["--vt", code], &marks);
        assert_eq!(output.status.code(), code.parse().ok());
        assert_eq!(text(&output), format!("<d;{code}>"));
    }
    assert_ne!(mode() & ENABLE_VIRTUAL_TERMINAL_PROCESSING, 0);
}

#[test]
fn anything_else_is_refused() {
    let isolated = Isolated::new("usage");
    for args in [&[][..], &["--help"], &["--print-env", "x"]] {
        let output = isolated.run(args, &[]);
        assert_eq!(output.status.code(), Some(64), "{args:?}");
        assert!(output.stdout.is_empty());
    }
    let token = "0".repeat(64);
    let output = isolated.run(
        &["Password: "],
        &[
            ("RUSTLE_ASKPASS_SOCKET", r"\\.\pipe\rustle-none"),
            ("RUSTLE_ASKPASS_TOKEN", &token),
        ],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
}
