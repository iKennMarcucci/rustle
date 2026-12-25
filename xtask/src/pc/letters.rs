#![allow(unsafe_code)]

use std::fs;
use std::path::Path;
use std::process::{Child, Command};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP,
    KEYEVENTF_UNICODE, VIRTUAL_KEY, VK_RETURN, VK_SHIFT, VkKeyScanW,
};

use super::desktop::{Desktop, send, wait_for};
use super::live::{App, Profile, Session, folders, launch, readable};
use crate::util::XResult;

const TEXT: &str = "the quick brown fox 0123456789 jumps over ABCDEFGHIJ lazy dogs";
const RECORD: &str = "RUSTLE_TRACE_KEYS";
const LIMIT: Duration = Duration::from_secs(40);
const BANNER: &str = "echo 'Agent pid 1234'\nfor step in 1 2 3 4 5 6; do part=\"$(uname -s)\"; done\nsleep 1\nfor step in 1 2 3 4 5 6; do part=\"$(uname -s)\"; done\n";
const QUESTION: &str = "echo 'Agent pid 1234'\nread -r -p 'Load it? ' answer\necho \"$answer\" > \"$HOME/../proof.txt\"\n";
const NO_PASTE: &str = "set enable-bracketed-paste off\n";

fn now() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros()
}

fn line(shell: &str, kind: &str, proof: &Path) -> String {
    let file = proof.display();
    match shell {
        _ if kind == "ask" => TEXT.to_string(),
        "cmd" => format!("echo {TEXT}> \"{file}\""),
        "git-bash" => format!(
            "echo \"{TEXT}\" > '{}'",
            proof.to_string_lossy().replace('\\', "/")
        ),
        _ => format!("\"{TEXT}\" | Tee-Object '{file}'"),
    }
}

fn unit(scan: u16, key: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                wScan: scan,
                dwFlags: flags,
                ..Default::default()
            },
        },
    }
}

fn press(letter: u16, real: bool) -> XResult<()> {
    let found = unsafe { VkKeyScanW(letter) };
    let up = KEYEVENTF_KEYUP;
    let down = KEYBD_EVENT_FLAGS(0);
    if !real || !(0..0x200).contains(&found) {
        return send(&[
            unit(letter, VIRTUAL_KEY(0), KEYEVENTF_UNICODE),
            unit(letter, VIRTUAL_KEY(0), KEYEVENTF_UNICODE | up),
        ]);
    }
    let key = VIRTUAL_KEY(found as u16 & 0xff);
    if found < 0x100 {
        return send(&[unit(0, key, down), unit(0, key, up)]);
    }
    send(&[
        unit(0, VK_SHIFT, down),
        unit(0, key, down),
        unit(0, key, up),
        unit(0, VK_SHIFT, up),
    ])
}

fn watch(window: super::desktop::Shown, over: &AtomicBool) {
    let Ok(desktop) = Desktop::connect() else {
        return;
    };
    while !over.load(Ordering::Relaxed) {
        let _ = desktop.controls(window);
        let _ = desktop.focused();
    }
}

fn busy() -> Vec<Child> {
    let cores = thread::available_parallelism().map_or(4, usize::from);
    let Ok(own) = std::env::current_exe() else {
        return Vec::new();
    };
    (0..cores)
        .filter_map(|_| Command::new(&own).args(["pc", "spin"]).spawn().ok())
        .collect()
}

pub fn spin() -> XResult<()> {
    let start = Instant::now();
    let mut count = 0u64;
    while start.elapsed() < Duration::from_secs(40) {
        count = std::hint::black_box(count.wrapping_mul(31).wrapping_add(7));
    }
    Ok(())
}

