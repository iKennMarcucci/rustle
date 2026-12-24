use std::thread;
use std::time::{Duration, Instant};

use rustle_core::shell::{MarkerKind, ShellMarker};
use rustle_shell::ShellMetadata;
use rustle_term::{Block, BlockKind, Phase, Terminal};

use crate::bash::Start;
use crate::pane::{LIMIT, Pane, texts};

const SECRET: &str = "hunter2";
const INTERRUPTED: i32 = 130;
const KILLED: i32 = 137;
const AGAIN: Duration = Duration::from_secs(2);
const ROWS: usize = 10_000;
const NO_HISTORY: &str = "HISTSIZE=0";

pub fn commands(pane: &Pane) -> Vec<Block> {
    let terminal = pane.terminal.lock();
    let blocks = terminal.blocks().iter();
    blocks
        .filter(|block| block.info.kind == BlockKind::Command)
        .cloned()
        .collect()
}

pub fn exit_of(pane: &Pane, text: &str) -> Option<i32> {
    let before = commands(pane).len();
    pane.run(text);
    let all = commands(pane);
    assert_eq!(all.len(), before + 1, "{text:?} gave {}", pane.shown());
    assert_eq!(all[before].info.command, text);
    all[before].info.exit
}

pub fn latest(pane: &Pane, kind: MarkerKind) -> ShellMarker {
    let begun = Instant::now();
    loop {
        let markers = pane.terminal.lock().take_markers();
        if let Some(last) = markers.into_iter().rfind(|marker| marker.kind == kind) {
            return last;
        }
        assert!(
            begun.elapsed() < LIMIT,
            "no {kind:?} came: {}",
            pane.shown()
        );
        thread::sleep(Duration::from_millis(5));
    }
}

fn is_modern(pane: &Pane) -> bool {
    pane.answer("echo ${BASH_VERSINFO[0]}") != "3"
}

fn names(pane: &Pane) -> ShellMetadata {
    ShellMetadata::parse(&latest(pane, MarkerKind::Metadata).payload)
}

#[test]
fn every_kind_of_end_gives_its_own_code() {
    let pane = Start::new().open();
    let cases = [
        ("true", 0),
        ("false", 1),
        ("(exit 3)", 3),
        ("echo after a failure", 0),
        ("echo $?", 0),
        ("nosuchcommand", 127),
        ("cat nofile", 1),
        ("sh -c 'exit 7'; echo last one worked", 0),
        ("false | true", 0),
        ("true | false", 1),
        ("! true", 1),
        ("[ 1 = 2 ]", 1),
        ("sh -c 'kill -9 $$'", KILLED),
        ("sh -c 'exit 255'", 255),
        ("x=1", 0),
        ("x=$(false)", 1),
        ("echo \"x is $x\"", 0),
        ("git nosuch", 1),
        ("git -C /nofile status 2>/dev/null", 128),
        ("true", 0),
    ];
    let wrong: Vec<String> = cases
        .iter()
        .filter_map(|(text, code)| {
            let found = exit_of(&pane, text);
            (found != Some(*code)).then(|| format!("{text}: {found:?} instead of {code}"))
        })
        .collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
    pane.gives("(exit 4)", &[], 4);
    pane.gives("echo $?", &["4"], 0);
    let refused = exit_of(&pane, "fi");
    assert!(refused.is_some_and(|code| code != 0), "{refused:?}");
    pane.gives("true", &[], 0);
}

#[test]
fn every_text_arrives_whole_and_runs_once() {
    let pane = Start::new().open();
    pane.gives(
        "cat <<'EOF'\n first $x\n\n  \"second\"\nEOF",
        &[" first $x", "", "  \"second\""],
        0,
    );
    pane.gives("add() {\n  echo $(($1 + $2))\n}\nadd 2 3", &["5"], 0);
    pane.gives("echo one\necho two", &["one", "two"], 0);
    pane.gives("echo 'ñandú é 漢字 🙂'", &["ñandú é 漢字 🙂"], 0);
    pane.gives("echo '~ $x \\ ` ! \"'", &["~ $x \\ ` ! \""], 0);
    pane.gives("echo 'a\tb'", &["a\t      b"], 0);
    pane.gives(
        &format!("echo {}", "x".repeat(4_000)),
        &[&"x".repeat(4_000)],
        0,
    );
    let long = format!("x='{}'; echo ${{#x}}", "ñ".repeat(100_000));
    pane.gives(&long, &["100000"], 0);
    pane.gives("for n in 1 2; do\n  echo $n\ndone\nfalse", &["1", "2"], 1);
    pane.gives(
        "echo \"$0 $# $1\"\necho end",
        &[&format!("{} 0", pane.answer("echo $0")), "end"],
        0,
    );
    pane.gives("echo a line\ncd /\npwd", &["a line", "/"], 0);
    assert_eq!(pane.answer("history | grep -c ñandú"), "2");
}

