use std::collections::BTreeMap;

use rustle_update::{Install as Decision, Reason, Version, decide};

use super::release::{Release, new_folder};
use super::*;
use crate::signature::sha256;

pub const FILES: [&str; 9] = [
    "licenses/ConPTY-MIT.txt",
    "licenses/JetBrainsMono-OFL.txt",
    "licenses/LICENSE-APACHE.txt",
    "licenses/LICENSE-MIT.txt",
    "licenses/NOTICE.txt",
    "conpty/1.26.1/conpty.dll",
    "conpty/1.26.1/OpenConsole.exe",
    "rustle-helper.exe",
    "rustle.exe",
];

const EVERYONE: &str = "*S-1-1-0";

pub struct Scratch(pub PathBuf);

impl Scratch {
    pub fn new(name: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("rustle-update ñ {name} {}", std::process::id()));
        clear(&root);
        fs::create_dir_all(&root).unwrap();
        Self(root)
    }

    pub fn write(&self, name: &str, content: impl AsRef<[u8]>) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, content).unwrap();
        path
    }

    pub fn release(&self, staging: &Path, version: &str) {
        for name in FILES {
            let path = new_folder(staging).join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, format!("{version} {name}")).unwrap();
        }
        let names = FILES.map(str::to_string);
        Release::record(staging, Version::parse(version).unwrap(), &names).unwrap();
    }

    pub fn list(&self, folder: &str) -> Vec<String> {
        self.digests(folder).into_keys().collect()
    }

    pub fn digests(&self, folder: &str) -> BTreeMap<String, String> {
        let mut found = BTreeMap::new();
        let mut folders = vec![(self.0.join(folder), String::new())];
        while let Some((folder, prefix)) = folders.pop() {
            for entry in fs::read_dir(folder).into_iter().flatten() {
                let entry = entry.unwrap();
                let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
                if entry.file_type().unwrap().is_dir() {
                    folders.push((entry.path(), format!("{name}/")));
                } else {
                    let digest = sha256(&fs::read(entry.path()).unwrap()).unwrap();
                    found.insert(name, digest);
                }
            }
        }
        found
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        clear(&self.0);
    }
}

fn crc32(content: &[u8]) -> u32 {
    !content.iter().fold(u32::MAX, |crc, byte| {
        (0..8).fold(crc ^ u32::from(*byte), |crc, _| {
            (crc >> 1) ^ (0xedb8_8320 & (crc & 1).wrapping_neg())
        })
    })
}

pub fn archive(entries: &[(&str, u32, &[u8])]) -> Vec<u8> {
    let mut whole = Vec::new();
    let mut index = Vec::new();
    for (name, mode, content) in entries {
        let start = whole.len() as u32;
        let size = content.len() as u32;
        let mut facts = vec![10, 0, 0, 0, 0, 0, 0, 0, 0x21, 0];
        for number in [crc32(content), size, size] {
            facts.extend(number.to_le_bytes());
        }
        facts.extend((name.len() as u16).to_le_bytes());
        facts.extend([0, 0]);
        whole.extend(b"PK\x03\x04");
        whole.extend(&facts);
        whole.extend(name.as_bytes());
        whole.extend(*content);
        index.extend(b"PK\x01\x02\x14\x03");
        index.extend(&facts);
        index.extend([0; 6]);
        index.extend((mode << 16).to_le_bytes());
        index.extend(start.to_le_bytes());
        index.extend(name.as_bytes());
    }
    let start = whole.len() as u32;
    let count = (entries.len() as u16).to_le_bytes();
    whole.extend(&index);
    whole.extend(b"PK\x05\x06\0\0\0\0");
    whole.extend(count);
    whole.extend(count);
    whole.extend((index.len() as u32).to_le_bytes());
    whole.extend(start.to_le_bytes());
    whole.extend([0, 0]);
    whole
}

