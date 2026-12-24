#![cfg(windows)]

mod alert;
mod click;
mod console;
mod crash;
mod dirs;
mod drives;
mod edition;
mod elevation;
mod environment;
mod file_dialog;
mod files;
mod fonts;
mod identity;
mod instance;
mod pipe;
mod preferences;
mod random;
mod registry;
mod secrets;
mod shells;
mod signature;
mod ssh;
mod text;
mod time;
mod update;

use rustle_core::metrics::{TitleInsets, size};

pub use alert::alert;
pub use click::ClickPlayer;
pub use console::attach_parent_console;
pub use crash::on_native_crash;
pub use dirs::{Folder, app_dirs, known_folder};
pub use drives::{expect_empty_drives, folder_entry, is_remote};
pub use edition::TEST_COPY_NAME;
pub use elevation::is_elevated;
pub use environment::{
    UserEnvironment, base_environment, bash_home, decode_environment, encode_environment,
    fresh_environment, host_name, shell_stamps,
};
pub use file_dialog::choose_file;
pub use files::{
    askpass_helper, command_name, create_private_file, create_private_folder, run_as_helper,
};
pub use fonts::{family_installed, monospaced_families};
pub use instance::{Instance, LOCK_FILE, Launch, RUNNING_MUTEX, claim, is_running, keep_out};
pub use pipe::{AskpassEndpoint, connect};
pub use preferences::Preferences;
pub use random::random_bytes;
pub use registry::system_name;
pub use secrets::SecretVault;
pub use shells::shells;
pub use signature::{SIGNATURE_SUFFIX, SIGNING_CERTIFICATE, sha256, signed_by};
pub use ssh::{Access, agent_is_running, distrusted, ssh_program};
pub use time::{LocalClock, process_started};
pub use update::{Download, Feed, INSTALL_COMMAND, Install, Probe, Relaunch, Verify, signature_of};

pub const TITLE_INSETS: TitleInsets = TitleInsets {
    left: 0.0,
    right: 3.0 * size::CAPTION_BUTTON,
};
