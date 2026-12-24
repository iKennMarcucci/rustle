use std::path::PathBuf;

use crate::ShellKind;

const FALLBACK_NAME: &str = "sh";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellProfile {
    pub id: String,
    pub kind: ShellKind,
    pub program: PathBuf,
    pub args: Vec<String>,
    pub name: String,
}

impl ShellProfile {
    /// Describes a login shell known only by its program.
    ///
    /// # Arguments
    /// * `program` - The shell's program.
    ///
    /// # Returns
    /// The shell named after its file, started without arguments.
    pub fn login(program: PathBuf) -> Self {
        let name = program.file_name().map_or_else(
            || FALLBACK_NAME.to_string(),
            |name| name.to_string_lossy().into_owned(),
        );
        Self {
            id: name.clone(),
            kind: ShellKind::detect(&program),
            program,
            args: Vec::new(),
            name,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_login_shell_is_named_after_its_program() {
        let shell = ShellProfile::login(PathBuf::from("/opt/homebrew/bin/bash"));
        assert_eq!((shell.id.as_str(), shell.name.as_str()), ("bash", "bash"));
        assert_eq!(shell.kind, ShellKind::Bash);
        assert!(shell.args.is_empty());
        let odd = ShellProfile::login(PathBuf::from("/"));
        assert_eq!((odd.name.as_str(), odd.kind), ("sh", ShellKind::Other));
    }
}
