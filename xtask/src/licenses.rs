mod choice;
mod crates;

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use self::choice::{choose, one_line};
use self::crates::{Crate, linked};
use crate::deps::{MACOS_TARGET, WINDOWS_TARGET};
use crate::util::{XResult, io_context, workspace_root};

const NOTICE: (&str, &str) = ("NOTICE", "NOTICE.txt");
const FILES: [(&str, &str); 3] = [
    ("LICENSE-APACHE", "LICENSE-APACHE.txt"),
    ("LICENSE-MIT", "LICENSE-MIT.txt"),
    ("assets/fonts/OFL.txt", "JetBrainsMono-OFL.txt"),
];
const CONSOLE_FILE: (&str, &str) = ("packaging/windows/conpty-license.txt", "ConPTY-MIT.txt");
const WIDTH: usize = 78;
const USAGE: &str = "usage: cargo xtask licenses [macos | windows]";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum System {
    MacOs,
    Windows,
}

impl System {
    /// Reads which system a command is about.
    ///
    /// # Arguments
    /// * `args` - The arguments after the command.
    ///
    /// # Returns
    /// The system named, or the one this runs on.
    ///
    /// # Errors
    /// Returns an error for any other word.
    fn asked(args: &[String]) -> XResult<Self> {
        match args.first().map(String::as_str) {
            None if cfg!(windows) => Ok(Self::Windows),
            None | Some("macos") => Ok(Self::MacOs),
            Some("windows") => Ok(Self::Windows),
            Some(_) => Err(USAGE.to_string()),
        }
    }

    /// Names the system for people.
    ///
    /// # Returns
    /// Its name.
    fn name(self) -> &'static str {
        match self {
            Self::MacOs => "macOS",
            Self::Windows => "Windows",
        }
    }

    /// Names the target its programs are built for.
    ///
    /// # Returns
    /// The target triple.
    fn target(self) -> &'static str {
        match self {
            Self::MacOs => MACOS_TARGET,
            Self::Windows => WINDOWS_TARGET,
        }
    }

    /// Names the programs its package holds.
    ///
    /// # Returns
    /// Their crates.
    fn programs(self) -> &'static [&'static str] {
        match self {
            Self::MacOs => &["rustle"],
            Self::Windows => &["rustle", "rustle-helper"],
        }
    }
}

/// Prints the notice of a package, with the texts of its crates.
///
/// # Arguments
/// * `args` - The system, or nothing for this one.
///
/// # Errors
/// Returns an error when the notice cannot be written.
pub fn print(args: &[String]) -> XResult<()> {
    print!("{}", notice(System::asked(args)?)?);
    Ok(())
}

/// Writes the licence files of a package.
///
/// # Arguments
/// * `system` - The system the package is for.
/// * `folder` - Where they go.
///
/// # Errors
/// Returns an error when a crate has no licence text or a file cannot be written.
pub fn ship(system: System, folder: &Path) -> XResult<()> {
    let root = workspace_root();
    fs::create_dir_all(folder).map_err(io_context("create the folder of licences"))?;
    let console = (system == System::Windows).then_some(CONSOLE_FILE);
    for (from, to) in FILES.into_iter().chain(console) {
        fs::copy(root.join(from), folder.join(to)).map_err(io_context(format!("copy {from}")))?;
    }
    let notice = notice(system)?;
    println!("licences: {} bytes in {}", notice.len(), NOTICE.1);
    fs::write(folder.join(NOTICE.1), notice).map_err(io_context("write the notice"))
}

/// Writes Rustle's notice and the texts of the crates in a package after it.
///
/// # Arguments
/// * `system` - The system the package is for.
///
/// # Returns
/// The text.
///
/// # Errors
/// Returns an error when the notice or the crates cannot be read, or a crate has no licence text.
fn notice(system: System) -> XResult<String> {
    let own = fs::read_to_string(workspace_root().join(NOTICE.0))
        .map_err(io_context("read the notice"))?;
    let crates = linked(system.target(), system.programs())?;
    Ok(format!(
        "{}\n\n{}",
        tidy(&own),
        crate_texts(system.name(), &crates)?
    ))
}

/// Lists crates with the licence each is used under, and every licence text once.
///
/// # Arguments
/// * `system` - The name of the system.
/// * `crates` - The crates.
///
/// # Returns
/// The text.
///
/// # Errors
/// Returns an error naming every crate without a licence Rustle knows and has a text for.
fn crate_texts(system: &str, crates: &[Crate]) -> XResult<String> {
    let mut list = String::new();
    let mut texts: Vec<(String, Vec<String>)> = Vec::new();
    let mut places: HashMap<String, usize> = HashMap::new();
    let mut unknown = Vec::new();
    for package in crates {
        let name = format!("{} {}", package.id.name, package.id.version);
        let Some(choice) = choose(package) else {
            unknown.push(format!("{name} ({})", package.offers));
            continue;
        };
        let used = choice.licenses.join(" AND ");
        list.push_str(&format!("{name}: {used}"));
        if used != package.offers {
            list.push_str(&format!(", offered as {}", package.offers));
        }
        if !choice.without_file.is_empty() {
            list.push_str(", standard text");
        }
        list.push('\n');
        for text in choice.texts {
            let place = *places.entry(one_line(&text)).or_insert_with(|| {
                texts.push((tidy(&text), Vec::new()));
                texts.len() - 1
            });
            if !texts[place].1.contains(&name) {
                texts[place].1.push(name.clone());
            }
        }
    }
    if !unknown.is_empty() {
        return Err(format!(
            "no known licence with a text for {}",
            unknown.join(", ")
        ));
    }
    let (thick, thin) = ("=".repeat(WIDTH), "-".repeat(WIDTH));
    let mut whole = format!(
        "{thick}\nRust crates in Rustle for {system}\n{thick}\n\n\
         Each crate is used under the license named after it. Where its authors offer a\n\
         choice, the line also says what they offer. \"Standard text\" marks a crate that\n\
         comes without a license file. Apart from the changes named above, the source\n\
         code of a crate is at https://crates.io/crates/<name>/<version>.\n\n\
         {list}\n\
         The license files and notices of these crates follow, equal texts only once.\n"
    );
    for (text, names) in texts {
        whole.push_str(&format!(
            "\n{thin}\n{}\n{thin}\n\n{text}\n",
            wrapped(&names)
        ));
    }
    Ok(whole)
}

