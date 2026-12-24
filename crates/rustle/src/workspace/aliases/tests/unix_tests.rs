use super::*;

fn plain_shell(program: &str, home: &Path, args: &[&str]) -> (String, String) {
    let output = std::process::Command::new(program)
        .args(args)
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin")
        .env("TERM", "dumb")
        .output()
        .unwrap();
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn exit_check_the_first_alias_offer_brings_the_alias_to_plain_zsh_and_bash_login_shells() {
    use super::super::super::rc::{apply_rc_changes, initial_choices, rc_changes, should_offer};
    use crate::aliases::read_rc;
    use rustle_alias::RcState;

    let home = TempHome::new();
    let root = home.path();
    let zshrc = "export KEEP=1\n";
    let profile = "[ -r ~/.bashrc ] && . ~/.bashrc\n";
    let bashrc = "export B=1\n";
    std::fs::create_dir_all(root.join("dotfiles")).unwrap();
    std::fs::write(root.join("dotfiles/zshrc"), zshrc).unwrap();
    std::os::unix::fs::symlink("dotfiles/zshrc", root.join(".zshrc")).unwrap();
    std::fs::write(root.join(".bash_profile"), profile).unwrap();
    std::fs::write(root.join(".bashrc"), bashrc).unwrap();

    let saved = run_change(
        &Change::Save {
            previous: None,
            alias: alias("rexit", "echo exit-ok 'it'\\''s'", Some("Exit check")),
        },
        root,
    )
    .unwrap();
    let entries = read_rc(&FileAliasFs, root, None, false);
    assert_eq!(entries.len(), 2);
    assert!(entries[1].target.path.ends_with(".bashrc"));
    assert!(should_offer(0, &saved.aliases, &entries));

    let choices = initial_choices(&entries, &saved.aliases);
    let errors = apply_rc_changes(&FileAliasFs, &rc_changes(&entries, &choices));
    assert!(errors.is_empty(), "{errors:?}");
    let installed = read_rc(&FileAliasFs, root, None, false);
    assert!(
        installed
            .iter()
            .all(|entry| entry.state() == Some(RcState::Installed))
    );
    assert!(!should_offer(0, &saved.aliases, &installed));
    assert!(
        std::fs::symlink_metadata(root.join(".zshrc"))
            .unwrap()
            .file_type()
            .is_symlink()
    );

    let (out, err) = plain_shell("/bin/zsh", root, &["-i", "-c", "rexit; echo $KEEP"]);
    assert_eq!(out, "exit-ok it's\n1\n", "{err}");
    let (out, err) = plain_shell("/bin/bash", root, &["-l", "-i", "-c", "rexit"]);
    assert_eq!(out, "exit-ok it's\n", "{err}");

    let off = vec![false; installed.len()];
    let errors = apply_rc_changes(&FileAliasFs, &rc_changes(&installed, &off));
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(
        std::fs::read_to_string(root.join("dotfiles/zshrc")).unwrap(),
        zshrc
    );
    assert_eq!(
        std::fs::read_to_string(root.join(".bash_profile")).unwrap(),
        profile
    );
    assert_eq!(
        std::fs::read_to_string(root.join(".bashrc")).unwrap(),
        bashrc
    );
    let (out, err) = plain_shell("/bin/zsh", root, &["-i", "-c", "rexit"]);
    assert_eq!(out, "");
    assert!(err.contains("rexit"), "{err}");
}
