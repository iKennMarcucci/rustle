use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::conpty::{fetch, file_hash, system_tool};
use crate::measure::{folder_bytes, show, write_step_summary};
use crate::util::{XResult, io_context, output, run, target_dir, workspace_root};

const PROGRAMS: [&str; 2] = ["rustle.exe", "rustle-helper.exe"];
const LICENSES: [(&str, &str); 5] = [
    ("LICENSE-APACHE", "LICENSE-APACHE.txt"),
    ("LICENSE-MIT", "LICENSE-MIT.txt"),
    ("NOTICE", "NOTICE.txt"),
    ("assets/fonts/OFL.txt", "JetBrainsMono-OFL.txt"),
    ("packaging/windows/conpty-license.txt", "ConPTY-MIT.txt"),
];
const FOLDER: &str = "rustle-windows";
const MAX_FOLDER_BYTES: u64 = 16_000_000;
const MAX_ZIP_BYTES: u64 = 10_000_000;

/// Puts the release build, its console host and the licences in a zip, with its checksum beside it.
///
/// # Errors
/// Returns an error when a file is missing, the console host cannot be fetched or a size limit is exceeded.
pub fn package() -> XResult<()> {
    let root = workspace_root();
    let folder = root.join("dist").join(FOLDER);
    if folder.exists() {
        fs::remove_dir_all(&folder).map_err(io_context("remove the previous folder"))?;
    }
    let licenses = folder.join("licenses");
    fs::create_dir_all(&licenses).map_err(io_context("create the program folder"))?;
    let built = target_dir().join("release");
    for program in PROGRAMS {
        fs::copy(built.join(program), folder.join(program))
            .map_err(io_context(format!("copy {program}")))?;
    }
    for (from, to) in LICENSES {
        fs::copy(root.join(from), licenses.join(to)).map_err(io_context(format!("copy {from}")))?;
    }
    fetch(&[folder.display().to_string()])?;
    let commit = output(
        Command::new("git")
            .args(["rev-parse", "--short=7", "HEAD"])
            .current_dir(&root),
    )?;
    let zip = zip(&folder, commit.trim())?;
    report(&folder, &zip)
}

/// Packs a folder's contents, so that they land where the user unpacks them.
///
/// # Arguments
/// * `folder` - The program folder.
/// * `commit` - The commit it was built from.
///
/// # Returns
/// The zip.
///
/// # Errors
/// Returns an error when the folder cannot be read or `tar` fails.
fn zip(folder: &Path, commit: &str) -> XResult<PathBuf> {
    let zip = folder.with_file_name(format!("{FOLDER}-{commit}.zip"));
    let mut names: Vec<_> = fs::read_dir(folder)
        .map_err(io_context("read the program folder"))?
        .flatten()
        .map(|entry| entry.file_name())
        .collect();
    names.sort();
    run(Command::new(system_tool("tar.exe"))
        .args(["-a", "-c", "-f"])
        .arg(&zip)
        .arg("-C")
        .arg(folder)
        .args(names))?;
    Ok(zip)
}

/// Prints the zip's name, hash and size, writes the hash beside it and enforces the size limits.
///
/// # Arguments
/// * `folder` - The program folder.
/// * `zip` - The zip.
///
/// # Errors
/// Returns an error when a file cannot be read or written, or a limit is exceeded.
fn report(folder: &Path, zip: &Path) -> XResult<()> {
    let bytes = |path: &Path| {
        fs::metadata(path)
            .map(|metadata| metadata.len())
            .map_err(io_context(format!("measure {}", path.display())))
    };
    let name = zip
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let hash = file_hash(zip)?;
    fs::write(
        zip.with_file_name(format!("{name}.sha256")),
        format!("{hash}  {name}\n"),
    )
    .map_err(io_context("write the checksum"))?;
    let (unpacked, packed) = (folder_bytes(folder)?, bytes(zip)?);
    let facts = format!("zip: {name}\nsha256: {hash}\nbytes: {packed}");
    println!("{facts}");
    write_step_summary("Rustle for Windows", &format!("```\n{facts}\n```"))?;
    show(
        "Rustle for Windows, sizes",
        &[
            ("rustle.exe", Some(bytes(&folder.join(PROGRAMS[0]))?), None),
            (
                "rustle-helper.exe",
                Some(bytes(&folder.join(PROGRAMS[1]))?),
                None,
            ),
            ("installed", Some(unpacked), Some(MAX_FOLDER_BYTES)),
            ("zip", Some(packed), Some(MAX_ZIP_BYTES)),
        ],
    )?;
    if unpacked > MAX_FOLDER_BYTES || packed > MAX_ZIP_BYTES {
        return Err("size gate exceeded".to_string());
    }
    println!("size gate: ok");
    Ok(())
}
