use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::conpty::{fetch, file_hash, system_tool};
use crate::measure::{Row, folder_bytes, show, write_step_summary};
use crate::util::{XResult, io_context, output, run, target_dir, workspace_root};
use crate::version::version;

const PROGRAMS: [&str; 2] = ["rustle.exe", "rustle-helper.exe"];
const LICENSES: [(&str, &str); 5] = [
    ("LICENSE-APACHE", "LICENSE-APACHE.txt"),
    ("LICENSE-MIT", "LICENSE-MIT.txt"),
    ("NOTICE", "NOTICE.txt"),
    ("assets/fonts/OFL.txt", "JetBrainsMono-OFL.txt"),
    ("packaging/windows/conpty-license.txt", "ConPTY-MIT.txt"),
];
const MAX_FOLDER_BYTES: u64 = 16_000_000;
const MAX_DOWNLOAD_BYTES: u64 = 10_000_000;
const SCRIPT: &str = "packaging/windows/rustle.iss";
const COMPILER: &str = r"Inno Setup 6\ISCC.exe";
const SIGN_VARIABLE: &str = "RUSTLE_SIGN_COMMAND";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edition {
    Rustle,
    TestCopy,
}

impl Edition {
    /// Reads which of the two programs a command is about.
    ///
    /// # Arguments
    /// * `args` - The arguments after the command.
    ///
    /// # Returns
    /// The test copy for `--test-copy`, else Rustle.
    pub fn asked(args: &[String]) -> Self {
        if args.iter().any(|arg| arg == "--test-copy") {
            Self::TestCopy
        } else {
            Self::Rustle
        }
    }

    /// Names the folder its files are gathered in.
    ///
    /// # Returns
    /// The folder's name under `dist`.
    fn folder(self) -> &'static str {
        match self {
            Self::Rustle => "rustle-windows",
            Self::TestCopy => "rustle-test-windows",
        }
    }

    /// Names the files people download.
    ///
    /// # Arguments
    /// * `version` - The version.
    ///
    /// # Returns
    /// The name without what tells the zip from the installer.
    fn file_name(self, version: &str) -> String {
        match self {
            Self::Rustle => format!("Rustle-{version}-windows-x64"),
            Self::TestCopy => format!("Rustle-Test-{version}-windows-x64"),
        }
    }
}

/// Puts the release build, its console host and the licences in a zip, with its checksum beside it.
///
/// # Arguments
/// * `edition` - What was built.
///
/// # Errors
/// Returns an error when a file is missing, the console host cannot be fetched or a size limit is exceeded.
pub fn package(edition: Edition) -> XResult<()> {
    let root = workspace_root();
    let folder = root.join("dist").join(edition.folder());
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
    let zip = zip(&folder, &format!("{}-{}", edition.folder(), commit.trim()))?;
    report(&folder, &zip)
}

/// Makes the files of a release from a program folder: the zip and the installer, signed for Windows when a command for it is set.
///
/// # Arguments
/// * `edition` - What the folder holds.
///
/// # Errors
/// Returns an error when the folder is missing, a tool fails or a size limit is exceeded.
pub fn release(edition: Edition) -> XResult<()> {
    let root = workspace_root();
    let folder = root.join("dist").join(edition.folder());
    let version = version()?;
    let name = edition.file_name(&version);
    let sign = std::env::var(SIGN_VARIABLE)
        .ok()
        .filter(|command| !command.trim().is_empty());
    match &sign {
        Some(command) => {
            for program in PROGRAMS {
                run(&mut signing(command, &folder.join(program)))?;
            }
        }
        None => println!("no Windows signature: {SIGN_VARIABLE} is not set"),
    }
    let mut rows = vec![(
        "installed",
        Some(folder_bytes(&folder)?),
        Some(MAX_FOLDER_BYTES),
    )];
    if edition == Edition::Rustle {
        let zip = zip(&folder, &name)?;
        rows.push(("zip", Some(size_of_file(&zip)?), Some(MAX_DOWNLOAD_BYTES)));
    }
    let installer = installer(edition, &folder, &version, &name, sign.as_deref())?;
    println!("installer: {}", installer.display());
    rows.push((
        "installer",
        Some(size_of_file(&installer)?),
        Some(MAX_DOWNLOAD_BYTES),
    ));
    show(&format!("{name}, sizes"), &rows)?;
    within_limits(&rows)
}

