#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rustle_alias::{
    FsError, RcRemoval, RcShell, RcState, RcTarget, Refusal, StartupError, StartupFs, StartupText,
    loader_line, remove_startup_lines, set_startup, startup_status, startup_targets,
};

const SHELLS: [RcShell; 3] = [
    RcShell::PowerShell,
    RcShell::WindowsPowerShell,
    RcShell::GitBash,
];

#[derive(Default)]
struct MemoryFs {
    files: RefCell<HashMap<PathBuf, Vec<u8>>>,
    writes: RefCell<usize>,
    refused: RefCell<HashMap<PathBuf, (Refusal, usize)>>,
}

impl MemoryFs {
    fn put(&self, path: &Path, bytes: &[u8]) {
        let mut files = self.files.borrow_mut();
        files.insert(path.to_path_buf(), bytes.to_vec());
    }

    fn refuse(&self, path: &Path, refusal: Refusal, after: usize) {
        let mut refused = self.refused.borrow_mut();
        refused.insert(path.to_path_buf(), (refusal, after));
    }
}

impl StartupFs for MemoryFs {
    fn read_bytes(&self, path: &Path) -> Result<Option<Vec<u8>>, StartupError> {
        match self.refused.borrow_mut().get_mut(path) {
            Some((refusal, 0)) => return Err(StartupError::Refused(*refusal)),
            Some((_, reads)) => *reads -= 1,
            None => {}
        }
        Ok(self.files.borrow().get(path).cloned())
    }

    fn write_bytes(&self, path: &Path, bytes: &[u8]) -> Result<(), FsError> {
        *self.writes.borrow_mut() += 1;
        self.put(path, bytes);
        Ok(())
    }
}

fn utf16(text: &str) -> Vec<u8> {
    [0xff, 0xfe]
        .into_iter()
        .chain(text.encode_utf16().flat_map(u16::to_le_bytes))
        .collect()
}

fn windows_1252(text: &str) -> Vec<u8> {
    text.chars()
        .map(|letter| u8::try_from(u32::from(letter)).unwrap())
        .collect()
}

fn utf8_with_mark(text: &str) -> Vec<u8> {
    [b"\xef\xbb\xbf", text.as_bytes()].concat()
}

