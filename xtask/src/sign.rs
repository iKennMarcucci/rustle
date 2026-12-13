use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::process::Command;

use crate::bundle::{APP_NAME, dmg_name};
use crate::util::{XResult, io_context, output, run, workspace_root};

const IDENTITY_VARIABLE: &str = "RUSTLE_SIGN_IDENTITY";
const KEYCHAIN_VARIABLE: &str = "RUSTLE_SIGN_KEYCHAIN";
const PIN_FILE: &str = "packaging/signing-certificate.sha1";
const BUNDLE_ID: &str = "io.github.ikennmarcucci.Rustle";
const IMAGE_ID: &str = "io.github.ikennmarcucci.Rustle.dmg";
const INSTALLER: &str = "packaging/install.sh";
const PIN_LENGTH: usize = 40;

/// Reads a signing variable, treating an empty value as unset.
///
/// # Arguments
/// * `name` - The variable.
///
/// # Returns
/// The value, or `None` when it is unset or empty.
fn variable(name: &str) -> Option<OsString> {
    std::env::var_os(name).filter(|value| !value.is_empty())
}

/// Builds the `codesign` arguments that pick the signing identity.
///
/// # Arguments
/// * `identity` - The certificate's name, or `None` to sign ad hoc.
/// * `keychain` - The keychain file that holds the identity, if not the user's.
///
/// # Returns
/// The `--sign` argument pair, preceded by `--keychain` when an identity comes from a file.
fn identity_args(identity: Option<OsString>, keychain: Option<OsString>) -> Vec<OsString> {
    match identity {
        Some(identity) => {
            let mut args = Vec::new();
            if let Some(keychain) = keychain {
                args.push("--keychain".into());
                args.push(keychain);
            }
            args.push("--sign".into());
            args.push(identity);
            args
        }
        None => vec!["--sign".into(), "-".into()],
    }
}

/// Signs a bundle with the hardened runtime, by the identity the environment names or ad hoc, and verifies it.
///
/// # Arguments
/// * `app` - Path of the application bundle.
/// * `entitlements` - Path of the entitlements property list.
///
/// # Errors
/// Returns an error when `codesign` fails to sign or verify.
pub fn sign(app: &Path, entitlements: &Path) -> XResult<()> {
    let identity = identity_args(variable(IDENTITY_VARIABLE), variable(KEYCHAIN_VARIABLE));
    run(Command::new("codesign")
        .args(["--force", "--options", "runtime", "--timestamp=none"])
        .args(identity)
        .arg("--entitlements")
        .arg(entitlements)
        .arg(app))?;
    run(Command::new("codesign")
        .args(["--verify", "--strict", "--verbose=2"])
        .arg(app))
}

/// Signs a disk image, by the identity the environment names or ad hoc, and verifies it.
///
/// # Arguments
/// * `image` - Path of the disk image.
///
/// # Errors
/// Returns an error when `codesign` fails to sign or verify.
pub fn sign_image(image: &Path) -> XResult<()> {
    let identity = identity_args(variable(IDENTITY_VARIABLE), variable(KEYCHAIN_VARIABLE));
    run(Command::new("codesign")
        .args(["--force", "--timestamp=none", "--identifier", IMAGE_ID])
        .args(identity)
        .arg(image))?;
    run(Command::new("codesign")
        .args(["--verify", "--strict", "--verbose=2"])
        .arg(image))
}

/// Finds what is wrong with a pinned certificate hash.
///
/// # Arguments
/// * `pin` - The hash as read from the pin file, trimmed.
///
/// # Returns
/// The problem, or `None` for 40 lowercase hexadecimal digits.
fn pin_problem(pin: &str) -> Option<String> {
    let hex = pin
        .chars()
        .all(|digit| digit.is_ascii_digit() || ('a'..='f').contains(&digit));
    (pin.len() != PIN_LENGTH || !hex).then(|| {
        format!("{PIN_FILE} must hold the certificate's SHA-1 as {PIN_LENGTH} lowercase hex digits")
    })
}

/// Writes the designated requirement a bundle signed with the pinned certificate has.
///
/// # Arguments
/// * `pin` - The certificate's SHA-1 in lowercase hex.
///
/// # Returns
/// The line `codesign -d -r-` prints for it.
fn expected_requirement(pin: &str) -> String {
    format!("designated => identifier \"{BUNDLE_ID}\" and certificate leaf = H\"{pin}\"")
}

/// Writes the requirement a disk image signed with the pinned certificate meets.
///
/// # Arguments
/// * `pin` - The certificate's SHA-1 in lowercase hex.
///
/// # Returns
/// The requirement text for `codesign -R`.
fn image_requirement(pin: &str) -> String {
    format!("=certificate leaf = H\"{pin}\"")
}

