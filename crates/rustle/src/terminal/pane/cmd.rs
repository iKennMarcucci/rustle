use std::time::Instant;

use gpui::Context;
use rustle_alias::{cmd_aliases, expand_alias};
use rustle_pty::SpawnSpec;
use rustle_shell::{
    CMD_BUILTINS, ShellKind, ShellMetadata, ask_exit_code, cmd_submissions, expand_first_word,
};
use rustle_term::{CmdEffects, Phase, Terminal};

use super::super::macros::user_macros;
use super::{Delivered, PaneEvent, PaneStatus, Relay, TerminalPane};
use crate::aliases::AliasBook;
use crate::platform::session_environment;
use crate::trace;

const SEARCH_PATH: &str = "PATH";
const PATH_ENDINGS: &str = "PATHEXT";
const ENTER: u8 = b'\r';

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
                    this.go_on(cx);
                    cx.notify();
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

    /// Puts the lines that wait back in the editor when the user goes on by hand, so that they never run later somewhere else.
    ///
    /// # Arguments
    /// * `keys` - The bytes about to be sent; only an Enter that does not answer the running line counts.
    /// * `terminal` - The locked terminal.
    /// * `cx` - The pane's context.
    pub(super) fn leave_waiting(
        &mut self,
        keys: &[u8],
        terminal: &Terminal,
        cx: &mut Context<Self>,
    ) {
        let enters = self.command.kind() == ShellKind::Cmd && keys.contains(&ENTER);
        if !enters || !terminal.may_wait_unmarked() {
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
        let (settling, running) = {
            let terminal = self.terminal.lock();
            (
                terminal.holds_keys(),
                terminal.phase() == Some(Phase::Running),
            )
        };
        if settling {
            return;
        }
        if let Some(size) = self.resize.pending {
            self.request_resize(size, cx);
        }
        if running {
            let keys = self.command.take_held();
            self.send_input(keys, cx);
        } else {
            self.type_waiting(cx);
        }
    }
}
