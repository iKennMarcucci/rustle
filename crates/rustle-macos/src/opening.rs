#![allow(unsafe_code)]

use std::path::Path;

use objc2::msg_send;
use objc2::rc::{Retained, autoreleasepool};
use objc2_foundation::{NSString, NSURL, NSURLContentTypeKey};

const STARTED_TYPES: [&str; 2] = ["com.apple.alias-file", "public.unix-executable"];

/// Tells whether opening a file runs it in Terminal or follows a Finder alias, instead of showing it.
///
/// # Arguments
/// * `path` - The file.
///
/// # Returns
/// What the type macOS gives the file means; true when it gives none.
pub fn runs_when_opened(path: &Path) -> bool {
    autoreleasepool(|_| content_type(path))
        .is_none_or(|name| STARTED_TYPES.contains(&name.as_str()))
}

/// Asks macOS for the type that decides which app opens a file.
///
/// # Arguments
/// * `path` - The file.
///
/// # Returns
/// The type's identifier, such as `public.plain-text`, or `None` for a missing file.
fn content_type(path: &Path) -> Option<String> {
    let url = NSURL::from_file_path(path)?;
    let mut value = None;
    unsafe { url.getResourceValue_forKey_error(&mut value, NSURLContentTypeKey) }.ok()?;
    let value = value?;
    let name: Retained<NSString> = unsafe { msg_send![&*value, identifier] };
    Some(name.to_string())
}

#[cfg(test)]
mod tests {
    use std::fs::{self, Permissions};
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    use super::*;

    const ALIAS_FLAG: &str = "0000000000000000800000000000000000000000000000000000000000000000";

    #[test]
    fn the_execute_bit_counts_only_where_macos_would_run_the_file() {
        let folder = std::env::temp_dir().join(format!("rustle-opening-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        let file = |name: &str, mode: u32| {
            let path = folder.join(name);
            fs::write(&path, "#!/bin/sh\n").unwrap();
            fs::set_permissions(&path, Permissions::from_mode(mode)).unwrap();
            path
        };
        for shown in ["report.txt", "report.pdf", "README", "notes.zz-unknown"] {
            assert!(!runs_when_opened(&file(shown, 0o755)), "{shown}");
        }
        assert!(!runs_when_opened(&file("plain", 0o644)));
        assert!(runs_when_opened(&file("tool", 0o755)));
        assert!(runs_when_opened(&folder.join("missing")));
        let alias = file("alias.txt", 0o644);
        assert!(!runs_when_opened(&alias));
        let marked = Command::new("/usr/bin/xattr")
            .args(["-wx", "com.apple.FinderInfo", ALIAS_FLAG])
            .arg(&alias)
            .status()
            .unwrap();
        assert!(marked.success());
        assert!(runs_when_opened(&alias));
        fs::remove_dir_all(&folder).unwrap();
    }
}
