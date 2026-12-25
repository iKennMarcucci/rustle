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
fn an_interrupt_right_behind_a_line_stops_it() {
    const ROUNDS: u64 = 40;
    everywhere(|start| {
        let endless = match start.kind() {
            ShellKind::PowerShell => "while ($true) { 'flood' }",
            _ => "sleep 60",
        };
        let mut rig = open(start, "");
        for round in 0..ROUNDS {
            rig.enter_line(endless);
            rig.settle(Duration::from_millis(round), |_| false);
            rig.press("\x03");
            rig.until("the prompt after an interrupt", |rig| {
                rig.terminal().editing()
            });
            let output = format!("after {round}");
            let next = ran(&format!("echo '{output}'"), &[&output]);
            rig.enter_line(&next.0);
            rig.until("the line after an interrupt", |rig| {
                rig.terminal().editing() && titled(rig).last() == Some(&next)
            });
        }
    });
}
