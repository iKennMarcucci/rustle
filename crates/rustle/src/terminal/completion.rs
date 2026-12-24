use std::path::Path;
use std::sync::{Arc, LazyLock};

use rustle_editor::complete::{Commands, FileEntry, Listing, Sources};
use rustle_editor::specs::{Spec, SpecPack, inflate};

use super::folders::FileCache;
use super::generators::Outputs;

const PACK: &[u8] = include_bytes!("../../../../assets/specs/specs.bin");
static SPECS: LazyLock<Option<SpecPack>> = LazyLock::new(|| SpecPack::open(PACK, inflate));

pub struct AppSources<'a> {
    pub commands: &'a Commands,
    pub files: &'a FileCache,
    pub outputs: &'a Outputs,
    pub cwd: &'a Path,
    pub git_root: Option<&'a str>,
}

impl Sources for AppSources<'_> {
    fn commands(&self) -> &Commands {
        self.commands
    }

    fn spec(&self, key: &str) -> Option<Arc<Spec>> {
        SPECS.as_ref()?.get(key)
    }

    fn describe(&self, name: &str) -> Option<String> {
        SPECS.as_ref()?.describe(name).map(str::to_string)
    }

    fn files(&self, folder: &Path) -> Vec<FileEntry> {
        self.listing(folder).to_vec()
    }

    fn listing(&self, folder: &Path) -> Arc<Listing> {
        self.files.list(folder)
    }

    fn variable(&self, name: &str) -> Option<String> {
        std::env::var(name).ok()
    }

    fn git_bash_root(&self) -> Option<&str> {
        self.git_root
    }

    fn output(&self, script: &[String]) -> Option<Arc<str>> {
        self.outputs.get(self.cwd, script)
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    mod unix_tests;

    use super::*;
    use rustle_editor::complete::{Kind, Request, complete};
    use rustle_shell::{PathScanner, ShellMetadata};
    use std::fs;
    use std::time::{Duration, Instant};

    #[test]
    fn the_embedded_pack_opens_and_describes_commands() {
        let specs = SPECS.as_ref().expect("the embedded pack opens");
        assert!(specs.describe("git").is_some());
        assert!(
            specs
                .get("git")
                .is_some_and(|spec| !spec.subcommands.is_empty())
        );
    }

    #[test]
    fn real_specs_offer_folders_for_cd_and_files_for_scripts() {
        let folder = std::env::temp_dir().join(format!("rustle-paths-{}", std::process::id()));
        fs::create_dir_all(folder.join("Applications")).unwrap();
        fs::write(folder.join("notes.txt"), "x").unwrap();
        let cache = FileCache::default();
        let commands = Commands::default();
        let outputs = Outputs::default();
        let sources = AppSources {
            commands: &commands,
            files: &cache,
            outputs: &outputs,
            cwd: &folder,
            git_root: None,
        };
        let first = |text: &str| {
            let request = Request {
                text,
                cursor: text.len(),
                cwd: &folder,
                home: &folder,
                comments: true,
            };
            complete(&request, &sources)
                .unwrap()
                .items
                .first()
                .map(|item| (item.kind, item.insert.clone()))
        };
        assert_eq!(
            first("cd Ap"),
            Some((Kind::Folder, "Applications/".to_string()))
        );
        assert_eq!(first("cd no"), None);
        assert_eq!(
            first("cd ~/Ap"),
            Some((Kind::Folder, "~/Applications/".to_string()))
        );
        assert_eq!(
            first("pushd Ap"),
            Some((Kind::Folder, "Applications/".to_string()))
        );
        assert_eq!(
            first("python3 no"),
            Some((Kind::File, "notes.txt ".to_string()))
        );
        assert_eq!(
            first("node no"),
            Some((Kind::File, "notes.txt ".to_string()))
        );
        assert_eq!(
            first("ls Ap"),
            Some((Kind::Folder, "Applications/".to_string()))
        );
        assert_eq!(first("git commit -m no"), None);
        fs::remove_dir_all(&folder).unwrap();
    }

    struct Listed(Vec<String>);

    impl PathScanner for Listed {
        fn executables(&self, _directory: &Path) -> Vec<String> {
            self.0.clone()
        }

        fn is_directory(&self, _path: &Path) -> bool {
            false
        }
    }

    const FRAME: Duration = Duration::from_micros(4_167);
    const DEBUG_FRAMES: u32 = 6;
    const RUNS: usize = 9;

    fn frame_budget() -> Duration {
        if cfg!(debug_assertions) {
            FRAME * DEBUG_FRAMES
        } else {
            FRAME
        }
    }

    fn median(mut runs: Vec<Duration>) -> Duration {
        runs.sort();
        runs[runs.len() / 2]
    }

    #[test]
    fn every_spec_in_the_pack_decodes_within_a_frame() {
        let fresh = SpecPack::open(PACK, inflate).unwrap();
        let names: Vec<String> = fresh.names().map(str::to_string).collect();
        assert!(names.len() > 500, "{}", names.len());
        let decode = |pack: &SpecPack, name: &str| {
            let started = Instant::now();
            assert!(pack.get(name).is_some(), "{name} decodes");
            started.elapsed()
        };
        for name in &names {
            if decode(&fresh, name) <= frame_budget() {
                continue;
            }
            let again = (0..RUNS)
                .map(|_| decode(&SpecPack::open(PACK, inflate).unwrap(), name))
                .collect();
            let typical = median(again);
            assert!(typical <= frame_budget(), "{name} took {typical:?}");
        }
    }

    #[test]
    fn completion_on_large_folders_commands_and_branches_fits_in_a_frame() {
        let folder = std::env::temp_dir().join(format!("rustle-latency-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        for index in 0..3000 {
            fs::write(folder.join(format!("file-{index:04}.txt")), "").unwrap();
        }
        let specs = SPECS.as_ref().unwrap();
        let mut names: Vec<String> = specs.names().map(str::to_string).collect();
        names.extend((0..4000).map(|index| format!("tool{index}")));
        let metadata = ShellMetadata {
            path: "/bin".to_string(),
            ..ShellMetadata::default()
        };
        let commands = Commands::new(&metadata, &Listed(names));
        let cache = FileCache::default();
        let outputs = Outputs::default();
        let sources = AppSources {
            commands: &commands,
            files: &cache,
            outputs: &outputs,
            cwd: &folder,
            git_root: None,
        };
        let run = |text: &str| {
            let request = Request {
                text,
                cursor: text.len(),
                cwd: &folder,
                home: &folder,
                comments: true,
            };
            complete(&request, &sources).unwrap()
        };
        let branches = run("git checkout ")
            .generators
            .into_iter()
            .find(|generator| generator.script.iter().any(|word| word == "branch"))
            .unwrap()
            .script;
        let listed: String = (0..2000)
            .map(|index| format!("  feature/branch-{index}\n"))
            .collect();
        outputs.store(&folder, &branches, Arc::from(listed));
        let cases = [
            ("g", Kind::Command),
            ("t", Kind::Command),
            ("git ", Kind::Subcommand),
            ("git checkout ", Kind::Value),
            ("git checkout fe", Kind::Value),
            ("docker run --", Kind::Option),
            ("kubectl ", Kind::Subcommand),
            ("ls ", Kind::File),
            ("cat file-1", Kind::File),
            ("sudo git com", Kind::Subcommand),
        ];
        for (text, kind) in cases {
            assert_eq!(run(text).items[0].kind, kind, "{text}");
            let runs = (0..RUNS)
                .map(|_| {
                    let started = Instant::now();
                    run(text);
                    started.elapsed()
                })
                .collect();
            let typical = median(runs);
            assert!(typical <= frame_budget(), "{text:?} took {typical:?}");
        }
        fs::remove_dir_all(&folder).unwrap();
    }
}
