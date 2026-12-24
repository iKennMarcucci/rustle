use std::path::{Component, Path, PathBuf};

use rustle_core::i18n::Text;

const BUNDLE_EXTENSION: &str = "app";
const TRANSLOCATION: &str = "AppTranslocation";
const STAGING_FOLDER: &str = ".update";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleFacts {
    pub bundle: Option<PathBuf>,
    pub read_only_volume: bool,
    pub folder_writable: bool,
    pub official: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Reason {
    NotBundled,
    Translocated,
    ReadOnlyVolume,
    NotWritable,
    NotOfficial,
}

impl Reason {
    pub const ALL: [Reason; 5] = [
        Reason::NotBundled,
        Reason::Translocated,
        Reason::ReadOnlyVolume,
        Reason::NotWritable,
        Reason::NotOfficial,
    ];

    /// Names the text that explains why this copy cannot update itself.
    ///
    /// # Returns
    /// The text key.
    pub fn text(self) -> Text {
        match self {
            Reason::NotBundled => Text::ReasonNotBundled,
            Reason::Translocated => Text::ReasonTranslocated,
            Reason::ReadOnlyVolume => Text::ReasonReadOnly,
            Reason::NotWritable => Text::ReasonNotWritable,
            Reason::NotOfficial => Text::ReasonNotOfficial,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Install {
    Allowed { bundle: PathBuf, staging: PathBuf },
    Refused(Reason),
}

/// Finds the application bundle an executable runs from.
///
/// # Arguments
/// * `executable` - The path of the running binary.
///
/// # Returns
/// The `.app` folder for a path shaped `…/Name.app/Contents/MacOS/binary`, else `None`.
pub fn bundle_of(executable: &Path) -> Option<PathBuf> {
    let macos = executable.parent()?;
    let contents = macos.parent()?;
    let bundle = contents.parent()?;
    let shaped = macos.file_name()? == "MacOS"
        && contents.file_name()? == "Contents"
        && bundle.extension()? == BUNDLE_EXTENSION
        && bundle.parent().is_some_and(|folder| folder.is_absolute());
    shaped.then(|| bundle.to_path_buf())
}

/// Tells whether macOS is running a bundle from a randomized read-only copy.
///
/// # Arguments
/// * `bundle` - The bundle path.
///
/// # Returns
/// True when a folder named `AppTranslocation` is on the path.
pub fn is_translocated(bundle: &Path) -> bool {
    bundle
        .components()
        .any(|part| matches!(part, Component::Normal(name) if name == TRANSLOCATION))
}

/// Names where an update waits, on the same disk as what it replaces.
///
/// # Arguments
/// * `bundle` - The installed bundle, or the folder Rustle is installed in on Windows.
///
/// # Returns
/// A hidden sibling of a bundle, such as `/Applications/.Rustle.app.update`, or `.update` inside any other folder.
pub fn staging_path(bundle: &Path) -> PathBuf {
    if bundle
        .extension()
        .is_none_or(|extension| extension != BUNDLE_EXTENSION)
    {
        return bundle.join(STAGING_FOLDER);
    }
    let name = bundle
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    bundle.with_file_name(format!(".{name}.update"))
}

/// Decides whether this copy of Rustle may replace itself.
///
/// # Arguments
/// * `facts` - What was found about the running bundle.
///
/// # Returns
/// The bundle and its staging path, or the first reason it may not.
pub fn decide(facts: &BundleFacts) -> Install {
    let Some(bundle) = &facts.bundle else {
        return Install::Refused(Reason::NotBundled);
    };
    let refusal = if is_translocated(bundle) {
        Some(Reason::Translocated)
    } else if facts.read_only_volume {
        Some(Reason::ReadOnlyVolume)
    } else if !facts.folder_writable {
        Some(Reason::NotWritable)
    } else if !facts.official {
        Some(Reason::NotOfficial)
    } else {
        None
    };
    match refusal {
        Some(reason) => Install::Refused(reason),
        None => Install::Allowed {
            staging: staging_path(bundle),
            bundle: bundle.clone(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    mod unix_tests;

    fn facts(bundle: &str) -> BundleFacts {
        BundleFacts {
            bundle: Some(PathBuf::from(bundle)),
            read_only_volume: false,
            folder_writable: true,
            official: true,
        }
    }

    #[test]
    fn an_official_bundle_in_a_writable_folder_may_update() {
        assert_eq!(
            decide(&facts("/Applications/Rustle.app")),
            Install::Allowed {
                bundle: PathBuf::from("/Applications/Rustle.app"),
                staging: PathBuf::from("/Applications/.Rustle.app.update"),
            }
        );
    }

    #[test]
    fn a_folder_keeps_its_update_inside() {
        for folder in ["/apps/Rustle", "/apps/Rustle 0.6.1", "/"] {
            assert_eq!(
                decide(&facts(folder)),
                Install::Allowed {
                    bundle: PathBuf::from(folder),
                    staging: Path::new(folder).join(".update"),
                }
            );
        }
        let mut loose = facts("/apps/Rustle");
        loose.official = false;
        assert_eq!(decide(&loose), Install::Refused(Reason::NotOfficial));
        loose.folder_writable = false;
        assert_eq!(decide(&loose), Install::Refused(Reason::NotWritable));
    }

    #[test]
    fn the_first_reason_found_refuses_the_update() {
        let translocated = "/private/var/folders/ab/T/AppTranslocation/1F2E/d/Rustle.app";
        let mut all_wrong = facts(translocated);
        all_wrong.read_only_volume = true;
        all_wrong.folder_writable = false;
        all_wrong.official = false;
        assert_eq!(decide(&all_wrong), Install::Refused(Reason::Translocated));
        let mut rest = facts("/Volumes/Rustle/Rustle.app");
        rest.read_only_volume = true;
        rest.folder_writable = false;
        rest.official = false;
        assert_eq!(decide(&rest), Install::Refused(Reason::ReadOnlyVolume));
        rest.read_only_volume = false;
        assert_eq!(decide(&rest), Install::Refused(Reason::NotWritable));
        rest.folder_writable = true;
        assert_eq!(decide(&rest), Install::Refused(Reason::NotOfficial));
        let mut loose = facts("/x/Rustle.app");
        loose.bundle = None;
        assert_eq!(decide(&loose), Install::Refused(Reason::NotBundled));
        assert!(!is_translocated(Path::new(
            "/Applications/AppTranslocationTool/Rustle.app"
        )));
    }
}
