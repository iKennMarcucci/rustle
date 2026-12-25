use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::choice::Paper;
use crate::util::{XResult, cargo, io_context, output, workspace_root};

const PAPER_NAMES: [&str; 8] = [
    "LICENSE",
    "LICENCE",
    "COPYING",
    "COPYRIGHT",
    "NOTICE",
    "AUTHORS",
    "PATENTS",
    "THIRD-PARTY",
];
const NOTICE_NAMES: [&str; 5] = ["COPYRIGHT", "NOTICE", "AUTHORS", "PATENTS", "THIRD-PARTY"];
const SOURCE_FOLDER: &str = "src";

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Id {
    pub name: String,
    pub version: String,
}

pub struct Crate {
    pub id: Id,
    pub offers: String,
    pub authors: Vec<String>,
    pub papers: Vec<Paper>,
}

/// Reads the crates of others that are linked into some programs, not those that only take part in the build.
///
/// # Arguments
/// * `target` - The target triple.
/// * `programs` - The workspace crates of the programs.
///
/// # Returns
/// The crates by name, with their licence files.
///
/// # Errors
/// Returns an error when cargo fails, `Cargo.lock` is out of date or a file cannot be read.
pub fn linked(target: &str, programs: &[&str]) -> XResult<Vec<Crate>> {
    let root = workspace_root();
    let mut tree = cargo();
    tree.current_dir(&root)
        .args(["tree", "--locked", "--target", target])
        .args(["--edges", "normal,no-proc-macro"])
        .args(["--prefix", "none", "--format", "{p}"]);
    for program in programs {
        tree.args(["--package", program]);
    }
    let raw = output(
        cargo()
            .current_dir(&root)
            .args(["metadata", "--locked", "--format-version", "1"])
            .args(["--filter-platform", target]),
    )?;
    let metadata: Value =
        serde_json::from_str(&raw).map_err(|error| format!("invalid metadata: {error}"))?;
    let own = own_crates(&metadata);
    let known: BTreeMap<Id, &Value> = metadata["packages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|package| Some((id_of(package)?, package)))
        .collect();
    named_in(&output(&mut tree)?)
        .into_iter()
        .filter(|id| !own.contains(id))
        .map(|id| match known.get(&id) {
            Some(package) => read(id, package),
            None => Err(format!(
                "cargo does not describe {} {}",
                id.name, id.version
            )),
        })
        .collect()
}

/// Reads the crates a dependency tree names.
///
/// # Arguments
/// * `tree` - What `cargo tree` printed, a crate and its version at the start of each line.
///
/// # Returns
/// The crates, each once.
fn named_in(tree: &str) -> BTreeSet<Id> {
    tree.lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            Some(Id {
                name: words.next()?.to_string(),
                version: words.next()?.strip_prefix('v')?.to_string(),
            })
        })
        .collect()
}