/// Reads the certificate hash the installer script checks downloads against.
///
/// # Arguments
/// * `script` - The installer's text.
///
/// # Returns
/// The value of its `pin=` line, if it has one.
fn installer_pin(script: &str) -> Option<&str> {
    script
        .lines()
        .find_map(|line| line.strip_prefix("pin=\""))
        .and_then(|rest| rest.strip_suffix('"'))
}

/// Checks that the built bundle and its disk image are signed with the pinned certificate.
///
/// # Errors
/// Returns an error when the pin is missing or malformed, the installer pins another hash, the bundle's requirement differs or the image fails the check.
pub fn check() -> XResult<()> {
    let root = workspace_root();
    let pin = fs::read_to_string(root.join(PIN_FILE)).map_err(io_context("read the pin"))?;
    let pin = pin.trim();
    if let Some(problem) = pin_problem(pin) {
        return Err(problem);
    }
    let script =
        fs::read_to_string(root.join(INSTALLER)).map_err(io_context("read the installer"))?;
    if installer_pin(&script) != Some(pin) {
        return Err(format!(
            "{INSTALLER} does not check downloads against {PIN_FILE}"
        ));
    }
    let app = root.join("dist").join(APP_NAME);
    let requirement = output(Command::new("codesign").args(["-d", "-r-"]).arg(&app))?;
    let expected = expected_requirement(pin);
    if !requirement.lines().any(|line| line.trim() == expected) {
        return Err(format!(
            "{} is not signed with the pinned certificate: {}",
            app.display(),
            requirement.trim()
        ));
    }
    println!("signature: {expected}");
    let image = root.join("dist").join(dmg_name()?);
    run(Command::new("codesign")
        .args(["--verify", "--strict"])
        .arg(format!("-R{}", image_requirement(pin)))
        .arg(&image))
    .map_err(|_| {
        format!(
            "{} is not signed with the pinned certificate",
            image.display()
        )
    })?;
    println!("image signature: certificate leaf = H\"{pin}\"");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(args: Vec<OsString>) -> Vec<String> {
        args.into_iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn an_identity_signs_from_its_keychain_and_none_signs_ad_hoc() {
        assert_eq!(texts(identity_args(None, None)), ["--sign", "-"]);
        assert_eq!(
            texts(identity_args(None, Some("/tmp/k.keychain-db".into()))),
            ["--sign", "-"]
        );
        assert_eq!(
            texts(identity_args(Some("Rustle Code Signing".into()), None)),
            ["--sign", "Rustle Code Signing"]
        );
        assert_eq!(
            texts(identity_args(
                Some("Rustle Code Signing".into()),
                Some("/tmp/k.keychain-db".into())
            )),
            [
                "--keychain",
                "/tmp/k.keychain-db",
                "--sign",
                "Rustle Code Signing"
            ]
        );
    }

    #[test]
    fn the_pin_is_a_lowercase_sha1_and_names_the_leaf() {
        let pin = "4db9561d5bacf98a5196ca05518f4ac2055dd312";
        assert_eq!(pin_problem(pin), None);
        assert!(pin_problem(&pin.to_uppercase()).is_some());
        assert!(pin_problem(&pin[1..]).is_some());
        assert!(pin_problem("").is_some());
        assert!(pin_problem(&pin.replace('4', "g")).is_some());
        assert_eq!(
            expected_requirement(pin),
            "designated => identifier \"io.github.ikennmarcucci.Rustle\" and certificate leaf = H\"4db9561d5bacf98a5196ca05518f4ac2055dd312\""
        );
    }

    #[test]
    fn the_image_requirement_names_the_pinned_leaf() {
        assert_eq!(
            image_requirement("4db9561d5bacf98a5196ca05518f4ac2055dd312"),
            "=certificate leaf = H\"4db9561d5bacf98a5196ca05518f4ac2055dd312\""
        );
    }

    #[test]
    fn the_installer_checks_downloads_against_the_pinned_certificate() {
        let root = workspace_root();
        let pin = fs::read_to_string(root.join(PIN_FILE)).unwrap_or_default();
        let script = fs::read_to_string(root.join(INSTALLER)).unwrap_or_default();
        assert_eq!(pin_problem(pin.trim()), None);
        assert_eq!(installer_pin(&script), Some(pin.trim()));
        assert_eq!(installer_pin("pin=abc\nother=\"x\""), None);
    }

    #[test]
    fn the_bundle_identifier_matches_the_info_plist() {
        let plist =
            fs::read_to_string(workspace_root().join("packaging/Info.plist")).unwrap_or_default();
        assert!(plist.contains(&format!("<string>{BUNDLE_ID}</string>")));
    }
}
