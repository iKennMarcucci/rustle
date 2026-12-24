use alacritty_terminal::vte::{Params, Parser, Perform};
use rustle_core::shell::{MARKER_CODE, MarkerKind, ShellMarker, decode_hex};

const ALTERNATE_SCREEN: u16 = 1049;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Stop {
    Marker(ShellMarker),
    Alternate,
}

struct Matcher {
    nonce: Option<Vec<u8>>,
    alternate: bool,
    found: Option<Stop>,
    foreign: usize,
}

impl Perform for Matcher {
    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], _ignore: bool, action: char) {
        let enters = self.alternate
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
            .zip(decode_hex(payload.first().copied().unwrap_or_default()));
        match marker {
            Some((kind, payload)) if self.nonce.as_deref() == Some(*nonce) => {
                self.found = Some(Stop::Marker(ShellMarker { kind, payload }));
            }
            _ => self.foreign += 1,
        }
    }

    fn terminated(&self) -> bool {
        self.found.is_some()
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
    /// * `alternate` - True to stop right before the alternate screen is entered.
    ///
    /// # Returns
    /// The scanner in the ground state.
    pub fn new(nonce: Option<&str>, alternate: bool) -> Self {
        Self {
            parser: Parser::new(),
            matcher: Matcher {
                nonce: nonce.map(|nonce| nonce.as_bytes().to_vec()),
                alternate,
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
    pub fn split(&mut self, mut bytes: &[u8], mut sink: impl FnMut(&[u8], Option<Stop>)) {
        while !bytes.is_empty() {
            let read = self
                .parser
                .advance_until_terminated(&mut self.matcher, bytes)
                .max(1)
                .min(bytes.len());
            let stop = self.matcher.found.take();
            let last = usize::from(stop == Some(Stop::Alternate));
            let (head, rest) = bytes.split_at(read - last);
            sink(head, stop);
            if last > 0 {
                sink(&rest[..last], None);
            }
            bytes = &rest[last..];
        }
    }

    /// Counts markers ignored for a wrong nonce or a malformed payload.
    ///
    /// # Returns
    /// The number of rejected markers since creation.
    pub fn foreign(&self) -> usize {
        self.matcher.foreign
    }
}
