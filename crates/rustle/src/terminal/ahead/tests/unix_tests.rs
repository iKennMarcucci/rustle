use super::*;

#[test]
fn a_bracketed_paste_stays_one_command() {
    everywhere(|start| {
        let mut rig = open(start, "");
        busy(&mut rig);
        rig.send(b"\x1b[200~echo one\recho two\x1b[201~\r");
        rig.open_gate();
        finished(&mut rig, 2);
        assert_eq!(
            typed_blocks(&rig)[1],
            ran("echo one\necho two", &["one", "two"])
        );
    });
}

#[test]
fn an_arrow_of_the_wheel_that_a_pager_leaves_behind_is_not_typed() {
    everywhere(|start| {
        let mut rig = open(start, "");
        fs::write(rig.folder().join("big"), "line\n".repeat(500)).unwrap();
        for round in 1..=3 {
            rig.enter_line("less big");
            rig.until("the pager", |rig| rig.terminal().modes().alt_screen);
            let mut keys = b"q".to_vec();
            keys.extend(rig.command.turn_wheel(1, true));
            rig.send(&keys);
            finished(&mut rig, round);
            assert_eq!(rig.command.buffer().text(), "", "{start:?}");
        }
    });
}

#[test]
fn text_typed_past_a_question_of_the_shells_own_editor_comes_back() {
    let mut rig = open(Start::Zsh, "");
    rig.close_gate();
    let gate = wait_for_gate(rig.kind(), rig.folder());
    let question = format!("{gate}; x=; vared x; echo $x > said");
    rig.enter_line(&question);
    rig.until("a busy shell", |rig| rig.runs(&question));
    rig.enter_line("answer");
    rig.press("echo next");
    rig.open_gate();
    rig.until("the text that is left", |rig| {
        rig.command.buffer().text() == "echo next"
    });
    let said = fs::read_to_string(rig.folder().join("said")).unwrap();
    assert_eq!(said, "answer\n");
}
