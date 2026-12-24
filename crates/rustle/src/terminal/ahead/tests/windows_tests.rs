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
