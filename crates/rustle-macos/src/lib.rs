#![cfg(target_os = "macos")]

mod askpass;
mod click;
mod files;
mod fonts;
mod keychain;
mod open_panel;
mod peer;
mod preferences;
mod random;
mod time;
mod update;

use rustle_core::metrics::TitleInsets;

pub use askpass::{AskpassEndpoint, run_askpass_helper};
pub use click::MacClickPlayer;
pub use files::{command_name, create_private_file, create_private_folder};
pub use fonts::{family_installed, monospaced_families};
pub use keychain::MacKeychain;
pub use open_panel::choose_file;
pub use peer::{descends_from, host_name, parent_of, process_started};
pub use preferences::MacSystemPreferences;
pub use random::random_bytes;
pub use time::MacLocalTime;
pub use update::{
    BundleInstaller, CodesignVerifier, CurlDownloader, CurlFeed, INSTALL_COMMAND, MacBundleProbe,
    Relaunch,
};

pub const TITLE_INSETS: TitleInsets = TitleInsets {
    left: 84.0,
    right: 0.0,
};