#[test]
fn what_a_command_leaves_for_the_next_one_is_still_there() {
    let pane = Start::with("trap 'seen=$BASH_COMMAND' DEBUG").open();
    let matched = "[[ abc123 =~ ([0-9]+) ]]";
    let show = "echo \"got ${BASH_REMATCH[1]}\"";
    pane.gives(&format!("{matched} && {show}"), &["got 123"], 0);
    pane.gives("[[ abc123 =~ ([a-z]+) ]]", &[], 0);
    pane.gives(show, &["got abc"], 0);
    pane.gives(&format!("{matched}\n{show}"), &["got 123"], 0);
    pane.gives(
        "touch a.txt b.txt; for f in *.txt; do [[ $f =~ ^(.*)\\.txt$ ]] && mv \"$f\" \"${BASH_REMATCH[1]}.md\"; done; echo *.md",
        &["a.md b.md"],
        0,
    );
    pane.gives("read <<< mine", &[], 0);
    pane.gives("echo $REPLY; echo \"$_\"", &["mine", "mine"], 0);
    if is_modern(&pane) {
        pane.gives("false | true; echo ${PIPESTATUS[*]}", &["1 0"], 0);
    }
    pane.gives("(exit 4)", &[], 4);
    pane.gives("echo $?\necho two", &["4", "two"], 0);
    pane.gives(": one\necho \"$seen\"", &["echo \"$seen\""], 0);
    pane.gives("trap 'mine=$BASH_COMMAND' DEBUG", &[], 0);
    pane.gives(":\ntrue", &[], 0);
    pane.gives("trap -p DEBUG", &["trap -- 'mine=$BASH_COMMAND' DEBUG"], 0);
    pane.gives("(exit 3)", &[], 3);
}

#[test]
fn a_line_counts_as_read_before_it_runs() {
    let pane = Start::new().open();
    if !is_modern(&pane) {
        println!("not run, this bash has no PS0");
        return;
    }
    for text in ["(sleep 2)", "sleep 2", "( sleep 1\nsleep 1 )"] {
        let before = pane.count();
        pane.terminal.lock().take_markers();
        pane.submit(text);
        latest(&pane, MarkerKind::LineTaken);
        assert_eq!(pane.count(), before, "{text}: {}", pane.shown());
        pane.finish(before);
    }
    pane.gives("echo \"[$PS1$PS2]\"", &["[]"], 0);
}

#[test]
fn ten_thousand_lines_and_a_last_one_without_its_end_are_kept() {
    let pane = Start::new().open();
    let blocks = pane.run(&format!("seq {ROWS}"));
    let wanted: Vec<String> = (1..=ROWS).map(|row| row.to_string()).collect();
    let found = texts(&blocks[0]);
    assert!(
        found == wanted,
        "{} lines, first {:?}",
        found.len(),
        found.first()
    );
    pane.gives("printf 'no end'", &["no end"], 0);
    pane.gives("printf 'one\\ntwo'", &["one", "two"], 0);
    pane.gives("printf ''", &[], 0);
    pane.gives("printf 'a\\n\\nb\\n'", &["a", "", "b"], 0);
    let plain = pane.run("echo red and plain");
    let red = pane.run("printf '\\033[31mred\\033[0m and plain\\n'");
    assert_eq!(texts(&red[0]), texts(&plain[0]));
    assert_ne!(red[0].lines, plain[0].lines);
    pane.gives("printf 'step 1\\rstep 2\\n'", &["step 2"], 0);
}

