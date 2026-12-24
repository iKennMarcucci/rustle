use std::ffi::OsString;
use std::path::PathBuf;

use crate::platform::Platform;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Opening {
    Nothing,
    Folder(PathBuf),
    Unusable(String),
}

impl Opening {
    /// Reads what the program was started to open; Explorer gives one folder that ends in `\.`.
    ///
    /// # Arguments
    /// * `platform` - The system; macOS starts apps without arguments of use.
    /// * `args` - The arguments, without the program.
    ///
    /// # Returns
    /// The folder's full path, not looked at yet, or the text of arguments that cannot be one.
    pub fn asked(platform: Platform, args: impl IntoIterator<Item = OsString>) -> Self {
        let args: Vec<OsString> = args.into_iter().collect();
        if platform == Platform::MacOs || args.is_empty() {
            return Self::Nothing;
        }
        match args.as_slice() {
            [folder] if !folder.as_encoded_bytes().starts_with(b"-") => {
                std::path::absolute(folder).ok().map(Self::Folder)
            }
            _ => None,
        }
        .unwrap_or_else(|| Self::Unusable(args.join(" ".as_ref()).to_string_lossy().into_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(platform: Platform, args: &[&str]) -> Opening {
        Opening::asked(platform, args.iter().map(OsString::from))
    }

    #[test]
    fn macos_ignores_its_arguments() {
        for args in [&[][..], &["/tmp"], &["--new"], &["", "x"]] {
            assert_eq!(asked(Platform::MacOs, args), Opening::Nothing);
        }
    }

    #[test]
    fn what_cannot_be_a_folder_is_kept_to_be_told() {
        assert_eq!(asked(Platform::Windows, &[]), Opening::Nothing);
        for (args, text) in [
            (&[""][..], ""),
            (&["-x"], "-x"),
            (&["--open-folder"], "--open-folder"),
            (&["one", "two words"], "one two words"),
            (&["", ""], " "),
        ] {
            let unusable = Opening::Unusable(text.to_string());
            assert_eq!(asked(Platform::Windows, args), unusable, "{args:?}");
        }
    }

    #[test]
    fn a_relative_folder_starts_where_the_program_was_started() {
        let here = std::env::current_dir().unwrap();
        for (given, folder) in [
            (".", here.clone()),
            ("src", here.join("src")),
            ("~", here.join("~")),
            ("%TEMP%", here.join("%TEMP%")),
            ("$HOME", here.join("$HOME")),
        ] {
            assert_eq!(
                asked(Platform::Windows, &[given]),
                Opening::Folder(folder),
                "{given}"
            );
        }
    }
}
