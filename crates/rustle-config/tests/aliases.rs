#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rustle_alias::{
    Alias, AliasDocument, AliasFs, AliasShell, Creation, FsError, FsErrorKind, Problem, SaveError,
    WindowsAliases,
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
        Ok(self.files.borrow().get(path).cloned())
    }

    fn write(&self, path: &Path, text: &str, _: Creation) -> Result<(), FsError> {
        self.writes.borrow_mut().push(path.to_path_buf());
        let path = path.to_path_buf();
        self.files.borrow_mut().insert(path, text.to_string());
        Ok(())
    }

    fn resolve(&self, path: &Path) -> PathBuf {
        path.to_path_buf()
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
    let taken = book.load().unwrap();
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
    assert_eq!(names(&book.delete("gs").unwrap()), ["la", "gp"]);
    assert_eq!(names(&book.load().unwrap()), ["la", "gp"]);
    assert_eq!(fs.text(MAC).unwrap(), MAC_TEXT);
    assert!(!fs.written().contains(&PathBuf::from(MAC)));
}

#[test]
fn nothing_is_written_until_there_is_an_alias() {
    let fs = MemoryFs::with(&[(MAC, "# only a comment\n")]);
    assert!(fs.book().load().unwrap().is_empty());
    assert!(fs.book().delete("gs").unwrap().is_empty());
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
    assert_eq!(names(&book.load().unwrap()), ["k"]);
    assert!(fs.text(POWERSHELL).unwrap().contains("@('k', 'kubectl')"));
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
