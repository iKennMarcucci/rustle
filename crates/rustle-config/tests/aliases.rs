#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rustle_alias::{
    Alias, AliasDocument, AliasFs, AliasShell, Creation, FsError, FsErrorKind, Managed, Problem,
    SaveError, WindowsAliases,
};
use rustle_config::TomlAliases;

const HOME: &str = "/home/k";
const STATE: &str = "/state";
const MAC: &str = "/home/k/.config/rustle/aliases.sh";
const SOURCE: &str = "/home/k/.config/rustle/aliases.toml";
const POWERSHELL: &str = "/state/aliases/aliases.ps1";
const BASH: &str = "/state/aliases/aliases.bash";
const MAC_TEXT: &str = "# Rustle aliases.\r\n\r\n# Short status\r\nalias gs='git status'\r\nexport A=1\r\nalias ll='ls -la'\r\n";

#[derive(Default)]
struct MemoryFs {
    files: RefCell<HashMap<PathBuf, String>>,
    writes: RefCell<Vec<PathBuf>>,
    unreadable: RefCell<Vec<PathBuf>>,
    locked: RefCell<Vec<PathBuf>>,
}

impl MemoryFs {
    fn with(files: &[(&str, &str)]) -> Self {
        let fs = Self::default();
        for (path, text) in files {
            let text = (*text).to_string();
            fs.files.borrow_mut().insert(PathBuf::from(path), text);
        }
        fs
    }

    fn text(&self, path: &str) -> Option<String> {
        self.files.borrow().get(Path::new(path)).cloned()
    }

    fn book(&self) -> WindowsAliases<'_> {
        WindowsAliases::new(self, &TomlAliases, Path::new(HOME), Path::new(STATE))
    }

    fn written(&self) -> Vec<PathBuf> {
        self.writes.borrow_mut().drain(..).collect()
    }
}

impl AliasFs for MemoryFs {
    fn read(&self, path: &Path) -> Result<Option<String>, FsError> {
        if self.unreadable.borrow().iter().any(|file| file == path) {
            return Err(failure(path, FsErrorKind::NotText));
        }
        Ok(self.files.borrow().get(path).cloned())
    }

    fn write(&self, path: &Path, text: &str, _: Creation) -> Result<(), FsError> {
        if self.locked.borrow().iter().any(|file| file == path) {
            return Err(failure(path, FsErrorKind::Denied));
        }
        self.unreadable.borrow_mut().retain(|file| file != path);
        self.writes.borrow_mut().push(path.to_path_buf());
        let path = path.to_path_buf();
        self.files.borrow_mut().insert(path, text.to_string());
        Ok(())
    }

    fn resolve(&self, path: &Path) -> PathBuf {
        path.to_path_buf()
    }
}

fn failure(path: &Path, kind: FsErrorKind) -> FsError {
    FsError {
        path: path.to_path_buf(),
        kind,
        message: "made up".to_string(),
    }
}

fn alias(name: &str, value: &str, shells: &[AliasShell]) -> Alias {
    Alias::new(name, value, None).in_shells(shells)
}

fn names(aliases: &[Alias]) -> Vec<&str> {
    aliases.iter().map(|alias| alias.name.as_str()).collect()
}

#[test]
fn the_aliases_of_a_mac_are_taken_once_and_their_file_is_never_written() {
    let fs = MemoryFs::with(&[(MAC, MAC_TEXT)]);
    let book = fs.book();
    let taken = book.load().unwrap().aliases;
    assert_eq!(
        taken,
        [
            Alias::new("gs", "git status", Some("Short status")).in_shells(&[AliasShell::GitBash]),
            alias("ll", "ls -la", &[AliasShell::GitBash]),
        ]
    );
    assert!(fs.text(BASH).unwrap().contains("alias ll='ls -la'\n"));
    book.save(None, &alias("gp", "git push", &AliasShell::ALL))
        .unwrap();
    book.save(Some("ll"), &alias("la", "ls -A", &[AliasShell::GitBash]))
        .unwrap();
    assert_eq!(names(&book.delete("gs").unwrap().aliases), ["la", "gp"]);
    assert_eq!(names(&book.load().unwrap().aliases), ["la", "gp"]);
    assert_eq!(fs.text(MAC).unwrap(), MAC_TEXT);
    assert!(!fs.written().contains(&PathBuf::from(MAC)));
}

#[test]
fn nothing_is_written_until_there_is_an_alias() {
    let fs = MemoryFs::with(&[(MAC, "# only a comment\n")]);
    assert_eq!(fs.book().load().unwrap(), Managed::default());
    assert_eq!(fs.book().delete("gs").unwrap(), Managed::default());
    assert!(fs.written().is_empty());
}

