#![allow(unsafe_code)]

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::{Child, Command};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rustle_core::i18n::Language;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP,
    KEYEVENTF_UNICODE, VIRTUAL_KEY, VK_RETURN, VK_SHIFT, VkKeyScanW,
};

use super::blocks::blocks;
use super::desktop::{Desktop, send, wait_for};
use super::live::{App, Profile, Session, folders, launch, readable};
use crate::util::XResult;

const TEXT: &str = "the quick brown fox 0123456789 jumps over ABCDEFGHIJ lazy dogs";
const ANSWER: &str = "yes 0123456789 please";
const RECORD: &str = "RUSTLE_TRACE_KEYS";
const LIMIT: Duration = Duration::from_secs(40);
const TYPING: Duration = Duration::from_millis(8);
const LOAD: &str =
    "load() { for step in $(seq 1 $((4 * $1))); do part=\"$(uname -s)\"; sleep 0.2; done; }\n";
const SHOWN: &str = "echo 'Agent pid 1234'\n: > \"$HOME/shown\"\n";
const SLOWLY: usize = 2;
const KEEP: &str = "echo \"$answer\" >> \"$HOME/answer\"\n";

fn now() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros()
}

fn line(shell: &str, proof: &Path) -> String {
    let file = proof.display();
    match shell {
        "cmd" => format!("echo {TEXT}>> \"{file}\""),
        "git-bash" => format!(
            "echo \"{TEXT}\" >> '{}'",
            proof.to_string_lossy().replace('\\', "/")
        ),
        _ => format!("\"{TEXT}\" | Tee-Object -Append '{file}'"),
    }
}

