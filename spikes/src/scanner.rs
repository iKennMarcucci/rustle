use alacritty_terminal::vte::{Params, Parser, Perform};

const CODE: &[u8] = b"7777";
const PICTURE_CODE: &[u8] = b"7778";
const RAW_KINDS: &[u8] = b"pbd";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Marker {
    pub kind: u8,
    pub payload: Vec<u8>,
}

impl Marker {
    /// Reads the payload as text.
    ///
    /// # Returns
    /// The text, with invalid UTF-8 replaced.
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.payload).into_owned()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    Marker(Marker),
    Picture(u32),
    Alternate,
}

struct Matcher {
    nonce: Vec<u8>,
    raw: bool,
    found: Option<Stop>,
    text: bool,
    question: bool,
}

impl Perform for Matcher {
    fn print(&mut self, _c: char) {
        self.text = true;
    }

    fn execute(&mut self, byte: u8) {
        self.text |= byte == b'\n';
    }

    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], _ignore: bool, action: char) {
        let alternate = params.iter().flatten().any(|mode| *mode == 1049);
        if intermediates == b"?" && action == 'h' && alternate {
            self.found = Some(Stop::Alternate);
        }
        let cursor = params.iter().flatten().eq(&[6]);
        self.question |= intermediates.is_empty() && action == 'n' && cursor && !self.text;
    }

    fn osc_dispatch(&mut self, params: &[&[u8]], _bell_terminated: bool) {
        if let [code, id] = params
            && *code == PICTURE_CODE
        {
            self.found = std::str::from_utf8(id)
                .ok()
                .and_then(|id| id.parse().ok())
                .map(Stop::Picture);
            return;
        }
        let [code, nonce, kind, payload @ ..] = params else {
            return;
        };
        let [kind] = kind else {
            return;
        };
        if *code != CODE || *nonce != self.nonce.as_slice() {
            return;
        }
        let payload = if RAW_KINDS.contains(kind) {
            self.raw.then(|| payload.join(&b';'))
        } else {
            decode_hex(payload.first().copied().unwrap_or_default())
        };
        self.found = payload.map(|payload| {
            Stop::Marker(Marker {
                kind: *kind,
                payload,
            })
        });
    }

    fn terminated(&self) -> bool {
        self.found.is_some()
    }
}

pub struct Scanner {
    parser: Parser,
    matcher: Matcher,
}

impl Scanner {
    /// Creates a scanner for one pane.
    ///
    /// # Arguments
    /// * `nonce` - The session nonce.
    /// * `raw` - True to accept cmd's lower-case kinds.
    ///
    /// # Returns
    /// The scanner in the ground state.
    pub fn new(nonce: &str, raw: bool) -> Self {
        Self {
            parser: Parser::new(),
            matcher: Matcher {
                nonce: nonce.as_bytes().to_vec(),
                raw,
                found: None,
                text: false,
                question: false,
            },
        }
    }

    /// Reads up to the next marker, picture request or switch to the alternate screen.
    ///
    /// # Arguments
    /// * `bytes` - Output, not empty.
    ///
    /// # Returns
    /// How many bytes belong to this step, and what ended it.
    pub fn next(&mut self, bytes: &[u8]) -> (usize, Option<Stop>) {
        let read = self
            .parser
            .advance_until_terminated(&mut self.matcher, bytes)
            .clamp(1, bytes.len());
        (read, self.matcher.found.take())
    }

    /// Tells whether the host asked for the cursor since the last call, before any text.
    ///
    /// # Returns
    /// True for `CSI 6n`; ask before `take_text`.
    pub fn take_question(&mut self) -> bool {
        std::mem::take(&mut self.matcher.question)
    }

    /// Tells whether text or a line break went by since the last call.
    ///
    /// # Returns
    /// True for printed characters and line feeds.
    pub fn take_text(&mut self) -> bool {
        std::mem::take(&mut self.matcher.text)
    }
}

/// Decodes hexadecimal text.
///
/// # Arguments
/// * `text` - The digits.
///
/// # Returns
/// The bytes, or `None` for an odd length or another character.
fn decode_hex(text: &[u8]) -> Option<Vec<u8>> {
    let (pairs, rest) = text.as_chunks::<2>();
    if !rest.is_empty() {
        return None;
    }
    pairs
        .iter()
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok())
        .collect()
}

/// Encodes bytes as hexadecimal.
///
/// # Arguments
/// * `bytes` - The bytes.
///
/// # Returns
/// Two lower-case digits for each byte.
pub fn encode_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
