const DEFAULT: &str = ".COM;.EXE;.BAT;.CMD";
const POWERSHELL_SCRIPT: &str = "ps1";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathExt {
    extensions: Vec<String>,
}

impl PathExt {
    /// Reads the value of `PATHEXT`.
    ///
    /// # Arguments
    /// * `value` - The value, as in `.COM;.EXE;.BAT`; the four oldest endings stand in for an empty one.
    ///
    /// # Returns
    /// The endings that make a file a command.
    pub fn parse(value: &str) -> Self {
        let read = |value: &str| -> Vec<String> {
            value
                .split(';')
                .filter_map(|ending| ending.trim().strip_prefix('.'))
                .filter(|ending| !ending.is_empty())
                .map(str::to_ascii_lowercase)
                .collect()
        };
        let extensions = Some(read(value))
            .filter(|found| !found.is_empty())
            .unwrap_or_else(|| read(DEFAULT));
        Self { extensions }
    }

    /// Adds PowerShell's scripts, which it runs whatever `PATHEXT` says.
    ///
    /// # Returns
    /// The endings with `.ps1` among them.
    pub fn with_powershell_scripts(mut self) -> Self {
        if !self
            .extensions
            .iter()
            .any(|known| known == POWERSHELL_SCRIPT)
        {
            self.extensions.push(POWERSHELL_SCRIPT.to_string());
        }
        self
    }

    /// Gives the name that runs a file.
    ///
    /// # Arguments
    /// * `file` - The file name.
    ///
    /// # Returns
    /// The name without its ending, or `None` when the ending makes no command.
    pub fn command<'a>(&self, file: &'a str) -> Option<&'a str> {
        let (stem, ending) = file.rsplit_once('.')?;
        let runs = !stem.is_empty()
            && self
                .extensions
                .iter()
                .any(|known| known.eq_ignore_ascii_case(ending));
        runs.then_some(stem)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listed_endings_make_commands_in_any_case() {
        let endings = PathExt::parse(".COM;.EXE; .Cmd ;;JS;.");
        for (file, command) in [
            ("git.exe", Some("git")),
            ("NPM.CMD", Some("NPM")),
            ("my.tool.exe", Some("my.tool")),
            ("notes.txt", None),
            ("build.js", None),
            ("tool.ps1", None),
            ("README", None),
            (".exe", None),
        ] {
            assert_eq!(endings.command(file), command, "{file}");
        }
    }

    #[test]
    fn an_empty_value_keeps_the_oldest_endings_and_powershell_adds_its_scripts() {
        let endings = PathExt::parse("");
        assert_eq!(endings.command("a.bat"), Some("a"));
        assert_eq!(endings.command("a.ps1"), None);
        let scripts = endings.with_powershell_scripts();
        assert_eq!(scripts.command("a.ps1"), Some("a"));
        assert_eq!(scripts.clone().with_powershell_scripts(), scripts);
    }
}