fn once(
    program: &Path,
    folder: &Path,
    shell: &str,
    index: usize,
    round: usize,
    desktop: &Desktop,
) -> XResult<Option<String>> {
    let record = folder.join(format!("{index:04}-{shell}.txt"));
    unsafe { std::env::set_var(RECORD, &record) };
    let (shell, kind) = shell.split_once('+').unwrap_or((shell, ""));
    let root = folders(shell)?;
    let home = root.join("state");
    fs::create_dir_all(&home).map_err(|error| error.to_string())?;
    let startup = match (shell, kind) {
        ("git-bash", "banner") => Some((".bash_profile", BANNER)),
        ("git-bash", "ask") => Some((".bash_profile", QUESTION)),
        ("git-bash", "nopaste") => Some((".inputrc", NO_PASTE)),
        _ => None,
    };
    if let Some((name, text)) = startup {
        fs::write(home.join(name), text).map_err(|error| error.to_string())?;
    }
    let profile = match (shell, kind) {
        ("pwsh" | "powershell", "banner") => Profile::User,
        _ => Profile::None,
    };
    let app = App::of(launch(program, &root, profile)?, root);
    let session = Session::of(app, desktop, folder)?;
    thread::sleep(Duration::from_millis((index as u64 / 2 % 8) * 60));
    let proof = session.app.root().join("proof.txt");
    let line = line(shell, kind, &proof);
    let real = round % 2 == 1;
    let watched = round / 2 % 2 == 1;
    let mut sent = format!("0 info {real} {watched}\n");
    let over = Arc::new(AtomicBool::new(!watched));
    let (window, ends) = (session.window.handle().0 as usize, Arc::clone(&over));
    let watcher = thread::spawn(move || {
        watch(super::desktop::Shown::of(window), &ends);
    });
    let mut typed = Ok(());
    for letter in line.encode_utf16() {
        sent.push_str(&format!("{} sent {letter:x}\n", now()));
        typed = typed.and_then(|()| press(letter, real));
        thread::sleep(Duration::from_millis(8));
    }
    sent.push_str(&format!("{} sent enter\n", now()));
    typed = typed.and_then(|()| {
        send(&[
            unit(0, VK_RETURN, KEYBD_EVENT_FLAGS(0)),
            unit(0, VK_RETURN, KEYEVENTF_KEYUP),
        ])
    });
    over.store(true, Ordering::Relaxed);
    let _ = watcher.join();
    typed?;
    let got = wait_for("running the line", LIMIT, || {
        let text = readable(&fs::read(&proof).ok()?);
        (!text.trim().is_empty()).then(|| text.trim().to_string())
    });
    let wrong = match got {
        Ok(text) if text == TEXT => None,
        Ok(text) => Some(text),
        Err(_) => Some("never ran".to_string()),
    };
    if wrong.is_some() {
        let _ = session.picture(&format!("{index:04}-{shell}-{kind}"));
    }
    drop(session);
    let _ = fs::write(record.with_extension("sent"), sent);
    Ok(wrong)
}

pub fn check(program: &Path, folder: &Path, shells: &str, minutes: &str) -> XResult<()> {
    fs::create_dir_all(folder).map_err(|error| error.to_string())?;
    let minutes: u64 = minutes.parse().map_err(|_| "no minutes")?;
    let end = Instant::now() + Duration::from_secs(minutes * 60);
    let desktop = Desktop::connect()?;
    let mut index = 0;
    let mut counts = std::collections::BTreeMap::<String, [usize; 2]>::new();
    for round in 0.. {
        if Instant::now() >= end {
            break;
        }
        for shell in shells.split(',') {
            for loaded in [false, true] {
                let mut load = if loaded { busy() } else { Vec::new() };
                let said = once(program, folder, shell, index, round, &desktop);
                for child in &mut load {
                    let _ = child.kill();
                    let _ = child.wait();
                }
                let manner = if loaded { "busy" } else { "calm" };
                match said {
                    Ok(wrong) => {
                        let count = counts.entry(format!("{shell} {manner}")).or_default();
                        count[0] += 1;
                        if let Some(wrong) = wrong {
                            count[1] += 1;
                            println!("letters: {index:04} {shell} {manner} WRONG: {wrong}");
                        }
                    }
                    Err(error) => {
                        println!("letters: {index:04} {shell} {manner} not measured: {error}")
                    }
                }
                index += 1;
            }
        }
    }
    for (kind, [lines, wrong]) in counts {
        println!("letters: total {kind}: {wrong} wrong of {lines}");
    }
    Ok(())
}