fn startup(kind: &str, seconds: usize) -> Option<String> {
    let load = format!("load {seconds}\n");
    let then = match kind {
        "once" => load,
        "twice" => format!("load 1\necho 'Loading nvm'\n{load}"),
        "part" => format!(
            "printf 'Loading nvm... '\nload {}\necho done\n",
            seconds + SLOWLY
        ),
        "ask" => format!("read -r -p 'Load it? ' answer\n{KEEP}{load}"),
        "secret" => format!("read -r -s -p 'Password: ' answer\necho\n{KEEP}{load}"),
        _ => return None,
    };
    Some(format!("{LOAD}{SHOWN}{then}"))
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

fn enter(text: &str, real: bool, sent: &mut String) -> XResult<()> {
    for letter in text.encode_utf16() {
        let shown = char::from_u32(u32::from(letter)).unwrap_or(' ');
        sent.push_str(&format!("{} sent {shown:?}\n", now()));
        press(letter, real)?;
        thread::sleep(TYPING);
    }
    sent.push_str(&format!("{} sent enter\n", now()));
    send(&[
        unit(0, VK_RETURN, KEYBD_EVENT_FLAGS(0)),
        unit(0, VK_RETURN, KEYEVENTF_KEYUP),
    ])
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

fn end(load: &mut Vec<Child>) {
    for mut child in load.drain(..) {
        let _ = child.kill();
        let _ = child.wait();
    }
}

pub fn spin() -> XResult<()> {
    let start = Instant::now();
    let mut count = 0u64;
    while start.elapsed() < Duration::from_secs(60) {
        count = std::hint::black_box(count.wrapping_mul(31).wrapping_add(7));
    }
    Ok(())
}

fn said(proof: &Path, limit: Duration) -> String {
    let got = wait_for("the line", limit, || {
        let text = readable(&fs::read(proof).ok()?);
        (!text.trim().is_empty()).then(|| text.trim().to_string())
    });
    got.unwrap_or_else(|_| "never came".to_string())
}

fn once(
    program: &Path,
    folder: &Path,
    case: &str,
    index: usize,
    round: usize,
    load: &mut Vec<Child>,
    desktop: &Desktop,
) -> XResult<Vec<String>> {
    let name = format!("{index:04}-{case}").replace('+', "-");
    let record = folder.join(format!("{name}.txt"));
    unsafe { std::env::set_var(RECORD, &record) };
    let mut parts = case.split('+');
    let shell = parts.next().unwrap_or_default();
    let kind = parts.next().unwrap_or_default();
    let asks = matches!(kind, "ask" | "secret");
    let waits = asks || parts.next() == Some("shown");
    let root = folders(shell)?;
    let home = root.join("state");
    fs::create_dir_all(&home).map_err(|error| error.to_string())?;
    let own_profile = shell != "git-bash" && !kind.is_empty();
    if let Some(text) = startup(kind, 1 + round % 3)
        && !own_profile
    {
        fs::write(home.join(".bash_profile"), text).map_err(|error| error.to_string())?;
    }
    let profile = if own_profile {
        Profile::User
    } else {
        Profile::None
    };
    let app = App::of(launch(program, &root, profile)?, root);
    let mut session = Session::of(app, desktop, folder)?;
    let moment = (round % 8) as u64;
    if waits {
        let shown = home.join("shown");
        while !shown.exists() {
            thread::sleep(Duration::from_millis(1));
            if session.app.ended_early() {
                return Err("Rustle ended".to_string());
            }
        }
        thread::sleep(Duration::from_millis(moment * 15));
    } else {
        thread::sleep(Duration::from_millis(moment * 60));
    }
    let proof = session.app.root().join("proof.txt");
    let line = line(shell, &proof);
    let real = round % 2 == 1;
    let mut sent = String::new();
    if asks {
        enter(ANSWER, real, &mut sent)?;
        thread::sleep(Duration::from_millis(moment * 100));
    }
    enter(&line, real, &mut sent)?;
    let mut wrong = Vec::new();
    let got = said(&proof, LIMIT);
    let proved = now();
    if got != TEXT {
        wrong.push(format!("line {got:?}"));
    }
    if asks {
        let got = said(&home.join("answer"), Duration::ZERO);
        if got != ANSWER {
            wrong.push(format!("answer {got:?}"));
        }
    }
    if !wrong.is_empty() {
        let _ = session.picture(&name);
    }
    end(load);
    match session.finish(Language::En) {
        Ok(_) => {
            let stored: Vec<String> = blocks(session.app.root())
                .map(|stored| stored.blocks)
                .unwrap_or_default()
                .iter()
                .map(|block| block.info.command.clone())
                .filter(|command| !command.is_empty())
                .collect();
            if stored != [line.as_str()] {
                wrong.push(format!("stored {stored:?}"));
            }
        }
        Err(error) => println!("letters: {name} was not closed: {error}"),
    }
    sent.push_str(&format!("{proved} proof\n"));
    let _ = fs::write(record.with_extension("sent"), sent);
    Ok(wrong)
}

pub fn check(program: &Path, folder: &Path, cases: &str, minutes: &str) -> XResult<()> {
    fs::create_dir_all(folder).map_err(|error| error.to_string())?;
    let minutes: u64 = minutes.parse().map_err(|_| "no minutes")?;
    let last = Instant::now() + Duration::from_secs(minutes * 60);
    let desktop = Desktop::connect()?;
    let mut index = 0;
    let mut counts = BTreeMap::<String, [usize; 2]>::new();
    for round in 0.. {
        if Instant::now() >= last {
            break;
        }
        for (place, case) in cases.split(',').enumerate() {
            for loaded in [false, true] {
                let mut load = if loaded { busy() } else { Vec::new() };
                let turn = round + place;
                let result = once(program, folder, case, index, turn, &mut load, &desktop);
                end(&mut load);
                let manner = if loaded { "busy" } else { "calm" };
                match result {
                    Ok(wrong) => {
                        let count = counts.entry(format!("{case} {manner}")).or_default();
                        count[0] += 1;
                        if !wrong.is_empty() {
                            count[1] += 1;
                            println!("letters: {index:04} {case} {manner} WRONG: {wrong:?}");
                        }
                    }
                    Err(error) => {
                        println!("letters: {index:04} {case} {manner} not measured: {error}");
                    }
                }
                index += 1;
            }
        }
    }
    let totals: String = counts
        .iter()
        .map(|(kind, [lines, wrong])| format!("letters: total {kind}: {wrong} wrong of {lines}\n"))
        .collect();
    print!("{totals}");
    fs::write(folder.join("totals"), totals).map_err(|error| error.to_string())
}
