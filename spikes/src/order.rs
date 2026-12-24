use std::io::Result;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::emit::git_command;
use crate::host::{Pty, Spec};
use crate::pane::fixture;
use crate::report::Report;
use crate::screen::{Family, Screen};
use crate::stream;

const SEED: u64 = 20_261_223;
const LIMIT: Duration = Duration::from_secs(240);
const NOT_EXPORTED: &str = "the library does not export ConptyDuplicateHostProcessHandle";

/// S1: compares everything the host delivers with what the program wrote.
///
/// # Arguments
/// * `host` - The bundled host's folder, or `None` for the inbox one.
/// * `count` - How many markers.
///
/// # Returns
/// The process exit code.
///
/// # Errors
/// Returns the system error.
pub fn run(host: Option<&Path>, count: usize) -> Result<i32> {
    let mut report = Report::new(&format!("S1 order, {count} markers, {}", name(host)));
    let folder = fixture("order")?;
    for (code_page, newlines) in [(65001, "cooked"), (65001, "raw"), (850, "cooked")] {
        one(&mut report, host, &folder, count, code_page, newlines)?;
    }
    if let Some(host) = host {
        fallback(&mut report, host, &folder)?;
    }
    Ok(report.finish())
}

/// Names a host for the reports.
///
/// # Arguments
/// * `host` - Its folder.
///
/// # Returns
/// The folder's name, or `inbox`.
pub fn name(host: Option<&Path>) -> String {
    host.and_then(Path::file_name)
        .map_or("inbox".to_string(), |name| {
            name.to_string_lossy().into_owned()
        })
}

/// Checks that the bundled host serves a program, and records its memory.
///
/// # Arguments
/// * `report` - Where results go.
/// * `host` - The host's folder, or `None` for the inbox one.
/// * `served` - What the library answered about its host.
/// * `label` - Which program.
pub fn check_host(
    report: &mut Report,
    host: Option<&Path>,
    served: &Result<Option<(PathBuf, u64)>>,
    label: &str,
) {
    let what = format!("the console host of {label}");
    match served {
        Ok(Some((image, memory))) => report.check(
            &what,
            host.is_some_and(|folder| {
                let bundled = folder.join("OpenConsole.exe");
                image.as_os_str().eq_ignore_ascii_case(bundled.as_os_str())
            }),
            &format!(
                "{} with {:.1} MB",
                image.display(),
                *memory as f64 / 1_048_576.0
            ),
        ),
        Ok(None) => report.note(&what, NOT_EXPORTED),
        Err(error) => report.check(&what, false, &format!("asking for it failed: {error}")),
    }
}

/// Takes the console host away from the library, as an antivirus could, and checks that it shows.
///
/// # Arguments
/// * `report` - Where results go.
/// * `host` - The bundled host's folder.
/// * `folder` - A working folder.
///
/// # Errors
/// Returns the system error.
fn fallback(report: &mut Report, host: &Path, folder: &Path) -> Result<()> {
    let alone = folder.join("alone");
    std::fs::create_dir_all(&alone)?;
    std::fs::copy(host.join("conpty.dll"), alone.join("conpty.dll"))?;
    let serving = |folder: &Path| -> Result<Option<(PathBuf, u64)>> {
        let pty = Pty::start(
            Some(folder),
            &Spec {
                command_line: "cmd.exe /d /k",
                folder,
                env: &[],
                size: (80, 24),
                job: false,
            },
        )?;
        pty.host()
    };
    let what = "a missing OpenConsole.exe can be noticed";
    match (serving(host), serving(&alone)) {
        (Ok(None), _) => report.note(what, &format!("no, {NOT_EXPORTED}")),
        (Ok(Some((whole, _))), Ok(Some((broken, _)))) => report.check(
            what,
            whole.ends_with("OpenConsole.exe") && broken.ends_with("conhost.exe"),
            &format!(
                "with it {}, without it {}",
                whole.display(),
                broken.display()
            ),
        ),
        (whole, broken) => report.check(what, false, &format!("{whole:?} and {broken:?}")),
    }
    Ok(())
}

/// Runs the planned stream once and compares it group by group.
///
/// # Arguments
/// * `report` - Where results go.
/// * `host` - The host's folder.
/// * `folder` - A folder with a git history.
/// * `count` - How many markers.
/// * `code_page` - The console output code page.
/// * `newlines` - `cooked` or `raw`.
///
/// # Errors
/// Returns the system error.
fn one(
    report: &mut Report,
    host: Option<&Path>,
    folder: &Path,
    count: usize,
    code_page: u32,
    newlines: &str,
) -> Result<()> {
    let exe = std::env::current_exe()?;
    let command_line = format!(
        "\"{}\" emit order {SEED} {count} {code_page} {newlines}",
        exe.display()
    );
    let size = (100, 24);
    let begun = Instant::now();
    let mut pty = Pty::start(
        host,
        &Spec {
            command_line: &command_line,
            folder,
            env: &[],
            size,
            job: false,
        },
    )?;
    let mut screen = Screen::new(Family::PowerShell, stream::NONCE, size);
    let last = stream::marker(count);
    let mut bytes = Vec::new();
    let mut served = pty.host();
    let mut warm = false;
    while begun.elapsed() < LIMIT {
        let Ok((_, part)) = pty.output.recv_timeout(Duration::from_secs(10)) else {
            break;
        };
        for reply in screen.feed(&part) {
            pty.write(reply.as_bytes())?;
        }
        bytes.extend_from_slice(&part);
        if !warm && bytes.len() > 100_000 {
            served = pty.host();
            warm = true;
        }
        let tail = bytes.len().saturating_sub(part.len() + last.len());
        if bytes[tail..].windows(last.len()).any(|text| text == last) {
            break;
        }
    }
    let seconds = begun.elapsed().as_secs_f32();
    let plan = stream::plan(SEED, count);
    let output = git_command().current_dir(folder).output()?;
    let git = String::from_utf8_lossy(&output.stdout).into_owned();
    let found = stream::groups(&bytes);
    let ordered = found
        .iter()
        .enumerate()
        .filter(|(at, (number, _))| at == number)
        .count();
    let label = format!("code page {code_page}, {newlines} newlines");
    report.check(
        &format!("markers, {label}"),
        ordered == count && found.len() == count,
        &format!("{ordered} of {count} whole and in place"),
    );
    let mut exact = 0;
    let mut compared = 0;
    let mut wrong = Vec::new();
    for (number, received) in &found {
        let Some(group) = plan.get(*number) else {
            continue;
        };
        let expected = stream::expected(group, &git);
        let comparable = code_page == 65001 || expected.is_ascii();
        if !comparable {
            continue;
        }
        compared += 1;
        if stream::reduce(received, group.exact) == expected {
            exact += 1;
        } else if wrong.len() < 3 {
            wrong.push(format!(
                "group {number} {:?} arrived as {:?}",
                String::from_utf8_lossy(&expected),
                String::from_utf8_lossy(received)
            ));
        }
    }
    report.check(
        &format!("text between markers, {label}"),
        exact == compared && compared > 0,
        &format!("{exact} of {compared} groups equal {}", wrong.join(" | ")),
    );
    let questions = bytes.windows(4).filter(|part| part == b"\x1b[6n").count();
    report.note(
        &format!("run, {label}"),
        &format!(
            "{} bytes in {seconds:.1} s, {questions} cursor questions",
            bytes.len()
        ),
    );
    check_host(report, host, &served, &label);
    Ok(())
}
