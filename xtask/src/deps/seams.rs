use std::fs;
use std::path::Path;

use crate::util::{XResult, workspace_root};

const SOURCE_FOLDERS: [&str; 2] = ["crates", "xtask"];
const BUILD_FOLDER: &str = "target";
const PLATFORM_FILES: [&str; 11] = [
    "crates/rustle-macos/",
    "crates/rustle-windows/",
    "crates/rustle-helper/src/main.rs",
    "crates/rustle-pty/src/sys/",
    "crates/rustle-store/src/platform.rs",
    "crates/rustle-store/src/platform/",
    "crates/rustle-config/src/platform.rs",
    "crates/rustle-config/src/platform/",
    FACADE,
    "crates/rustle/build.rs",
    "xtask/",
];
const FACADE: &str = "crates/rustle/src/platform.rs";
const APP: &str = "crates/rustle/";
const APP_MAIN: &str = "crates/rustle/src/main.rs";
const CONSOLE_ATTRIBUTE: &str =
    "#![cfg_attr(all(windows, not(test)), windows_subsystem = \"windows\")]";
const PREDICATES: [&str; 5] = [
    "unix",
    "windows",
    "target_os",
    "target_family",
    "target_vendor",
];
const ADAPTER_NAMES: [&str; 3] = ["rustle_macos", "rustle_windows", "std::os::"];
const TEST_SYSTEMS: [&str; 2] = ["unix", "windows"];

/// Finds the platform `cfg` and the adapter names written outside the files meant for them.
///
/// # Returns
/// One line per violation.
///
/// # Errors
/// Returns an error when a source file cannot be read.
pub fn violations() -> XResult<Vec<String>> {
    let root = workspace_root();
    let mut found = Vec::new();
    for folder in SOURCE_FOLDERS {
        visit(&root, &root.join(folder), &mut found)?;
    }
    Ok(found)
}

/// Checks every Rust file under a folder.
///
/// # Arguments
/// * `root` - The workspace root.
/// * `folder` - The folder.
/// * `found` - Collector for violations.
///
/// # Errors
/// Returns an error when a folder or a file cannot be read.
fn visit(root: &Path, folder: &Path, found: &mut Vec<String>) -> XResult<()> {
    let failed = |error| format!("{}: {error}", folder.display());
    let mut entries: Vec<_> = fs::read_dir(folder)
        .map_err(failed)?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            if !path.ends_with(BUILD_FOLDER) {
                visit(root, &path, found)?;
            }
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            let text = fs::read_to_string(&path)
                .map_err(|error| format!("{}: {error}", path.display()))?;
            let name = path.strip_prefix(root).unwrap_or(&path);
            let name = name.to_string_lossy().replace('\\', "/");
            found.extend(check(&name, &text));
        }
    }
    Ok(())
}

/// Checks one source file.
///
/// # Arguments
/// * `name` - Its path from the workspace root, with slashes.
/// * `text` - Its contents.
///
/// # Returns
/// One line per violation.
fn check(name: &str, text: &str) -> Vec<String> {
    let for_one_system = is_system_test(name, text);
    let mut found = Vec::new();
    if !for_one_system
        && !PLATFORM_FILES
            .iter()
            .any(|allowed| name.starts_with(allowed))
    {
        found.extend(platform_cfgs(name, text).into_iter().map(|line| {
            format!("{name}:{line}: platform cfg belongs in the files listed in check-deps")
        }));
    }
    if name.starts_with(APP) && name != FACADE && !for_one_system {
        found.extend(
            text.lines()
                .enumerate()
                .filter(|(_, line)| ADAPTER_NAMES.iter().any(|adapter| line.contains(adapter)))
                .map(|(at, _)| format!("{name}:{}: only {FACADE} may name an adapter", at + 1)),
        );
    }
    found
}

/// Tells whether a file holds tests that only one system runs.
///
/// # Arguments
/// * `name` - Its path from the workspace root, with slashes.
/// * `text` - Its contents.
///
/// # Returns
/// True for `unix_tests.rs`, `windows_tests.rs` and an integration test that opens with its system's `cfg`.
fn is_system_test(name: &str, text: &str) -> bool {
    TEST_SYSTEMS.iter().any(|system| {
        name.ends_with(&format!("/{system}_tests.rs"))
            || (name.split('/').nth(2) == Some("tests")
                && text.starts_with(&format!("#![cfg({system})]")))
    })
}