fn encodings(text: &str) -> [(&'static str, Vec<u8>); 4] {
    [
        ("UTF-8", text.as_bytes().to_vec()),
        ("UTF-8 with BOM", utf8_with_mark(text)),
        ("UTF-16 LE", utf16(text)),
        ("Windows-1252", windows_1252(text)),
    ]
}

fn target(shell: RcShell) -> RcTarget {
    RcTarget {
        shell,
        path: PathBuf::from("/copies/profile"),
    }
}

#[test]
fn adding_and_removing_the_line_gives_back_the_same_bytes() {
    let texts = [
        "",
        "\n",
        "\r\n",
        "# café ñ",
        "function prompt { 'é> ' }\r\nSet-Alias g git\r\n",
        "function prompt { 'é> ' }\r\nSet-Alias g git",
        "export PS1='ñ '\nalias g=git\n",
        "export PS1='ñ '\nalias g=git",
        "mixed\r\nlines\nhere\r\n\r\n",
        "mixed\r\nlines\nhere",
        "two\n\n\n",
        "blank at the end\r\n\r\n   ",
        "\r",
        "a\r",
        "a\nb\r",
        "a\r\nb\r",
        "old\rmac\rfile\r",
    ];
    let mut checked = 0;
    for shell in SHELLS {
        let line = loader_line(shell, None);
        for text in texts {
            for (encoding, bytes) in encodings(text) {
                let fs = MemoryFs::default();
                let target = target(shell);
                fs.put(&target.path, &bytes);
                let state = || startup_status(&fs, &target).unwrap().state;
                assert_eq!(state(), RcState::Absent);
                set_startup(&fs, &target, Some(&line)).unwrap();
                assert_eq!(state(), RcState::Installed, "{encoding} {text:?}");
                let changed = fs.read_bytes(&target.path).unwrap().unwrap();
                assert!(changed.starts_with(&bytes), "{encoding} {text:?}");
                set_startup(&fs, &target, Some(&line)).unwrap();
                assert_eq!(*fs.writes.borrow(), 1);
                set_startup(&fs, &target, None).unwrap();
                let back = fs.read_bytes(&target.path).unwrap().unwrap();
                assert_eq!(back, bytes, "{encoding} {text:?}");
                checked += 1;
            }
        }
    }
    assert_eq!(checked, 204);
}

#[test]
fn the_line_is_written_as_the_rest_of_the_file() {
    let line = loader_line(RcShell::PowerShell, None);
    let with = |bytes: &[u8], shell| StartupText::new(bytes).unwrap().with_line(&line, shell);
    let powershell = RcShell::PowerShell;
    assert_eq!(
        with(b"a\r\n", powershell),
        format!("a\r\n{line}\r\n").into_bytes()
    );
    assert_eq!(
        with(b"a\nb", powershell),
        format!("a\nb\n{line} (after a new line)\n").into_bytes()
    );
    assert_eq!(
        with(b"a", powershell),
        format!("a\r\n{line} (after a new line)\r\n").into_bytes()
    );
    assert_eq!(
        with(b"", RcShell::GitBash),
        format!("{line}\n").into_bytes()
    );
    assert_eq!(
        with(&utf16("a\r\n"), powershell),
        utf16(&format!("a\r\n{line}\r\n"))
    );
}

#[test]
fn what_was_written_after_the_line_stays() {
    let shell = RcShell::WindowsPowerShell;
    let line = loader_line(shell, None);
    for before in ["a\r\n", "a"] {
        let bytes = StartupText::new(before.as_bytes())
            .unwrap()
            .with_line(&line, shell);
        let later = [bytes.as_slice(), b"\r\n$x = 1\r\n"].concat();
        let left = StartupText::new(&later).unwrap().without_line(shell);
        let left = String::from_utf8(left).unwrap();
        assert!(!left.contains("aliases"), "{left:?}");
        assert!(left.starts_with("a\r\n") && left.ends_with("$x = 1\r\n"));
    }
}

#[test]
fn what_another_program_writes_right_behind_the_line_is_kept() {
    let added = "export PATH=$PATH:/x\n";
    let mut checked = 0;
    for shell in SHELLS {
        let line = loader_line(shell, None);
        for before in ["", "a", "a\n", "a\nb", "a\r\nb", "a\r"] {
            let more = encodings(added).into_iter();
            for ((encoding, bytes), (_, more)) in encodings(before).into_iter().zip(more) {
                let mark = encodings("").map(|(_, mark)| mark);
                let more = mark.iter().fold(more.as_slice(), |more, mark| {
                    more.strip_prefix(mark.as_slice()).unwrap_or(more)
                });
                let with = StartupText::new(&bytes).unwrap().with_line(&line, shell);
                let later = [with.as_slice(), more].concat();
                let left = StartupText::new(&later).unwrap().without_line(shell);
                assert!(left.starts_with(&bytes), "{encoding} {before:?}");
                assert!(left.ends_with(more), "{encoding} {before:?}");
                let between = &left[bytes.len()..left.len() - more.len()];
                let between: Vec<u8> = between.iter().copied().filter(|byte| *byte != 0).collect();
                let wanted: &[&[u8]] = match before.is_empty() || before.ends_with('\n') {
                    true => &[b""],
                    false => &[b"\n", b"\r\n"],
                };
                assert!(
                    wanted.contains(&between.as_slice()),
                    "{encoding} {before:?}"
                );
                checked += 1;
            }
        }
    }
    assert_eq!(checked, 72);
}

#[test]
fn only_rustles_part_of_its_line_goes_out() {
    let shell = RcShell::GitBash;
    let line = loader_line(shell, None);
    let without = |text: &str| {
        let left = StartupText::new(text.as_bytes())
            .unwrap()
            .without_line(shell);
        String::from_utf8(left).unwrap()
    };
    let ended = " (after a new line)";
    for (text, left) in [
        (format!("a\n{line}export B=1\nc\n"), "a\nexport B=1\nc\n"),
        (format!("a\n{line}{ended}export B=1"), "a\nexport B=1"),
        (format!("a\n{line}{ended}"), "a"),
        (format!("a\n{line}{ended}\nb"), "a\nb"),
        (format!("a\n{line}  \nb\n"), "a\nb\n"),
        (format!("{line}{ended}\n"), ""),
        (format!("a\n{line}alias ñ=x\n"), "a\nalias ñ=x\n"),
        (
            format!("a\n{line} do not touch\n"),
            "a\n# rustle-aliases do not touch\n",
        ),
    ] {
        assert_eq!(without(&text), left, "{text:?}");
    }
}

#[test]
fn a_line_of_the_users_own_and_one_of_a_mac_are_told_apart() {
    let state = |text: &str, shell| StartupText::new(text.as_bytes()).unwrap().state(shell);
    let own = ". \"$env:LOCALAPPDATA\\Rustle\\aliases\\aliases.ps1\"\r\n";
    assert_eq!(state(own, RcShell::PowerShell), RcState::Manual);
    assert_eq!(
        state(&format!("  # {own}"), RcShell::PowerShell),
        RcState::Absent
    );
    let mac = "[ -f \"$HOME/.config/rustle/aliases.sh\" ] && . \"$HOME/.config/rustle/aliases.sh\" # rustle-aliases\n";
    assert_eq!(state(mac, RcShell::GitBash), RcState::Absent);
    let text = StartupText::new(mac.as_bytes()).unwrap();
    assert_eq!(text.without_line(RcShell::GitBash), mac.as_bytes());
}

#[test]
fn an_encoding_rustle_cannot_keep_is_refused() {
    let shell = RcShell::PowerShell;
    let line = loader_line(shell, None);
    for bytes in [
        &b"\xfe\xff\0a"[..],
        b"\xff\xfe\0\0a\0\0\0",
        b"a\0b\0",
        b"\xff\xfea",
    ] {
        let fs = MemoryFs::default();
        let target = target(shell);
        fs.put(&target.path, bytes);
        assert_eq!(
            startup_status(&fs, &target).unwrap().state,
            RcState::Refused(Refusal::Encoding)
        );
        assert_eq!(
            set_startup(&fs, &target, Some(&line)),
            Err(StartupError::Refused(Refusal::Encoding))
        );
        assert_eq!(*fs.writes.borrow(), 0);
    }
}

#[test]
fn the_line_names_the_usual_folder_through_a_variable_and_is_ascii() {
    for shell in SHELLS {
        let line = loader_line(shell, None);
        assert!(line.is_ascii() && line.contains("LOCALAPPDATA"), "{line}");
        assert!(line.ends_with(" # rustle-aliases"));
        let folder = Path::new(r"C:\test\Rustle\aliases");
        assert!(!loader_line(shell, Some(folder)).contains("LOCALAPPDATA"));
    }
    assert_eq!(
        loader_line(RcShell::GitBash, Some(Path::new(r"C:\a b\Rustle"))),
        "[ -f \"C:/a b/Rustle/aliases.bash\" ] && . \"C:/a b/Rustle/aliases.bash\" # rustle-aliases"
    );
}

#[test]
fn git_bash_gets_the_line_in_the_file_it_reads() {
    let (documents, home) = (Path::new("/docs"), Path::new("/home"));
    let bash = |fs: &MemoryFs| startup_targets(fs, documents, home)[2].path.clone();
    let fs = MemoryFs::default();
    let targets = startup_targets(&fs, documents, home);
    assert_eq!(targets.map(|target| target.shell), SHELLS);
    assert_eq!(
        startup_status(&fs, &startup_targets(&fs, documents, home)[0])
            .unwrap()
            .state,
        RcState::Missing
    );
    assert_eq!(bash(&fs), home.join(".bashrc"));
    fs.put(&home.join(".profile"), b"export A=1\n");
    assert_eq!(bash(&fs), home.join(".profile"));
    fs.put(&home.join(".bash_profile"), b". ~/.bashrc\n");
    assert_eq!(bash(&fs), home.join(".bashrc"));
}

#[test]
fn a_login_file_rustle_cannot_read_is_shown_and_not_replaced_by_another() {
    let (documents, home) = (Path::new("/docs"), Path::new("/home"));
    for refusal in [Refusal::Link, Refusal::ReadOnly, Refusal::Unanswered] {
        for name in [".bash_profile", ".profile"] {
            let fs = MemoryFs::default();
            fs.put(&home.join(".bashrc"), b"export A=1\n");
            fs.refuse(&home.join(name), refusal, 0);
            let [_, _, bash] = startup_targets(&fs, documents, home);
            assert_eq!(bash.path, home.join(name));
            let status = startup_status(&fs, &bash).unwrap();
            assert_eq!(status.state, RcState::Refused(refusal));
            assert_eq!(*fs.writes.borrow(), 0);
        }
    }
}

#[test]
fn a_purge_says_so_when_a_file_stops_answering_before_the_line_is_out() {
    let fs = MemoryFs::default();
    let target = target(RcShell::PowerShell);
    let line = loader_line(target.shell, None);
    set_startup(&fs, &target, Some(&line)).unwrap();
    let with = fs.read_bytes(&target.path).unwrap();
    fs.refuse(&target.path, Refusal::Unanswered, 1);
    assert_eq!(
        remove_startup_lines(&fs, std::slice::from_ref(&target)),
        [RcRemoval::Refused(target.path.clone(), Refusal::Unanswered)]
    );
    assert_eq!(fs.files.borrow().get(&target.path), with.as_ref());
}

#[test]
fn a_purge_takes_out_only_its_own_lines() {
    let fs = MemoryFs::default();
    let targets = startup_targets(&fs, Path::new("/docs"), Path::new("/home"));
    let line = loader_line(RcShell::PowerShell, None);
    fs.put(&targets[0].path, b"mine\r\n");
    set_startup(&fs, &targets[0], Some(&line)).unwrap();
    let own = b". ~/AppData/Local/Rustle/aliases/aliases.ps1\n";
    fs.put(&targets[1].path, own);
    fs.put(&targets[2].path, b"\xfe\xff\0a");
    assert_eq!(
        remove_startup_lines(&fs, &targets),
        [
            RcRemoval::Removed(targets[0].path.clone()),
            RcRemoval::KeptManual(targets[1].path.clone()),
        ]
    );
    let read = |target: &RcTarget| fs.read_bytes(&target.path).unwrap().unwrap();
    assert_eq!(read(&targets[0]), b"mine\r\n");
    assert_eq!(read(&targets[1]), own);
}