#[test]
fn text_typed_while_a_command_runs_is_not_output() {
    let pane = Start::new().open();
    let empty = pane.screen();
    for text in ["sleep 2", "for n in $(seq 60); do sleep 0.01; done"] {
        pane.submit(text);
        pane.running();
        pane.terminal.lock().take_markers();
        for letter in "typed ñ ahead".chars() {
            pane.press(letter.to_string().as_bytes());
            thread::sleep(Duration::from_millis(20));
        }
        pane.wait("the prompt", Terminal::editing);
        assert_eq!(
            latest(&pane, MarkerKind::EditorReady).text(),
            "typed ñ ahead",
            "{text}"
        );
        assert_eq!(pane.screen(), empty, "{text}");
    }
    pane.gives("echo next", &["next"], 0);
}

#[test]
fn what_a_command_writes_to_a_file_is_all_the_file_gets() {
    let pane = Start::new().open();
    for text in [
        "{ echo a; echo b; } > saved",
        "for name in a b; do echo $name; done > saved",
        "if true; then printf 'a\nb\n'; fi > saved",
        "exec > saved; echo a; echo b; exec > /dev/tty",
        "exec > saved\n\necho a; echo b",
    ] {
        pane.gives(text, &[], 0);
        pane.gives("exec > /dev/tty", &[], 0);
        pane.gives("cat saved", &["a", "b"], 0);
        pane.gives("echo $(wc -c < saved)", &["4"], 0);
    }
    pane.run("exec 2> saved");
    pane.gives("(exit 3)", &[], 3);
    pane.gives("echo fine", &["fine"], 0);
    pane.run("exec 2> /dev/tty");
    pane.gives("grep -c 7777 saved", &["0"], 1);
}

#[test]
fn a_slow_start_shows_its_text_and_keeps_it() {
    let pane = Start::with("echo loading; sleep 3").launch();
    pane.wait("the text of the start", |terminal| {
        terminal.phase() == Some(Phase::Starting) && terminal.live_lines() == ["loading"]
    });
    pane.wait("the first prompt", Terminal::editing);
    assert_eq!(texts(&pane.terminal.lock().blocks()[0]), ["loading"]);
    pane.gives("echo first", &["first"], 0);
    assert_eq!(pane.count(), 2, "{}", pane.shown());
}

#[test]
fn no_startup_file_takes_codes_or_blocks_away() {
    let git_prompt = "__git_ps1() { git rev-parse --abbrev-ref HEAD 2>/dev/null; git config --get x; sleep 0.2; printf ' (main)'; }";
    let slow = format!("{git_prompt}; PS1='\\w$(__git_ps1)\\$ '");
    let command = format!("{git_prompt}; PROMPT_COMMAND='PS1=\"$(__git_ps1) \"'");
    for profile in [
        "",
        "PROMPT_COMMAND='true; false'",
        "PROMPT_COMMAND='printf \"\\033]0;a title\\007\";'",
        "PROMPT_COMMAND=$'echo noise\\necho more'",
        "PROMPT_COMMAND=(false 'true; false' 'echo noise')",
        "PROMPT_COMMAND=([3]=false [7]=true)",
        "PROMPT_COMMAND=(false)",
        "PROMPT_COMMAND=()",
        "PROMPT_COMMAND=true; PROMPT_COMMAND+=(false)",
        &slow,
        &command,
        "PS0='\\e[0m'",
        "PS1=$'\\\\[\\\\e]133;A\\\\a\\\\]two\\nlines '; PS2='... '",
        "set -o vi",
        "set -u",
        "set -e",
        "set -euo pipefail",
        "set -o noclobber",
        "set -o ignoreeof",
        "shopt -s nullglob extglob autocd checkwinsize",
        "HISTCONTROL=ignoreboth:erasedups; HISTTIMEFORMAT='%F %T '; shopt -s histappend; PROMPT_COMMAND='history -a'",
        "unset HISTFILE",
        NO_HISTORY,
        "IFS=:",
        "trap 'x=1' DEBUG",
        "trap 'x=1' RETURN; set -o functrace",
        "alias echo='echo' printf='printf %s' history=true local=true read=false",
        "printf() { command printf \"$@\"; }; read() { builtin read \"$@\"; }",
        "bind 'set editing-mode vi'; bind '\"\\C-u\": self-insert'",
        "bind '\"\\e\": self-insert'; bind 'set keyseq-timeout 1'",
        "stty -echo",
        "false; nosuchcommand; return 3",
        "if then fi",
        "echo half; echo 'unfinished",
    ] {
        println!("{profile}");
        let pane = Start::with(profile).open();
        if profile == NO_HISTORY && !is_modern(&pane) {
            continue;
        }
        let before = commands(&pane).len();
        let mut codes = vec![exit_of(&pane, "(exit 3)")];
        pane.run("/bin/echo hi");
        let output = commands(&pane).split_off(before + 1);
        codes.push(exit_of(&pane, "(exit 4)"));
        let again = if is_modern(&pane) {
            "(exit 4)"
        } else {
            "( exit 4)"
        };
        codes.push(exit_of(&pane, again));
        codes.push(exit_of(&pane, ":\n(exit 5)"));
        assert_eq!(codes, [3, 4, 4, 5].map(Some), "{profile}: {}", pane.shown());
        assert_eq!(texts(&output[0]), ["hi"], "{profile}");
        assert_eq!(output[0].info.exit, Some(0), "{profile}");
        assert_eq!(commands(&pane).len(), before + 6, "{profile}");
    }
}