#[test]
fn the_generated_files_follow_every_change_and_are_written_only_when_they_differ() {
    let fs = MemoryFs::default();
    let book = fs.book();
    book.save(
        None,
        &alias(
            "gp",
            "git push",
            &[AliasShell::PowerShell, AliasShell::GitBash],
        ),
    )
    .unwrap();
    assert!(
        fs.text(POWERSHELL)
            .unwrap()
            .contains(", @('gp', 'git push')")
    );
    assert!(fs.text(BASH).unwrap().ends_with("alias gp='git push'\n"));
    fs.written();
    book.load().unwrap();
    assert!(fs.written().is_empty());
    book.save(
        Some("gp"),
        &alias("gp", "git pull", &[AliasShell::PowerShell]),
    )
    .unwrap();
    assert!(fs.text(POWERSHELL).unwrap().contains("git pull"));
    assert!(!fs.text(BASH).unwrap().contains("alias gp"));
    book.delete("gp").unwrap();
    assert!(!fs.text(POWERSHELL).unwrap().contains("@('gp'"));
    let edited = "[[alias]]\nname = \"k\"\ncommand = \"kubectl\"\nshells = [\"powershell\"]\n";
    fs.files
        .borrow_mut()
        .insert(PathBuf::from(SOURCE), edited.to_string());
    assert_eq!(names(&book.load().unwrap().aliases), ["k"]);
    assert!(fs.text(POWERSHELL).unwrap().contains("@('k', 'kubectl')"));
}

#[test]
fn a_generated_file_that_cannot_be_read_is_made_again() {
    let fs = MemoryFs::default();
    let book = fs.book();
    book.save(None, &alias("gp", "git push", &AliasShell::ALL))
        .unwrap();
    let made = fs.text(POWERSHELL);
    fs.files
        .borrow_mut()
        .insert(PathBuf::from(POWERSHELL), "ansi".to_string());
    fs.unreadable.borrow_mut().push(PathBuf::from(POWERSHELL));
    let loaded = book.load().unwrap();
    assert_eq!(names(&loaded.aliases), ["gp"]);
    assert_eq!(loaded.outdated, None);
    assert_eq!(fs.text(POWERSHELL), made);
}

#[test]
fn a_generated_file_that_cannot_be_written_is_told_apart_from_the_aliases() {
    let fs = MemoryFs::default();
    let book = fs.book();
    book.save(None, &alias("gp", "git push", &AliasShell::ALL))
        .unwrap();
    fs.locked.borrow_mut().push(PathBuf::from(POWERSHELL));
    let locked = failure(Path::new(POWERSHELL), FsErrorKind::Denied);
    let saved = book
        .save(None, &alias("x", "echo x", &AliasShell::ALL))
        .unwrap();
    assert_eq!(names(&saved.aliases), ["gp", "x"]);
    assert_eq!(saved.outdated.as_ref(), Some(&locked));
    assert!(fs.text(SOURCE).unwrap().contains("\"x\""));
    assert!(fs.text(BASH).unwrap().contains("alias x='echo x'\n"));
    assert_eq!(book.load().unwrap(), saved);
    let deleted = book.delete("gp").unwrap();
    assert_eq!(names(&deleted.aliases), ["x"]);
    assert_eq!(deleted.outdated, Some(locked));
    fs.locked.borrow_mut().clear();
    assert_eq!(book.load().unwrap().outdated, None);
    assert!(!fs.text(POWERSHELL).unwrap().contains("@('gp'"));
}

#[test]
fn a_new_file_begins_with_what_it_is_for_and_grows_at_the_end() {
    let fs = MemoryFs::default();
    let book = fs.book();
    let header = "# Rustle aliases for Windows. Change them here or in the Alias tab.\n\n";
    let first = "[[alias]]\nname = \"gp\"\ncommand = \"git push\"\nshells = [\"powershell\", \"cmd\", \"git-bash\"]\n";
    let second = "\n[[alias]]\nname = \"ll\"\ncommand = \"ls -la\"\ndescription = \"Long\"\nshells = [\"git-bash\"]\n";
    let list = Alias::new("ll", "ls -la", Some("Long")).in_shells(&[AliasShell::GitBash]);
    let text = || fs.text(SOURCE).unwrap();
    for _ in 0..2 {
        book.save(None, &alias("gp", "git push", &AliasShell::ALL))
            .unwrap();
        assert_eq!(text(), format!("{header}{first}"));
        book.save(None, &list).unwrap();
        assert_eq!(text(), format!("{header}{first}{second}"));
        book.delete("ll").unwrap();
        assert_eq!(text(), format!("{header}{first}"));
        book.delete("gp").unwrap();
        assert_eq!(text(), header);
    }
}

#[test]
fn a_new_alias_goes_after_everything_the_user_wrote() {
    let added = "[[alias]]\nname = \"b\"\ncommand = \"two\"\nshells = [\"cmd\"]\n";
    let new = alias("b", "two", &[AliasShell::CommandPrompt]);
    let first = "# mine\n[[alias]]\nname = \"a\"\ncommand = \"one\"\nshells = [\"cmd\"]\n";
    for (before, gap) in [
        ("", ""),
        ("# only a note", "\n\n"),
        ("[other]\nkeep = true\n", "\n"),
        (&format!("{first}\n[other]\nkeep = 1\n# the end\n\n"), ""),
        (&format!("{first}# the end"), "\n\n"),
    ] {
        let after = TomlAliases.write(Some(before), None, &new).unwrap();
        assert_eq!(after, format!("{before}{gap}{added}"));
        let read = TomlAliases.read(&after).unwrap();
        assert_eq!(read.last(), Some(&new), "{after}");
        assert_eq!(read.len(), 1 + usize::from(before.contains("[[")));
    }
}

