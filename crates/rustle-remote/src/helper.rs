use std::io::{self, Read, Write};
use std::path::Path;

use rustle_core::secret::Secret;

use crate::askpass::PromptKind;
use crate::wire::{
    MAX_REPLY_BYTES, PROMPT_KIND_VARIABLE, Reply, Request, SOCKET_VARIABLE, TOKEN_VARIABLE, Token,
    decode_reply, encode_request, frame_length,
};

/// Answers ssh's askpass call through the running app when both helper variables are set.
///
/// # Arguments
/// * `connect` - Opens the app's askpass address.
///
/// # Returns
/// The exit status to end with, `None` when this process is not a helper.
pub fn run_helper<S: Read + Write>(connect: impl FnOnce(&Path) -> io::Result<S>) -> Option<i32> {
    let socket = std::env::var_os(SOCKET_VARIABLE).filter(|value| !value.is_empty())?;
    let token = std::env::var_os(TOKEN_VARIABLE).filter(|value| !value.is_empty())?;
    let prompt = std::env::args_os()
        .nth(1)
        .map(|prompt| prompt.to_string_lossy().into_owned())
        .unwrap_or_default();
    let kind = PromptKind::from_env(std::env::var(PROMPT_KIND_VARIABLE).ok().as_deref());
    let Some(token) = token.to_str().and_then(Token::parse) else {
        return Some(1);
    };
    let request = Request {
        token,
        kind,
        prompt,
    };
    let reply = connect(Path::new(&socket)).and_then(|mut stream| ask(&mut stream, &request));
    Some(match reply {
        Ok(Reply::Answer(secret)) => print_answer(&secret),
        Ok(Reply::Cancel) | Err(_) => 1,
    })
}

/// Sends one request to the app and waits, with no deadline, for its reply.
///
/// # Arguments
/// * `stream` - The connection to the app.
/// * `request` - Token, kind and prompt.
///
/// # Returns
/// The reply.
///
/// # Errors
/// The I/O error, or `InvalidData` for a reply that does not decode.
pub fn ask(stream: &mut (impl Read + Write), request: &Request) -> io::Result<Reply> {
    stream.write_all(&encode_request(request))?;
    let mut header = [0u8; 4];
    stream.read_exact(&mut header)?;
    let length = frame_length(header, MAX_REPLY_BYTES)
        .map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
    let mut body = vec![0u8; length];
    let read = stream.read_exact(&mut body);
    let reply = read.and_then(|()| {
        decode_reply(&body).map_err(|_| io::Error::from(io::ErrorKind::InvalidData))
    });
    body.fill(0);
    reply
}

/// Prints the answer and a newline, as ssh reads it.
///
/// # Arguments
/// * `secret` - The answer.
///
/// # Returns
/// 0 once written, 1 when stdout failed.
fn print_answer(secret: &Secret) -> i32 {
    let mut line = Vec::with_capacity(secret.expose().len() + 1);
    line.extend_from_slice(secret.expose());
    line.push(b'\n');
    let mut out = io::stdout().lock();
    let written = out.write_all(&line).and_then(|()| out.flush());
    line.fill(0);
    match written {
        Ok(()) => 0,
        Err(_) => 1,
    }
}
