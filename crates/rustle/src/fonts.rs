use std::borrow::Cow;

use gpui::App;
use miniz_oxide::inflate::decompress_to_vec;
use rustle_core::repeats::unfold;

const JETBRAINS_MONO: [&[u8]; 4] = [
    include_bytes!(concat!(env!("OUT_DIR"), "/Regular.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/Bold.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/Italic.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/BoldItalic.packed")),
];

/// Registers the bundled terminal font faces with the text system.
///
/// # Arguments
/// * `cx` - Application context.
///
/// # Errors
/// Returns the text system error when a face cannot be loaded.
pub fn register(cx: &App) -> gpui::Result<()> {
    cx.text_system().add_fonts(faces())
}

/// Unpacks the bundled faces; each one was packed without what the faces before it hold.
///
/// # Returns
/// The font files.
fn faces() -> Vec<Cow<'static, [u8]>> {
    let mut known = Vec::new();
    let unpack = |packed: &&[u8]| {
        let face = unfold(&known, &decompress_to_vec(packed).ok()?)?;
        known.extend_from_slice(&face);
        Some(Cow::Owned(face))
    };
    JETBRAINS_MONO.iter().map_while(unpack).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bundled_faces_are_the_original_files() {
        let originals: [&[u8]; 4] = [
            include_bytes!("../../../assets/fonts/JetBrainsMono-Regular.ttf"),
            include_bytes!("../../../assets/fonts/JetBrainsMono-Bold.ttf"),
            include_bytes!("../../../assets/fonts/JetBrainsMono-Italic.ttf"),
            include_bytes!("../../../assets/fonts/JetBrainsMono-BoldItalic.ttf"),
        ];
        let packed: usize = JETBRAINS_MONO.iter().map(|face| face.len()).sum();
        assert_eq!(faces(), originals);
        assert!(packed < 330_000, "{packed} bytes");
    }
}
