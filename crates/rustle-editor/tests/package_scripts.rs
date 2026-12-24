#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};

use rustle_editor::complete::package_files;

const READER: [&str; 3] = [
    "bash",
    "-c",
    "until [[ -f package.json ]] || [[ $PWD = '/' ]]; do cd ..; done; cat package.json",
];

fn script(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| word.to_string()).collect()
}

#[test]
fn the_search_goes_from_the_folder_to_the_root() {
    let files: Vec<PathBuf> = package_files(&script(&READER), Path::new("/a/b c"))
        .unwrap()
        .collect();
    assert_eq!(
        files,
        ["/a/b c/package.json", "/a/package.json", "/package.json"].map(PathBuf::from)
    );
}

#[test]
fn other_generators_are_left_alone() {
    for words in [
        &["git", "branch"][..],
        &["bash", "-c", "ls ~/.ssh"],
        &["sh", "-c", "cat package.json"],
        &[],
    ] {
        assert!(package_files(&script(words), Path::new("/a")).is_none());
    }
}
