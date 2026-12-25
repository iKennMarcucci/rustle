use std::time::Instant;

use super::*;

fn number(name: &str, usual: u64) -> u64 {
    std::env::var(name).map_or(usual, |text| text.parse().unwrap())
}

fn stop(rig: &mut Rig, start: Start, line: &str, after: Duration) -> usize {
    rig.send(&[INTERRUPT]);
    let mut presses = 1;
    while !rig.settle(Duration::from_millis(2_500), |rig| rig.terminal().editing()) {
        if presses == 1 {
            let (phase, shown) = {
                let terminal = rig.terminal();
                (terminal.phase(), terminal.live_lines())
            };
            println!(
                "LOST {start:?} `{line}` {after:?}: {phase:?} {:?}",
                &shown[shown.len().saturating_sub(2)..]
            );
        }
        assert!(presses < 6, "{start:?} {after:?} never stopped");
        rig.send(&[INTERRUPT]);
        presses += 1;
    }
    presses
}

fn next_line_runs(rig: &mut Rig, start: Start, line: &str, after: Duration, round: u64) -> bool {
    let said = format!("said {round}");
    let count = commands(&rig.blocks());
    rig.enter_line(&format!("echo '{said}'"));
    let ran = rig.settle(Duration::from_secs(5), |rig| {
        rig.terminal().editing() && commands(&rig.blocks()) > count
    });
    let last = rig.blocks().pop();
    let whole = last
        .as_ref()
        .is_some_and(|(_, lines)| lines == std::slice::from_ref(&said));
    if !ran || !whole {
        println!(
            "NEXT {start:?} `{line}` {after:?}: next line {last:?}, left {:?}",
            rig.command.buffer().text()
        );
        rig.settle(Duration::from_secs(3), |rig| rig.terminal().editing());
    }
    ran && whole
}

fn floods(start: Start) -> [&'static str; 2] {
    match start.kind() {
        ShellKind::PowerShell => [
            "while ($true) { 'the quick brown fox' }",
            "ping -n 60 127.0.0.1",
        ],
        _ => ["while true; do echo the quick brown fox; done", "sleep 60"],
    }
}

fn busy_machine() {
    for _ in 0..number("PROBE_BUSY", 0) {
        thread::spawn(|| {
            loop {
                std::hint::spin_loop();
            }
        });
    }
}

#[test]
#[ignore]
fn probe_interrupts() {
    busy_machine();
    let (step, rounds) = (number("PROBE_STEP", 3), number("PROBE_ROUNDS", 60));
    for &start in shells() {
        for line in floods(start) {
            let mut rig = open(start, "");
            let (mut lost, mut broken) = (Vec::new(), Vec::new());
            for round in 0..rounds {
                let after = Duration::from_millis(round * step);
                rig.enter_line(line);
                let began = Instant::now();
                while began.elapsed() < after {
                    rig.settle(Duration::from_micros(500), |_| false);
                }
                if stop(&mut rig, start, line, after) > 1 {
                    lost.push(after.as_millis());
                }
                if !next_line_runs(&mut rig, start, line, after, round) {
                    broken.push(after.as_millis());
                }
            }
            println!(
                "PROBE {start:?} `{line}`: lost {} of {rounds} {lost:?}, next line broken {broken:?}",
                lost.len()
            );
        }
    }
}

#[test]
#[ignore]
fn probe_after_start() {
    busy_machine();
    let repeats = number("PROBE_REPEATS", 10);
    for &start in shells() {
        for line in floods(start) {
            let mut rig = open(start, "");
            let mut lost = Vec::new();
            let offsets = [
                0, 1, 2, 3, 5, 8, 10, 15, 20, 25, 30, 40, 50, 60, 80, 100, 150, 200,
            ];
            for offset in offsets {
                let after = Duration::from_millis(offset);
                let mut count = 0;
                for _ in 0..repeats {
                    rig.enter_line(line);
                    rig.until("the start", |rig| rig.runs(line));
                    let began = Instant::now();
                    while began.elapsed() < after {
                        std::hint::spin_loop();
                    }
                    count += usize::from(stop(&mut rig, start, line, after) > 1);
                }
                lost.push((offset, count));
            }
            println!("AFTER {start:?} `{line}`: of {repeats} each {lost:?}");
        }
    }
}

struct Bare {
    pty: rustle_pty::PtyHandle,
    terminal: rustle_term::SharedTerminal,
}

