use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use rustle_update::{Asset, Problem, Verifier, Version, gate};

use super::curl::system_tool;
use super::program::{is_x64, version_of};
use super::release::{PROGRAM, Release, in_order, new_folder};
use super::{clear, signature_of};
use crate::signature::{UPDATE_CERTIFICATE, sha1, sha256, signed_by};

const TAR: &str = "tar.exe";
const ARCHIVE: &str = "archive.zip";
const ARCHIVE_FROM_NEW: &str = r"..\archive.zip";
const TEXT_EXTENSION: &str = "txt";

pub struct Verify {
    certificate: &'static [u8],
}

impl Verify {
    /// Prepares the check of downloads against the certificate in this program.
    ///
    /// # Arguments
    /// * `pin` - The SHA-1 of the certificate official builds are signed with.
    /// * `_folder` - Where macOS opens downloads.
    ///
    /// # Returns
    /// The verifier, or `None` when the pin names another certificate.
    pub fn new(pin: &str, _folder: &Path) -> Option<Self> {
        (sha1(UPDATE_CERTIFICATE)? == pin).then_some(Self {
            certificate: UPDATE_CERTIFICATE,
        })
    }
}

/// Runs `tar` on the archive of a staging folder, from the folder its files go to.
///
/// # Arguments
/// * `folder` - That folder, where `tar` stays.
/// * `action` - `-t` to list or `-x` to unpack.
/// * `names` - The only files to take; none for all.
///
/// # Returns
/// What it printed.
///
/// # Errors
/// Returns the I/O error, also when `tar` says that something failed.
fn tar(folder: &Path, action: &str, names: &[String]) -> io::Result<Vec<u8>> {
    let output = system_tool(TAR)?
        .current_dir(folder)
        .args([action, "-f", ARCHIVE_FROM_NEW])
        .args(names)
        .output()?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err(io::ErrorKind::InvalidData.into())
    }
}

/// Lists the files under a folder.
///
/// # Arguments
/// * `folder` - The folder.
/// * `prefix` - What goes before their names.
///
/// # Returns
/// Their names with slashes, or `None` when something is neither a plain file nor a folder.
fn plain_files(folder: &Path, prefix: &str) -> Option<Vec<String>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(folder).ok()? {
        let entry = entry.ok()?;
        let name = format!("{prefix}{}", entry.file_name().to_str()?);
        let kind = entry.file_type().ok()?;
        if kind.is_dir() {
            names.extend(plain_files(&entry.path(), &format!("{name}/"))?);
        } else {
            kind.is_file().then(|| names.push(name))?;
        }
    }
    Some(names)
}

/// Tells why a step of the unpacking failed.
///
/// # Arguments
/// * `error` - The I/O error.
///
/// # Returns
/// `NoSpace` for a full disk, else `StageFailed`.
fn staging_problem(error: &io::Error) -> Problem {
    match error.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => Problem::NoSpace,
        _ => Problem::StageFailed,
    }
}

/// Unpacks an archive that holds exactly the files of a release.
///
/// # Arguments
/// * `image` - The archive.
/// * `staging` - Where updates wait.
///
/// # Returns
/// The files, in the order they are swapped.
///
/// # Errors
/// Returns `WrongApp` for any other archive, `NoSpace` or `StageFailed`.
fn unpack(image: &Path, staging: &Path) -> Result<Vec<String>, Problem> {
    let folder = new_folder(staging);
    let failed = |error: io::Error| staging_problem(&error);
    Release::forget(staging);
    fs::create_dir_all(&folder).map_err(failed)?;
    fs::copy(image, staging.join(ARCHIVE)).map_err(failed)?;
    let listed = tar(&folder, "-t", &[]).map_err(|_| Problem::WrongApp)?;
    let listed = String::from_utf8(listed).map_err(|_| Problem::WrongApp)?;
    let listed: Vec<&str> = listed.lines().collect();
    let names = in_order(&listed).ok_or(Problem::WrongApp)?;
    tar(&folder, "-x", &names).map_err(failed)?;
    let mut unpacked = plain_files(&folder, "").ok_or(Problem::WrongApp)?;
    let mut expected = names.clone();
    unpacked.sort_unstable();
    expected.sort_unstable();
    if unpacked == expected {
        Ok(names)
    } else {
        Err(Problem::WrongApp)
    }
}

