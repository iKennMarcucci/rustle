use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::util::{XResult, io_context, output, run, workspace_root};

const PIN_FILE: &str = "packaging/windows/conpty.toml";
const FOLDER: &str = "conpty";
const LIBRARY: &str = "conpty.dll";
const HOST: &str = "OpenConsole.exe";
const PROGRAM_FOLDERS: [&str; 2] = ["debug", "debug/deps"];
const HASH_LENGTH: usize = 64;

struct Pin {
    version: String,
    url: String,
    sha256: String,
    library: String,
    host: String,
}

/// Downloads the pinned console host, checks its hash and puts it beside the programs of some folders.
///
/// # Arguments
/// * `folders` - Folders that hold a program; the debug build and its tests when empty.
///
/// # Errors
/// Returns an error when the pin cannot be read, the download fails or its hash differs.
pub fn fetch(folders: &[String]) -> XResult<()> {
    let root = workspace_root();
    let pin = read_pin(&root)?;
    let target = std::env::var_os("CARGO_TARGET_DIR").map_or(root.join("target"), PathBuf::from);
    let work = target.join("conpty-package").join(&pin.version);
    fs::create_dir_all(&work).map_err(io_context("create the download folder"))?;
    let package = work.join("package.nupkg");
    if file_hash(&package).as_deref() != Ok(pin.sha256.as_str()) {
        download(&pin.url, &package)?;
        let found = file_hash(&package)?;
        if found != pin.sha256 {
            let _ = fs::remove_file(&package);
            return Err(format!(
                "the ConPTY package has the hash {found}, expected {}",
                pin.sha256
            ));
        }
    }
    run(Command::new(system_tool("tar.exe"))
        .arg("-xf")
        .arg(&package)
        .arg("-C")
        .arg(&work)
        .args([&pin.library, &pin.host]))?;
    let programs: Vec<PathBuf> = if folders.is_empty() {
        PROGRAM_FOLDERS.map(|folder| target.join(folder)).into()
    } else {
        folders.iter().map(PathBuf::from).collect()
    };
    for program in programs {
        let place = program.join(FOLDER).join(&pin.version);
        fs::create_dir_all(&place).map_err(io_context("create the console host's folder"))?;
        for (from, to) in [(&pin.library, LIBRARY), (&pin.host, HOST)] {
            fs::copy(work.join(from), place.join(to)).map_err(io_context(format!("copy {to}")))?;
        }
        println!("conpty {}: {}", pin.version, place.display());
    }
    Ok(())
}

/// Downloads a file with the `curl` that comes with Windows.
///
/// # Arguments
/// * `url` - The address.
/// * `path` - Where the file goes.
///
/// # Errors
/// Returns an error when `curl` cannot start or fails.
fn download(url: &str, path: &Path) -> XResult<()> {
    run(Command::new(system_tool("curl.exe"))
        .args([
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--retry",
            "3",
        ])
        .args(["--proto", "=https", "--proto-redir", "=https", "--output"])
        .arg(path)
        .arg(url))
}

/// Computes a file's SHA-256 with the `certutil` that comes with Windows.
///
/// # Arguments
/// * `path` - The file.
///
/// # Returns
/// The hash in lower-case hexadecimal.
///
/// # Errors
/// Returns an error when the file cannot be read or `certutil` prints no hash.
fn file_hash(path: &Path) -> XResult<String> {
    let text = output(
        Command::new(system_tool("certutil.exe"))
            .arg("-hashfile")
            .arg(path)
            .arg("SHA256"),
    )?;
    hash_in(&text).ok_or_else(|| "certutil printed no hash".to_string())
}

/// Finds the hash in what `certutil -hashfile` prints.
///
/// # Arguments
/// * `text` - The output, whose first and last lines are in the system's language.
///
/// # Returns
/// The hash in lower case, or `None` without one.
fn hash_in(text: &str) -> Option<String> {
    text.lines()
        .map(|line| line.trim().replace(' ', "").to_ascii_lowercase())
        .find(|line| {
            line.len() == HASH_LENGTH && line.chars().all(|digit| digit.is_ascii_hexdigit())
        })
}

/// Gives the full path of a program in the Windows system folder.
///
/// # Arguments
/// * `name` - The program's file name.
///
/// # Returns
/// Its path under `System32`.
fn system_tool(name: &str) -> PathBuf {
    let root = std::env::var_os("SystemRoot").map_or(PathBuf::from(r"C:\Windows"), PathBuf::from);
    root.join("System32").join(name)
}

/// Reads the pinned console host package.
///
/// # Arguments
/// * `root` - The workspace root.
///
/// # Returns
/// Its version, address, hash and the two files in it.
///
/// # Errors
/// Returns an error when the file is missing or lacks a value.
fn read_pin(root: &Path) -> XResult<Pin> {
    let text = fs::read_to_string(root.join(PIN_FILE)).map_err(io_context("read the pin"))?;
    let value = |key: &str| {
        text.lines()
            .filter_map(|line| line.split_once('='))
            .find(|(name, _)| name.trim() == key)
            .map(|(_, value)| value.trim().trim_matches('"').to_string())
            .filter(|value| !value.is_empty())
            .ok_or_else(|| format!("{PIN_FILE} has no {key}"))
    };
    Ok(Pin {
        version: value("version")?,
        url: value("url")?,
        sha256: value("sha256")?,
        library: value("library")?,
        host: value("host")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pin_names_one_microsoft_package_and_its_hash() {
        let pin = read_pin(&workspace_root()).unwrap();
        assert!(
            pin.url
                .starts_with("https://github.com/microsoft/terminal/releases/download/")
        );
        assert!(pin.url.ends_with(&format!("{}.nupkg", pin.version)));
        assert_eq!(hash_in(&pin.sha256), Some(pin.sha256.clone()));
        assert!(pin.library.ends_with(LIBRARY) && pin.library.contains("x64"));
        assert!(pin.host.ends_with(HOST) && pin.host.contains("x64"));
    }

    #[test]
    fn a_hash_is_found_whatever_the_language_around_it() {
        let hash = "ab".repeat(32);
        let text = format!(
            "Hash SHA256 del archivo x:\r\n{}\r\nCertUtil: listo\r\n",
            hash.to_uppercase()
        );
        assert_eq!(hash_in(&text), Some(hash));
        assert_eq!(hash_in("CertUtil: -hashfile error"), None);
    }

    #[test]
    fn a_file_hash_matches_a_known_one() {
        let path = std::env::temp_dir().join(format!("rustle-hash-{}", std::process::id()));
        fs::write(&path, "abc").unwrap();
        assert_eq!(
            file_hash(&path).as_deref(),
            Ok("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
        fs::remove_file(&path).unwrap();
        assert!(file_hash(&path).is_err());
    }
}
