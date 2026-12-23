use super::*;

#[test]
fn the_shell_history_file_is_read_once_and_goes_below_the_session() {
    let mut command = line(ShellKind::Zsh, "make");
    command.take();
    assert_eq!(command.history_source(), None);
    command.set_metadata(ShellMetadata {
        history_file: "relative/.zsh_history".to_string(),
        ..ShellMetadata::default()
    });
    assert_eq!(command.history_source(), None);
    command.set_metadata(ShellMetadata {
        history_file: "/home/me/.zsh_history".to_string(),
        ..ShellMetadata::default()
    });
    assert_eq!(
        command.history_source(),
        Some(PathBuf::from("/home/me/.zsh_history"))
    );
    command.reset();
    command.set_metadata(ShellMetadata {
        history_file: "/home/me/.zsh_history".to_string(),
        ..ShellMetadata::default()
    });
    assert_eq!(command.history_source(), None);
    command.seed(vec!["git status".to_string(), "ls".to_string()]);
    command.up(false);
    assert_eq!(command.buffer().text(), "make");
    command.up(false);
    assert_eq!(command.buffer().text(), "ls");
}