/// Unpacks a release, checks that it is the one announced and records it as ready.
///
/// # Arguments
/// * `image` - The archive.
/// * `expected` - The version announced.
/// * `running` - The version that is running.
/// * `staging` - Where updates wait.
///
/// # Errors
/// Returns `WrongApp`, `WrongVersion`, `NotNewer`, `NoSpace` or `StageFailed`.
fn prepare(
    image: &Path,
    expected: &Version,
    running: &Version,
    staging: &Path,
) -> Result<(), Problem> {
    let names = unpack(image, staging)?;
    let folder = new_folder(staging);
    let programs = names
        .iter()
        .map(|name| folder.join(name))
        .filter(|path: &PathBuf| path.extension().is_none_or(|kind| kind != TEXT_EXTENSION));
    if !programs.into_iter().all(|path| is_x64(&path)) {
        return Err(Problem::WrongApp);
    }
    let found = version_of(&folder.join(PROGRAM)).ok_or(Problem::WrongApp)?;
    gate(&found, expected, running)?;
    Release::record(staging, found, &names).map_err(|error| staging_problem(&error))
}

impl Verifier for Verify {
    fn image(&self, image: &Path, asset: &Asset) -> Result<(), Problem> {
        let content = fs::read(image).map_err(|_| Problem::SizeMismatch)?;
        if u64::try_from(content.len()).ok() != Some(asset.size) {
            return Err(Problem::SizeMismatch);
        }
        if let Some(expected) = &asset.sha256
            && sha256(&content).as_ref() != Some(expected)
        {
            return Err(Problem::ChecksumMismatch);
        }
        fs::read(signature_of(image))
            .is_ok_and(|signature| signed_by(&content, &signature, self.certificate))
            .then_some(())
            .ok_or(Problem::BadSignature)
    }

    fn stage(
        &self,
        image: &Path,
        expected: &Version,
        running: &Version,
        staging: &Path,
    ) -> Result<(), Problem> {
        let outcome = prepare(image, expected, running, staging);
        clear(&staging.join(ARCHIVE));
        outcome.inspect_err(|_| Release::forget(staging))
    }

    fn staged(&self, staging: &Path) -> Option<Version> {
        Release::waiting(staging)
            .filter(|release| release.is_whole(staging))
            .map(|release| release.version)
    }

    fn sweep(&self) {}
}

#[cfg(test)]
mod tests {
    use super::super::tests::{FILES, Scratch, archive};
    use super::*;
    use crate::dirs::{Folder, known_folder};

    const PIN: &str = include_str!("../../../../packaging/signing-certificate.sha1").trim_ascii();
    const TEST_CERTIFICATE: &[u8] = include_bytes!("../../tests/signature/certificate.der");
    const FILE: &[u8] = include_bytes!("../../tests/signature/file.txt");
    const SIGNATURE: &[u8] = include_bytes!("../../tests/signature/trusted.p7s");
    const FILE_MODE: u32 = 0o100_644;
    const LINK_MODE: u32 = 0o120_777;

