use std::error::Error;
use std::path::Path;
use std::{env, fs};

use miniz_oxide::deflate::compress_to_vec;
use rustle_core::repeats::fold;

const FONTS: &str = "../../assets/fonts";
const DEFLATE_LEVEL: u8 = 10;
const FACES: [&str; 4] = ["Regular", "Bold", "Italic", "BoldItalic"];

/// Compresses the fonts and embeds the Windows resources; other systems keep the icon and the version in their bundle.
///
/// # Errors
/// Returns an error when a font cannot be compressed or the resources cannot be embedded.
fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo::rerun-if-changed=build.rs");
    compress_fonts()?;
    #[cfg(windows)]
    resources::embed()?;
    Ok(())
}

/// Writes a small copy of each font face, without what the faces before it already hold.
///
/// # Errors
/// Returns an error when a face cannot be read or its copy cannot be written.
fn compress_fonts() -> Result<(), Box<dyn Error>> {
    let folder = env::var("OUT_DIR")?;
    let mut known = Vec::new();
    for face in FACES {
        let source = format!("{FONTS}/JetBrainsMono-{face}.ttf");
        println!("cargo::rerun-if-changed={source}");
        let face_bytes = fs::read(source)?;
        let packed = compress_to_vec(&fold(&known, &face_bytes), DEFLATE_LEVEL);
        fs::write(Path::new(&folder).join(format!("{face}.packed")), packed)?;
        known.extend_from_slice(&face_bytes);
    }
    Ok(())
}

#[cfg(windows)]
mod resources {
    use std::error::Error;
    use std::path::PathBuf;
    use std::{env, fs};

    const ICON: &str = "../../packaging/windows/rustle.ico";
    const VERSION_VARIABLE: &str = "RUSTLE_BUILD_VERSION";

    /// Gives the program its icon and its version details.
    ///
    /// # Errors
    /// Returns an error when the resources cannot be written or compiled.
    pub fn embed() -> Result<(), Box<dyn Error>> {
        println!("cargo::rerun-if-changed={ICON}");
        println!("cargo::rerun-if-env-changed={VERSION_VARIABLE}");
        let version = match env::var(VERSION_VARIABLE) {
            Ok(version) if !version.is_empty() => version,
            _ => env::var("CARGO_PKG_VERSION")?,
        };
        let icon = format!("{}/{ICON}", env::var("CARGO_MANIFEST_DIR")?).replace('\\', "/");
        let script = PathBuf::from(env::var("OUT_DIR")?).join("rustle.rc");
        fs::write(&script, resources(&icon, &version))?;
        embed_resource::compile(&script, embed_resource::NONE).manifest_required()?;
        Ok(())
    }

    /// Writes the resource script.
    ///
    /// # Arguments
    /// * `icon` - The icon's path; GPUI takes the window icon from resource 1.
    /// * `version` - The version being built.
    ///
    /// # Returns
    /// The script's text.
    fn resources(icon: &str, version: &str) -> String {
        let numbers = numbers(version).map(|part| part.to_string()).join(",");
        format!(
            r#"1 ICON "{icon}"
1 VERSIONINFO
FILEVERSION {numbers}
PRODUCTVERSION {numbers}
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "Kenn Marcucci"
      VALUE "FileDescription", "Rustle"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "rustle"
      VALUE "LegalCopyright", "Copyright (c) 2026 Kenn Marcucci"
      VALUE "OriginalFilename", "rustle.exe"
      VALUE "ProductName", "Rustle"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#
        )
    }

    /// Reads the four numbers Windows compares from a version.
    ///
    /// # Arguments
    /// * `version` - A version such as `0.6.0-alpha.2`.
    ///
    /// # Returns
    /// Its three numbers and the one of its pre-release, 0 for those missing or too large.
    fn numbers(version: &str) -> [u16; 4] {
        let mut found = version
            .split(|letter: char| !letter.is_ascii_digit())
            .filter(|part| !part.is_empty())
            .map(|part| part.parse().unwrap_or(0));
        [(); 4].map(|()| found.next().unwrap_or(0))
    }
}
