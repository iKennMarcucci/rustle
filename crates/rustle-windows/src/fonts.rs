#![allow(unsafe_code)]

use std::collections::BTreeSet;

use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_NORMAL, DWriteCreateFactory, IDWriteFactory, IDWriteFont1,
    IDWriteFontCollection, IDWriteFontFamily,
};
use windows::core::{BOOL, HSTRING, Interface, Result, w};

/// Lists the installed font families that have fixed-pitch faces, by name.
///
/// # Returns
/// The families sorted by name.
pub fn monospaced_families() -> Vec<String> {
    let Ok(fonts) = installed_fonts() else {
        return Vec::new();
    };
    let families: BTreeSet<String> = (0..unsafe { fonts.GetFontFamilyCount() })
        .filter_map(|index| unsafe { fonts.GetFontFamily(index) }.ok())
        .filter(|family| is_monospaced(family).unwrap_or(false))
        .filter_map(|family| family_name(&family).ok())
        .collect();
    families.into_iter().collect()
}

/// Tells whether a font family is installed on this PC.
///
/// # Arguments
/// * `family` - The family name, as the font picker shows it.
///
/// # Returns
/// True when the family has at least one face.
pub fn family_installed(family: &str) -> bool {
    let (mut index, mut exists) = (0, BOOL(0));
    installed_fonts()
        .and_then(|fonts| unsafe {
            fonts.FindFamilyName(&HSTRING::from(family), &mut index, &mut exists)
        })
        .is_ok_and(|()| exists.as_bool())
}

/// Opens the collection of fonts installed for this user and for everyone.
///
/// # Returns
/// The collection, read again when a font was added since.
///
/// # Errors
/// Returns DirectWrite's error.
fn installed_fonts() -> Result<IDWriteFontCollection> {
    let mut fonts = None;
    unsafe {
        let factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        factory.GetSystemFontCollection(&mut fonts, true)?;
    }
    fonts.ok_or_else(|| windows::Win32::Foundation::E_POINTER.into())
}

/// Tells whether a family's regular face has the same width for every character.
///
/// # Arguments
/// * `family` - The family.
///
/// # Returns
/// True for a fixed-pitch face.
///
/// # Errors
/// Returns DirectWrite's error.
fn is_monospaced(family: &IDWriteFontFamily) -> Result<bool> {
    unsafe {
        let font: IDWriteFont1 = family
            .GetFirstMatchingFont(
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
            )?
            .cast()?;
        Ok(font.IsMonospacedFont().as_bool())
    }
}

/// Reads a family's name, in English when it has one.
///
/// # Arguments
/// * `family` - The family.
///
/// # Returns
/// The name.
///
/// # Errors
/// Returns DirectWrite's error.
fn family_name(family: &IDWriteFontFamily) -> Result<String> {
    unsafe {
        let names = family.GetFamilyNames()?;
        let (mut index, mut exists) = (0, BOOL(0));
        names.FindLocaleName(w!("en-us"), &mut index, &mut exists)?;
        if !exists.as_bool() {
            index = 0;
        }
        let length = usize::try_from(names.GetStringLength(index)?).unwrap_or(0);
        let mut text = vec![0u16; length + 1];
        names.GetString(index, &mut text)?;
        text.truncate(length);
        Ok(String::from_utf16_lossy(&text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fixed_pitch_fonts_of_windows_are_listed() {
        let families = monospaced_families();
        assert!(families.contains(&"Consolas".to_string()), "{families:?}");
        assert!(families.contains(&"Courier New".to_string()));
        assert!(!families.contains(&"Arial".to_string()));
        assert!(families.is_sorted());
        assert!(families.iter().all(|family| family_installed(family)));
    }

    #[test]
    fn installed_families_are_found_whatever_their_case() {
        assert!(family_installed("Segoe UI"));
        assert!(family_installed("consolas"));
        assert!(!family_installed("No Such Family 42"));
        assert!(!family_installed(""));
    }
}