/// Names the crates of the workspace itself.
///
/// # Arguments
/// * `metadata` - What `cargo metadata` printed.
///
/// # Returns
/// The crates.
fn own_crates(metadata: &Value) -> BTreeSet<Id> {
    let members = metadata["workspace_members"].as_array();
    let is_member = |package: &&Value| members.is_some_and(|ids| ids.contains(&package["id"]));
    metadata["packages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(is_member)
        .filter_map(id_of)
        .collect()
}

/// Reads the name and the version of a package.
///
/// # Arguments
/// * `package` - An entry of `packages` in `cargo metadata`.
///
/// # Returns
/// Both, or `None` when one is missing.
fn id_of(package: &Value) -> Option<Id> {
    Some(Id {
        name: package["name"].as_str()?.to_string(),
        version: package["version"].as_str()?.to_string(),
    })
}

/// Reads what a crate says about its licence and its licence files.
///
/// # Arguments
/// * `id` - The crate.
/// * `package` - Its entry in `cargo metadata`.
///
/// # Returns
/// The crate.
///
/// # Errors
/// Returns an error when its folder is unknown or a file cannot be read.
fn read(id: Id, package: &Value) -> XResult<Crate> {
    let folder = package["manifest_path"]
        .as_str()
        .and_then(|manifest| Path::new(manifest).parent())
        .ok_or_else(|| format!("{} {} has no folder", id.name, id.version))?;
    let mut paths = paper_paths(folder)?;
    let sources = folder.join(SOURCE_FOLDER);
    if sources.is_dir() {
        visit(&sources, &mut paths)?;
    }
    paths.extend(
        package["license_file"]
            .as_str()
            .map(|file| folder.join(file)),
    );
    let papers = paths
        .iter()
        .map(|path| read_paper(path))
        .collect::<XResult<_>>()?;
    let authors = package["authors"].as_array().into_iter().flatten();
    Ok(Crate {
        id,
        offers: package["license"].as_str().unwrap_or_default().to_string(),
        authors: authors
            .filter_map(|author| author.as_str()?.split('<').next())
            .map(|author| author.trim().to_string())
            .collect(),
        papers,
    })
}

/// Collects the licence files of a folder of sources and of the folders in it.
///
/// # Arguments
/// * `folder` - The folder.
/// * `paths` - Collector for the files.
///
/// # Errors
/// Returns an error when a folder cannot be read.
fn visit(folder: &Path, paths: &mut Vec<PathBuf>) -> XResult<()> {
    paths.extend(paper_paths(folder)?);
    for path in entries(folder)? {
        if path.is_dir() {
            visit(&path, paths)?;
        }
    }
    Ok(())
}

/// Finds the licence files directly in a folder.
///
/// # Arguments
/// * `folder` - The folder.
///
/// # Returns
/// Their paths, by name.
///
/// # Errors
/// Returns an error when the folder cannot be read.
fn paper_paths(folder: &Path) -> XResult<Vec<PathBuf>> {
    let is_paper = |path: &PathBuf| path.is_file() && is_named(path, &PAPER_NAMES);
    Ok(entries(folder)?.into_iter().filter(is_paper).collect())
}

/// Lists what is in a folder.
///
/// # Arguments
/// * `folder` - The folder.
///
/// # Returns
/// The paths, by name.
///
/// # Errors
/// Returns an error when the folder cannot be read.
fn entries(folder: &Path) -> XResult<Vec<PathBuf>> {
    let mut paths = fs::read_dir(folder)
        .and_then(|entries| {
            entries
                .map(|entry| entry.map(|entry| entry.path()))
                .collect::<Result<Vec<_>, _>>()
        })
        .map_err(io_context(format!("read {}", folder.display())))?;
    paths.sort();
    Ok(paths)
}

/// Tells whether the name of a file that is not Rust code holds one of some words.
///
/// # Arguments
/// * `path` - The file.
/// * `words` - The words, in capitals.
///
/// # Returns
/// True when it does.
fn is_named(path: &Path, words: &[&str]) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let name = name.to_uppercase();
    !name.ends_with(".RS") && words.iter().any(|word| name.contains(word))
}

/// Reads a licence file, taking it for Latin-1 when it is not UTF-8.
///
/// # Arguments
/// * `path` - The file.
///
/// # Returns
/// Its text, with what its name says about it.
///
/// # Errors
/// Returns an error when it cannot be read.
fn read_paper(path: &Path) -> XResult<Paper> {
    let bytes = fs::read(path).map_err(io_context(format!("read {}", path.display())))?;
    let text = String::from_utf8(bytes)
        .unwrap_or_else(|error| error.as_bytes().iter().copied().map(char::from).collect());
    Ok(Paper {
        text,
        is_notice: is_named(path, &NOTICE_NAMES),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn id(name: &str, version: &str) -> Id {
        Id {
            name: name.to_string(),
            version: version.to_string(),
        }
    }

    #[test]
    fn a_tree_names_each_crate_once() {
        let tree = concat!(
            "rustle v0.0.0 (/a folder/crates/rustle)\n",
            "libc v0.2.191\n",
            "\n",
            "spin v0.9.9\n",
            "spin v0.10.1\n",
            "libc v0.2.191 (*)\n",
        );
        assert_eq!(
            named_in(tree).into_iter().collect::<Vec<_>>(),
            [
                id("libc", "0.2.191"),
                id("rustle", "0.0.0"),
                id("spin", "0.10.1"),
                id("spin", "0.9.9"),
            ]
        );
    }

    #[test]
    fn a_patched_crate_in_a_folder_belongs_to_somebody_else() {
        let metadata = json!({
            "workspace_members": ["path+file:///r/crates/rustle#0.0.0"],
            "packages": [
                {"id": "path+file:///r/crates/rustle#0.0.0", "name": "rustle", "version": "0.0.0"},
                {"id": "path+file:///r/vendor/gpui#0.3.0", "name": "gpui", "version": "0.3.0"},
            ],
        });
        let own: Vec<Id> = own_crates(&metadata).into_iter().collect();
        assert_eq!(own, [id("rustle", "0.0.0")]);
    }

    #[test]
    fn licence_files_are_found_by_name_and_code_is_not() {
        let named = |name: &str| is_named(Path::new(name), &PAPER_NAMES);
        for name in [
            "LICENSE",
            "license-apache-2.0",
            "LICENCE",
            "UNLICENSE",
            "LICENSE-MIT.md",
            "COPYING",
            "LICENSE-THIRD-PARTY",
        ] {
            assert!(named(name), "{name}");
        }
        for name in ["copying.rs", "README.md", "Cargo.toml"] {
            assert!(!named(name), "{name}");
        }
        assert!(is_named(Path::new("COPYRIGHT"), &NOTICE_NAMES));
        assert!(!is_named(Path::new("LICENSE-MIT"), &NOTICE_NAMES));
    }
}