impl Bare {
    fn open(start: Start) -> Self {
        use crate::platform::SCREEN_OWNER;
        use rustle_pty::{PtyCallbacks, PtyHandle, PtySize, Purpose, SpawnSpec};
        use rustle_term::{GridSize, OutputFeed, SharedTerminal, Terminal};
        if PLATFORM == Platform::Windows {
            console_host::bring_console_host();
        }
        let args: &[&str] = match start.kind() {
            ShellKind::PowerShell => &["-NoLogo", "-NoProfile"],
            _ => &["--noprofile", "--norc", "-i"],
        };
        let size = GridSize {
            columns: 100,
            rows: 30,
            cell_width: 8,
            cell_height: 16,
        };
        let theme = rustle_core::theme::Theme::builtin(rustle_core::theme::Appearance::Dark);
        let terminal = Terminal::new(size, crate::terminal::pane::palette(&theme), 100)
            .with_owner(SCREEN_OWNER);
        let terminal = SharedTerminal::new(terminal);
        let mut feed = OutputFeed::new(terminal.clone());
        let callbacks = PtyCallbacks {
            output: Box::new(move |bytes, writer| {
                writer.write(feed.feed(bytes));
            }),
            closed: Box::new(|| {}),
            exited: Box::new(|_| {}),
        };
        let spec = SpawnSpec {
            purpose: Purpose::Pane,
            program: start.program(),
            argv0: None,
            args: args.iter().map(ToString::to_string).collect(),
            cwd: std::env::temp_dir(),
            env: vec![
                ("PS1".into(), "PS >".into()),
                ("TERM".into(), "xterm-256color".into()),
            ],
            env_remove: vec!["PSModulePath".into()],
            clear_env: false,
            size: PtySize {
                cols: 100,
                rows: 30,
                cell_width: 8,
                cell_height: 16,
            },
        };
        let pty = PtyHandle::spawn(spec, callbacks).unwrap();
        let bare = Self { pty, terminal };
        assert!(bare.prompts(Duration::from_secs(40)), "{:?}", bare.shown());
        bare
    }

    fn shown(&self) -> Vec<String> {
        self.terminal.lock().live_lines()
    }

    fn prompts(&self, limit: Duration) -> bool {
        let began = Instant::now();
        while began.elapsed() < limit {
            let shown = self.shown();
            let last = shown.last().map(|line| line.trim_end().to_string());
            if last.is_some_and(|line| line.starts_with("PS ") && line.ends_with('>')) {
                return true;
            }
            thread::sleep(Duration::from_millis(1));
        }
        false
    }
}

#[test]
#[ignore]
fn probe_bare() {
    for &start in shells() {
        if start == Start::Zsh {
            continue;
        }
        for line in floods(start) {
            let bare = Bare::open(start);
            thread::sleep(Duration::from_secs(2));
            let mut lost = Vec::new();
            for offset in (0..=60).step_by(2).chain([80, 100, 150, 200]) {
                let mut count = 0;
                for _ in 0..number("PROBE_REPEATS", 4) {
                    bare.pty.write(format!("{line}\r").into_bytes());
                    let after = Duration::from_millis(offset);
                    let began = Instant::now();
                    while began.elapsed() < after {
                        thread::sleep(Duration::from_micros(200));
                    }
                    bare.pty.write(vec![INTERRUPT]);
                    thread::sleep(Duration::from_millis(30));
                    let mut presses = 1;
                    while !bare.prompts(Duration::from_millis(2_500)) {
                        assert!(presses < 6, "{start:?} {after:?} {:?}", bare.shown());
                        bare.pty.write(vec![INTERRUPT]);
                        presses += 1;
                    }
                    count += usize::from(presses > 1);
                    thread::sleep(Duration::from_millis(20));
                }
                if count > 0 {
                    lost.push((offset, count));
                }
            }
            println!("BARE {start:?} `{line}`: lost {lost:?}");
        }
    }
}

#[test]
#[ignore]
fn probe_loops_of_bash() {
    for line in [
        "while true; do echo the quick brown fox; done",
        "bash --norc -c 'while true; do echo the quick brown fox; done'",
        "while true; do :; done",
    ] {
        let mut rig = open(Start::Bash, "");
        let mut lost = Vec::new();
        for round in 0..150 {
            let after = Duration::from_millis(120 + round);
            rig.enter_line(line);
            let began = Instant::now();
            while began.elapsed() < after {
                rig.settle(Duration::from_micros(500), |_| false);
            }
            if stop(&mut rig, Start::Bash, line, after) > 1 {
                lost.push(after.as_millis());
            }
        }
        println!("LOOP `{line}`: lost {} of 150 {lost:?}", lost.len());
    }
}
