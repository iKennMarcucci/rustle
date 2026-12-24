#![forbid(unsafe_code)]

mod book;
mod file;
mod model;
mod rc;
mod shells;
mod windows;

pub use book::{
    ALIAS_FILE, AliasFs, Creation, FsError, FsErrorKind, MAX_FILE_BYTES, RcRemoval, RcStatus,
    SaveError, aliases_path, delete, load, offer_rc, rc_status, rc_targets, remove_rc_lines, save,
    set_rc,
};
pub use file::{AliasFile, HEADER, alias_line, single_quoted};
pub use model::{
    Alias, MAX_DESCRIPTION, MAX_NAME, MAX_VALUE, Problem, description_problem, name_problem,
    value_problem,
};
pub use rc::{
    BASH_LOGIN_FILES, BASH_RC, RC_LINE, RC_MARK, RcShell, RcState, RcTarget, Refusal, ZSH_RC,
    bash_rc, rc_candidates, rc_state, with_rc_line, without_rc_line, zsh_rc,
};
pub use shells::{AliasShell, aliases_of, name_problem_in, same_name, value_problem_in};
pub use windows::{
    AliasDocument, Managed, POLICY_COMMAND, ScriptPolicy, StartupError, StartupFs, StartupText,
    WindowsAliases, bash_aliases, cmd_aliases, expand_alias, loader_line, policy_question,
    powershell_aliases, remove_startup_lines, set_startup, startup_status, startup_targets,
};
