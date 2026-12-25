use super::*;
use crate::terminal::pane::Relay;

const ANSWER: Duration = Duration::from_millis(600);

#[test]
fn a_key_typed_before_the_pane_follows_the_shell_stays_the_first() {
    everywhere(|start| {
        let mut rig = Rig::open(start, |_| String::new(), Some(ANSWER));
        rig.until("the first prompt", |rig| rig.terminal().editing());
        rig.enter_line("echo one");
        rig.see("the question for unread keys", Terminal::reads_ahead);
        rig.press_unpumped("l");
        rig.press("s");
        rig.until("the prompt", |rig| rig.terminal().editing());
        assert_eq!(rig.command.buffer().text(), "ls", "{start:?}");
    });
}

#[test]
fn a_line_typed_behind_another_keeps_its_letters_in_order_while_the_shell_gives_back() {
    everywhere(|start| {
        let (first, [begun, next, rest]) = match start.kind() {
            ShellKind::PowerShell => ("$first = 'one'", ["\"$first, two", "\" ", "| Write-Output"]),
            _ => ("first=one", ["echo \"$first, two", "\" ", "| cat"]),
        };
        for parsed in [Terminal::reads_ahead, Terminal::editing] {
            let mut rig = Rig::open(start, |_| String::new(), Some(ANSWER));
            rig.until("the first prompt", |rig| rig.terminal().editing());
            rig.enter_line(first);
            rig.press_unpumped(begun);
            rig.see("the question for unread keys", Terminal::reads_ahead);
            let followed = rig.terminal().take_markers();
            rig.see("the report nobody followed", parsed);
            rig.follow(&followed, &mut ());
            rig.press_unpumped(next);
            rig.until("the text", |rig| {
                rig.terminal().editing() && !rig.command.buffer().is_empty()
            });
            rig.enter_line(rest);
            finished(&mut rig, 2);
            let second = [begun, next, rest].concat();
            let expected = [ran(first, &[]), ran(&second, &["one, two"])];
            assert_eq!(titled(&rig), expected, "{start:?}");
        }
    });
}

#[test]
fn a_prompt_followed_after_the_next_line_went_out_does_not_end_the_wait_for_that_line() {
    everywhere(|start| {
        let mut rig = Rig::open(start, |_| String::new(), Some(ANSWER));
        rig.until("the first prompt", |rig| rig.terminal().editing());
        rig.enter_line("echo one");
        rig.see("the question for unread keys", Terminal::reads_ahead);
        rig.press("echo two");
        rig.see("the prompt", Terminal::editing);
        let prompt = rig.terminal().take_markers();
        rig.press_unpumped("\r");
        assert!(rig.command.awaiting(), "{start:?}");
        rig.follow(&prompt, &mut ());
        assert!(rig.command.awaiting(), "{start:?}");
        finished(&mut rig, 2);
        let lines = ["one", "two"].map(|name| ran(&format!("echo {name}"), &[name]));
        assert_eq!(titled(&rig), lines, "{start:?}");
    });
}

#[test]
fn a_prompt_followed_after_the_next_line_went_out_leaves_the_keys_behind_that_line_alone() {
    everywhere(|start| {
        let mut rig = Rig::open(start, |_| String::new(), Some(ANSWER));
        rig.until("the first prompt", |rig| rig.terminal().editing());
        rig.enter_line("echo one");
        rig.see("the question for unread keys", Terminal::reads_ahead);
        rig.close_gate();
        let line = wait_for_gate(rig.kind(), rig.folder());
        rig.press(&line);
        rig.see("the prompt", Terminal::editing);
        rig.press_unpumped("\r");
        rig.press_unpumped("l");
        rig.until("a busy shell", |rig| rig.runs(&line));
        rig.open_gate();
        rig.see("the question for unread keys", Terminal::reads_ahead);
        rig.press("s");
        rig.until("the prompt", |rig| rig.terminal().editing());
        assert_eq!(rig.command.buffer().text(), "ls", "{start:?}");
    });
}
