use std::fs;

use crate::bundle::{APP_NAME, dmg_name};
use crate::fig::SPECS_PATH;
use crate::measure::{folder_bytes, show};
use crate::util::{XResult, io_context, workspace_root};

const MAX_APP_BYTES: u64 = 14_000_000;
const MAX_DMG_BYTES: u64 = 10_000_000;
const MAX_SPECS_BYTES: u64 = 3_000_000;

/// Prints the size of the binary, bundle and disk image, optionally enforcing the limits.
///
/// # Arguments
/// * `gate` - When true, fails if a limit is exceeded or the disk image is missing.
///
/// # Errors
/// Returns an error when the bundle is missing or a gated limit is exceeded.
pub fn report(gate: bool) -> XResult<()> {
    let root = workspace_root();
    let dist = root.join("dist");
    let app = dist.join(APP_NAME);
    let binary_bytes = fs::metadata(app.join("Contents/MacOS/rustle"))
        .map_err(io_context(
            "bundle not found, run `cargo xtask bundle` first",
        ))?
        .len();
    let app_bytes = folder_bytes(&app)?;
    let dmg_bytes = fs::metadata(dist.join(dmg_name()?))
        .ok()
        .map(|meta| meta.len());
    let specs_bytes = fs::metadata(root.join(SPECS_PATH))
        .ok()
        .map(|meta| meta.len());
    let rows = [
        ("binary", Some(binary_bytes), None),
        ("Rustle.app", Some(app_bytes), Some(MAX_APP_BYTES)),
        ("dmg", dmg_bytes, Some(MAX_DMG_BYTES)),
        ("spec pack", specs_bytes, Some(MAX_SPECS_BYTES)),
    ];
    show("Rustle size report", &rows)?;
    if !gate {
        return Ok(());
    }
    let dmg_bytes = dmg_bytes.ok_or("disk image missing, run `cargo xtask dmg` first")?;
    let specs_bytes = specs_bytes.ok_or("spec pack missing, run `cargo xtask fig-import` first")?;
    if app_bytes > MAX_APP_BYTES || dmg_bytes > MAX_DMG_BYTES || specs_bytes > MAX_SPECS_BYTES {
        return Err("size gate exceeded".to_string());
    }
    println!("size gate: ok");
    Ok(())
}