#[test]
fn a_shell_told_to_end_at_the_first_error_stays_open() {
    let pane = Start::new().open();
    for text in ["set -e", "set -eu\ntrue"] {
        pane.gives(text, &[], 0);
        pane.gives("(exit 3)", &[], 3);
        pane.gives("nosuchcommand 2>/dev/null", &[], 127);
        pane.gives("echo fine", &["fine"], 0);
    }
    pane.gives("(set -e; false; echo never)", &[], 1);
}

#[test]
fn both_usual_startup_files_are_read_once() {
    let mut start = Start::with("echo profile >> ~/seen; . ~/.bashrc");
    start.files = &[(".bashrc", "echo rc >> ~/seen; alias hey='echo from the rc'")];
    let pane = start.open();
    pane.gives("cat ~/seen", &["profile", "rc"], 0);
    pane.gives("hey", &["from the rc"], 0);
    pane.gives("(exit 3)", &[], 3);
}

#[test]
fn a_prompt_replaced_later_leaves_at_most_one_command_without_its_code() {
    let mut start = Start::with(". ~/.bashrc");
    start.files = &[(
        ".bashrc",
        "PROMPT_COMMAND='echo again >/dev/null'; PS1='mine> '",
    )];
    let pane = start.open();
    for text in [". ~/.bashrc", ". ~/.bash_profile", "source ~/.bashrc; true"] {
        assert_eq!(exit_of(&pane, text), Some(0), "{text}");
        assert_eq!(exit_of(&pane, "(exit 3)"), Some(3), "{text}");
    }
    for text in [
        "PROMPT_COMMAND=true",
        "unset PROMPT_COMMAND",
        "PROMPT_COMMAND=(true false)",
    ] {
        pane.submit(text);
        thread::sleep(Duration::from_secs(1));
        pane.press(b"true\r");
        pane.wait("the prompt after a line typed by hand", Terminal::editing);
        assert_eq!(exit_of(&pane, "(exit 3)"), Some(3), "{text}");
        pane.gives("echo fine", &["fine"], 0);
    }
}

#[test]
fn a_submission_from_vi_command_mode_replaces_what_was_typed() {
    let pane = Start::with("set -o vi").open();
    for _ in 0..10 {
        pane.wait_for_line_editor();
        pane.press(b"zz");
        pane.press(b"\x1b");
        thread::sleep(Duration::from_millis(600));
        pane.gives("echo vi", &["vi"], 0);
    }
}

#[test]
fn ctrl_c_ends_a_program_a_loop_and_a_list() {
    let pane = Start::new().open();
    let modern = is_modern(&pane);
    for text in [
        "sleep 30",
        "while :; do sleep 0.1; done",
        "sleep 30; echo never",
    ] {
        let before = pane.count();
        pane.submit(text);
        pane.running();
        let mut pressed = 0;
        while pressed == 0 || !pane.holds(AGAIN, Terminal::editing) {
            assert!(pressed < 5, "{text} goes on: {}", pane.shown());
            thread::sleep(Duration::from_millis(500));
            pane.press(b"\x03");
            pressed += 1;
        }
        println!("{text} ended after Ctrl+C was pressed {pressed} times");
        let blocks = pane.finish(before);
        let code = blocks[0].info.exit;
        assert!(code == Some(INTERRUPTED) || !modern, "{text}: {code:?}");
        assert!(!modern || !texts(&blocks[0]).contains(&"never"), "{text}");
    }
    pane.gives("echo alive", &["alive"], 0);
}

