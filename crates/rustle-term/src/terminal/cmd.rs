use std::time::Instant;

use rustle_core::shell::{MarkerKind, ShellMarker};

use super::Terminal;
use crate::blocks::{BlockEngine, CmdEffects, Limits, Phase};
use crate::input::{Key, Modifiers, NamedKey};
use crate::markers::{MarkerScanner, Watch};

const HELD_SHIFT: u8 = 0x10;
const HELD_CONTROL: u8 = 0x08;
const HELD_ALT: u8 = 0x02;

impl Terminal {
    /// Splits the output of a cmd session into command blocks.
    ///
    /// # Arguments
    /// * `nonce` - The nonce given to the shell; markers with any other nonce are ignored.
    /// * `exit_codes` - Whether a hidden line reads each exit code.
    pub fn start_cmd_blocks(&mut self, nonce: &str, exit_codes: bool) {
        self.scanner = Some(MarkerScanner::new(Some(nonce), Watch::Cmd));
        self.use_engine(BlockEngine::for_cmd(
            self.owner,
            Limits::DEFAULT,
            exit_codes,
        ));
    }

    /// Turns the hidden line that reads cmd's exit codes on or off.
    ///
    /// # Arguments
    /// * `on` - True to read them.
    pub fn set_exit_codes(&mut self, on: bool) {
        if let Some(engine) = self.engine.as_mut() {
            engine.set_exit_codes(on);
        }
    }

    /// Tells the block engine that the editor is sending a line to cmd.
    ///
    /// # Arguments
    /// * `text` - The submitted text, used as the block header.
    /// * `effects` - What the line does that its output does not tell.
    ///
    /// # Returns
    /// False when cmd is not waiting for a line; nothing should be sent then.
    pub fn submit_to_cmd(&mut self, text: &str, effects: CmdEffects) -> bool {
        let accepted = self.submit(text);
        if accepted && let Some(engine) = self.engine.as_mut() {
            engine.submitted_to_cmd(effects);
        }
        accepted
    }

    /// Tells whether keys and a new size must wait until cmd's prompt is settled.
    ///
    /// # Returns
    /// True for a few milliseconds after a prompt of cmd; Ctrl+C must never wait.
    pub fn holds_keys(&self) -> bool {
        self.engine.as_ref().is_some_and(BlockEngine::holds_keys)
    }

    /// Finds when [`Terminal::settle`] has something to decide.
    ///
    /// # Returns
    /// The moment, or `None` while only more output can change anything.
    pub fn settles_at(&self) -> Option<Instant> {
        self.engine.as_ref().and_then(BlockEngine::settles_at)
    }

    /// Decides whether cmd waits for a line, once nothing was printed for long enough.
    ///
    /// # Arguments
    /// * `now` - The current time.
    ///
    /// # Returns
    /// True when the hidden line that asks for the exit code must be sent now.
    pub fn settle(&mut self, now: Instant) -> bool {
        let Some(engine) = self.engine.as_mut() else {
            return false;
        };
        let edited = engine.editing();
        let asks = engine.settle(now, &mut self.term, &mut self.parser);
        if !edited && engine.editing() {
            self.markers.push(editor_ready());
            self.dirty = true;
            self.drain_events();
        }
        asks
    }

    /// Encodes F3 with modifiers as a console key in cmd sessions, where the usual text reads as an answer about the cursor.
    ///
    /// # Arguments
    /// * `key` - The key.
    /// * `modifiers` - Modifiers held with it.
    ///
    /// # Returns
    /// The key going down and up, or `None` for any other key or shell.
    pub(super) fn encode_console_key(&self, key: Key, modifiers: Modifiers) -> Option<Vec<u8>> {
        let meant = key == Key::Named(NamedKey::Function(3)) && modifiers != Modifiers::default();
        if !meant || !self.engine.as_ref().is_some_and(BlockEngine::is_cmd) {
            return None;
        }
        let held = [
            (modifiers.shift, HELD_SHIFT),
            (modifiers.control, HELD_CONTROL),
            (modifiers.alt, HELD_ALT),
        ]
        .into_iter()
        .filter_map(|(held, bit)| held.then_some(bit))
        .sum::<u8>();
        let keys = format!("\x1b[114;61;0;1;{held};1_\x1b[114;61;0;0;{held};1_");
        Some(keys.into_bytes())
    }

    /// Tells whether cmd may be waiting at a prompt without markers, which leaves the block open.
    ///
    /// # Returns
    /// False while the window title says that cmd runs the line it was sent; true also when a program chose the title.
    pub fn may_wait_unmarked(&self) -> bool {
        let unsaid = |engine: &BlockEngine| engine.is_cmd() && !engine.runs_line();
        self.phase() == Some(Phase::Running) && self.engine.as_ref().is_some_and(unsaid)
    }

    /// Reads from a window title what cmd is doing.
    ///
    /// # Arguments
    /// * `title` - The title.
    ///
    /// # Returns
    /// True when it is the line Rustle sent, which nobody should see.
    pub(super) fn follow_title(&mut self, title: &str) -> bool {
        let before = self
            .scanner
            .as_ref()
            .and_then(|scanner| scanner.before_nonce(title));
        if let Some(engine) = self.engine.as_mut() {
            engine.title_heard(title, before);
        }
        before.is_some()
    }
}

/// Builds the notice that cmd waits for a line, which cmd itself cannot send.
///
/// # Returns
/// The same marker the other shells send.
pub(super) fn editor_ready() -> ShellMarker {
    ShellMarker {
        kind: MarkerKind::EditorReady,
        payload: Vec::new(),
    }
}
