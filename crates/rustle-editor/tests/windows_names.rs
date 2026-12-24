#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use rustle_editor::complete::means_something_else;
use rustle_editor::specs::{SpecPack, inflate};

const PACK: &[u8] = include_bytes!("../../../assets/specs/specs.bin");
const SAME_AS_ON_UNIX: [&str; 7] = ["curl", "docker", "scp", "sftp", "ssh", "ssh-keygen", "tar"];

#[test]
fn programs_of_windows_do_not_get_the_help_of_other_programs() {
    let pack = SpecPack::open(PACK, inflate).unwrap();
    let known: BTreeSet<&str> = pack.names().collect();
    let system = Path::new(&std::env::var("SystemRoot").unwrap()).join("System32");
    let folders = [system.clone(), system.join("OpenSSH"), system.join("wbem")];
    let helped: BTreeSet<String> = folders
        .iter()
        .flat_map(|folder| fs::read_dir(folder).into_iter().flatten())
        .map(|entry| entry.unwrap().path())
        .filter(|file| {
            let ending = file.extension().unwrap_or_default().to_ascii_lowercase();
            ["exe", "com", "cmd", "bat"]
                .iter()
                .any(|known| ending == *known)
        })
        .map(|file| {
            file.file_stem()
                .unwrap()
                .to_string_lossy()
                .to_ascii_lowercase()
        })
        .filter(|name| known.contains(name.as_str()) && !means_something_else(name))
        .collect();
    let other: Vec<&String> = helped
        .iter()
        .filter(|name| !SAME_AS_ON_UNIX.contains(&name.as_str()))
        .collect();
    assert!(other.is_empty(), "{other:?}");
    assert!(helped.contains("curl"), "{helped:?}");
}
