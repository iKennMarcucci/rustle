#![cfg(windows)]

mod click;
mod console;
mod dirs;
mod environment;
mod file_dialog;
mod fonts;
mod instance;
mod preferences;
mod random;
mod secrets;
mod shells;
mod text;
mod time;

pub use click::ClickPlayer;
pub use console::attach_parent_console;
pub use dirs::{Folder, known_folder};
pub use environment::base_environment;
pub use file_dialog::choose_file;
pub use fonts::{family_installed, monospaced_families};
pub use instance::{Instance, Launch, RUNNING_MUTEX, claim};
pub use preferences::Preferences;
pub use random::random_bytes;
pub use secrets::{KEYCHAIN_VARIABLE, SecretVault};
pub use shells::{FoundShell, ShellId, shells};
pub use time::LocalClock;
