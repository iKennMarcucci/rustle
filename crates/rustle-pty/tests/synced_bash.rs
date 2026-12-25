#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/bash.rs"]
mod bash;
#[path = "support/bash_session.rs"]
mod bash_session;
#[path = "support/pane.rs"]
#[allow(dead_code)]
mod pane;

mod console_host {
    pub fn bring_console_host() {}
}

fn program() -> std::path::PathBuf {
    "/bin/bash".into()
}
