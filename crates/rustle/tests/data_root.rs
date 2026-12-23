#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::PathBuf;
use std::process::Command;

const RC_LINE: &str = "[ -f \"$HOME/.config/rustle/aliases.sh\" ] && . \"$HOME/.config/rustle/aliases.sh\" # rustle-aliases\n";

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("rustle-data-root-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn an_isolated_run_removes_only_what_is_under_its_root() {
    let scratch = Scratch::new();
    let zshrc = scratch.write("home/.zshrc", RC_LINE);
    let settings = scratch.write("home/.config/rustle/config.toml", "");
    let moved = [
        scratch.write("root/.config/rustle/config.toml", ""),
        scratch.write("root/state/state.toml", ""),
        scratch.write("root/cache/updates/feed.json", ""),
        scratch.write("root/logs/rustle.log", ""),
    ];
    let update = scratch.write(".Rustle.app.update/Rustle.app/Contents/Info.plist", "");
    let program = scratch.write("Rustle.app/Contents/MacOS/rustle", "");
    fs::copy(env!("CARGO_BIN_EXE_rustle"), &program).unwrap();
    let purge = |root: Option<&str>| {
        let mut command = Command::new(&program);
        command
            .arg("--purge-all-data")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", scratch.0.join("home"))
            .env("RUSTLE_KEYCHAIN", scratch.0.join("test.keychain-db"));
        if let Some(root) = root {
            command.env("RUSTLE_DATA_ROOT", root);
        }
        let output = command.current_dir(&scratch.0).output().unwrap();
        assert!(output.status.success(), "{output:?}");
    };
    purge(Some("root"));
    for path in &moved {
        assert!(!path.exists(), "{path:?}");
    }
    assert_eq!(fs::read_to_string(&zshrc).unwrap(), RC_LINE);
    assert!(settings.exists());
    assert!(update.exists());
    purge(None);
    assert_eq!(fs::read_to_string(&zshrc).unwrap(), "");
    assert!(!settings.exists());
    assert!(!update.exists());
    assert!(program.exists());
}
