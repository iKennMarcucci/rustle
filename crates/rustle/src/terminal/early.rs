use std::time::Duration;

use rustle_term::Terminal;

use super::pane::INTERRUPT;

pub const QUIET: Duration = Duration::from_secs(1);
const ENTER: u8 = b'\r';

#[derive(Debug, Default)]
pub struct EarlyKeys {
    keys: Vec<u8>,
    loading: bool,
    asked: bool,
}

impl EarlyKeys {
    /// Follows a shell that starts and gets what was typed before it.
    ///
    /// # Arguments
    /// * `mixes_keys` - Whether it loses or mixes up the keys it finds waiting while it loads, as Git Bash does.
    pub fn shell_starts(&mut self, mixes_keys: bool) {
        self.loading = mixes_keys;
        self.asked = false;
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

    /// Takes the keys the shell may get now; a line editor turns bracketed paste on when it begins to read.
    ///
    /// # Arguments
    /// * `terminal` - The locked terminal.
    /// * `starting` - Whether the shell may still be loading its startup files.
    ///
    /// # Returns
    /// The keys in the order they were typed: none while they have to wait, one line for a question, all at an interrupt.
    pub fn take(&mut self, terminal: &Terminal, starting: bool) -> Vec<u8> {
        let reads = terminal.modes().bracketed_paste;
        self.loading &= belongs_to_the_editor(terminal) || starting && !reads;
        if !self.loading || self.keys.last() == Some(&INTERRUPT) {
            return std::mem::take(&mut self.keys);
        }
        self.asked &= terminal.cursor_position().column > 0;
        if !self.asked {
            return Vec::new();
        }
        let enter = self.keys.iter().position(|key| *key == ENTER);
        let later = enter.map_or_else(Vec::new, |at| self.keys.split_off(at + 1));
        self.asked = enter.is_none();
        std::mem::replace(&mut self.keys, later)
    }

    /// Follows a shell that has shown nothing new for a while, which asks something if it stopped where one types.
    ///
    /// # Arguments
    /// * `terminal` - The locked terminal.
    pub fn went_quiet(&mut self, terminal: &Terminal) {
        if belongs_to_the_editor(terminal) {
            return;
        }
        self.asked = terminal.cursor_position().column > 0;
        let plain = terminal.phase().is_none();
        self.loading &= !terminal.modes().alt_screen && !(plain && self.asked);
    }

    /// Takes everything that waits once the prompt is there, for the editor instead of the shell.
    ///
    /// # Returns
    /// The keys in the order they were typed.
    pub fn give_back(&mut self) -> Vec<u8> {
        self.loading = false;
        std::mem::take(&mut self.keys)
    }
}

/// Tells whether what waits goes to the editor, because the shell is giving back what it did not read or did so.
///
/// # Arguments
/// * `terminal` - The locked terminal.
///
/// # Returns
/// Always false for a shell without the editor.
fn belongs_to_the_editor(terminal: &Terminal) -> bool {
    terminal.reads_ahead() || terminal.editing()
}

#[cfg(test)]
mod tests {
    use rustle_core::shell::{MarkerKind, encode_marker};
    use rustle_core::theme::{Appearance, Theme};
    use rustle_term::GridSize;

    use super::*;
    use crate::terminal::pane::palette;

    const PROMPT: &[u8] = b"\x1b[?2004h\x1b]0;~\x07\r\nuser@pc MINGW64 ~\r\n$ ";
    const CLEAR: &[u8] = b"\x1b[H\x1b[2J\x1b[3J";
    const NONCE: &str = "0f1e2d3c4b5a69788796a5b4c3d2e1f0";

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

    fn with_the_editor() -> (EarlyKeys, Terminal) {
        let (early, mut terminal) = git_bash();
        terminal.set_marker_nonce(NONCE);
        terminal.start_shell_blocks();
        (early, terminal)
    }

    fn mark(kind: MarkerKind) -> Vec<u8> {
        encode_marker(NONCE, kind, b"")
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
            assert_eq!(typed(&mut early, b"\r", &terminal), b"\r");
            assert_eq!(typed(&mut early, b"ls\r", &terminal), b"ls\r");
        }
    }

    #[test]
    fn with_the_editor_what_was_typed_stays_out_of_the_shell_until_the_prompt() {
        let (mut early, mut terminal) = with_the_editor();
        for shown in [
            b"Agent pid 1234\r\n".to_vec(),
            mark(MarkerKind::Ready),
            mark(MarkerKind::Unread),
            b"half a prompt".to_vec(),
            mark(MarkerKind::EditorReady),
            b"\x1b[?2004h".to_vec(),
        ] {
            terminal.feed(&shown);
            early.went_quiet(&terminal);
            assert!(typed(&mut early, b"o", &terminal).is_empty());
        }
        assert!(early.take(&terminal, false).is_empty());
        assert_eq!(early.give_back(), b"ecoooooo");
        assert_eq!(typed(&mut early, b"y", &terminal), b"y");
    }

    #[test]
    fn with_the_editor_each_question_gets_one_line_and_the_rest_waits_for_the_prompt() {
        let (mut early, mut terminal) = with_the_editor();
        early.push(b"ho\rtwo\rls\r".to_vec());
        for (asks, answer) in [
            (&b"Agent pid 1234\r\nPassword: "[..], &b"echo\r"[..]),
            (b"\r\nOnce more: ", b"two\r"),
        ] {
            terminal.feed(asks);
            assert!(early.take(&terminal, true).is_empty());
            early.went_quiet(&terminal);
            assert_eq!(early.take(&terminal, true), answer);
            terminal.feed(b"\r\nLoading nvm\r\n");
            early.went_quiet(&terminal);
            assert!(early.take(&terminal, true).is_empty());
        }
        terminal.feed(&mark(MarkerKind::EditorReady));
        assert_eq!(early.give_back(), b"ls\r");
    }

    #[test]
    fn another_program_in_the_place_of_the_shell_gets_every_key() {
        for shown in [&b"\x1b[?2004h% "[..], b"\x1b[?1049h\x1b[H"] {
            let (mut early, mut terminal) = with_the_editor();
            terminal.feed(shown);
            early.went_quiet(&terminal);
            assert_eq!(early.take(&terminal, true), b"ec");
            terminal.feed(b"\x1b[?2004l\r\n");
            assert_eq!(typed(&mut early, b"ho\r", &terminal), b"ho\r");
            assert_eq!(typed(&mut early, b"ls\r", &terminal), b"ls\r");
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
