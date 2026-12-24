use std::time::Instant;

use gpui::Context;
use rustle_alias::{cmd_aliases, expand_alias};
use rustle_editor::Motion;
use rustle_pty::SpawnSpec;
use rustle_shell::{
    CMD_BUILTINS, ShellKind, ShellMetadata, ask_exit_code, cmd_submissions, expand_first_word,
};
use rustle_term::{CmdEffects, Phase};

use super::super::macros::user_macros;
use super::{Delivered, INTERRUPT, PaneEvent, PaneStatus, TerminalPane};
use crate::aliases::AliasBook;
use crate::platform::session_environment;
use crate::trace;

const SEARCH_PATH: &str = "PATH";
const PATH_ENDINGS: &str = "PATHEXT";
const ESCAPE: char = '\u{1b}';
const DELETE: char = '\u{7f}';
const BACKSPACE: char = '\u{8}';
const ENTER: u8 = b'\r';

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HeldKey<'a> {
    Text(&'a str),
    Enter,
    Erase,
    Other,
}

impl TerminalPane {
    /// Tells whether the names cmd knows are still being read, without which no line can be expanded.
    ///
    /// # Returns
    /// True for the first moments of a cmd session.
    pub(super) fn learning(&self) -> bool {
        self.command.kind() == ShellKind::Cmd && self.command.metadata().is_none()
    }

