use std::path::PathBuf;

use rustle_pty::{PtySize, Purpose, SpawnSpec};
use rustle_shell::{LaunchRequest, ShellKind, launch};
use rustle_term::Terminal;

use crate::pane::{NONCE, Pane, new_scratch};

pub struct Start<'a> {
    pub profile: Option<&'a str>,
    pub files: &'a [(&'a str, &'a str)],
    pub env: &'a [(&'a str, &'a str)],
    pub folder: Option<PathBuf>,
    pub aliases: Option<PathBuf>,
    pub script: bool,
    pub integrated: bool,
    pub size: (u16, u16),
}

impl<'a> Start<'a> {
    pub fn new() -> Self {
        Self {
            profile: None,
            files: &[],
            env: &[],
            folder: None,
            aliases: None,
            script: true,
            integrated: true,
            size: (100, 30),
        }
    }

    pub fn with(profile: &'a str) -> Self {
        Self {
            profile: Some(profile),
            ..Self::new()
        }
    }

    pub fn open(&self) -> Pane {
        let pane = self.launch();
        pane.wait("the first prompt", Terminal::editing);
        pane
    }

    pub fn launch(&self) -> Pane {
        let scratch = new_scratch();
        let home = scratch.join("casa de Ana Ñandú");
        std::fs::create_dir_all(&home).unwrap();
        let profile = self.profile.map(|text| (".bash_profile", text));
        for (name, text) in self.files.iter().copied().chain(profile) {
            std::fs::write(home.join(name), text).unwrap();
        }
        let run_file = scratch.join("run it's here");
        let program = crate::program();
        let mut args = vec!["--login".to_string(), "-i".to_string()];
        let mut env = vec![
            ("HOME".to_string(), home.to_string_lossy().into_owned()),
            ("CHERE_INVOKING".to_string(), "1".to_string()),
            ("TERM".to_string(), "xterm-256color".to_string()),
            ("LANG".to_string(), "en_US.UTF-8".to_string()),
            (
                "BASH_SILENCE_DEPRECATION_WARNING".to_string(),
                "1".to_string(),
            ),
        ];
        if self.integrated {
            let missing = scratch.join("no such folder");
            let launch = launch(LaunchRequest {
                program: &program,
                args: &args,
                integration_dir: if self.script { &scratch } else { &missing },
                nonce: NONCE,
                inherited_zdotdir: None,
                aliases: self.aliases.as_deref(),
                run_file: Some(&run_file),
            });
            args = launch.args;
            env.extend(launch.env);
        }
        env.extend(
            self.env
                .iter()
                .map(|(name, value)| (name.to_string(), value.to_string())),
        );
        let (cols, rows) = self.size;
        let spec = SpawnSpec {
            purpose: Purpose::Pane,
            program,
            argv0: None,
            args,
            cwd: self.folder.clone().unwrap_or(home),
            env,
            env_remove: ["HISTFILE", "PROMPT_COMMAND", "PS1"]
                .map(str::to_string)
                .into(),
            clear_env: false,
            size: PtySize {
                cols,
                rows,
                cell_width: 8,
                cell_height: 16,
            },
        };
        Pane::open(spec, self.integrated, scratch, run_file, ShellKind::Bash)
    }
}
