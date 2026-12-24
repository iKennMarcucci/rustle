use std::os::unix::fs::PermissionsExt;

use super::super::*;

fn sorted(mut names: Vec<String>) -> Vec<String> {
    names.sort();
    names
}

#[test]
fn listings_are_cached_until_the_folder_changes() {
    let folder = std::env::temp_dir().join(format!("rustle-listings-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let tool = folder.join("tool");
    fs::write(&tool, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(folder.join("notes.txt"), "x").unwrap();
    fs::create_dir_all(folder.join("sub")).unwrap();
    std::os::unix::fs::symlink(&tool, folder.join("link")).unwrap();
    let cache = PathCache::default();
    assert_eq!(sorted(cache.executables(&folder)), vec!["link", "tool"]);
    fs::write(folder.join("readme"), "x").unwrap();
    let other = folder.join("other");
    fs::write(&other, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&other, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(
        sorted(cache.executables(&folder)),
        vec!["link", "other", "tool"]
    );
    assert!(cache.is_directory(&folder.join("sub")));
    assert!(!cache.is_directory(&tool));
    assert!(cache.executables(&folder.join("missing")).is_empty());
    fs::remove_dir_all(&folder).unwrap();
}
