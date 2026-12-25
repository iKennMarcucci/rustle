#![allow(clippy::unwrap_used, clippy::expect_used)]

use rustle_editor::specs::{
    Arg, Generator, Opt, Spec, SpecPack, Suggestion, Templates, deflate, encode, inflate,
};
use std::cell::RefCell;

thread_local! {
    static STORED: RefCell<Vec<Vec<u8>>> = const { RefCell::new(Vec::new()) };
}

fn compress(bytes: &[u8]) -> Option<Vec<u8>> {
    STORED.with_borrow_mut(|stored| {
        stored.push(bytes.to_vec());
        Some(
            u32::try_from(stored.len() - 1)
                .unwrap()
                .to_le_bytes()
                .to_vec(),
        )
    })
}

fn decompress(bytes: &[u8], raw: usize) -> Option<Vec<u8>> {
    let index = u32::from_le_bytes(bytes.try_into().ok()?);
    STORED.with_borrow(|stored| {
        stored
            .get(usize::try_from(index).ok()?)
            .filter(|data| data.len() == raw)
            .cloned()
    })
}

fn git() -> Spec {
    Spec {
        names: vec!["git".to_string()],
        description: Some("The stupid content tracker".to_string()),
        options: vec![Opt {
            names: vec!["-C".to_string()],
            description: Some("Run as if git was started in <path>".to_string()),
            args: vec![Arg {
                name: Some("path".to_string()),
                templates: Templates {
                    folders: true,
                    ..Templates::default()
                },
                ..Arg::default()
            }],
            persistent: true,
            ..Opt::default()
        }],
        subcommands: vec![Spec {
            names: vec!["checkout".to_string(), "co".to_string()],
            description: Some("Switch branches".to_string()),
            args: vec![Arg {
                name: Some("branch".to_string()),
                optional: true,
                generators: vec![Generator {
                    script: vec!["git".to_string(), "branch".to_string()],
                    split: Some("\n".to_string()),
                    templates: Templates::default(),
                    post: true,
                }],
                suggestions: vec![Suggestion {
                    names: vec!["-".to_string()],
                    description: Some("Previous branch".to_string()),
                    priority: Some(90),
                    ..Suggestion::default()
                }],
                ..Arg::default()
            }],
            options: vec![Opt {
                names: vec!["-b".to_string()],
                separator: Some("=".to_string()),
                args: vec![Arg::default()],
                ..Opt::default()
            }],
            priority: Some(70),
            ..Spec::default()
        }],
        additional: vec![Suggestion {
            names: vec!["commit -m 'msg'".to_string()],
            insert: Some("commit -m '{cursor}'".to_string()),
            ..Suggestion::default()
        }],
        ..Spec::default()
    }
}

fn pack(compressed: bool) -> Vec<u8> {
    let entries = vec![
        ("git".to_string(), git()),
        (
            "python".to_string(),
            Spec {
                names: vec!["python".to_string(), "python3".to_string()],
                ..Spec::default()
            },
        ),
        (
            "dotnet/dotnet-build".to_string(),
            Spec {
                names: vec!["build".to_string()],
                posix_noncompliant: true,
                options_first: true,
                hidden: true,
                ..Spec::default()
            },
        ),
    ];
    if compressed {
        encode(&entries, compress)
    } else {
        encode(&entries, |_| None)
    }
}

#[test]
fn a_pack_round_trips_every_field_and_indexes_aliases() {
    for compressed in [false, true] {
        let pack = SpecPack::open(pack(compressed), decompress).expect("pack opens");
        assert_eq!(
            pack.names().collect::<Vec<_>>(),
            ["build", "dotnet/dotnet-build", "git", "python", "python3"]
        );
        assert_eq!(*pack.get("git").unwrap(), git());
        let checkout = pack.get("git").unwrap();
        let checkout = checkout.subcommand("co").unwrap();
        assert_eq!(checkout.names[0], "checkout");
        assert!(same_spec(&pack, "python", "python3"));
        assert!(pack.get("dotnet/dotnet-build").unwrap().posix_noncompliant);
        assert!(pack.get("build").unwrap().hidden);
        assert!(pack.get("ruby").is_none());
        assert!(pack.contains("git") && !pack.contains("gi"));
        assert_eq!(pack.describe("git"), Some("The stupid content tracker"));
        assert_eq!(pack.describe("python3"), None);
    }
}

