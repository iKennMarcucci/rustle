use super::*;

const STOP: &str = "\x03";
const TRIES: usize = 3;

fn loading(profile: impl Fn(&Path) -> String) -> Rig {
    let mut rig = Rig::launch(Start::Bash, profile);
    rig.keep_early_keys();
    rig
}

fn shows(rig: &mut Rig, text: &str) {
    rig.until(text, |rig| {
        let lines = rig.terminal().live_lines();
        lines.iter().any(|line| line.trim_end() == text)
    });
}

#[test]
fn what_is_typed_while_a_startup_file_loads_goes_to_the_editor_and_not_to_bash() {
    let mut rig = loading(|folder| {
        format!(
            "echo loading; {}; echo reading; IFS= read -r -n 200 -t 2 taken; echo \"took <$taken>\"",
            wait_for_gate(ShellKind::Bash, folder)
        )
    });
    shows(&mut rig, "loading");
    rig.enter_line("echo one");
    rig.open_gate();
    shows(&mut rig, "reading");
    rig.enter_line("echo two");
    rig.press("echo th");
    rig.until("the text", |rig| rig.command.buffer().text() == "echo th");
    rig.enter_line("ree");
    finished(&mut rig, 3);
    let printed = ran("", &["loading", "reading", "took <>"]);
    let lines = ["one", "two", "three"].map(|name| ran(&format!("echo {name}"), &[name]));
    assert_eq!(rig.blocks(), [&[printed][..], &lines].concat());
}

#[test]
fn a_question_of_a_startup_file_gets_its_answer_and_what_follows_goes_to_the_editor() {
    let mut rig = loading(|folder| {
        format!(
            "read -r -p 'Load it?' one; read -r -s -p 'Password:' two; echo; {}; echo \"<$one> <${{#two}}>\"",
            wait_for_gate(ShellKind::Bash, folder)
        )
    });
    shows(&mut rig, "Load it?");
    rig.enter_line("yes");
    shows(&mut rig, "Password:");
    rig.until("the hidden question", |rig| {
        rig.hides_input() == (PLATFORM == Platform::MacOs)
    });
    rig.enter_line(SECRET);
    rig.until("the end of the question", |rig| !rig.hides_input());
    rig.enter_line("echo one");
    rig.press("echo two");
    rig.open_gate();
    rig.until("the text", |rig| rig.command.buffer().text() == "echo two");
    assert_eq!(titled(&rig), [ran("echo one", &["one"])]);
    let printed = rig.blocks()[0].1.concat();
    assert!(printed.ends_with("<yes> <7>"), "{printed}");
    assert_unseen(&mut rig, SECRET);
}

#[test]
fn an_interrupt_stops_a_startup_file_that_loads() {
    let mut rig = loading(|_| {
        "trap 'stopped=1' INT; echo loading; while [ -z \"$stopped\" ]; do sleep 1; done; trap - INT"
            .to_string()
    });
    shows(&mut rig, "loading");
    rig.press("ec");
    let stopped = (0..TRIES).any(|_| {
        thread::sleep(BEAT * 10);
        rig.press(STOP);
        rig.settle(SOON, |rig| rig.terminal().editing())
    });
    assert!(stopped, "{:?}", rig.terminal().live_lines());
}

#[test]
fn one_key_for_a_question_does_not_let_the_next_line_go_to_a_shell_that_loads() {
    let mut rig = loading(|folder| {
        format!(
            "read -r -n 1 -p 'Go on?' one; echo; {}; IFS= read -r -n 200 -t 2 taken; echo \"<$one> took <$taken>\"",
            wait_for_gate(ShellKind::Bash, folder)
        )
    });
    shows(&mut rig, "Go on?");
    rig.press("y");
    rig.until("the end of the question", |rig| {
        rig.terminal().cursor_position().column == 0
    });
    rig.enter_line("echo one");
    rig.open_gate();
    finished(&mut rig, 1);
    let printed = rig.blocks()[0].1.concat();
    assert!(printed.ends_with("<y> took <>"), "{printed}");
}

#[test]
fn enter_right_at_the_first_prompt_reaches_a_shell_nobody_followed_yet() {
    let mut rig = loading(|_| "sleep 1".to_string());
    rig.press("echo one");
    rig.see("the prompt", Terminal::editing);
    rig.press_unpumped("\r");
    rig.see("the end of the line", |terminal| {
        !terminal.blocks().is_empty()
    });
    finished(&mut rig, 1);
    assert_eq!(rig.blocks(), [ran("echo one", &["one"])]);
}