#[test]
fn clear_empties_the_pane_and_both_screens() {
    let pane = Start::new().open();
    let modern = is_modern(&pane);
    for text in ["clear", "clear; true"] {
        pane.run("echo before");
        pane.submit(text);
        pane.wait("an empty pane", |terminal| {
            let mut blocks = terminal.blocks().iter();
            terminal.editing() && blocks.all(|block| !modern && texts(block).is_empty())
        });
        assert!(pane.screen().iter().all(String::is_empty));
        assert_eq!(pane.terminal.lock().cursor_position().row, 0);
        pane.gives("echo after", &["after"], 0);
    }
}

#[test]
fn a_killed_full_screen_program_leaves_a_usable_prompt() {
    let pane = Start::new().open();
    let modes = "\\033[?1049h\\033[?1000h\\033[?1006h\\033[?1h\\033[?25l\\033[2Jinside";
    pane.gives(
        &format!("sh -c 'echo before; printf \"{modes}\"; kill -9 $$'"),
        &["before"],
        KILLED,
    );
    let modes = pane.terminal.lock().modes();
    assert!(!modes.alt_screen && !modes.mouse.any() && !modes.app_cursor);
    assert!(pane.screen().iter().all(String::is_empty));
    pane.gives("echo after", &["after"], 0);
}

#[test]
fn resizes_while_a_command_prints_lose_and_repeat_no_line() {
    let pane = Start::new().open();
    let before = pane.count();
    pane.submit(
        "sh -c 'for n in $(seq 400); do echo \"line $n\"; [ $((n % 10)) = 0 ] && sleep 0.05; done; true'",
    );
    pane.running();
    for size in [
        (100, 45),
        (100, 12),
        (140, 24),
        (60, 24),
        (100, 30),
        (90, 50),
        (100, 30),
    ] {
        thread::sleep(Duration::from_millis(200));
        pane.resize(size);
    }
    let blocks = pane.finish(before);
    let wanted: Vec<String> = (1..=400).map(|number| format!("line {number}")).collect();
    assert_eq!(texts(&blocks[0]), wanted);
    pane.gives("echo after", &["after"], 0);
}

#[test]
fn a_given_up_question_for_a_password_gives_nothing_back() {
    let pane = Start::new().open();
    for text in [
        "read -s -t 1 x",
        "read -s -t 1 x; echo gave up",
        "read -r -s -p 'word: ' -t 1 x || echo gave up",
        "{ read -s -t 1 x; echo gave up; } > /dev/null",
        "if ! read -s -t 1 x; then echo gave up; fi",
        "until read -t 1 -rs x || (( ++tries > 1 )); do :; done",
        "read -s -t 1 x\necho gave up",
        "! read -s -t 1 x\ntrue",
        "read -s -n 20 -t 1 x",
    ] {
        let before = pane.count();
        pane.submit(text);
        pane.running();
        thread::sleep(Duration::from_millis(400));
        pane.terminal.lock().take_markers();
        pane.press(SECRET.as_bytes());
        let blocks = pane.finish(before);
        let shown = texts(&blocks[0]).concat();
        assert!(!shown.contains(SECRET), "{text}: {shown}");
        let back = latest(&pane, MarkerKind::EditorReady).text();
        assert!(back.is_empty(), "{text}: {back:?}");
    }
    let before = pane.count();
    pane.submit("read -s x; echo ${#x}");
    pane.running();
    thread::sleep(Duration::from_millis(400));
    pane.press(format!("{SECRET}\r").as_bytes());
    assert_eq!(texts(&pane.finish(before)[0]).concat(), "7");
    assert_eq!(latest(&pane, MarkerKind::EditorReady).text(), "");
}