    /// Finds out what cmd itself does not report: the user's macros and the search path.
    ///
    /// # Arguments
    /// * `spec` - How the shell starts, before the integration is added.
    /// * `cx` - The pane's context.
    pub(super) fn learn_names(&mut self, spec: &SpawnSpec, cx: &mut Context<Self>) {
        let macros = user_macros(&spec.program, &spec.args, cx);
        cx.spawn(async move |this, cx| {
            let macros = macros.await;
            let variables = cx
                .background_executor()
                .spawn(async { session_environment().unwrap_or_default() })
                .await;
            let value = |wanted: &str| {
                variables
                    .iter()
                    .find(|(name, _)| name.eq_ignore_ascii_case(wanted))
                    .map(|(_, value)| value.clone())
                    .unwrap_or_default()
            };
            let metadata = ShellMetadata {
                aliases: macros.to_vec(),
                builtins: CMD_BUILTINS.iter().map(|name| name.to_string()).collect(),
                path: value(SEARCH_PATH),
                endings: value(PATH_ENDINGS),
                ..ShellMetadata::default()
            };
            this.update(cx, |this, cx| {
                if this.command.kind() == ShellKind::Cmd {
                    this.command.set_metadata(metadata);
                    this.refresh_index(cx);
                    this.deliver_queued(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Sends the first of the lines to cmd and keeps the others for its next prompts.
    ///
    /// # Arguments
    /// * `text` - The sanitized text.
    /// * `cx` - The pane's context.
    ///
    /// # Returns
    /// `NotYet` when cmd does not wait for a line, `Refused` when one is too long.
    pub(super) fn deliver_to_cmd(&mut self, text: &str, cx: &mut Context<Self>) -> Delivered {
        let Some(metadata) = self.command.metadata() else {
            return Delivered::NotYet;
        };
        let aliases = cmd_aliases(&AliasBook::aliases_in(cx, &self.shell));
        let expand = |line: &str| {
            expand_alias(line, &aliases)
                .unwrap_or_else(|| expand_first_word(line, &metadata.aliases))
        };
        let Some(lines) = cmd_submissions(text, expand) else {
            cx.emit(PaneEvent::LineTooLong);
            return Delivered::Refused;
        };
        let mut lines = lines.into_iter();
        let Some(line) = lines.next() else {
            return Delivered::Sent;
        };
        let effects = CmdEffects {
            clears_blocks: line.clears_blocks,
            keeps_code: line.keeps_code,
            types_ahead: line.types_ahead,
        };
        if !self.terminal.lock().submit_to_cmd(&line.text, effects) {
            return Delivered::NotYet;
        }
        self.command.submitted();
        self.transmit(line.keys);
        trace::frame("submit");
        let rest: Vec<String> = lines.map(|line| line.text).collect();
        if !rest.is_empty() {
            self.command.queue(rest.join("\n"));
        }
        Delivered::Sent
    }

    /// Puts a submission cmd can never take back in the editor, and after it what was typed since.
    ///
    /// # Arguments
    /// * `text` - The submission.
    /// * `cx` - The pane's context.
    pub(super) fn give_back(&mut self, text: &str, cx: &mut Context<Self>) {
        let keys = self.command.give_back(text);
        self.type_held(&String::from_utf8_lossy(&keys), cx);
        cx.notify();
    }

    /// Puts the lines that wait back in the editor when the user goes on by hand, so that they never run later somewhere else.
    ///
    /// # Arguments
    /// * `keys` - The bytes about to be sent; only an Enter that does not answer the running line counts.
    /// * `cx` - The pane's context.
    pub(super) fn leave_waiting(&mut self, keys: &[u8], cx: &mut Context<Self>) {
        let enters = self.command.kind() == ShellKind::Cmd && keys.contains(&ENTER);
        if !enters || !self.terminal.lock().may_wait_unmarked() {
            return;
        }
        if let Some(text) = self.command.take_queued() {
            self.command.restore(&text);
            cx.emit(PaneEvent::LinesLeft);
        }
    }

    /// Decides whether cmd waits for a line, asks it for the exit code and wakes up when there is more to decide.
    ///
    /// # Arguments
    /// * `cx` - The pane's context.
    pub(super) fn settle_prompt(&mut self, cx: &mut Context<Self>) {
        if self.command.kind() != ShellKind::Cmd || self.status != PaneStatus::Running {
            return;
        }
        let (asks, next) = {
            let mut terminal = self.terminal.lock();
            (terminal.settle(Instant::now()), terminal.settles_at())
        };
        if asks {
            self.transmit(ask_exit_code());
        }
        self.settle_timer = next.map(|at| {
            let wait = at.saturating_duration_since(Instant::now());
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                this.update(cx, |this, cx| this.sync_terminal(cx)).ok();
            })
        });
    }

    /// Passes on the keys and the size that waited until it was known whether cmd reads a line.
    ///
    /// # Arguments
    /// * `cx` - The pane's context.
    pub(super) fn release_held(&mut self, cx: &mut Context<Self>) {
        if self.command.kind() != ShellKind::Cmd {
            return;
        }
        let (holds, running) = {
            let terminal = self.terminal.lock();
            (
                terminal.holds_keys() || self.command.holds_keys(&terminal),
                terminal.phase() == Some(Phase::Running),
            )
        };
        if holds {
            return;
        }
        if let Some(size) = self.resize.pending {
            self.request_resize(size, cx);
        }
        let edits = self.editor_active();
        if !edits && !running {
            return;
        }
        let keys = self.command.take_held();
        if edits {
            self.type_held(&String::from_utf8_lossy(&keys), cx);
        } else {
            self.send_input(keys, cx);
        }
    }

    /// Drops what waits for cmd's next prompts, because the user interrupted it.
    ///
    /// # Arguments
    /// * `keys` - The bytes about to be sent.
    pub(super) fn forget_interrupted(&mut self, keys: &[u8]) {
        if keys == [INTERRUPT] && self.command.kind() == ShellKind::Cmd {
            self.command.take_queued();
            self.command.take_held();
        }
    }

    /// Types keys in the editor that were pressed while a command was about to end.
    ///
    /// # Arguments
    /// * `keys` - The keys, encoded for a program.
    /// * `cx` - The pane's context.
    fn type_held(&mut self, mut keys: &str, cx: &mut Context<Self>) {
        while !keys.is_empty() {
            let (key, rest) = next_held(keys);
            keys = rest;
            match key {
                HeldKey::Text(text) => self.command.insert(text),
                HeldKey::Erase => self.command.buffer_mut().delete(Motion::Left),
                HeldKey::Enter => {
                    self.enter(cx);
                    if !self.editor_active() {
                        self.send_input(keys.as_bytes().to_vec(), cx);
                        return;
                    }
                }
                HeldKey::Other => {}
            }
            cx.notify();
        }
    }
}

/// Reads the first key of bytes that were encoded for a program.
///
/// # Arguments
/// * `keys` - The keys, not empty.
///
/// # Returns
/// What it means in the editor, and the keys after it.
fn next_held(keys: &str) -> (HeldKey<'_>, &str) {
    let first = keys.chars().next().unwrap_or_default();
    let length = match first {
        ESCAPE => escape_length(keys),
        _ if first.is_control() => first.len_utf8(),
        _ => keys.find(char::is_control).unwrap_or(keys.len()),
    };
    let (key, rest) = keys.split_at(length);
    let key = match first {
        '\r' | '\n' => HeldKey::Enter,
        DELETE | BACKSPACE => HeldKey::Erase,
        _ if first.is_control() => HeldKey::Other,
        _ => HeldKey::Text(key),
    };
    (key, rest)
}

/// Measures the escape sequence that a key starts with.
///
/// # Arguments
/// * `keys` - The keys, starting with an escape.
///
/// # Returns
/// The length in bytes.
fn escape_length(keys: &str) -> usize {
    let mut letters = keys.char_indices().skip(1);
    let ends = |(at, letter): (usize, char)| at + letter.len_utf8();
    match letters.next() {
        Some((_, '[')) => letters
            .find(|(_, letter)| ('@'..='~').contains(letter))
            .map_or(keys.len(), ends),
        Some((_, 'O')) => letters.next().map_or(keys.len(), ends),
        Some((at, letter)) if !letter.is_control() => ends((at, letter)),
        _ => ESCAPE.len_utf8(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_keys_become_editor_keys() {
        let mut keys = "dir\u{7f}ñ\u{1b}[A\u{1b}[1;5C\u{1b}OPx\t\u{1b}b\u{1b}\r\u{8}z\u{1b}[1;";
        let mut read = Vec::new();
        while !keys.is_empty() {
            let (key, rest) = next_held(keys);
            assert!(rest.len() < keys.len());
            keys = rest;
            read.push(key);
        }
        assert_eq!(
            read,
            [
                HeldKey::Text("dir"),
                HeldKey::Erase,
                HeldKey::Text("ñ"),
                HeldKey::Other,
                HeldKey::Other,
                HeldKey::Other,
                HeldKey::Text("x"),
                HeldKey::Other,
                HeldKey::Other,
                HeldKey::Other,
                HeldKey::Enter,
                HeldKey::Erase,
                HeldKey::Text("z"),
                HeldKey::Other,
            ]
        );
    }
}
