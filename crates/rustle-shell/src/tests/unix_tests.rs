use super::*;

fn pairs(items: &[(&str, &str)]) -> Vec<(String, String)> {
    items
        .iter()
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect()
}

#[test]
fn zsh_runs_as_login_shell_through_rustle_zdotdir() {
    let launch = launch(request(Path::new("/bin/zsh"), None));
    assert_eq!(launch.argv0, "-zsh");
    assert!(launch.args.is_empty());
    assert_eq!(
        launch.env,
        pairs(&[("ZDOTDIR", "/state/shell/zsh"), ("RUSTLE_NONCE", "abc123")])
    );
    assert_eq!(
        launch.env_remove,
        vec!["RUSTLE_USER_ZDOTDIR", "RUSTLE_ALIASES"]
    );
}

#[test]
fn bash_reads_the_rustle_rcfile_interactively() {
    let launch = launch(request(Path::new("/bin/bash"), None));
    assert_eq!(launch.argv0, "bash");
    assert_eq!(
        launch.args,
        vec!["--rcfile", "/state/shell/bash/rustle.bash", "-i"]
    );
    assert_eq!(launch.env, pairs(&[("RUSTLE_NONCE", "abc123")]));
}
