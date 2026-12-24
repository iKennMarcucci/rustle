#![allow(unsafe_code)]

use std::fs;
use std::path::Path;
use std::process::Command;

use rustle_windows::random_bytes;
use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows::Win32::System::Threading::{
    CREATE_SUSPENDED, CreateProcessWithLogonW, GetExitCodeProcess, LOGON_WITH_PROFILE,
    PROCESS_INFORMATION, ResumeThread, STARTF_USESHOWWINDOW, STARTUPINFOW, TerminateProcess,
    WaitForSingleObject,
};
use windows::core::{HSTRING, Owned, PCWSTR, PWSTR};

use crate::conpty::system_tool;
use crate::pc::desktop::failed;
use crate::pc::runner::only_on_a_runner;
use crate::util::{XResult, io_context};

const NAME: &str = "José Núñez";
const LIMIT_MS: u32 = 290_000;

/// Runs a suite as a user without administrator rights whose name has a space and accents, made for it on a CI runner.
///
/// # Arguments
/// * `folder` - A folder that user can write to, for the output.
/// * `suite` - The suite and its arguments.
///
/// # Errors
/// Returns an error outside a CI runner, when the user cannot be made or signed in, or when the suite fails.
pub fn run(folder: &Path, suite: &[&str]) -> XResult<()> {
    only_on_a_runner()?;
    let password = password()?;
    if !net(&["user", NAME, &password])? && !net(&["user", NAME, &password, "/add"])? {
        return Err("the user could not be made".to_string());
    }
    let program = std::env::current_exe().map_err(io_context("find this program"))?;
    let output = folder.join(format!("suite-{}.log", std::process::id()));
    let words: String = suite.iter().map(|word| format!(" \"{word}\"")).collect();
    let line = format!(
        "\"{}\" /D /S /C \"set GITHUB_ACTIONS=true&& cd /D \"{}\" && \"{}\" pc{words} > \"{}\" 2>&1\"",
        system_tool("cmd.exe").display(),
        folder.display(),
        program.display(),
        output.display()
    );
    let ended = sign_in_and_run(&password, &line);
    let said = fs::read_to_string(&output).unwrap_or_default();
    print!("{said}");
    let _ = fs::remove_file(&output);
    match ended? {
        0 => Ok(()),
        code => Err(format!("the suite ended with {code} as another user")),
    }
}

/// Invents a password that is never shown.
///
/// # Returns
/// 14 characters of every kind Windows asks for.
///
/// # Errors
/// Returns an error when Windows gives no random bytes.
fn password() -> XResult<String> {
    let bytes = random_bytes::<5>().map_err(io_context("draw a password"))?;
    let digits: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(format!("{digits}aB3!"))
}

/// Runs `net`, whose command line is never shown because it holds a password.
///
/// # Arguments
/// * `args` - Its arguments.
///
/// # Returns
/// Whether it worked.
///
/// # Errors
/// Returns an error when it cannot start.
fn net(args: &[&str]) -> XResult<bool> {
    Command::new(system_tool("net.exe"))
        .args(args)
        .output()
        .map(|output| output.status.success())
        .map_err(io_context("start net.exe"))
}

/// Creates a job object whose processes all end when it is dropped.
///
/// # Returns
/// The job, still empty.
///
/// # Errors
/// Returns the Windows error.
fn job() -> XResult<Owned<HANDLE>> {
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    unsafe {
        let job =
            Owned::new(CreateJobObjectW(None, PCWSTR::null()).map_err(failed("create a job"))?);
        SetInformationJobObject(
            *job,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of_val(&limits) as u32,
        )
        .map_err(failed("limit a job"))?;
        Ok(job)
    }
}

/// Signs the user in, runs a command line with their profile on this desktop and ends whatever it leaves running.
///
/// # Arguments
/// * `password` - Their password.
/// * `line` - The command line.
///
/// # Returns
/// The exit code.
///
/// # Errors
/// Returns an error when Windows refuses or the program takes too long.
fn sign_in_and_run(password: &str, line: &str) -> XResult<u32> {
    let mut line: Vec<u16> = line.encode_utf16().chain([0]).collect();
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        dwFlags: STARTF_USESHOWWINDOW,
        ..Default::default()
    };
    let mut started = PROCESS_INFORMATION::default();
    let job = job()?;
    unsafe {
        CreateProcessWithLogonW(
            &HSTRING::from(NAME),
            &HSTRING::from("."),
            &HSTRING::from(password),
            LOGON_WITH_PROFILE,
            PCWSTR::null(),
            Some(PWSTR(line.as_mut_ptr())),
            CREATE_SUSPENDED,
            None,
            &HSTRING::from(r"C:\Users\Public"),
            &startup,
            &mut started,
        )
        .map_err(failed("sign the user in"))?;
        let (process, thread) = (Owned::new(started.hProcess), Owned::new(started.hThread));
        if let Err(error) = AssignProcessToJobObject(*job, *process) {
            let _ = TerminateProcess(*process, 1);
            return Err(failed("hold the suite in a job")(error));
        }
        ResumeThread(*thread);
        if WaitForSingleObject(*process, LIMIT_MS) != WAIT_OBJECT_0 {
            return Err("the suite took too long".to_string());
        }
        let mut code = 0;
        GetExitCodeProcess(*process, &mut code).map_err(failed("read the exit code"))?;
        Ok(code)
    }
}

#[cfg(test)]
mod tests {
    use std::os::windows::io::AsRawHandle;
    use std::process::Stdio;
    use std::time::Duration;

    use super::*;
    use crate::pc::desktop::wait_for;
    use crate::pc::processes::{family, left};

    #[test]
    fn everything_a_suite_started_ends_with_its_job() {
        let job = job().unwrap();
        let mut suite = Command::new(system_tool("cmd.exe"))
            .args(["/C", "pause > nul & ping -n 60 127.0.0.1"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        unsafe { AssignProcessToJobObject(*job, HANDLE(suite.as_raw_handle())) }.unwrap();
        drop(suite.stdin.take());
        let limit = Duration::from_secs(20);
        let started = wait_for("starting the child", limit, || {
            family(suite.id()).ok().filter(|found| found.len() > 1)
        })
        .unwrap();
        drop(job);
        wait_for("ending both", limit, || {
            left(&started).ok()?.is_empty().then_some(())
        })
        .unwrap();
        suite.wait().unwrap();
    }
}
