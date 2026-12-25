use std::collections::BTreeSet;
use std::fs;
use std::sync::Mutex;
use std::thread;

use rustle_editor::specs::{Arg, Spec, SpecPack, inflate};

use super::*;

const PACK: &[u8] = include_bytes!("../../../../../../assets/specs/specs.bin");
const LAUNCHERS: [&str; 3] = ["bash", "sh", "wsl"];
const WORKERS: usize = 8;
const TRIES_WHEN_BUSY: usize = 5;

fn collect(args: &[Arg], found: &mut BTreeSet<Vec<String>>) {
    let generators = args.iter().flat_map(|arg| &arg.generators);
    found.extend(
        generators
            .map(|generator| generator.script.clone())
            .filter(|script| !script.is_empty()),
    );
}

fn walk(spec: &Spec, found: &mut BTreeSet<Vec<String>>) {
    collect(&spec.args, found);
    for option in &spec.options {
        collect(&option.args, found);
    }
    for sub in &spec.subcommands {
        walk(sub, found);
    }
}

fn trap(folder: &Path, name: &str, note: &Path) {
    let plain = name
        .chars()
        .all(|c| c.is_alphanumeric() || "-_.".contains(c));
    if !plain {
        return;
    }
    for ending in ["cmd", "bat"] {
        let line = format!("@echo {name}>>\"{}\"\r\n", note.display());
        fs::write(folder.join(format!("{name}.{ending}")), line).unwrap();
    }
}

fn ran(folder: &Path, path: &str, words: &[&str]) -> String {
    let mut outputs = (0..TRIES_WHEN_BUSY).map(|_| run(&script(words), folder, folder, Some(path)));
    let output = outputs.find(|output| !output.is_empty());
    output.unwrap_or_default().trim().replace("\r\n", "\n")
}

#[test]
fn no_generator_starts_linux_or_a_program_of_the_current_folder() {
    let base = std::env::temp_dir().join(format!("rustle-generators-{}", std::process::id()));
    let (here, decoys, tools) = (base.join("here"), base.join("decoys"), base.join("tools"));
    for folder in [&here, &decoys, &tools] {
        fs::create_dir_all(folder).unwrap();
    }
    let note = base.join("started.txt");
    let pack = SpecPack::open(PACK, inflate).unwrap();
    let mut scripts = BTreeSet::new();
    let names: Vec<String> = pack.names().map(str::to_string).collect();
    for name in &names {
        walk(&pack.get(name).unwrap(), &mut scripts);
    }
    assert!(scripts.len() > 300, "{}", scripts.len());
    for script in &scripts {
        trap(&here, &script[0], &note);
    }
    for name in LAUNCHERS.iter().chain(&["node", "helper"]) {
        trap(&here, name, &note);
    }
    for name in LAUNCHERS {
        trap(&decoys, name, &note);
    }
    fs::write(tools.join("npm.cmd"), "@echo ran %*\r\n").unwrap();
    fs::write(
        tools.join("asks.cmd"),
        "@helper 2>nul || echo no helper\r\n",
    )
    .unwrap();
    let usual = std::env::var("PATH").unwrap();
    let path = format!("{};{};.;{usual}", decoys.display(), tools.display());
    let queue = Mutex::new(scripts.into_iter().collect::<Vec<_>>());
    let slowest = Mutex::new((Duration::ZERO, Vec::new()));
    let answered = Mutex::new(Vec::new());
    thread::scope(|scope| {
        for _ in 0..WORKERS {
            scope.spawn(|| {
                loop {
                    let Some(script) = queue.lock().unwrap().pop() else {
                        return;
                    };
                    let started = Instant::now();
                    let output = run(&script, &here, &base, Some(&path));
                    let took = started.elapsed();
                    if !output.is_empty() {
                        answered.lock().unwrap().push(script[0].clone());
                    }
                    let mut slowest = slowest.lock().unwrap();
                    if took > slowest.0 {
                        *slowest = (took, script);
                    }
                }
            });
        }
    });
    let started = fs::read_to_string(&note).unwrap_or_default();
    assert!(started.is_empty(), "{started}");
    println!("slowest: {:?}", slowest.lock().unwrap());
    println!("answered: {:?}", answered.lock().unwrap());
    assert_eq!(ran(&here, &path, &["npm", "a b", "c"]), "ran \"a b\" \"c\"");
    assert_eq!(ran(&here, &path, &["asks"]), "no helper");
    assert_eq!(ran(&here, &path, &["helper"]), "");
    let version = ran(&here, &path, &["git", "--version"]);
    assert!(version.starts_with("git version"), "{version}");
    let system = ran(&here, &path, &["bash", "-c", "uname -s"]);
    assert!(
        system.starts_with("MINGW") || system.starts_with("MSYS"),
        "{system}"
    );
    assert!(!note.exists());
    fs::remove_dir_all(&base).unwrap();
}
