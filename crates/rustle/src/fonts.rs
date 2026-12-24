use std::borrow::Cow;

use gpui::App;
use miniz_oxide::inflate::decompress_to_vec;

const JETBRAINS_MONO: [&[u8]; 4] = [
    include_bytes!(concat!(env!("OUT_DIR"), "/Regular.deflate")),
    include_bytes!(concat!(env!("OUT_DIR"), "/Bold.deflate")),
    include_bytes!(concat!(env!("OUT_DIR"), "/Italic.deflate")),
    include_bytes!(concat!(env!("OUT_DIR"), "/BoldItalic.deflate")),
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

/// Unpacks the bundled faces.
///
/// # Returns
/// The font files.
fn faces() -> Vec<Cow<'static, [u8]>> {
    JETBRAINS_MONO
        .iter()
        .filter_map(|packed| decompress_to_vec(packed).ok())
        .map(Cow::Owned)
        .collect()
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
        assert!(packed < 560_000, "{packed} bytes");
    }
}