/// Builds the command that signs a program for Windows.
///
/// # Arguments
/// * `command` - The signing command, to which the file is added.
/// * `file` - The file.
///
/// # Returns
/// The command, run by `cmd` as it is written.
fn signing(command: &str, file: &Path) -> Command {
    let mut shell = Command::new(system_tool("cmd.exe"));
    shell.raw_arg(format!("/D /S /C \"{command} \"{}\"\"", file.display()));
    shell
}

/// Compiles the installer with the Inno Setup that is on the machine.
///
/// # Arguments
/// * `edition` - What it installs.
/// * `folder` - The program folder.
/// * `version` - The version.
/// * `name` - The start of its file name.
/// * `sign` - The Windows signing command, if any.
///
/// # Returns
/// The installer.
///
/// # Errors
/// Returns an error when the compiler is missing, is not the expected version or fails.
fn installer(
    edition: Edition,
    folder: &Path,
    version: &str,
    name: &str,
    sign: Option<&str>,
) -> XResult<PathBuf> {
    let file_name = format!("{name}-setup");
    let output = workspace_root().join("dist");
    let numbers = version.split('-').next().unwrap_or(version);
    let mut compiler = Command::new(compiler()?);
    compiler
        .arg("/Qp")
        .arg(format!("/DVersion={version}"))
        .arg(format!("/DNumbers={numbers}"))
        .arg(format!("/DFolder={}", folder.display()))
        .arg(format!("/DOutput={}", output.display()))
        .arg(format!("/DFileName={file_name}"));
    if edition == Edition::TestCopy {
        compiler.arg("/DTestCopy");
    }
    if let Some(command) = sign {
        compiler.arg("/DSigned");
        compiler.arg(format!("/Srustle={} $f", command.replace('"', "$q")));
    }
    run(compiler.arg(workspace_root().join(SCRIPT)))?;
    Ok(output.join(format!("{file_name}.exe")))
}

/// Finds Inno Setup's command-line compiler.
///
/// # Returns
/// Its path.
///
/// # Errors
/// Returns an error when Inno Setup 6 is not installed.
fn compiler() -> XResult<PathBuf> {
    ["ProgramFiles(x86)", "ProgramFiles"]
        .iter()
        .filter_map(std::env::var_os)
        .map(|folder| PathBuf::from(folder).join(COMPILER))
        .find(|program| program.is_file())
        .ok_or_else(|| "Inno Setup 6 is not installed".to_string())
}

/// Packs a folder's contents, so that they land where the user unpacks them.
///
/// # Arguments
/// * `folder` - The program folder.
/// * `name` - The zip's name without its extension.
///
/// # Returns
/// The zip.
///
/// # Errors
/// Returns an error when the folder cannot be read or `tar` fails.
fn zip(folder: &Path, name: &str) -> XResult<PathBuf> {
    let zip = folder.with_file_name(format!("{name}.zip"));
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
    let (unpacked, packed) = (folder_bytes(folder)?, size_of_file(zip)?);
    let facts = format!("zip: {name}\nsha256: {hash}\nbytes: {packed}");
    println!("{facts}");
    write_step_summary("Rustle for Windows", &format!("```\n{facts}\n```"))?;
    let rows = [
        (
            "rustle.exe",
            Some(size_of_file(&folder.join(PROGRAMS[0]))?),
            None,
        ),
        (
            "rustle-helper.exe",
            Some(size_of_file(&folder.join(PROGRAMS[1]))?),
            None,
        ),
        ("installed", Some(unpacked), Some(MAX_FOLDER_BYTES)),
        ("zip", Some(packed), Some(MAX_DOWNLOAD_BYTES)),
    ];
    show("Rustle for Windows, sizes", &rows)?;
    within_limits(&rows)
}

/// Measures a file.
///
/// # Arguments
/// * `path` - The file.
///
/// # Returns
/// Its size in bytes.
///
/// # Errors
/// Returns an error when it is missing.
fn size_of_file(path: &Path) -> XResult<u64> {
    fs::metadata(path)
        .map(|metadata| metadata.len())
        .map_err(io_context(format!("measure {}", path.display())))
}

/// Enforces the size limits.
///
/// # Arguments
/// * `rows` - Names, sizes and limits.
///
/// # Errors
/// Returns an error when a limit is exceeded.
fn within_limits(rows: &[Row<'_>]) -> XResult<()> {
    let exceeded = |(_, size, limit): &Row<'_>| matches!((size, limit), (Some(size), Some(limit)) if size > limit);
    if rows.iter().any(exceeded) {
        return Err("size gate exceeded".to_string());
    }
    println!("size gate: ok");
    Ok(())
}
