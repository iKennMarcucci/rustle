use std::fmt;

use rustle_core::secret::{MAX_SECRET_BYTES, Secret};

use crate::askpass::PromptKind;

pub const SOCKET_VARIABLE: &str = "RUSTLE_ASKPASS_SOCKET";
pub const TOKEN_VARIABLE: &str = "RUSTLE_ASKPASS_TOKEN";
pub const PROMPT_KIND_VARIABLE: &str = "SSH_ASKPASS_PROMPT";
pub const TOKEN_BYTES: usize = 32;
pub const MAX_PROMPT_BYTES: usize = 16 * 1024;
pub const MAX_REQUEST_BYTES: usize = 2 + TOKEN_BYTES * 2 + MAX_PROMPT_BYTES;
pub const MAX_REPLY_BYTES: usize = 2 + MAX_SECRET_BYTES;
const VERSION: u8 = 1;
const TAG_CANCEL: u8 = 0;
const TAG_ANSWER: u8 = 1;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Token([u8; TOKEN_BYTES]);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub token: Token,
    pub kind: PromptKind,
    pub prompt: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    Answer(Secret),
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireError {
    TooLong,
    Truncated,
    Version,
    Token,
    Kind,
    Tag,
    Answer,
}

impl Token {
    /// Wraps 32 bytes from a secure random source.
    ///
    /// # Arguments
    /// * `bytes` - The random bytes.
    ///
    /// # Returns
    /// The token.
    pub fn from_bytes(bytes: [u8; TOKEN_BYTES]) -> Self {
        Self(bytes)
    }

    /// Reads a token from its 64 lowercase hex characters.
    ///
    /// # Arguments
    /// * `text` - The hex form.
    ///
    /// # Returns
    /// The token, or `None` for any other text.
    pub fn parse(text: &str) -> Option<Self> {
        let bytes = text.as_bytes();
        if bytes.len() != TOKEN_BYTES * 2 {
            return None;
        }
        let mut out = [0u8; TOKEN_BYTES];
        for (index, [high, low]) in bytes.as_chunks::<2>().0.iter().enumerate() {
            out[index] = (nibble(*high)? << 4) | nibble(*low)?;
        }
        Some(Self(out))
    }

    /// Formats the token as 64 lowercase hex characters.
    ///
    /// # Returns
    /// The hex form.
    pub fn to_hex(&self) -> String {
        self.0.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    /// Compares two tokens in a time that does not depend on where they differ.
    ///
    /// # Arguments
    /// * `other` - The other token.
    ///
    /// # Returns
    /// True when equal.
    pub fn matches(&self, other: &Token) -> bool {
        self.0
            .iter()
            .zip(other.0.iter())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0
    }
}

impl fmt::Debug for Token {
    /// Prints a placeholder, never the token.
    ///
    /// # Arguments
    /// * `f` - The formatter.
    ///
    /// # Errors
    /// Propagates formatter errors.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(••••)")
    }
}

/// Decodes one lowercase hex digit.
///
/// # Arguments
/// * `byte` - An ASCII byte.
///
/// # Returns
/// Its value, or `None`.
fn nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

/// Reads the length prefix of a frame.
///
/// # Arguments
/// * `header` - The four big-endian length bytes.
/// * `limit` - The largest body allowed.
///
/// # Returns
/// The body length.
///
/// # Errors
/// `TooLong` above the limit.
pub fn frame_length(header: [u8; 4], limit: usize) -> Result<usize, WireError> {
    let length = usize::try_from(u32::from_be_bytes(header)).map_err(|_| WireError::TooLong)?;
    if length > limit {
        Err(WireError::TooLong)
    } else {
        Ok(length)
    }
}

/// Encodes a request from the helper, cutting a long prompt at a character boundary.
///
/// # Arguments
/// * `request` - The request.
///
/// # Returns
/// The frame: length prefix, then the body.
pub fn encode_request(request: &Request) -> Vec<u8> {
    let mut cut = request.prompt.len().min(MAX_PROMPT_BYTES);
    while !request.prompt.is_char_boundary(cut) {
        cut -= 1;
    }
    let mut body = Vec::with_capacity(2 + TOKEN_BYTES * 2 + cut);
    body.push(VERSION);
    body.extend_from_slice(request.token.to_hex().as_bytes());
    body.push(match request.kind {
        PromptKind::Answer => 0,
        PromptKind::Confirm => 1,
        PromptKind::Notice => 2,
    });
    body.extend_from_slice(&request.prompt.as_bytes()[..cut]);
    frame(&body)
}