    fn version(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    fn stage(scratch: &Scratch, entries: &[(&str, u32, &[u8])]) -> Result<(), Problem> {
        let image = scratch.write("cache/Rustle ñ.zip", archive(entries));
        Verify::new(PIN, Path::new("")).unwrap().stage(
            &image,
            &version("0.6.1"),
            &version("0.6.0"),
            &scratch.0.join("installed/.update"),
        )
    }

    fn release(program: &[u8]) -> Vec<(&'static str, u32, Vec<u8>)> {
        FILES
            .into_iter()
            .map(|name| {
                let text = name.ends_with(".txt");
                let content = if text { b"text" } else { program };
                (name, FILE_MODE, content.to_vec())
            })
            .collect()
    }

    fn borrowed<'a>(entries: &'a [(&'a str, u32, Vec<u8>)]) -> Vec<(&'a str, u32, &'a [u8])> {
        entries
            .iter()
            .map(|(name, mode, content)| (*name, *mode, content.as_slice()))
            .collect()
    }

    #[test]
    fn a_download_needs_its_size_its_digest_and_its_signature() {
        let scratch = Scratch::new("signature");
        let image = scratch.write("Rustle ñ.zip", FILE);
        let asset = |size: usize, sha256: Option<String>| Asset {
            name: String::new(),
            url: String::new(),
            size: size as u64,
            sha256,
        };
        let verify = Verify {
            certificate: TEST_CERTIFICATE,
        };
        let right = asset(FILE.len(), sha256(FILE));
        assert_eq!(verify.image(&image, &right), Err(Problem::BadSignature));
        fs::write(signature_of(&image), SIGNATURE).unwrap();
        assert_eq!(verify.image(&image, &right), Ok(()));
        assert_eq!(verify.image(&image, &asset(FILE.len(), None)), Ok(()));
        assert_eq!(
            verify.image(&image, &asset(FILE.len() + 1, None)),
            Err(Problem::SizeMismatch)
        );
        assert_eq!(
            verify.image(&image, &asset(FILE.len(), sha256(b"other"))),
            Err(Problem::ChecksumMismatch)
        );
        let real = Verify::new(PIN, &scratch.0).unwrap();
        assert_eq!(real.image(&image, &right), Err(Problem::BadSignature));
        assert!(Verify::new("", &scratch.0).is_none());
    }

    #[test]
    fn an_archive_with_a_file_no_release_holds_writes_nothing() {
        let good = release(b"x");
        for (name, mode) in [
            ("../evil.txt", FILE_MODE),
            ("../../evil.txt", FILE_MODE),
            (r"..\evil.txt", FILE_MODE),
            ("/evil.txt", FILE_MODE),
            ("C:/evil.txt", FILE_MODE),
            ("C:evil.txt", FILE_MODE),
            ("rustle.exe:evil", FILE_MODE),
            ("licenses/NUL", FILE_MODE),
            ("CON.txt", FILE_MODE),
            ("evil.txt", LINK_MODE),
            ("rustle.exe", LINK_MODE),
            ("Rustle.exe", FILE_MODE),
            ("licenses/evil.txt", FILE_MODE),
        ] {
            let scratch = Scratch::new("outside");
            let mut entries = borrowed(&good);
            entries.push((name, mode, b"evil"));
            assert_eq!(
                stage(&scratch, &entries),
                Err(Problem::WrongApp),
                "{name:?}"
            );
            assert_eq!(scratch.list("."), ["cache/Rustle ñ.zip"], "{name:?}");
        }
    }

    #[test]
    fn a_link_in_place_of_a_file_is_not_taken() {
        let scratch = Scratch::new("link");
        let outside = scratch.write("outside.txt", "outside");
        let target = outside.to_string_lossy().replace('\\', "/");
        for name in ["rustle.exe", "licenses/NOTICE.txt"] {
            let mut entries = release(b"x");
            for entry in entries.iter_mut().filter(|entry| entry.0 == name) {
                *entry = (name, LINK_MODE, target.clone().into_bytes());
            }
            assert!(stage(&scratch, &borrowed(&entries)).is_err(), "{name}");
            assert_eq!(fs::read(&outside).unwrap(), b"outside");
            assert!(scratch.list("installed").is_empty(), "{name}");
        }
    }

    #[test]
    fn programs_must_be_rustle_for_x64_in_a_whole_archive() {
        let scratch = Scratch::new("programs");
        let system = known_folder(Folder::System).unwrap();
        let x64 = fs::read(system.join("where.exe")).unwrap();
        let x86 = fs::read(system.with_file_name("SysWOW64").join("where.exe")).unwrap();
        for program in [x86, x64, b"text".to_vec()] {
            let entries = release(&program);
            assert_eq!(stage(&scratch, &borrowed(&entries)), Err(Problem::WrongApp));
            assert!(scratch.list("installed").is_empty());
        }
        let whole = archive(&borrowed(&release(b"x")));
        for size in [0, 10, whole.len() / 2, whole.len() - 1] {
            let image = scratch.write("cut.zip", &whole[..size]);
            let staging = scratch.0.join("installed/.update");
            let cut = unpack(&image, &staging);
            assert_eq!(cut, Err(Problem::WrongApp), "{size}");
        }
    }

    #[test]
    fn a_release_that_waits_is_offered_only_while_nothing_in_it_changed() {
        let scratch = Scratch::new("waiting");
        let staging = scratch.0.join("installed/.update");
        let verify = Verify::new(PIN, &scratch.0).unwrap();
        assert_eq!(verify.staged(&staging), None);
        scratch.release(&staging, "0.6.1");
        assert_eq!(verify.staged(&staging), Some(version("0.6.1")));
        let notice = new_folder(&staging).join("licenses/NOTICE.txt");
        let content = fs::read(&notice).unwrap();
        fs::write(&notice, "other").unwrap();
        assert_eq!(verify.staged(&staging), None);
        fs::write(&notice, content).unwrap();
        assert_eq!(verify.staged(&staging), Some(version("0.6.1")));
        fs::remove_file(&notice).unwrap();
        assert_eq!(verify.staged(&staging), None);
    }
}
