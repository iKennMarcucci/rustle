mod bash;
mod book;
mod cmd;
mod policy;
mod powershell;
mod startup;

pub use bash::bash_aliases;
pub use book::{AliasDocument, Managed, WindowsAliases};
pub use cmd::{cmd_aliases, expand_alias};
pub use policy::{POLICY_COMMAND, ScriptPolicy, policy_question};
pub use powershell::powershell_aliases;
pub use startup::{
    StartupError, StartupFs, StartupText, loader_line, remove_startup_lines, set_startup,
    startup_status, startup_targets,
};
