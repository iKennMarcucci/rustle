use std::fmt::Write;
use std::fs;
use std::process::Command;

use super::snapshot::registry;
use crate::conpty::system_tool;
use crate::util::{XResult, io_context, output};

const KEY: &str = r"HKCU\Environment";
const FULL_KEY: &str = r"HKEY_CURRENT_USER\Environment";
const PLAIN: u32 = 1;
const EXPANDED: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Plain,
    Expanded,
}

pub type UserPath = Option<(Kind, String)>;

/// Reads the user's PATH as it is stored, with its variables unexpanded.
///
/// # Returns
/// Its type and text, or `None` when the user has none.
///
/// # Errors
/// Returns an error when the registry cannot be read or the value is of another type.
pub fn read() -> XResult<UserPath> {
    let values = registry(KEY)?;
    let stored = values
        .iter()
        .find(|(place, _)| place.eq_ignore_ascii_case(&format!(r"{FULL_KEY}\Path")));
    let Some((_, data)) = stored else {
        return Ok(None);
    };
    if let Some(bytes) = data.strip_prefix("hex(2):") {
        return Ok(Some((Kind::Expanded, text_of(bytes)?)));
    }
    data.strip_prefix('"')
        .and_then(|data| data.strip_suffix('"'))
        .map(|text| Some((Kind::Plain, text.replace(r"\\", r"\").replace("\\\"", "\""))))
        .ok_or_else(|| format!("the user's PATH is of another type: {data}"))
}

/// Stores the user's PATH.
///
/// # Arguments
/// * `path` - Its type and text, or `None` to have none.
///
/// # Errors
/// Returns an error when the registry refuses.
pub fn write(path: &UserPath) -> XResult<()> {
    let value = match path {
        Some((kind, text)) => {
            let kind = match kind {
                Kind::Plain => PLAIN,
                Kind::Expanded => EXPANDED,
            };
            format!("hex({kind}):{}", bytes_of(text))
        }
        None => "-".to_string(),
    };
    let file = std::env::temp_dir().join(format!("rustle-path-{}.reg", std::process::id()));
    fs::write(
        &file,
        format!("Windows Registry Editor Version 5.00\r\n\r\n[{FULL_KEY}]\r\n\"Path\"={value}\r\n"),
    )
    .map_err(io_context("write the registry file"))?;
    let imported = output(
        Command::new(system_tool("reg.exe"))
            .arg("import")
            .arg(&file),
    );
    let _ = fs::remove_file(&file);
    imported.map(|_| ())
}

/// Writes a text as the bytes of a registry file.
///
/// # Arguments
/// * `text` - The text.
///
/// # Returns
/// Its UTF-16 with a final zero, in hexadecimal.
fn bytes_of(text: &str) -> String {
    text.encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .enumerate()
        .fold(String::new(), |mut hex, (at, byte)| {
            let comma = if at == 0 { "" } else { "," };
            let _ = write!(hex, "{comma}{byte:02x}");
            hex
        })
}

/// Reads a text from the bytes of a registry file.
///
/// # Arguments
/// * `hex` - The bytes in hexadecimal.
///
/// # Returns
/// The text without its final zero.
///
/// # Errors
/// Returns an error for anything that is not UTF-16 in hexadecimal.
fn text_of(hex: &str) -> XResult<String> {
    let bytes: Vec<u8> = hex
        .split(',')
        .filter(|byte| !byte.is_empty())
        .map(|byte| u8::from_str_radix(byte.trim(), 16))
        .collect::<Result<_, _>>()
        .map_err(|error| format!("the user's PATH has no readable bytes: {error}"))?;
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    String::from_utf16(units.strip_suffix(&[0]).unwrap_or(&units))
        .map_err(|error| format!("the user's PATH is not text: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_survives_the_registry_format() {
        for text in ["", ";", r"C:\ñ;%USERPROFILE%\bin;", "C:\\a b\\"] {
            assert_eq!(text_of(&bytes_of(text)).unwrap(), text);
        }
        assert_eq!(bytes_of("A;"), "41,00,3b,00,00,00");
        assert!(text_of("zz").is_err());
    }
}
