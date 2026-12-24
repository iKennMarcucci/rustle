use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use futures::FutureExt;
use futures::future::Shared;
use gpui::{App, Global, Task};
use rustle_pty::{Capture, capture};
use rustle_shell::{CLINK_VARIABLE, list_macros, parse_macros};

use crate::platform::{home_dir, session_environment};

const TIMEOUT: Duration = Duration::from_secs(10);
const MAX_LISTING: usize = 1024 * 1024;

pub type Macros = Arc<Vec<(String, String)>>;

#[derive(Default)]
struct UserMacros(Option<Shared<Task<Macros>>>);

impl Global for UserMacros {}

/// Returns the doskey macros that the user's `AutoRun` defines, asking a hidden cmd the first time only.
///
/// # Arguments
/// * `program` - cmd.
/// * `args` - The arguments a session of it gets.
/// * `cx` - Application context.
///
/// # Returns
/// The names and bodies once they are known; none when cmd did not answer.
pub fn user_macros(program: &Path, args: &[String], cx: &mut App) -> Shared<Task<Macros>> {
    let argv: Vec<String> = std::iter::once(program.to_string_lossy().into_owned())
        .chain(list_macros(args))
        .collect();
    let executor = cx.background_executor().clone();
    cx.default_global::<UserMacros>()
        .0
        .get_or_insert_with(|| executor.spawn(async move { Arc::new(ask(&argv)) }).shared())
        .clone()
}

/// Asks a hidden cmd for its macros.
///
/// # Arguments
/// * `argv` - The program and its arguments.
///
/// # Returns
/// Names and bodies.
fn ask(argv: &[String]) -> Vec<(String, String)> {
    let mut env = session_environment().unwrap_or_default();
    env.push((CLINK_VARIABLE.to_string(), "1".to_string()));
    capture(&Capture {
        argv,
        cwd: &home_dir(),
        env: &env,
        timeout: TIMEOUT,
        limit: MAX_LISTING,
        clear_env: false,
    })
    .map(|listing| parse_macros(&String::from_utf8_lossy(&listing)))
    .unwrap_or_default()
}
