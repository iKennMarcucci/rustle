use std::collections::BTreeSet;

use objc2::MainThreadMarker;
use objc2_app_kit::{NSFont, NSFontManager, NSFontTraitMask};
use objc2_foundation::NSString;

const PROBE_SIZE: f64 = 12.0;

/// Lists the installed font families that have fixed-pitch faces, by name.
///
/// # Returns
/// The families sorted by name, or none when called off the main thread.
pub fn monospaced_families() -> Vec<String> {
    let Some(mtm) = MainThreadMarker::new() else {
        return Vec::new();
    };
    let manager = NSFontManager::sharedFontManager(mtm);
    let Some(names) = manager.availableFontNamesWithTraits(NSFontTraitMask::FixedPitchFontMask)
    else {
        return Vec::new();
    };
    let families: BTreeSet<String> = names
        .iter()
        .filter_map(|name| NSFont::fontWithName_size(&name, PROBE_SIZE)?.familyName())
        .map(|family| family.to_string())
        .filter(|family| !family.starts_with('.'))
        .collect();
    families.into_iter().collect()
}

/// Tells whether a font family is installed on this Mac.
///
/// # Arguments
/// * `family` - The family name, as the font picker shows it.
///
/// # Returns
/// True when the family has at least one face; false off the main thread.
pub fn family_installed(family: &str) -> bool {
    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    NSFontManager::sharedFontManager(mtm)
        .availableMembersOfFontFamily(&NSString::from_str(family))
        .is_some_and(|members| !members.is_empty())
}
