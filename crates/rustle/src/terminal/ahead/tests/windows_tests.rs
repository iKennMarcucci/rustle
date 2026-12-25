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
