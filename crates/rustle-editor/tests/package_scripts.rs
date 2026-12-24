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

#[cfg(unix)]
#[test]
fn the_file_found_is_the_one_bash_prints() {
    let root = std::env::temp_dir().join(format!("rustle-package-{}", std::process::id()));
    let inner = root.join("app/node_modules/dep");
    std::fs::create_dir_all(root.join("app/src/deep folder")).unwrap();
    std::fs::create_dir_all(inner.join("package.json")).unwrap();
    std::fs::write(
        root.join("package.json"),
        "{\"scripts\":{\"outer\":\"1\"}}\n",
    )
    .unwrap();
    std::fs::write(
        root.join("app/package.json"),
        "{\"scripts\":{\"dev\":\"vite\",\"build\":\"vite build\"}}\n",
    )
    .unwrap();
    let root = root.canonicalize().unwrap();
    for folder in [
        "",
        "app",
        "app/src",
        "app/src/deep folder",
        "app/node_modules/dep",
    ] {
        let cwd = root.join(folder);
        let printed = std::process::Command::new(READER[0])
            .args(&READER[1..])
            .current_dir(&cwd)
            .output()
            .unwrap();
        assert!(printed.status.success());
        let read = package_files(&script(&READER), &cwd)
            .unwrap()
            .find(|file| file.is_file())
            .map(std::fs::read)
            .unwrap()
            .unwrap();
        assert_eq!(read, printed.stdout, "{folder}");
    }
    std::fs::remove_dir_all(&root).unwrap();
}