#[test]
fn only_a_folder_with_the_whole_program_is_an_installation() {
    let scratch = Scratch::new("probe");
    let folder = scratch.0.join("installed");
    let probe = Probe {
        folder: Some(folder.clone()),
    };
    assert_eq!(
        decide(&probe.facts()),
        Decision::Refused(Reason::NotBundled)
    );
    for name in [PROGRAM, HELPER, "conpty/1.26.1/conpty.dll"] {
        assert_eq!(probe.facts().bundle, None);
        scratch.write(&format!("installed/{name}"), "x");
    }
    assert_eq!(probe.facts(), facts_of(Some(folder.clone()), Allows::Swaps));
    assert!(!folder.join(".update").exists());
    assert!(Probe::current("").folder.unwrap().is_absolute());
}

#[test]
fn trying_out_a_folder_leaves_a_waiting_update_alone() {
    let scratch = Scratch::new("try");
    let staging = scratch.0.join(".update");
    scratch.release(&staging, "0.6.1");
    let before = scratch.digests(".");
    assert_eq!(try_out(&scratch.0), Allows::Swaps);
    assert_eq!(scratch.digests("."), before);
}

#[test]
fn what_a_folder_allows_decides_what_the_user_is_told() {
    for (allows, refusal) in [
        (Allows::Nothing, Some(Reason::NotWritable)),
        (Allows::NoSecondNames, Some(Reason::ReadOnlyVolume)),
        (Allows::Swaps, None),
    ] {
        let facts = |official| BundleFacts {
            official,
            ..facts_of(Some(PathBuf::from(r"C:\Rustle")), allows)
        };
        let expected = refusal.map(Decision::Refused).unwrap_or(Decision::Allowed {
            bundle: PathBuf::from(r"C:\Rustle"),
            staging: PathBuf::from(r"C:\Rustle\.update"),
        });
        assert_eq!(decide(&facts(true)), expected);
        assert!(matches!(decide(&facts(false)), Decision::Refused(_)));
    }
    assert_eq!(facts_of(None, Allows::Swaps).official, UPDATES_ITSELF);
}

fn rights(place: &Path, change: [&str; 2]) {
    let changed = curl::system_tool("icacls.exe")
        .unwrap()
        .arg(place)
        .args(change)
        .status()
        .unwrap();
    assert!(changed.success(), "{} {change:?}", place.display());
}

#[test]
fn a_folder_whose_files_this_user_may_not_replace_is_not_writable() {
    let scratch = Scratch::new("rights");
    for name in FILES {
        scratch.write(name, "x");
    }
    let held = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(scratch.0.join(PROGRAM))
        .unwrap();
    assert_eq!(
        try_out(&scratch.0),
        Allows::Swaps,
        "held by another program"
    );
    drop(held);
    let cases: [&[(&str, &str)]; 3] = [
        &[(PROGRAM, "(WA)")],
        &[(".", "(DC)"), (HELPER, "(DE)")],
        &[("licenses", "(DC)"), (FILES[4], "(DE,WA)")],
    ];
    for case in cases {
        for (name, right) in case {
            rights(
                &scratch.0.join(name),
                ["/deny", &format!("{EVERYONE}:{right}")],
            );
        }
        assert_eq!(try_out(&scratch.0), Allows::Nothing, "{case:?}");
        for (name, _) in case {
            rights(&scratch.0.join(name), ["/remove:d", EVERYONE]);
        }
        assert_eq!(try_out(&scratch.0), Allows::Swaps, "{case:?} no more");
    }
}

#[test]
fn a_file_that_is_held_is_waited_for_and_other_errors_are_not() {
    let calls = std::cell::Cell::new(0);
    let answer = |code: u32| {
        calls.set(calls.get() + 1);
        if calls.get() < 3 {
            Err(io::Error::from_raw_os_error(code.cast_signed()))
        } else {
            Ok(calls.get())
        }
    };
    assert_eq!(patiently(|| answer(ERROR_SHARING_VIOLATION)).unwrap(), 3);
    calls.set(0);
    assert!(patiently(|| answer(3)).is_err());
    assert_eq!(calls.get(), 1);
}

#[test]
fn the_install_command_opens_the_releases_page() {
    assert!(INSTALL_COMMAND.ends_with("https://github.com/iKennMarcucci/rustle/releases"));
}
