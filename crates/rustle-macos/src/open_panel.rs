#![allow(unsafe_code)]

use std::cell::Cell;
use std::path::{Path, PathBuf};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::{MainThreadMarker, class, msg_send};
use objc2_app_kit::{NSModalResponse, NSModalResponseOK, NSOpenPanel};
use objc2_foundation::{NSString, NSURL};

/// Shows the macOS file chooser opened at `directory` and hands the chosen file to `done`.
///
/// # Arguments
/// * `directory` - The folder the chooser starts in.
/// * `prompt` - The title of the confirm button.
/// * `done` - Called once with the chosen file, or `None` when cancelled or unavailable.
pub fn choose_file(directory: &Path, prompt: &str, done: impl FnOnce(Option<PathBuf>) + 'static) {
    let Some(panel) = open_panel() else {
        done(None);
        return;
    };
    panel.setCanChooseFiles(true);
    panel.setCanChooseDirectories(false);
    panel.setAllowsMultipleSelection(false);
    panel.setResolvesAliases(false);
    panel.setPrompt(Some(&NSString::from_str(prompt)));
    if let Some(url) = NSURL::from_directory_path(directory) {
        panel.setDirectoryURL(Some(&url));
    }
    let done = Cell::new(Some(done));
    let chosen = panel.clone();
    let handler = RcBlock::new(move |response: NSModalResponse| {
        if let Some(done) = done.take() {
            done(chosen_file(&chosen, response));
        }
    });
    panel.beginWithCompletionHandler(&handler);
}

/// # Returns
/// A new open panel, or `None` off the main thread or when AppKit gives none.
fn open_panel() -> Option<Retained<NSOpenPanel>> {
    MainThreadMarker::new()?;
    unsafe { msg_send![class!(NSOpenPanel), openPanel] }
}

/// # Arguments
/// * `panel` - The closed panel.
/// * `response` - How it was closed.
///
/// # Returns
/// The first chosen file when the panel was confirmed.
fn chosen_file(panel: &NSOpenPanel, response: NSModalResponse) -> Option<PathBuf> {
    if response != NSModalResponseOK {
        return None;
    }
    panel
        .URLs()
        .iter()
        .filter(|url| url.isFileURL())
        .find_map(|url| url.to_file_path())
}