/// Finds the lines whose `cfg` asks for a system, apart from the one that joins a file of system tests.
///
/// # Arguments
/// * `name` - The file's path from the workspace root.
/// * `text` - The file's contents.
///
/// # Returns
/// The line numbers.
fn platform_cfgs(name: &str, text: &str) -> Vec<usize> {
    let joins_tests = |at: usize| {
        TEST_SYSTEMS.iter().any(|system| {
            text[at..].split_whitespace().take(3).eq([
                &format!("cfg({system})]"),
                "mod",
                &format!("{system}_tests;"),
            ])
        })
    };
    text.match_indices("cfg")
        .filter(|(at, _)| asks_for_system(&text[*at..]) && !joins_tests(*at))
        .map(|(at, _)| text[..at].matches('\n').count() + 1)
        .filter(|line| {
            let line = text.lines().nth(line - 1).unwrap_or_default().trim();
            !line.starts_with("///") && !(name == APP_MAIN && line == CONSOLE_ATTRIBUTE)
        })
        .collect()
}

/// Tells whether a `cfg`, `cfg_attr`, `cfg!` or `cfg_select!` asks for a system.
///
/// # Arguments
/// * `text` - The source from the word `cfg` on.
///
/// # Returns
/// True when its predicate names one.
fn asks_for_system(text: &str) -> bool {
    let rest = ["cfg_select!", "cfg_attr", "cfg!", "cfg"]
        .iter()
        .find_map(|form| text.strip_prefix(form))
        .unwrap_or_default()
        .trim_start();
    if !rest.starts_with(['(', '{']) {
        return false;
    }
    let mut depth = 0usize;
    let end = rest
        .find(|character| {
            match character {
                '(' | '{' => depth += 1,
                ')' | '}' => depth -= 1,
                _ => {}
            }
            depth == 0
        })
        .unwrap_or(rest.len());
    rest[..end]
        .split(|character: char| !(character.is_alphanumeric() || character == '_'))
        .any(|word| PREDICATES.contains(&word))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOMAIN: &str = "crates/rustle-core/src/keymap.rs";

    #[test]
    fn a_platform_cfg_is_found_in_every_form() {
        let text = concat!(
            "#[cfg(unix)]\nuse x;\n",
            "#[cfg(all(test,\n    not(target_os = \"macos\")))]\nmod y;\n",
            "let z = cfg!(windows);\n",
            "cfg_select! { windows => {} _ => {} }\n",
            "#[cfg_attr(unix, link(name = \"z\"))]\n",
        );
        assert_eq!(platform_cfgs(DOMAIN, text), [1, 3, 6, 7, 8]);
        assert_eq!(check(DOMAIN, text).len(), 5);
        assert!(check("crates/rustle-pty/src/sys/mod.rs", text).is_empty());
        assert!(check("crates/rustle-pty/src/lib.rs", text).len() == 5);
        assert!(check(FACADE, text).is_empty());
    }

    #[test]
    fn other_cfgs_and_plain_words_are_left_alone() {
        let text = concat!(
            "#[cfg(test)]\nmod tests {}\n",
            "#[cfg(feature = \"x\")]\nfn unix() {}\n",
            "/// Not even `cfg(unix)` in a doc comment.\n",
            "let cfg = windows(1);\n",
        );
        assert_eq!(platform_cfgs(DOMAIN, text), Vec::<usize>::new());
    }

    #[test]
    fn tests_of_one_system_have_one_form() {
        let joined = "mod tests {\n    #[cfg(unix)]\n    mod unix_tests;\n}\n";
        assert!(check(DOMAIN, joined).is_empty());
        let inline = "mod tests {\n    #[cfg(unix)]\n    #[test]\n    fn x() {}\n}\n";
        assert_eq!(check(DOMAIN, inline).len(), 1);
        let modes = "use std::os::unix::fs::symlink;\n";
        let file = "crates/rustle/src/terminal/paths/tests/unix_tests.rs";
        assert!(check(file, modes).is_empty());
        let integration = format!("#![cfg(unix)]\n{modes}");
        assert!(check("crates/rustle/tests/sshd.rs", &integration).is_empty());
        assert_eq!(check("crates/rustle/tests/sshd.rs", modes).len(), 1);
        assert_eq!(check("crates/rustle/src/tests.rs", &integration).len(), 2);
    }

    #[test]
    fn only_the_facade_names_an_adapter() {
        for line in [
            "use rustle_macos::x;",
            "std::os::unix::x()",
            "rustle_windows::y",
        ] {
            assert_eq!(check("crates/rustle/src/purge.rs", line).len(), 1, "{line}");
            assert!(check(FACADE, line).is_empty(), "{line}");
        }
        assert!(check("crates/rustle-store/src/store.rs", "use std::os::unix::x;").is_empty());
    }

    #[test]
    fn the_app_may_only_hide_its_console() {
        assert!(check(APP_MAIN, CONSOLE_ATTRIBUTE).is_empty());
        assert_eq!(check(APP_MAIN, "#[cfg(windows)]\nfn x() {}").len(), 1);
        assert_eq!(
            check("crates/rustle/src/purge.rs", CONSOLE_ATTRIBUTE).len(),
            1
        );
    }
}
