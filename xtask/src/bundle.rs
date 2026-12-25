use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::image::{APP_ICON, BUNDLE_ICON, add_volume_icon, pack_image};
use crate::licenses::{System, ship};
use crate::sign::{sign, sign_image};
use crate::util::{XResult, cargo, io_context, output, run, target_dir, workspace_root};
use crate::version::version;

pub const APP_NAME: &str = "Rustle.app";

const ENTITLEMENTS: &str = "packaging/Rustle.entitlements";
const BINARY: &str = "Contents/MacOS/rustle";
const LICENSES: &str = "Contents/Resources/licenses";
const SPANISH: (&str, &str) = (
    "packaging/es.lproj/InfoPlist.strings",
    "Contents/Resources/es.lproj",
);

/// Returns the file name of the disk image for the version being packaged.
///
/// # Returns
/// The versioned arm64 disk image name.
///
/// # Errors
/// Returns an error when the version override is not a version.
pub fn dmg_name() -> XResult<String> {
    Ok(format!("Rustle-{}-arm64.dmg", version()?))
}

/// Builds the release binary and assembles the signed application bundle.
///
/// # Returns
/// The path of `dist/Rustle.app`.
///
/// # Errors
/// Returns an error when building, copying, writing or signing fails.
pub fn bundle() -> XResult<PathBuf> {
    let root = workspace_root();
    let version = version()?;
    run(cargo()
        .current_dir(&root)
        .args(["build", "--release", "--locked", "-p", "rustle"]))?;
    let app = root.join("dist").join(APP_NAME);
    if app.exists() {
        fs::remove_dir_all(&app).map_err(io_context("remove previous bundle"))?;
    }
    let contents = app.join("Contents");
    fs::create_dir_all(contents.join("MacOS")).map_err(io_context("create MacOS dir"))?;
    fs::create_dir_all(contents.join("Resources")).map_err(io_context("create Resources dir"))?;
    fs::copy(root.join(APP_ICON), app.join(BUNDLE_ICON))
        .map_err(io_context("copy the app icon"))?;
    fs::copy(
        target_dir().join("release/rustle"),
        contents.join("MacOS/rustle"),
    )
    .map_err(io_context("copy binary"))?;
    ship(System::MacOs, &app.join(LICENSES))?;
    let (questions, spanish) = SPANISH;
    fs::create_dir_all(app.join(spanish)).map_err(io_context("create the Spanish folder"))?;
    fs::copy(
        root.join(questions),
        app.join(spanish).join("InfoPlist.strings"),
    )
    .map_err(io_context("copy the Spanish questions"))?;
    let plist = fs::read_to_string(root.join("packaging/Info.plist"))
        .map_err(io_context("read Info.plist"))?
        .replace("__VERSION__", &version)
        .replace("__BUILD__", build_number(&version));
    fs::write(contents.join("Info.plist"), plist).map_err(io_context("write Info.plist"))?;
    fs::write(contents.join("PkgInfo"), "APPL????").map_err(io_context("write PkgInfo"))?;
    sign(&app, &root.join(ENTITLEMENTS))?;
    println!("bundle: {}", app.display());
    Ok(app)
}

/// Signs the bundle a previous step left in `dist`, without building it again.
///
/// # Arguments
/// * `root` - The workspace root.
///
/// # Returns
/// The path of `dist/Rustle.app`.
///
/// # Errors
/// Returns an error when the bundle is missing or signing fails.
fn prebuilt(root: &Path) -> XResult<PathBuf> {
    let app = root.join("dist").join(APP_NAME);
    if !app.join(BINARY).is_file() {
        return Err(format!(
            "{} is missing, run `cargo xtask bundle` first",
            app.display()
        ));
    }
    sign(&app, &root.join(ENTITLEMENTS))?;
    println!("bundle: {}", app.display());
    Ok(app)
}

/// Returns the numeric part of a version, as `CFBundleVersion` requires.
///
/// # Arguments
/// * `version` - A SemVer version such as `0.1.0-rc.1`.
///
/// # Returns
/// The version without its pre-release suffix, such as `0.1.0`.
fn build_number(version: &str) -> &str {
    version.split(['-', '+']).next().unwrap_or(version)
}

/// Packs the bundle into a signed, compressed disk image and writes the checksum of the signed file.
///
/// # Arguments
/// * `reuse` - Whether to sign the bundle already in `dist` instead of building one.
///
/// # Returns
/// The path of the created disk image.
///
/// # Errors
/// Returns an error when bundling, staging, `hdiutil`, `xattr`, signing or `shasum` fails.
pub fn dmg(reuse: bool) -> XResult<PathBuf> {
    let root = workspace_root();
    let app = if reuse { prebuilt(&root)? } else { bundle()? };
    let dist = root.join("dist");
    let staging = dist.join("dmg-staging");
    if staging.exists() {
        fs::remove_dir_all(&staging).map_err(io_context("remove staging"))?;
    }
    fs::create_dir_all(&staging).map_err(io_context("create staging"))?;
    run(Command::new("ditto").arg(&app).arg(staging.join(APP_NAME)))?;
    std::os::unix::fs::symlink("/Applications", staging.join("Applications"))
        .map_err(io_context("link Applications"))?;
    add_volume_icon(&staging, &root)?;
    let name = dmg_name()?;
    let dmg = dist.join(&name);
    pack_image(&staging, &dmg)?;
    fs::remove_dir_all(&staging).map_err(io_context("remove staging"))?;
    sign_image(&dmg)?;
    let checksum = output(
        Command::new("shasum")
            .args(["-a", "256"])
            .arg(&name)
            .current_dir(&dist),
    )?;
    fs::write(dist.join(format!("{name}.sha256")), checksum)
        .map_err(io_context("write checksum"))?;
    println!("dmg: {}", dmg.display());
    Ok(dmg)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    fn questions(file: &str) -> BTreeMap<String, String> {
        let json = output(
            Command::new("plutil")
                .args(["-convert", "json", "-o", "-"])
                .arg(workspace_root().join(file)),
        )
        .unwrap();
        let all: BTreeMap<String, serde_json::Value> = serde_json::from_str(&json).unwrap();
        all.into_iter()
            .filter(|(key, _)| key.ends_with("UsageDescription"))
            .map(|(key, text)| (key, text.as_str().unwrap().to_string()))
            .collect()
    }

    #[test]
    fn every_permission_question_is_also_in_spanish() {
        let english = questions("packaging/Info.plist");
        let spanish = questions(SPANISH.0);
        assert!(!english.is_empty());
        assert!(english.keys().eq(spanish.keys()));
        for (key, text) in &spanish {
            assert!(text.starts_with("Un programa ") && text != &english[key]);
        }
    }

    #[test]
    fn bundle_version_drops_the_pre_release_suffix() {
        assert_eq!(build_number("0.1.0-rc.1"), "0.1.0");
        assert_eq!(build_number("0.1.0+abc"), "0.1.0");
        assert_eq!(build_number("1.2.3"), "1.2.3");
    }
}