/// Decodes a request body.
///
/// # Arguments
/// * `body` - The bytes after the length prefix.
///
/// # Returns
/// The request; a prompt that is not UTF-8 is read lossily.
///
/// # Errors
/// The first malformed part.
pub fn decode_request(body: &[u8]) -> Result<Request, WireError> {
    if body.len() > MAX_REQUEST_BYTES {
        return Err(WireError::TooLong);
    }
    let (&version, rest) = body.split_first().ok_or(WireError::Truncated)?;
    if version != VERSION {
        return Err(WireError::Version);
    }
    if rest.len() < TOKEN_BYTES * 2 + 1 {
        return Err(WireError::Truncated);
    }
    let (hex, rest) = rest.split_at(TOKEN_BYTES * 2);
    let token = std::str::from_utf8(hex)
        .ok()
        .and_then(Token::parse)
        .ok_or(WireError::Token)?;
    let (&kind, prompt) = rest.split_first().ok_or(WireError::Truncated)?;
    let kind = match kind {
        0 => PromptKind::Answer,
        1 => PromptKind::Confirm,
        2 => PromptKind::Notice,
        _ => return Err(WireError::Kind),
    };
    Ok(Request {
        token,
        kind,
        prompt: String::from_utf8_lossy(prompt).into_owned(),
    })
}

/// Encodes the app's reply.
///
/// # Arguments
/// * `reply` - The answer or a cancel.
///
/// # Returns
/// The frame: length prefix, then the body.
pub fn encode_reply(reply: &Reply) -> Vec<u8> {
    let mut body = vec![VERSION];
    match reply {
        Reply::Cancel => body.push(TAG_CANCEL),
        Reply::Answer(secret) => {
            body.push(TAG_ANSWER);
            body.extend_from_slice(secret.expose());
        }
    }
    let framed = frame(&body);
    body.iter_mut().for_each(|byte| *byte = 0);
    framed
}

/// Decodes a reply body.
///
/// # Arguments
/// * `body` - The bytes after the length prefix.
///
/// # Returns
/// The reply.
///
/// # Errors
/// The first malformed part; an answer with a line break or NUL is `Answer`.
pub fn decode_reply(body: &[u8]) -> Result<Reply, WireError> {
    if body.len() > MAX_REPLY_BYTES {
        return Err(WireError::TooLong);
    }
    let (&version, rest) = body.split_first().ok_or(WireError::Truncated)?;
    if version != VERSION {
        return Err(WireError::Version);
    }
    let (&tag, answer) = rest.split_first().ok_or(WireError::Truncated)?;
    match tag {
        TAG_CANCEL if answer.is_empty() => Ok(Reply::Cancel),
        TAG_ANSWER => Secret::new(answer.to_vec())
            .map(Reply::Answer)
            .map_err(|_| WireError::Answer),
        _ => Err(WireError::Tag),
    }
}