#[test]
fn deleting_an_alias_keeps_the_comments_above_it() {
    let one = "[[alias]]\nname = \"a\" # beside\ncommand = \"one\"\n";
    let two = "[[alias]]\nname = \"b\"\ncommand = \"two\"\n";
    let notes = "# my notes at the top\n# keep me\n\n";
    let without = |text: &str, name| TomlAliases.remove(text, name).unwrap();
    let text = format!("{notes}{one}\n# about b\n{two}# the end\n");
    assert_eq!(
        without(&text, "a"),
        format!("{notes}\n# about b\n{two}# the end\n")
    );
    let left = without(&text, "b");
    assert_eq!(left, format!("{notes}{one}\n# about b\n# the end\n"));
    assert_eq!(
        without(&left, "a"),
        format!("{notes}\n# about b\n# the end\n")
    );
    assert_eq!(without(&text, "c"), text);
    let other = "[other]\nkeep = true\n";
    assert_eq!(
        without(&format!("{one}\n{two}\n{other}"), "b"),
        format!("{one}\n{other}")
    );
}

#[test]
fn a_change_keeps_what_the_user_wrote_in_the_file() {
    let text = "# mine\n[other]\nkeep = true\n\n# git\n[[alias]]\nname = \"gs\" # short\ncommand = \"git status\"\nshells = [\"cmd\", \"fish\"]\n\n[[alias]]\nname = \"ll\"\ncommand = \"dir\"\nshells = [\"cmd\"]\n";
    let fs = MemoryFs::with(&[(SOURCE, text)]);
    let book = fs.book();
    book.save(
        Some("gs"),
        &alias("gst", "git status -sb", &[AliasShell::CommandPrompt]),
    )
    .unwrap();
    assert_eq!(
        fs.text(SOURCE).unwrap(),
        text.replace("\"gs\" #", "\"gst\" #")
            .replace("\"git status\"", "\"git status -sb\"")
            .replace("[\"cmd\", \"fish\"]", "[\"cmd\"]")
    );
    book.delete("ll").unwrap();
    let left = fs.text(SOURCE).unwrap();
    assert!(left.contains("# mine\n[other]\nkeep = true") && !left.contains("\"ll\""));
}

#[test]
fn problems_are_told_apart_by_shell() {
    let fs = MemoryFs::default();
    let book = fs.book();
    let powershell = [AliasShell::PowerShell];
    book.save(None, &alias("gs", "git status", &powershell))
        .unwrap();
    let refused = |previous, alias: Alias| match book.save(previous, &alias) {
        Err(SaveError::Invalid(problems)) => problems,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        refused(None, alias("GS", "x", &powershell)),
        [Problem::Duplicate]
    );
    assert_eq!(
        refused(None, alias("if", "x", &powershell)),
        [Problem::Unusable(AliasShell::PowerShell)]
    );
    assert_eq!(refused(None, alias("x", "y", &[])), [Problem::NoShell]);
    book.save(None, &alias("GS", "git stash", &[AliasShell::GitBash]))
        .unwrap();
    book.save(Some("gs"), &alias("Gs", "git status", &powershell))
        .unwrap();
}

#[test]
fn a_file_that_cannot_be_read_says_where_and_stays() {
    for (text, message) in [
        ("[[alias]]\nname = \"a\ncommand", "aliases.toml:2: "),
        ("alias = 1\n", "aliases.toml: write each alias"),
    ] {
        let fs = MemoryFs::with(&[(SOURCE, text)]);
        let error = fs.book().load().unwrap_err();
        assert_eq!(error.kind, FsErrorKind::NotText);
        assert!(error.message.starts_with(message), "{}", error.message);
        let saved = fs.book().save(None, &alias("b", "c", &AliasShell::ALL));
        assert!(matches!(saved, Err(SaveError::Fs(_))));
        assert!(fs.book().delete("a").is_err());
        assert_eq!(fs.text(SOURCE).unwrap(), text);
    }
}

#[test]
fn the_last_alias_with_a_name_counts_and_goes_with_the_others() {
    let text = "[[alias]]\nname = \"a\"\ncommand = \"one\"\n[[alias]]\nname = \"a\"\ncommand = \"two\"\n[[alias]]\nname = \"b\"\n";
    let read = TomlAliases.read(text).unwrap();
    assert_eq!(read, [alias("a", "two", &[])]);
    let edited = TomlAliases
        .write(Some(text), Some("a"), &alias("a", "three", &[]))
        .unwrap();
    assert!(edited.contains("one") && !edited.contains("two"));
    assert_eq!(TomlAliases.read(&edited).unwrap()[0].value, "three");
    let removed = TomlAliases.remove(text, "a").unwrap();
    assert!(!removed.contains("one") && removed.contains("\"b\""));
}
