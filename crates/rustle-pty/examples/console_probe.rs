#[cfg(windows)]
#[allow(unsafe_code)]
mod probe {
    use std::io::{self, BufWriter, Read, Write};
    use std::process::{Command, exit};
    use std::ptr;
    use std::thread;
    use std::time::Duration;

    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::Console::{
        CONSOLE_SCREEN_BUFFER_INFO, DISABLE_NEWLINE_AUTO_RETURN,
        ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleMode, GetConsoleScreenBufferInfo,
        GetStdHandle, STD_OUTPUT_HANDLE, SetConsoleCtrlHandler, SetConsoleMode,
    };

    const TICK: Duration = Duration::from_millis(50);
    const BUFFER: usize = 32 * 1024;
    const BAD_USAGE: i32 = 64;

    /// Runs the part of a console test that happens inside the console.
    pub fn run() {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let word = |index: usize| args.get(index).map(String::as_str).unwrap_or_default();
        let number = |index: usize| word(index).parse::<usize>().unwrap_or(0);
        match word(0) {
            "flood" => flood(number(1), number(2)),
            "forever" => forever(),
            "size" => sizes(),
            "tree" => tree(number(1)),
            "stubborn" => stubborn(number(1)),
            "lines" => lines(),
            "exit" => exit(word(1).parse::<u32>().unwrap_or(0).cast_signed()),
            "sleep" => {
                println!("ready");
                thread::sleep(Duration::from_secs(60));
            }
            "show" => show(word(1)),
            "stdin" => stdin(),
            _ => exit(BAD_USAGE),
        }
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
        println!("pid{below}={} ", std::process::id());
        if below > 0
            && let Ok(program) = std::env::current_exe()
        {
            let _ = Command::new(program)
                .args(["tree", &(below - 1).to_string()])
                .spawn();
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
            if let Ok(program) = std::env::current_exe() {
                let _ = Command::new(program).args(["stubborn", "0"]).spawn();
            }
        }
        println!("pid{more}={} ", std::process::id());
        thread::sleep(Duration::from_secs(120));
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
}

/// Runs the probe that the Windows console tests start.
#[cfg(windows)]
fn main() {
    probe::run();
}

/// Does nothing on other systems.
#[cfg(not(windows))]
fn main() {}