/// Prefixes a body with its big-endian length.
///
/// # Arguments
/// * `body` - The body.
///
/// # Returns
/// The frame.
fn frame(body: &[u8]) -> Vec<u8> {
    let length = u32::try_from(body.len()).unwrap_or(u32::MAX);
    let mut out = Vec::with_capacity(4 + body.len());
    out.extend_from_slice(&length.to_be_bytes());
    out.extend_from_slice(body);
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    fn split(frame: &[u8], limit: usize) -> &[u8] {
        let length = frame_length(frame[..4].try_into().unwrap(), limit).unwrap();
        assert_eq!(frame.len(), 4 + length);
        &frame[4..]
    }

    fn token() -> Token {
        let mut bytes = [0u8; TOKEN_BYTES];
        bytes
            .iter_mut()
            .enumerate()
            .for_each(|(index, byte)| *byte = index as u8 * 7);
        Token::from_bytes(bytes)
    }

    #[test]
    fn requests_and_replies_round_trip() {
        for kind in [PromptKind::Answer, PromptKind::Confirm, PromptKind::Notice] {
            let request = Request {
                token: token(),
                kind,
                prompt: "ana@h1's password: ".into(),
            };
            let frame = encode_request(&request);
            assert_eq!(
                decode_request(split(&frame, MAX_REQUEST_BYTES)),
                Ok(request)
            );
        }
        let answer = Reply::Answer(Secret::from_text("p4ss word").unwrap());
        let frame = encode_reply(&answer);
        assert_eq!(decode_reply(split(&frame, MAX_REPLY_BYTES)), Ok(answer));
        let frame = encode_reply(&Reply::Cancel);
        assert_eq!(
            decode_reply(split(&frame, MAX_REPLY_BYTES)),
            Ok(Reply::Cancel)
        );
        let empty = Reply::Answer(Secret::new(Vec::new()).unwrap());
        let frame = encode_reply(&empty);
        assert_eq!(decode_reply(split(&frame, MAX_REPLY_BYTES)), Ok(empty));
    }

    #[test]
    fn long_prompts_are_cut_at_a_character_boundary() {
        let request = Request {
            token: token(),
            kind: PromptKind::Answer,
            prompt: "é".repeat(MAX_PROMPT_BYTES),
        };
        let frame = encode_request(&request);
        let decoded = decode_request(split(&frame, MAX_REQUEST_BYTES)).unwrap();
        assert_eq!(decoded.prompt.len(), MAX_PROMPT_BYTES);
        assert!(decoded.prompt.chars().all(|c| c == 'é'));
    }

    #[test]
    fn malformed_frames_are_refused() {
        assert_eq!(
            frame_length([0, 0, 0x40, 0x43], MAX_REQUEST_BYTES),
            Err(WireError::TooLong)
        );
        assert_eq!(decode_request(&[]), Err(WireError::Truncated));
        assert_eq!(decode_request(&[2]), Err(WireError::Version));
        assert_eq!(decode_request(&[1, b'a']), Err(WireError::Truncated));
        let mut body = encode_request(&Request {
            token: token(),
            kind: PromptKind::Answer,
            prompt: String::new(),
        })[4..]
            .to_vec();
        body[1] = b'A';
        assert_eq!(decode_request(&body), Err(WireError::Token));
        body[1] = b'0';
        let kind_at = 1 + TOKEN_BYTES * 2;
        body[kind_at] = 9;
        assert_eq!(decode_request(&body), Err(WireError::Kind));
        assert_eq!(decode_reply(&[1, 0, b'x']), Err(WireError::Tag));
        assert_eq!(decode_reply(&[1, 7]), Err(WireError::Tag));
        assert_eq!(decode_reply(&[1, 1, b'a', b'\n']), Err(WireError::Answer));
        assert_eq!(decode_reply(&[1]), Err(WireError::Truncated));
        assert_eq!(
            decode_reply(&vec![1; MAX_REPLY_BYTES + 1]),
            Err(WireError::TooLong)
        );
    }

    #[test]
    fn tokens_parse_compare_and_never_print() {
        let hex = token().to_hex();
        assert_eq!(hex.len(), 64);
        let parsed = Token::parse(&hex).unwrap();
        assert!(parsed.matches(&token()));
        assert!(!parsed.matches(&Token::from_bytes([0; TOKEN_BYTES])));
        assert_eq!(Token::parse(&hex[1..]), None);
        assert_eq!(Token::parse(&hex.to_uppercase()), None);
        assert_eq!(format!("{parsed:?}"), "Token(••••)");
    }

    #[test]
    fn random_bytes_never_panic() {
        let mut state: u64 = 0x1234_5678_9abc_def1;
        for _ in 0..20_000 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let length = (state % 200) as usize;
            let mut body: Vec<u8> = (0..length)
                .map(|index| (state >> (index % 8 * 8)) as u8 ^ index as u8)
                .collect();
            if let Some(first) = body.first_mut() {
                *first = (state % 3) as u8;
            }
            let _ = decode_request(&body);
            let _ = decode_reply(&body);
            let _ = frame_length(
                [body.first().copied().unwrap_or(0), 0, 1, 2],
                MAX_REQUEST_BYTES,
            );
        }
    }
}
