use std::time::Duration;

use rustle_term::Terminal;

use super::pane::INTERRUPT;

pub const QUIET: Duration = Duration::from_secs(1);

#[derive(Debug, Default)]
pub struct EarlyKeys {
    keys: Vec<u8>,
    loading: bool,
}

impl EarlyKeys {
    /// Follows a shell that starts and gets what was typed before it.
    ///
    /// # Arguments
    /// * `mixes_keys` - Whether it loses or mixes up the keys it finds waiting while it loads, as Git Bash does.
    pub fn shell_starts(&mut self, mixes_keys: bool) {
        self.loading = mixes_keys;
    }

    /// Adds keys behind those that wait.
    ///
    /// # Arguments
    /// * `keys` - The bytes for the shell.
    pub fn push(&mut self, keys: Vec<u8>) {
        self.keys.extend(keys);
    }

    /// Tells whether the shell may not get keys yet.
    ///
    /// # Returns
    /// True until it reads them, for a shell that mixes them up.
    pub fn loading(&self) -> bool {
        self.loading
    }

    /// Takes the keys the shell may get now; its line editor turns bracketed paste on when it begins to read.
    ///
    /// # Arguments
    /// * `terminal` - The locked terminal.
    /// * `starting` - Whether the shell may still be loading its startup files.
    ///
    /// # Returns
    /// The keys in the order they were typed, empty while they have to wait; an interrupt lets them go.
    pub fn take(&mut self, terminal: &Terminal, starting: bool) -> Vec<u8> {
        self.loading &= starting && !terminal.modes().bracketed_paste;
        if self.loading && self.keys.last() != Some(&INTERRUPT) {
            return Vec::new();
        }
        std::mem::take(&mut self.keys)
    }

    /// Follows a shell that has shown nothing new for a while, which reads keys if it stopped where one types.
    ///
    /// # Arguments
    /// * `terminal` - The locked terminal.
    pub fn went_quiet(&mut self, terminal: &Terminal) {
        self.loading &= !terminal.modes().alt_screen && terminal.cursor_position().column == 0;
    }
}

#[cfg(test)]
mod tests {
    use rustle_core::theme::{Appearance, Theme};
    use rustle_term::GridSize;

    use super::*;
    use crate::terminal::pane::palette;

    const PROMPT: &[u8] = b"\x1b[?2004h\x1b]0;~\x07\r\nuser@pc MINGW64 ~\r\n$ ";
    const CLEAR: &[u8] = b"\x1b[H\x1b[2J\x1b[3J";

    fn git_bash() -> (EarlyKeys, Terminal) {
        let size = GridSize {
            columns: 40,
            rows: 6,
            cell_width: 8,
            cell_height: 16,
        };
        let mut early = EarlyKeys::default();
        early.push(b"ec".to_vec());
        early.shell_starts(true);
        let palette = palette(&Theme::builtin(Appearance::Dark));
        (early, Terminal::new(size, palette, 100))
    }

    fn typed(early: &mut EarlyKeys, keys: &[u8], terminal: &Terminal) -> Vec<u8> {
        early.push(keys.to_vec());
        early.take(terminal, true)
    }

    #[test]
    fn keys_wait_for_the_prompt_of_git_bash_whatever_its_startup_files_print() {
        let (mut early, mut terminal) = git_bash();
        assert!(typed(&mut early, b"h", &terminal).is_empty());
        for printed in [
            &b"\x1b[2J\x1b[H\x1b]0;Git Bash\x07"[..],
            b"Agent pid 1234\r\n",
            b"Loading",
            b" nvm\r\n",
        ] {
            terminal.feed(printed);
            assert!(typed(&mut early, b"o", &terminal).is_empty());
        }
        early.went_quiet(&terminal);
        assert!(early.take(&terminal, true).is_empty() && early.loading());
        terminal.feed(PROMPT);
        assert_eq!(early.take(&terminal, true), b"echoooo");
        assert_eq!(typed(&mut early, b"\r", &terminal), b"\r");
    }

    #[test]
    fn a_program_on_an_empty_screen_gets_its_keys_once_the_prompt_was_there() {
        let (mut early, mut terminal) = git_bash();
        terminal.feed(PROMPT);
        assert_eq!(early.take(&terminal, true), b"ec");
        terminal.feed(b"\x1b[?2004l\r");
        terminal.feed(CLEAR);
        assert!(terminal.live_lines().is_empty());
        assert_eq!(typed(&mut early, b"note", &terminal), b"note");
    }

    #[test]
    fn a_question_of_a_startup_file_and_a_prompt_without_bracketed_paste_get_keys_when_all_is_quiet()
     {
        for asks in [
            &b"Agent pid 1234\r\nEnter passphrase: "[..],
            b"\r\nuser@pc MINGW64 ~\r\n$ ",
            b"\x1b[?1049h\x1b[H",
        ] {
            let (mut early, mut terminal) = git_bash();
            terminal.feed(asks);
            assert!(early.take(&terminal, true).is_empty());
            early.went_quiet(&terminal);
            assert_eq!(early.take(&terminal, true), b"ec");
            terminal.feed(b"\r\n");
            assert_eq!(typed(&mut early, b"ho", &terminal), b"ho");
        }
    }

    #[test]
    fn an_interrupt_and_the_end_of_the_startup_time_let_keys_go() {
        let (mut early, terminal) = git_bash();
        assert_eq!(typed(&mut early, b"\x03", &terminal), b"ec\x03");
        assert!(typed(&mut early, b"ls", &terminal).is_empty());
        assert_eq!(early.take(&terminal, false), b"ls");
        assert_eq!(typed(&mut early, b"\r", &terminal), b"\r");
    }

    #[test]
    fn other_shells_get_at_once_what_was_typed_before_they_started() {
        let (mut early, terminal) = git_bash();
        early.shell_starts(false);
        assert_eq!(typed(&mut early, b"ho", &terminal), b"echo");
    }
}
