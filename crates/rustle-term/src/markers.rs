use alacritty_terminal::vte::{Params, Parser, Perform};
use rustle_core::shell::{MARKER_CODE, MarkerKind, ShellMarker, decode_hex};

const ALTERNATE_SCREEN: u16 = 1049;
const CURSOR_POSITION: u16 = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Watch {
    Markers,
    Host,
    Cmd,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Stop {
    Marker(ShellMarker),
    Alternate,
    Question,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Piece<'a> {
    pub bytes: &'a [u8],
    pub text: bool,
    pub stop: Option<Stop>,
}

struct Matcher {
    nonce: Option<String>,
    watch: Watch,
    found: Option<Stop>,
    foreign: usize,
}

struct CmdMatcher<'a> {
    matcher: &'a mut Matcher,
    text: bool,
}

impl Perform for Matcher {
    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], _ignore: bool, action: char) {
        let enters = self.watch != Watch::Markers
            && action == 'h'
            && intermediates == b"?"
            && params.iter().any(|param| param == [ALTERNATE_SCREEN]);
        if enters {
            self.found = Some(Stop::Alternate);
        }
    }

    fn osc_dispatch(&mut self, params: &[&[u8]], _bell_terminated: bool) {
        let [code, nonce, kind, payload @ ..] = params else {
            return;
        };
        if *code != MARKER_CODE.as_bytes() {
            return;
        }
        let marker = MarkerKind::from_code(kind)
            .filter(|kind| !kind.raw() || self.watch == Watch::Cmd)
            .and_then(|kind| {
                let payload = if kind.raw() {
                    payload.join(&b';')
                } else {
                    decode_hex(payload.first().copied().unwrap_or_default())?
                };
                Some(ShellMarker { kind, payload })
            });
        match marker {
            Some(marker) if self.nonce.as_deref().map(str::as_bytes) == Some(*nonce) => {
                self.found = Some(Stop::Marker(marker));
            }
            _ => self.foreign += 1,
        }
    }

    fn terminated(&self) -> bool {
        self.found.is_some()
    }
}

impl Perform for CmdMatcher<'_> {
    fn print(&mut self, _character: char) {
        self.text = true;
    }

    fn execute(&mut self, byte: u8) {
        self.text |= byte == b'\n';
    }

    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], ignore: bool, action: char) {
        if action == 'n' && intermediates.is_empty() && params.iter().eq([[CURSOR_POSITION]]) {
            self.matcher.found = Some(Stop::Question);
        } else {
            self.matcher
                .csi_dispatch(params, intermediates, ignore, action);
        }
    }

    fn osc_dispatch(&mut self, params: &[&[u8]], bell_terminated: bool) {
        self.matcher.osc_dispatch(params, bell_terminated);
    }

    fn terminated(&self) -> bool {
        self.matcher.terminated()
    }
}

pub(crate) struct MarkerScanner {
    parser: Parser,
    matcher: Matcher,
}

impl MarkerScanner {
    /// Creates a scanner that accepts only markers carrying the session nonce.
    ///
    /// # Arguments
    /// * `nonce` - The nonce given to the shell; without one no marker is accepted.
    /// * `watch` - What to stop at besides markers: `Host` right before the alternate screen is entered, `Cmd` also after a cursor question, and it accepts cmd's own markers.
    ///
    /// # Returns
    /// The scanner in the ground state.
    pub fn new(nonce: Option<&str>, watch: Watch) -> Self {
        Self {
            parser: Parser::new(),
            matcher: Matcher {
                nonce: nonce.map(str::to_string),
                watch,
                found: None,
                foreign: 0,
            },
        }
    }

    /// Splits output right after each accepted marker, using the same grammar as the terminal.
    ///
    /// # Arguments
    /// * `bytes` - Output that does not end inside a UTF-8 character.
    /// * `sink` - Receives each slice in order, with what must happen before the next one, if anything.
    pub fn split(&mut self, mut bytes: &[u8], mut sink: impl FnMut(Piece<'_>)) {
        while !bytes.is_empty() {
            let (read, text) = self.advance(bytes);
            let read = read.max(1).min(bytes.len());
            let stop = self.matcher.found.take();
            let last = usize::from(stop == Some(Stop::Alternate));
            let (head, rest) = bytes.split_at(read - last);
            sink(Piece {
                bytes: head,
                text,
                stop,
            });
            if last > 0 {
                sink(Piece {
                    bytes: &rest[..last],
                    text: false,
                    stop: None,
                });
            }
            bytes = &rest[last..];
        }
    }

    /// Reads up to the next stop.
    ///
    /// # Arguments
    /// * `bytes` - The output.
    ///
    /// # Returns
    /// The bytes read and, for cmd only, whether characters or line breaks were among them.
    fn advance(&mut self, bytes: &[u8]) -> (usize, bool) {
        if self.matcher.watch != Watch::Cmd {
            let read = self
                .parser
                .advance_until_terminated(&mut self.matcher, bytes);
            return (read, false);
        }
        let mut watcher = CmdMatcher {
            matcher: &mut self.matcher,
            text: false,
        };
        let read = self.parser.advance_until_terminated(&mut watcher, bytes);
        (read, watcher.text)
    }

    /// Finds the session nonce in some text, as the title cmd makes of a running line holds it.
    ///
    /// # Arguments
    /// * `text` - The text.
    ///
    /// # Returns
    /// What stands before the nonce; `None` without it and for any shell but cmd, whose lines carry it.
    pub fn before_nonce<'a>(&self, text: &'a str) -> Option<&'a str> {
        let nonce = self.matcher.nonce.as_deref()?;
        let (before, _) = text.split_once(nonce)?;
        (self.matcher.watch == Watch::Cmd).then_some(before)
    }

    /// Counts markers ignored for a wrong nonce or a malformed payload.
    ///
    /// # Returns
    /// The number of rejected markers since creation.
    pub fn foreign(&self) -> usize {
        self.matcher.foreign
    }
}