#[test]
fn the_shell_tells_its_names_and_keeps_rustles_own_to_itself() {
    let mut start = Start::with("hello() { echo hi; }; alias hey='hello there'");
    start.env = &[("USERS_OWN", "1")];
    let pane = start.open();
    let markers = pane.terminal.lock().take_markers();
    let first = |kind: MarkerKind| {
        let mut found = markers.iter().filter(|marker| marker.kind == kind);
        found.next().unwrap()
    };
    assert!(first(MarkerKind::Ready).text().starts_with("bash "));
    let told = ShellMetadata::parse(&first(MarkerKind::Metadata).payload);
    assert_eq!(
        told.functions
            .iter()
            .filter(|name| *name == "hello")
            .count(),
        1
    );
    assert!(!told.functions.iter().any(|name| name.contains("rustle")));
    assert!(told.aliases.contains(&("hey".into(), "hello there".into())));
    assert!(told.builtins.contains(&"cd".to_string()));
    assert!(told.reserved.contains(&"while".to_string()));
    assert!(told.history_file.ends_with("/.bash_history"));
    pane.run("echo same names");
    pane.run("PATH=$PATH:/opt/new");
    assert!(names(&pane).path.ends_with(":/opt/new"));
    pane.gives("env | grep ^RUSTLE", &[], 1);
    pane.gives("set | grep ^RUSTLE", &[], 1);
    pane.gives("env | grep -c USERS_OWN", &["1"], 0);
}

#[test]
fn history_follows_the_rules_of_bash_and_reaches_its_file() {
    let mut start = Start::with("HISTCONTROL=ignorespace");
    start.files = &[(".bash_history", "echo from before\n")];
    let pane = start.open();
    pane.gives(" echo not kept", &["not kept"], 0);
    pane.gives("echo kept", &["kept"], 0);
    pane.gives("echo one\necho two", &["one", "two"], 0);
    pane.gives("history | grep -c 'not kept$'", &["0"], 1);
    pane.gives("fc -ln 1 1 | tr -d '\\t'", &[" echo from before"], 0);
    let home = pane.scratch.join("casa de Ana Ñandú");
    pane.submit("exit 5");
    let begun = Instant::now();
    let mut saved = String::new();
    while !saved.contains("exit 5") {
        assert!(begun.elapsed() < LIMIT, "{saved:?}");
        thread::sleep(Duration::from_millis(50));
        saved = std::fs::read_to_string(home.join(".bash_history")).unwrap();
    }
    assert!(saved.contains("echo from before\necho kept\necho one\necho two\n"));
    assert!(!saved.contains("\n echo not kept"));
}

#[test]
fn a_missing_script_and_a_start_that_runs_something_else_are_plain_terminals() {
    let mut missing = Start::new();
    missing.script = false;
    let other = Start::with("export PS1='other$ '; exec bash --norc -i");
    for start in [missing, other] {
        let pane = start.launch();
        pane.wait("a prompt", |terminal| {
            let lines = terminal.live_lines();
            lines.last().is_some_and(|line| line.ends_with('$'))
        });
        assert_eq!(pane.terminal.lock().phase(), Some(Phase::Starting));
        pane.press(b"echo cla''ssic\r");
        pane.wait("the answer", |terminal| {
            terminal.live_lines().iter().any(|line| line == "classic")
        });
    }
}

#[test]
fn aliases_come_from_their_file_and_follow_it() {
    let folder = std::env::temp_dir().join(format!("rustle aliases ñ {}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("aliases.bash");
    std::fs::write(&file, "alias hey='echo one'\n").unwrap();
    let mut start = Start::new();
    start.aliases = Some(file.clone());
    let pane = start.open();
    let modern = is_modern(&pane);
    let save = |text: &str| {
        std::fs::write(&file, text).unwrap();
        if !modern {
            pane.run("true");
        }
    };
    pane.gives("hey", &["one"], 0);
    save("alias hey='echo two'\nalias more='echo ñ'\n");
    pane.gives("hey", &["two"], 0);
    pane.gives("more", &["ñ"], 0);
    if modern {
        save("alias hey='echo\n");
        pane.gives("hey", &["two"], 0);
    }
    save("");
    pane.gives("alias hey 2>/dev/null", &[], 1);
    std::fs::remove_dir_all(&folder).unwrap();
}
