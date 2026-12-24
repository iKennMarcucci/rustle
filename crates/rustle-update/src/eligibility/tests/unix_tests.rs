use super::*;

#[test]
fn the_bundle_is_found_only_from_a_binary_inside_one() {
    assert_eq!(
        bundle_of(Path::new("/Applications/Rustle.app/Contents/MacOS/rustle")),
        Some(PathBuf::from("/Applications/Rustle.app"))
    );
    for loose in [
        "/Users/me/code/target/release/rustle",
        "/Applications/Rustle.app/Contents/Resources/rustle",
        "/Applications/Rustle.app/MacOS/rustle",
        "/Applications/Rustle/Contents/MacOS/rustle",
        "Rustle.app/Contents/MacOS/rustle",
        "/rustle",
        "",
    ] {
        assert_eq!(bundle_of(Path::new(loose)), None, "{loose}");
    }
}
