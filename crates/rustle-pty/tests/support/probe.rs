use std::fs::{File, OpenOptions};
use std::io::{self, BufWriter, Read, Write};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, exit};
use std::ptr;
use std::sync::Once;
use std::thread;
use std::time::Duration;

use rustle_pty::{Capture, PtyCallbacks, PtyHandle, PtySize, Purpose, SpawnSpec, capture};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::Console::{
    CONSOLE_SCREEN_BUFFER_INFO, COORD, DISABLE_NEWLINE_AUTO_RETURN,
    ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleMode, GetConsoleScreenBufferInfo, GetStdHandle,
    ReadConsoleOutputCharacterW, STD_OUTPUT_HANDLE, SetConsoleCtrlHandler, SetConsoleMode,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows_sys::Win32::System::Threading::{
    CREATE_NEW_CONSOLE, GetCurrentProcess, OpenProcess, PROCESS_TERMINATE, TerminateProcess,
};

const TICK: Duration = Duration::from_millis(50);
const BUFFER: usize = 32 * 1024;
const BAD_USAGE: i32 = 64;
const WORDS_VARIABLE: &str = "RUSTLE_PROBE";
pub const HIDDEN_VARIABLE: &str = "RUSTLE_PROBE_HIDDEN";
const ENTRY: [&str; 4] = ["probe_entry", "--exact", "--nocapture", "--test-threads=1"];

/// Names this very program, which acts as the probe when it is asked to.
///
/// # Arguments
/// * `words` - What the probe does.
///
/// # Returns
/// The program, its arguments and the variable that carries the words.
pub fn command(words: &str) -> (PathBuf, Vec<String>, (String, String)) {
    (
        std::env::current_exe().unwrap(),
        ENTRY.map(str::to_string).into(),
        (WORDS_VARIABLE.to_string(), words.to_string()),
    )
}

/// Puts this process in a job that lets programs leave it, because cargo's own job does not.
pub fn allow_leaving() {
    static JOB: Once = Once::new();
    JOB.call_once(|| unsafe {
        let job = CreateJobObjectW(ptr::null(), ptr::null());
        let mut limits = std::mem::zeroed::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_BREAKAWAY_OK;
        let limited = SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            ptr::from_ref(&limits).cast(),
            size_of_val(&limits) as u32,
        );
        assert_ne!(limited, 0, "{}", io::Error::last_os_error());
        let inside = AssignProcessToJobObject(job, GetCurrentProcess());
        assert_ne!(inside, 0, "{}", io::Error::last_os_error());
    });
}

/// Ends a process a test has left running.
///
/// # Arguments
/// * `pid` - The process.
pub fn end(pid: u32) {
    unsafe {
        let process = OpenProcess(PROCESS_TERMINATE, 0, pid);
        TerminateProcess(process, 0);
        CloseHandle(process);
    }
}

/// Runs the part of a console test that happens inside the console, when this process is a probe.
pub fn run() {
    let Ok(words) = std::env::var(WORDS_VARIABLE) else {
        return;
    };
    let words: Vec<&str> = words.split(' ').collect();
    let word = |index: usize| words.get(index).copied().unwrap_or_default();
    let number = |index: usize| word(index).parse::<usize>().unwrap_or(0);
    match word(0) {
        "flood" => flood(number(1), number(2)),
        "forever" => forever(),
        "size" => sizes(),
        "tree" => tree(number(1)),
        "stubborn" => stubborn(number(1)),
        "child" => child(word(1).parse().unwrap_or(0)),
        "lines" => lines(),
        "old_msys" => super::old_msys::lines(),
        "exit" => exit(word(1).parse::<u32>().unwrap_or(0).cast_signed()),
        "sleep" => {
            println!("ready");
            thread::sleep(Duration::from_secs(60));
        }
        "show" => show(word(1)),
        "stdin" => stdin(),
        "clock" => clock(word(1)),
        "open" => open(word(1)),
        "hold" => hold(word(1)),
        "hide" => hide(),
        "watch" => watch(word(1)),
        _ => exit(BAD_USAGE),
    }
    exit(0);
}

/// Runs a script in a hidden PowerShell, as Rustle runs its own.
fn hide() {
    let words = std::env::var(HIDDEN_VARIABLE).unwrap_or_default();
    let argv: Vec<String> = words.split('\n').map(str::to_string).collect();
    capture(&Capture {
        argv: &argv,
        cwd: &std::env::temp_dir(),
        env: &[],
        timeout: Duration::from_secs(120),
        limit: usize::MAX,
        clear_env: false,
    });
}

/// Starts another probe in the same console.
///
/// # Arguments
/// * `words` - What it does.
fn start_another(words: &str) {
    let (program, args, (name, value)) = command(words);
    let _ = Command::new(program).args(args).env(name, value).spawn();
}

