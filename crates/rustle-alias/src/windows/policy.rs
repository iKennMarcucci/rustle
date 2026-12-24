const QUESTION: &str = r"if ($PSEdition -eq 'Core') { Import-Module $PSHOME\Microsoft.PowerShell.Security.dll }; ((Get-ExecutionPolicy), (Get-ExecutionPolicy -Scope MachinePolicy), (Get-ExecutionPolicy -Scope UserPolicy)) -join ' '";
const BLOCKING: [&str; 3] = ["Restricted", "AllSigned", "Undefined"];
const UNSET: &str = "Undefined";

pub const POLICY_COMMAND: &str = "Set-ExecutionPolicy -Scope CurrentUser RemoteSigned";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptPolicy {
    Allowed,
    Blocked,
    BlockedByOrganization,
}

impl ScriptPolicy {
    /// Reads what a PowerShell answered to `policy_question`.
    ///
    /// # Arguments
    /// * `answer` - Its output: the policy in force, then the two an organization can set.
    ///
    /// # Returns
    /// Whether it runs a profile, or `None` when it did not answer.
    pub fn parse(answer: &str) -> Option<Self> {
        let mut words = answer.split_whitespace();
        let current = words.next()?;
        Some(if !BLOCKING.contains(&current) {
            Self::Allowed
        } else if words.any(|word| word != UNSET) {
            Self::BlockedByOrganization
        } else {
            Self::Blocked
        })
    }
}

/// Builds the arguments that make a hidden PowerShell tell its execution policy, which it only reads.
///
/// # Returns
/// The arguments; no profile is loaded and PowerShell 7 reads no file of its own that the policy may block.
pub fn policy_question() -> [String; 5] {
    [
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        QUESTION,
    ]
    .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_policy_that_stops_profiles_blocks_and_an_organization_is_named() {
        for (answer, policy) in [
            ("RemoteSigned Undefined Undefined", ScriptPolicy::Allowed),
            (
                "Unrestricted Undefined Undefined\r\n",
                ScriptPolicy::Allowed,
            ),
            ("Bypass", ScriptPolicy::Allowed),
            ("Restricted Undefined Undefined", ScriptPolicy::Blocked),
            ("AllSigned Undefined Undefined", ScriptPolicy::Blocked),
            (
                "AllSigned AllSigned Undefined",
                ScriptPolicy::BlockedByOrganization,
            ),
            (
                "Restricted Undefined Restricted",
                ScriptPolicy::BlockedByOrganization,
            ),
        ] {
            assert_eq!(ScriptPolicy::parse(answer), Some(policy), "{answer}");
        }
        assert_eq!(ScriptPolicy::parse(" \r\n"), None);
    }

    #[test]
    fn the_question_changes_nothing() {
        let text = policy_question().join(" ");
        assert!(!text.contains("Set-") && !text.contains(" -ExecutionPolicy"));
        assert!(!text.contains('"') && !text.contains("-EncodedCommand"));
    }
}
