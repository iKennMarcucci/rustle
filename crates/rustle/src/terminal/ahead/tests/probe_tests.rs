use super::*;

#[test]
#[ignore]
fn probe_interrupts() {
    let hold = std::env::var("PROBE_HOLD").is_ok();
    let step: u64 = std::env::var("PROBE_STEP").map_or(3, |step| step.parse().unwrap());
    let rounds: u64 = std::env::var("PROBE_ROUNDS").map_or(60, |rounds| rounds.parse().unwrap());
    for &start in shells() {
        let own = match start.kind() {
            ShellKind::PowerShell => "while ($true) { 'the quick brown fox' }",
            _ => "while true; do echo the quick brown fox; done",
        };
        let program = match start.kind() {
            ShellKind::PowerShell => "ping -n 60 127.0.0.1",
            _ => "sleep 60",
        };
        for line in [own, program] {
            let mut rig = open(start, "");
            let (mut lost, mut broken, mut starts) = (Vec::new(), Vec::new(), Vec::new());
            for round in 0..rounds {
                let after = Duration::from_millis(round * step);
                rig.enter_line(line);
                let began = std::time::Instant::now();
                if hold {
                    rig.until("the start", |rig| rig.runs(line));
                    starts.push(began.elapsed().as_millis());
                    thread::sleep(after / 4);
                } else {
                    while began.elapsed() < after {
                        rig.settle(Duration::from_micros(500), |_| false);
                    }
                    if rig.runs(line) {
                        starts.push(began.elapsed().as_millis());
                    }
                }
                rig.send(&[INTERRUPT]);
                let mut presses = 1;
                while !rig.settle(Duration::from_secs(3), |rig| rig.terminal().editing()) {
                    if presses == 1 {
                        println!(
                            "{start:?} `{line}` {after:?}: {:?} {:?}",
                            rig.terminal().phase(),
                            rig.terminal()
                                .live_lines()
                                .iter()
                                .rev()
                                .take(3)
                                .collect::<Vec<_>>()
                        );
                    }
                    assert!(presses < 6, "{start:?} {after:?} never stopped");
                    rig.send(&[INTERRUPT]);
                    presses += 1;
                }
                if presses > 1 {
                    lost.push(after.as_millis());
                }
                let said = format!("said {round}");
                let count = commands(&rig.blocks());
                rig.enter_line(&format!("echo '{said}'"));
                let ran = rig.settle(Duration::from_secs(5), |rig| {
                    rig.terminal().editing() && commands(&rig.blocks()) > count
                });
                let last = rig.blocks().pop();
                if !ran
                    || last
                        .as_ref()
                        .is_none_or(|(_, lines)| lines != std::slice::from_ref(&said))
                {
                    println!(
                        "{start:?} `{line}` {after:?}: next line {last:?}, {:?}, left {:?}",
                        rig.terminal().live_lines(),
                        rig.command.buffer().text()
                    );
                    broken.push(after.as_millis());
                    rig.settle(Duration::from_secs(3), |rig| rig.terminal().editing());
                }
            }
            starts.sort_unstable();
            println!(
                "PROBE {start:?} hold {hold} `{line}`: lost {} of {rounds} {lost:?}, next line broken {} {broken:?}, starts {:?}",
                lost.len(),
                broken.len(),
                (starts.first(), starts.get(starts.len() / 2), starts.last())
            );
        }
    }
}