/// Writes numbered lines as fast as it can.
///
/// # Arguments
/// * `count` - How many lines.
/// * `code` - The exit code.
fn flood(count: usize, code: usize) {
    pass_output_through();
    let mut output = BufWriter::with_capacity(BUFFER, io::stdout().lock());
    for index in 0..count {
        let _ = write!(output, "{index:08} ñandú 🚀 {}\r\n", "x".repeat(40));
    }
    let _ = write!(output, "last byte");
    let _ = output.flush();
    exit(i32::try_from(code).unwrap_or(0));
}

/// Writes until something ends it.
fn forever() {
    let mut output = BufWriter::with_capacity(BUFFER, io::stdout().lock());
    while writeln!(output, "{}", "y".repeat(60)).is_ok() {}
}

/// Prints the window's size at the start and each time it changes.
fn sizes() {
    let mut last = (0, 0);
    loop {
        let mut info = unsafe { std::mem::zeroed::<CONSOLE_SCREEN_BUFFER_INFO>() };
        unsafe { GetConsoleScreenBufferInfo(output_handle(), &mut info) };
        let window = info.srWindow;
        let size = (
            window.Right - window.Left + 1,
            window.Bottom - window.Top + 1,
        );
        if size != last {
            println!("size {}x{}", size.0, size.1);
            last = size;
        }
        thread::sleep(TICK);
    }
}

/// Starts a chain of processes that all keep printing.
///
/// # Arguments
/// * `below` - How many more processes to start under this one.
fn tree(below: usize) {
    println!("pid{below}={};", std::process::id());
    if below > 0 {
        start_another(&format!("tree {}", below - 1));
    }
    loop {
        println!("tick{below}");
        thread::sleep(TICK);
    }
}

/// Ignores that its console closes, alone or with more of its kind.
///
/// # Arguments
/// * `more` - How many others to start.
fn stubborn(more: usize) {
    unsafe extern "system" fn ignore(_event: u32) -> i32 {
        loop {
            thread::sleep(Duration::from_secs(60));
        }
    }
    unsafe { SetConsoleCtrlHandler(Some(ignore), 1) };
    for _ in 0..more {
        start_another("stubborn 0");
    }
    println!("pid{more}={};", std::process::id());
    thread::sleep(Duration::from_secs(120));
}

/// Starts a probe that sleeps and prints its id, or the error when Windows refuses to.
///
/// # Arguments
/// * `flags` - How it is created.
fn child(flags: u32) {
    let (program, args, (name, value)) = command("sleep");
    let started = Command::new(program)
        .args(args)
        .env(name, value)
        .creation_flags(flags)
        .spawn();
    match started {
        Ok(child) => println!("child={};", child.id()),
        Err(error) => println!("refused={};", error.raw_os_error().unwrap_or(-1)),
    }
    thread::sleep(Duration::from_secs(60));
}

/// Repeats each line it is given with its length in bytes.
fn lines() {
    println!("ready");
    for line in io::stdin().lines().map_while(Result::ok) {
        println!("got {} in {}", line.trim(), line.trim().len());
    }
}

/// Prints a variable and the folder it was started in.
///
/// # Arguments
/// * `name` - The variable.
fn show(name: &str) {
    println!("[{}]", std::env::var(name).unwrap_or_default());
    println!(
        "[{}]",
        std::env::current_dir().unwrap_or_default().display()
    );
    println!("[{}]", std::env::vars_os().count());
}

/// Prints how many bytes its input holds.
fn stdin() {
    let mut input = Vec::new();
    let read = io::stdin().read_to_end(&mut input);
    println!("{} {}", read.is_ok(), input.len());
}

/// Names the file a clock writes to.
///
/// # Arguments
/// * `name` - The clock.
///
/// # Returns
/// Its path in the folder for temporary files.
pub fn clock_file(name: &str) -> PathBuf {
    std::env::temp_dir().join(name)
}

/// Writes its id and then a tick over and over to a file.
///
/// # Arguments
/// * `name` - The clock.
fn clock(name: &str) {
    let mut file = File::create(clock_file(name)).unwrap();
    let _ = write!(file, "{};", std::process::id());
    loop {
        let _ = file.write_all(b".");
        thread::sleep(TICK);
    }
}

/// Runs a clock in this console and another in a window of its own.
///
/// # Arguments
/// * `name` - What both clocks are called, followed by `-inside` and `-outside`.
fn open(name: &str) {
    let (program, args, (variable, words)) = command(&format!("clock {name}-outside"));
    let _ = Command::new(program)
        .args(args)
        .env(variable, words)
        .creation_flags(CREATE_NEW_CONSOLE)
        .spawn();
    clock(&format!("{name}-inside"));
}

