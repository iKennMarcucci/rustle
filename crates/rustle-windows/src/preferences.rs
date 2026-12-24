#![allow(unsafe_code)]

use std::ptr;

use rustle_core::ports::SystemPreferences;
use windows_sys::Win32::Globalization::{
    GetUserDefaultLocaleName, GetUserPreferredUILanguages, MUI_LANGUAGE_NAME,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW,
};

const MAX_LOCALE: usize = 85;
const COUNTRY_LETTERS: usize = 2;
const REGION_DIGITS: usize = 3;

#[derive(Debug, Default, Clone, Copy)]
pub struct Preferences;

impl SystemPreferences for Preferences {
    fn preferred_languages(&self) -> Vec<String> {
        let mut count = 0;
        let mut length = 0;
        let asked = unsafe {
            GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, ptr::null_mut(), &mut length)
        };
        let mut names = vec![0u16; usize::try_from(length).unwrap_or(0)];
        if asked == 0 || names.is_empty() {
            return Vec::new();
        }
        let read = unsafe {
            GetUserPreferredUILanguages(
                MUI_LANGUAGE_NAME,
                &mut count,
                names.as_mut_ptr(),
                &mut length,
            )
        };
        if read == 0 {
            return Vec::new();
        }
        names
            .split(|unit| *unit == 0)
            .filter(|name| !name.is_empty())
            .map(String::from_utf16_lossy)
            .collect()
    }

    fn ui_sounds_enabled(&self) -> bool {
        true
    }

    fn reduce_motion(&self) -> bool {
        let mut animated: i32 = 1;
        let read = unsafe {
            SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                ptr::from_mut(&mut animated).cast(),
                0,
            )
        };
        read != 0 && animated == 0
    }

    fn locale_identifier(&self) -> Option<String> {
        let mut name = [0u16; MAX_LOCALE];
        let length = unsafe { GetUserDefaultLocaleName(name.as_mut_ptr(), MAX_LOCALE as i32) };
        let length = usize::try_from(length).ok()?.checked_sub(1)?;
        posix_locale(&String::from_utf16_lossy(name.get(..length)?))
    }
}

/// Converts a Windows locale name to the form programs from Unix read.
///
/// # Arguments
/// * `name` - A name such as `es-CO` or `sr-Latn-RS`.
///
/// # Returns
/// A name such as `es_CO`, only the language without a region, or `None` for an empty name.
fn posix_locale(name: &str) -> Option<String> {
    let mut parts = name.split('-');
    let language = parts.next().filter(|language| !language.is_empty())?;
    let region = parts.find(|part| {
        (part.len() == COUNTRY_LETTERS && part.chars().all(|letter| letter.is_ascii_alphabetic()))
            || (part.len() == REGION_DIGITS && part.chars().all(|digit| digit.is_ascii_digit()))
    });
    Some(region.map_or_else(
        || language.to_string(),
        |region| format!("{language}_{region}"),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_system_preferences() {
        let preferences = Preferences;
        let languages = preferences.preferred_languages();
        assert!(!languages.is_empty());
        assert!(
            languages.iter().all(|tag| tag.len() >= 2 && tag.is_ascii()),
            "{languages:?}"
        );
        assert!(preferences.ui_sounds_enabled());
        let _ = preferences.reduce_motion();
        let locale = preferences.locale_identifier().unwrap();
        assert!(!locale.contains('-'), "{locale}");
    }

    #[test]
    fn locale_names_keep_language_and_region() {
        for (name, expected) in [
            ("es-CO", Some("es_CO")),
            ("sr-Latn-RS", Some("sr_RS")),
            ("ca-ES-valencia", Some("ca_ES")),
            ("es-419", Some("es_419")),
            ("en", Some("en")),
            ("", None),
        ] {
            assert_eq!(posix_locale(name).as_deref(), expected, "{name}");
        }
    }
}