fn same_spec(pack: &SpecPack, left: &str, right: &str) -> bool {
    std::sync::Arc::ptr_eq(&pack.get(left).unwrap(), &pack.get(right).unwrap())
}

#[test]
fn damaged_packs_are_refused_without_panicking() {
    for compressed in [false, true] {
        let bytes = pack(compressed);
        for len in 0..bytes.len() {
            assert!(SpecPack::open(bytes[..len].to_vec(), decompress).is_none());
        }
        for index in 0..bytes.len() {
            let mut damaged = bytes.clone();
            damaged[index] ^= 0x5A;
            if let Some(pack) = SpecPack::open(damaged, decompress) {
                for name in pack.names().map(str::to_string).collect::<Vec<_>>() {
                    let _ = pack.get(&name);
                }
            }
        }
    }
}

#[test]
fn the_packs_own_codec_restores_chunks_and_refuses_damage() {
    let raw: Vec<u8> = (0..4000u32).map(|index| (index % 90) as u8).collect();
    let packed = deflate(&raw).unwrap();
    assert!(packed.len() < raw.len() / 4);
    assert_eq!(inflate(&packed, raw.len()), Some(raw.clone()));
    assert_eq!(inflate(&packed, raw.len() - 1), None);
    assert_eq!(inflate(&packed, raw.len() + 1), None);
    assert_eq!(inflate(&packed[..packed.len() / 2], raw.len()), None);
    let spec = Spec {
        names: vec!["tool".to_string()],
        description: Some("a tool ".repeat(200)),
        ..Spec::default()
    };
    let bytes = encode(&[("tool".to_string(), spec.clone())], deflate);
    for index in 0..bytes.len() {
        let mut damaged = bytes.clone();
        damaged[index] ^= 0x5A;
        if let Some(pack) = SpecPack::open(damaged, inflate) {
            for name in pack.names().map(str::to_string).collect::<Vec<_>>() {
                let _ = pack.get(&name);
            }
        }
    }
    let pack = SpecPack::open(bytes, inflate).unwrap();
    assert_eq!(*pack.get("tool").unwrap(), spec);
}

fn tool(name: &str, options: std::ops::Range<u32>) -> Spec {
    Spec {
        names: vec![name.to_string()],
        description: Some(format!("The tool {name}")),
        options: options
            .map(|number| Opt {
                names: vec![format!("--{:08x}", number.wrapping_mul(2_654_435_761))],
                description: Some(format!("What option {number} does\u{1f}and\u{0}not")),
                ..Opt::default()
            })
            .collect(),
        ..Spec::default()
    }
}

#[test]
fn a_command_much_like_another_is_stored_as_its_differences() {
    let names = ["alone", "small", "large", "middle"];
    let specs = [
        tool("alone", 5_000..5_400),
        tool("small", 0..500),
        tool("large", 0..900),
        tool("middle", 100..800),
    ];
    let entries: Vec<(String, Spec)> = names
        .iter()
        .map(ToString::to_string)
        .zip(specs.clone())
        .collect();
    let bytes = encode(&entries, deflate);
    let apart: usize = entries
        .iter()
        .map(|entry| encode(std::slice::from_ref(entry), deflate).len())
        .sum();
    assert!(
        bytes.len() * 10 < apart * 7,
        "{} of {apart} bytes",
        bytes.len()
    );
    let pack = SpecPack::open(bytes.clone(), inflate).unwrap();
    for (name, spec) in names.iter().zip(&specs) {
        let restored = pack.get(name).unwrap();
        assert_eq!(restored.options.len(), spec.options.len());
        for (restored, original) in restored.options.iter().zip(&spec.options) {
            assert_eq!(restored.names, original.names);
            let description = original.description.as_deref().unwrap();
            assert_eq!(
                restored.description,
                Some(description.replace('\u{1f}', " "))
            );
        }
    }
    for index in (0..bytes.len()).step_by(61) {
        let mut damaged = bytes.clone();
        damaged[index] ^= 0x5A;
        if let Some(pack) = SpecPack::open(damaged, inflate) {
            for name in names {
                let _ = pack.get(name);
            }
        }
    }
}
