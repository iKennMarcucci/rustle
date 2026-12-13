use std::fs;
use std::path::Path;
use std::process::Command;

use crate::util::{XResult, io_context, run};

pub const APP_ICON: &str = "packaging/AppIcon.icns";
pub const BUNDLE_ICON: &str = "Contents/Resources/AppIcon.icns";
const VOLUME_NAME: &str = "Rustle";
const VOLUME_ICON: &str = ".VolumeIcon.icns";
const FINDER_INFO: &str = "com.apple.FinderInfo";
const CUSTOM_ICON_INFO: &str = "0000000000000000040000000000000000000000000000000000000000000000";

/// Puts the app icon at the root of a disk image folder, where the volume looks for its icon.
///
/// # Arguments
/// * `staging` - The folder the image is made from.
/// * `root` - The workspace root.
///
/// # Errors
/// Returns an error when the icon cannot be copied.
pub fn add_volume_icon(staging: &Path, root: &Path) -> XResult<()> {
    fs::copy(root.join(APP_ICON), staging.join(VOLUME_ICON))
        .map(|_| ())
        .map_err(io_context("copy the volume icon"))
}

/// Builds a compressed disk image from a folder, with the volume's custom icon turned on.
///
/// # Arguments
/// * `staging` - The folder the image is made from.
/// * `dmg` - Where the compressed image goes.
///
/// # Errors
/// Returns an error when `hdiutil` or `xattr` fails; the writable copy and its mount point are removed either way.
pub fn pack_image(staging: &Path, dmg: &Path) -> XResult<()> {
    let writable = dmg.with_extension("rw.dmg");
    let mount = dmg.with_extension("mount");
    let _ = fs::remove_file(&writable);
    let _ = fs::remove_dir(&mount);
    run(Command::new("hdiutil")
        .args(["create", "-quiet", "-volname", VOLUME_NAME])
        .args(["-fs", "HFS+", "-format", "UDRW", "-ov", "-srcfolder"])
        .arg(staging)
        .arg(&writable))?;
    let packed = mark_and_convert(&writable, &mount, dmg);
    let _ = fs::remove_file(&writable);
    let _ = fs::remove_dir(&mount);
    packed
}

/// Turns the custom icon on in a writable image, then compresses it.
///
/// # Arguments
/// * `writable` - The writable image.
/// * `mount` - A free folder to open it at.
/// * `dmg` - Where the compressed image goes.
///
/// # Errors
/// Returns an error when opening, marking, closing or converting fails.
fn mark_and_convert(writable: &Path, mount: &Path, dmg: &Path) -> XResult<()> {
    fs::create_dir(mount).map_err(io_context("create the mount point"))?;
    run(Command::new("hdiutil")
        .args([
            "attach",
            "-quiet",
            "-readwrite",
            "-nobrowse",
            "-noautoopen",
            "-mountpoint",
        ])
        .arg(mount)
        .arg(writable))?;
    let marked = run(Command::new("xattr")
        .args(["-wx", FINDER_INFO, CUSTOM_ICON_INFO])
        .arg(mount));
    let detached = run(Command::new("hdiutil")
        .args(["detach", "-quiet"])
        .arg(mount));
    marked?;
    detached?;
    run(Command::new("hdiutil")
        .args(["convert", "-quiet"])
        .arg(writable)
        .args(["-format", "ULMO", "-ov", "-o"])
        .arg(dmg))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::workspace_root;

    #[test]
    fn the_app_icon_is_an_icns_file_the_plist_names() {
        let root = workspace_root();
        let icon = fs::read(root.join(APP_ICON)).unwrap_or_default();
        assert_eq!(icon.get(..4), Some(&b"icns"[..]));
        let plist = fs::read_to_string(root.join("packaging/Info.plist")).unwrap_or_default();
        assert!(plist.contains("<key>CFBundleIconFile</key>\n\t<string>AppIcon</string>"));
        assert!(BUNDLE_ICON.ends_with("AppIcon.icns"));
    }

    #[test]
    fn the_finder_flag_turns_on_only_the_custom_icon_bit() {
        assert_eq!(CUSTOM_ICON_INFO.len(), 64);
        assert_eq!(&CUSTOM_ICON_INFO[16..18], "04");
        assert!(CUSTOM_ICON_INFO[..16].chars().all(|digit| digit == '0'));
        assert!(CUSTOM_ICON_INFO[18..].chars().all(|digit| digit == '0'));
    }
}
