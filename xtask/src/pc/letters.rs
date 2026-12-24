#![allow(unsafe_code)]

use std::fs;
use std::path::Path;
use std::process::{Child, Command};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP,
    KEYEVENTF_UNICODE, VIRTUAL_KEY, VK_RETURN,
};

use super::desktop::{Desktop, send, wait_for};
use super::live::{Session, readable};
use crate::util::XResult;

const TEXT: &str = "the quick brown fox 0123456789 jumps over ABCDEFGHIJ lazy dogs";
const RECORD: &str = "RUSTLE_TRACE_KEYS";
const LIMIT: Duration = Duration::from_secs(15);

fn now() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros()
}

fn line(shell: &str, proof: &Path) -> String {
    let file = proof.display();
    match shell {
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
    desktop: &Desktop,
) -> XResult<Option<String>> {
    let record = folder.join(format!("{index:04}-{shell}.txt"));
    unsafe { std::env::set_var(RECORD, &record) };
    let late = shell.strip_suffix("-late");
    let shell = late.unwrap_or(shell);
    let session = Session::open(program, shell, desktop, folder)?;
    thread::sleep(match late {
        Some(_) => Duration::from_secs(if index % 2 == 1 { 6 } else { 3 }),
        None => Duration::from_millis((index as u64 / 2 % 8) * 60),
    });
    let proof = session.app.root().join("proof.txt");
    let line = line(shell, &proof);
    let mut sent = String::new();
    for letter in line.encode_utf16() {
        sent.push_str(&format!("{} sent {letter:x}\n", now()));
        send(&[
            unit(letter, VIRTUAL_KEY(0), KEYEVENTF_UNICODE),
            unit(letter, VIRTUAL_KEY(0), KEYEVENTF_UNICODE | KEYEVENTF_KEYUP),
        ])?;
        thread::sleep(Duration::from_millis(8));
    }
    sent.push_str(&format!("{} sent enter\n", now()));
    send(&[
        unit(0, VK_RETURN, KEYBD_EVENT_FLAGS(0)),
        unit(0, VK_RETURN, KEYEVENTF_KEYUP),
    ])?;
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
        let _ = session.picture(&format!("{index:04}-{shell}"));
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
    while Instant::now() < end {
        for shell in shells.split(',') {
            for loaded in [false, true] {
                let mut load = if loaded { busy() } else { Vec::new() };
                let said = once(program, folder, shell, index, &desktop);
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