/// Joins names with commas in lines of limited length.
///
/// # Arguments
/// * `names` - The names.
///
/// # Returns
/// The lines.
fn wrapped(names: &[String]) -> String {
    let mut lines = String::new();
    let mut length = 0;
    for (at, name) in names.iter().enumerate() {
        let comma = if at + 1 < names.len() { "," } else { "" };
        let size = name.len() + comma.len();
        if length > 0 && length + 1 + size > WIDTH {
            lines.push('\n');
            length = 0;
        } else if length > 0 {
            lines.push(' ');
            length += 1;
        }
        lines.push_str(name);
        lines.push_str(comma);
        length += size;
    }
    lines
}

/// Takes the spaces at the ends of lines and the empty lines around a text away.
///
/// # Arguments
/// * `text` - The text.
///
/// # Returns
/// The same words, with one kind of line end.
fn tidy(text: &str) -> String {
    let lines: Vec<&str> = text
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim_end)
        .collect();
    lines.join("\n").trim_matches('\n').to_string()
}

#[cfg(test)]
mod tests {
    use super::choice::Paper;
    use super::crates::Id;
    use super::*;

    fn package(name: &str, offers: &str, texts: &[&str]) -> Crate {
        Crate {
            id: Id {
                name: name.to_string(),
                version: "1.0.0".to_string(),
            },
            offers: offers.to_string(),
            authors: Vec::new(),
            papers: texts
                .iter()
                .map(|text| Paper {
                    text: text.to_string(),
                    is_notice: false,
                })
                .collect(),
        }
    }

    #[test]
    fn equal_texts_are_written_once_with_the_crates_that_share_them() {
        let mit = include_str!("licenses/standard/MIT.txt").replace("<holders>", "Ana");
        let broken_elsewhere = mit.replace("obtaining a copy\nof", "obtaining a\r\ncopy of  ");
        assert_ne!(mit, broken_elsewhere);
        let text = crate_texts(
            "macOS",
            &[
                package("one", "MIT", &[&mit]),
                package("three", "MIT", &[&mit.replace("Ana", "Luis")]),
                package("two", "MIT/Apache-2.0", &[&broken_elsewhere]),
            ],
        )
        .unwrap();
        assert!(text.contains("\none 1.0.0: MIT\n"));
        assert!(text.contains("\ntwo 1.0.0: MIT, offered as MIT/Apache-2.0\n"));
        assert!(text.contains("-\none 1.0.0, two 1.0.0\n-"));
        assert!(text.contains("-\nthree 1.0.0\n-"));
        assert_eq!(text.matches("Copyright (c) Ana").count(), 1);
        assert_eq!(text.matches("Copyright (c) Luis").count(), 1);
    }

    #[test]
    fn every_crate_without_a_known_licence_is_named() {
        let crates = [
            package("one", "GPL-3.0-only", &["GNU GENERAL PUBLIC LICENSE"]),
            package("two", "MIT", &[]),
            package("three", "", &["Mine"]),
        ];
        let error = crate_texts("macOS", &crates).unwrap_err();
        assert!(error.contains("one 1.0.0 (GPL-3.0-only), three 1.0.0 ()"));
        assert!(!error.contains("two"));
    }

    #[test]
    fn long_lists_of_names_are_broken_between_them() {
        let names: Vec<String> = (0..40).map(|at| format!("crate-{at} 1.0.0")).collect();
        let lines = wrapped(&names);
        assert!(lines.lines().count() > 1);
        assert!(lines.lines().all(|line| line.len() <= WIDTH));
        assert_eq!(one_line(&lines), names.join(", "));
    }

    #[test]
    fn the_notice_names_the_crates_of_this_system() {
        let text = notice(System::asked(&[]).unwrap()).unwrap();
        for name in ["gpui", "alacritty_terminal", "vte", "serde_json"] {
            assert!(text.contains(&format!("\n{name} ")), "{name}");
        }
        assert!(!text.contains("\nrustle 0") && !text.contains("\nsyn "));
        assert!(!text.contains(char::REPLACEMENT_CHARACTER));
    }

    #[test]
    fn windows_gets_only_the_files_an_installed_copy_accepts() {
        let accepted = fs::read_to_string(
            workspace_root().join("crates/rustle-windows/src/update/release.rs"),
        )
        .unwrap();
        for (_, name) in FILES.into_iter().chain([CONSOLE_FILE, NOTICE]) {
            assert!(
                accepted.contains(&format!("    \"licenses/{name}\",\n")),
                "{name}"
            );
        }
    }
}
