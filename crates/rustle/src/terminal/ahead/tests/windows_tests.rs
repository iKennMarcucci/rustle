mod rounds;

use super::*;

#[test]
fn alt_and_backspace_delete_a_word_before_the_prompt() {
    everywhere(|start| {
        let mut rig = open(start, "");
        busy(&mut rig);
        for keys in ["echo a bcd", "\x1b\x7f", "e"] {
            rig.press(keys);
            thread::sleep(BEAT * 5);
        }
        rig.open_gate();
        rig.until("the text", |rig| {
            rig.terminal().editing() && !rig.command.buffer().is_empty()
        });
        assert_eq!(rig.command.buffer().text(), "echo a e", "{start:?}");
    });
}

#[test]
fn git_bash_waits_for_what_a_busy_machine_hands_over_late() {
    assert_nothing_is_lost(Start::Bash, Duration::from_secs(6));
}

#[test]
fn an_interrupt_right_behind_a_line_stops_powershell() {
    const ROUNDS: u64 = 40;
    const STOPS: Duration = Duration::from_secs(10);
    for start in [Start::PowerShell, Start::WindowsPowerShell] {
        let mut rig = open(start, "");
        for round in 0..ROUNDS {
            rig.enter_line("Start-Sleep 60");
            rig.settle(Duration::from_millis(round), |_| false);
            rig.press("\x03");
            let stopped = rig.settle(STOPS, |rig| rig.terminal().editing());
            assert!(stopped, "{start:?} {round}: {:?}", rig.terminal().phase());
            let output = format!("after {round}");
            let next = ran(&format!("echo '{output}'"), &[&output]);
            rig.enter_line(&next.0);
            rig.until("the line after an interrupt", |rig| {
                rig.terminal().editing() && titled(rig).last() == Some(&next)
            });
        }
    }
}
