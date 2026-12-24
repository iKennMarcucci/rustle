use std::fs;
use std::path::{Path, PathBuf};

use rustle_windows::{SIGNATURE_SUFFIX, SIGNING_CERTIFICATE, sha256, signature_of, signed_by};

use crate::util::{XResult, io_context};

const USAGE: &str = "usage: xtask verify-windows <folder> [--certificate <file.der>]";
const KINDS: [&str; 2] = [".zip", ".exe"];

/// Checks the detached signature of every zip and installer in a folder, as the app does.
///
/// # Arguments
/// * `args` - The folder and, for throwaway signatures, `--certificate` and a certificate file.
///
/// # Errors
/// Returns an error when there is nothing to check, a signature is missing or wrong, or a signature covers no file.
pub fn check(args: &[String]) -> XResult<()> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let (folder, certificate) = match words.as_slice() {
        [folder] => (folder, SIGNING_CERTIFICATE.to_vec()),
        [folder, "--certificate", file] => (
            folder,
            fs::read(file).map_err(io_context("read the certificate"))?,
        ),
        _ => return Err(USAGE.to_string()),
    };
    let files = files_in(Path::new(folder))?;
    let ends_with = |file: &Path, end: &str| file.to_string_lossy().ends_with(end);
    let (signatures, others): (Vec<PathBuf>, Vec<PathBuf>) = files
        .into_iter()
        .partition(|file| ends_with(file, SIGNATURE_SUFFIX));
    let signed: Vec<PathBuf> = others
        .into_iter()
        .filter(|file| KINDS.iter().any(|kind| ends_with(file, kind)))
        .collect();
    if signed.is_empty() || signed.len() != signatures.len() {
        return Err(format!(
            "{} files and {} signatures in {folder}",
            signed.len(),
            signatures.len()
        ));
    }
    for file in &signed {
        let content = fs::read(file).map_err(io_context("read a file"))?;
        let signature = fs::read(signature_of(file)).map_err(io_context("read its signature"))?;
        if !signed_by(&content, &signature, &certificate) {
            return Err(format!(
                "{} is not signed by the certificate",
                file.display()
            ));
        }
        println!(
            "signature ok: {} ({} bytes, sha256 {})",
            file.display(),
            content.len(),
            sha256(&content).unwrap_or_default()
        );
    }
    Ok(())
}

/// Lists the files of a folder.
///
/// # Arguments
/// * `folder` - The folder.
///
/// # Returns
/// Their paths, by name.
///
/// # Errors
/// Returns an error when the folder cannot be read.
fn files_in(folder: &Path) -> XResult<Vec<PathBuf>> {
    let mut files: Vec<PathBuf> = fs::read_dir(folder)
        .map_err(io_context(format!("read {}", folder.display())))?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .collect();
    files.sort();
    Ok(files)
}
