use super::*;

fn throwing_keys_away(start: Start) -> Rig {
    let mut rig = open(start, "");
    rig.flushes = true;
    rig
}

#[test]
fn a_line_typed_behind_ctrl_c_stays_whole_when_the_pane_learns_late_that_a_command_started() {
    everywhere(|start| {
        let mut rig = throwing_keys_away(start);
        for (round, told) in [true, false].into_iter().cycle().take(6).enumerate() {
            rig.enter_line("sleep 9");
            if told {
                rig.see("the command", |terminal| {
                    terminal.phase() == Some(Phase::Running)
                });
            }
            rig.press_unpumped("\x03");
            let line = ran(&format!("echo {round}"), &[&round.to_string()]);
            rig.enter_line(&line.0);
            let whole = rig.settle(SOON, |rig| {
                rig.terminal().editing() && titled(rig).last() == Some(&line)
            });
            assert!(whole, "{start:?} {told}: {:?}", rig.blocks());
        }
    });
}

#[test]
fn a_line_typed_behind_ctrl_c_at_the_prompt_of_a_shell_inside_another_stays_whole() {
    let mut rig = throwing_keys_away(Start::Zsh);
    rig.enter_line("PS1='> ' zsh -f");
    let shows = |rig: &Rig, wanted: &str, last: &str| {
        let lines = rig.terminal().live_lines();
        let mut lines = lines.iter().map(|line| line.trim_end());
        lines.next_back() == Some(last) && (wanted == last || lines.any(|line| line == wanted))
    };
    rig.until("the inner prompt", |rig| shows(rig, ">", ">"));
    for round in 0..3 {
        rig.press("half a");
        rig.until("the text", |rig| shows(rig, "> half a", "> half a"));
        rig.press("\x03");
        rig.enter_line(&format!("echo after {round}"));
        let after = format!("after {round}");
        rig.until("the line", |rig| shows(rig, &after, ">"));
    }
}

#[test]
fn a_program_that_ignores_ctrl_c_gets_what_was_typed_behind_it() {
    everywhere(|start| {
        let mut rig = throwing_keys_away(start);
        let line = "trap '' INT; read x; echo \"<$x>\"; trap - INT";
        rig.enter_line(line);
        rig.until("the question", |rig| rig.runs(line));
        rig.press("\x03");
        rig.enter_line("yes");
        let answered = rig.settle(SOON, |rig| rig.terminal().editing());
        assert!(answered, "{start:?}: {:?}", rig.terminal().live_lines());
        assert!(rig.blocks()[0].1.concat().contains("<yes>"), "{start:?}");
    });
}

#[test]
fn a_bracketed_paste_stays_one_command() {
    everywhere(|start| {
        let mut rig = open(start, "");
        busy(&mut rig);
        rig.send(b"\x1b[200~echo one\recho two\x1b[201~\r");
        rig.open_gate();
        finished(&mut rig, 2);
        assert_eq!(rig.blocks()[1], ran("echo one\necho two", &["one", "two"]));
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