/// Pauses a job step the way Rustle does and waits to be ended.
///
/// # Arguments
/// * `name` - What its clocks are called.
fn hold(name: &str) {
    let (program, args, variable) = command(&format!("open {name}"));
    let step = SpawnSpec {
        purpose: Purpose::JobStep,
        program,
        argv0: None,
        args,
        cwd: std::env::temp_dir(),
        env: vec![variable],
        env_remove: Vec::new(),
        clear_env: false,
        size: PtySize {
            cols: 80,
            rows: 24,
            cell_width: 8,
            cell_height: 16,
        },
    };
    let callbacks = PtyCallbacks {
        output: Box::new(|_, _| {}),
        closed: Box::new(|| {}),
        exited: Box::new(|_| {}),
    };
    let step = PtyHandle::spawn(step, callbacks).unwrap();
    let mut line = String::new();
    println!("holding");
    io::stdin().read_line(&mut line).unwrap();
    step.tree().suspend().unwrap();
    println!("paused");
    thread::sleep(Duration::from_secs(60));
}

/// Names the files a watch talks through: the question, the answer and the one that ends it.
///
/// # Arguments
/// * `name` - The watch.
///
/// # Returns
/// Their paths.
fn watch_files(name: &str) -> [PathBuf; 3] {
    ["ask", "rows", "stop"].map(|what| clock_file(&format!("{name}-{what}")))
}

/// Writes down the console's window and its cursor each time it is asked to.
///
/// # Arguments
/// * `name` - The watch.
fn watch(name: &str) {
    let [ask, answer, stop] = watch_files(name);
    let mut console = OpenOptions::new();
    let console = console.read(true).write(true).open("CONOUT$").unwrap();
    let screen: HANDLE = console.as_raw_handle();
    while !stop.exists() {
        thread::sleep(Duration::from_millis(2));
        if !ask.exists() {
            continue;
        }
        let mut info = unsafe { std::mem::zeroed::<CONSOLE_SCREEN_BUFFER_INFO>() };
        unsafe { GetConsoleScreenBufferInfo(screen, &mut info) };
        let (window, cursor) = (info.srWindow, info.dwCursorPosition);
        let mut text = format!("{} {}", cursor.X - window.Left, cursor.Y - window.Top);
        for row in window.Top..=window.Bottom {
            let mut cells = vec![0u16; (window.Right - window.Left + 1) as usize];
            let start = COORD {
                X: window.Left,
                Y: row,
            };
            let mut read = 0;
            unsafe {
                ReadConsoleOutputCharacterW(
                    screen,
                    cells.as_mut_ptr(),
                    cells.len() as u32,
                    start,
                    &mut read,
                )
            };
            text.push('\n');
            text.push_str(String::from_utf16_lossy(&cells[..read as usize]).trim_end());
        }
        let part = answer.with_extension("part");
        std::fs::write(&part, text).unwrap();
        std::fs::remove_file(&ask).unwrap();
        std::fs::rename(part, &answer).unwrap();
    }
}

/// Asks a watch for what its console shows.
///
/// # Arguments
/// * `name` - The watch.
///
/// # Returns
/// The rows of the window, and the column and the row of the cursor.
pub fn watched(name: &str) -> (Vec<String>, (u16, u16)) {
    let [ask, answer, _] = watch_files(name);
    std::fs::write(ask, "").unwrap();
    let mut left = 10_000;
    let text = loop {
        if let Ok(text) = std::fs::read_to_string(&answer) {
            break text;
        }
        left -= 1;
        assert!(left > 0, "the watch does not answer");
        thread::sleep(Duration::from_millis(2));
    };
    std::fs::remove_file(answer).unwrap();
    let mut lines = text.split('\n').map(str::to_string);
    let cursor = lines.next().unwrap();
    let (column, row) = cursor.split_once(' ').unwrap();
    (
        lines.collect(),
        (column.parse().unwrap(), row.parse().unwrap()),
    )
}

/// Ends a watch.
///
/// # Arguments
/// * `name` - The watch.
pub fn stop_watching(name: &str) {
    let [_, _, stop] = watch_files(name);
    std::fs::write(&stop, "").unwrap();
    thread::sleep(Duration::from_secs(1));
    std::fs::remove_file(stop).ok();
}

/// Makes the console host hand every byte on as it is.
fn pass_output_through() {
    let output = output_handle();
    let mut mode = 0;
    unsafe {
        GetConsoleMode(output, &mut mode);
        SetConsoleMode(
            output,
            mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING | DISABLE_NEWLINE_AUTO_RETURN,
        );
    }
}

/// Gives the console's output.
///
/// # Returns
/// The handle, null without a console.
fn output_handle() -> HANDLE {
    let handle = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
    if handle.is_null() {
        return ptr::null_mut();
    }
    handle
}
