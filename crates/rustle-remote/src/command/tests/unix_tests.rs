use std::process::Command;

use super::*;

fn shell_split(command: &str) -> Vec<String> {
    let output = Command::new("/bin/sh")
        .arg("-c")
        .arg(format!("printf '%s\\0' {command}"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{command}");
    let text = String::from_utf8(output.stdout).unwrap();
    let mut words: Vec<String> = text.split('\0').map(str::to_string).collect();
    words.pop();
    words
}

#[test]
fn proxy_commands_split_back_into_the_intended_words_through_ssh_and_sh() {
    let options = CommandOptions {
        home: "/Users/a'n a",
        ..options()
    };
    proxy::check(&options, "/tmp/a b/%c'onfig", ["/k/", "~/"], shell_split);
}
