use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::io::AsRawHandle;
use std::thread;
use std::time::Duration;

use windows_sys::Win32::System::Console::{
    CONSOLE_SCREEN_BUFFER_INFO, ENABLE_VIRTUAL_TERMINAL_INPUT, ENABLE_WINDOW_INPUT,
    GetConsoleScreenBufferInfo, INPUT_RECORD, KEY_EVENT, PeekConsoleInputW, ReadConsoleInputW,
    SetConsoleMode, WINDOW_BUFFER_SIZE_EVENT,
};
use windows_sys::Win32::System::Threading::{INFINITE, WaitForSingleObject};

const RECORDS: usize = 256;
const LONGEST_SLEEP: u64 = 10;
const LOOKS_PER_MILLISECOND: u64 = 8;

struct Input {
    input: File,
    output: File,
    ahead: VecDeque<u8>,
    ready: bool,
    size: (i16, i16),
}

impl Input {
    /// Opens the console as the MSYS2 runtime does for a program that reads single keys.
    ///
    /// # Returns
    /// The reader.
    fn open() -> Self {
        let open = |name| OpenOptions::new().read(true).write(true).open(name);
        let input = open("CONIN$").unwrap();
        let mode = ENABLE_WINDOW_INPUT | ENABLE_VIRTUAL_TERMINAL_INPUT;
        let set = unsafe { SetConsoleMode(input.as_raw_handle(), mode) };
        assert_ne!(set, 0, "{}", io::Error::last_os_error());
        Self {
            input,
            output: open("CONOUT$").unwrap(),
            ahead: VecDeque::new(),
            ready: false,
            size: (0, 0),
        }
    }

    /// Reads the size of the window, as the runtime does before it waits.
    ///
    /// # Returns
    /// True when it is another one.
    fn learn_size(&mut self) -> bool {
        let mut info = unsafe { std::mem::zeroed::<CONSOLE_SCREEN_BUFFER_INFO>() };
        unsafe { GetConsoleScreenBufferInfo(self.output.as_raw_handle(), &mut info) };
        let window = info.srWindow;
        let size = (window.Right - window.Left, window.Bottom - window.Top);
        std::mem::replace(&mut self.size, size) != size
    }

    /// Goes through the waiting events as runtime 3.6.10 does, which throws away the keys before a new size when `select` looks.
    ///
    /// # Arguments
    /// * `reads` - True for `read`, which takes one key, false for `select`, which takes none.
    fn look(&mut self, reads: bool) {
        let handle = self.input.as_raw_handle();
        let mut records = vec![unsafe { std::mem::zeroed::<INPUT_RECORD>() }; RECORDS];
        let mut count = 0;
        unsafe { PeekConsoleInputW(handle, records.as_mut_ptr(), RECORDS as u32, &mut count) };
        let (mut seen, mut keys, mut resized) = (0, false, false);
        for record in &records[..count as usize] {
            seen += 1;
            match u32::from(record.EventType) {
                KEY_EVENT => {
                    let key = unsafe { record.Event.KeyEvent };
                    let unit = unsafe { key.uChar.UnicodeChar };
                    if key.bKeyDown == 0 || unit == 0 {
                        continue;
                    }
                    self.ahead.push_back(unit as u8);
                    self.ready = true;
                    keys = true;
                }
                WINDOW_BUFFER_SIZE_EVENT => resized = self.learn_size(),
                _ => {}
            }
            if resized || reads && keys {
                break;
            }
        }
        if !reads {
            self.ahead.clear();
        }
        if seen > 0 && (reads || resized || !keys) {
            unsafe { ReadConsoleInputW(handle, records.as_mut_ptr(), seen, &mut count) };
        }
    }

    /// Waits for a key like `select`, looking less and less often.
    fn select(&mut self) {
        self.learn_size();
        let mut looks = 0;
        while !self.ready {
            if unsafe { WaitForSingleObject(self.input.as_raw_handle(), 0) } == 0 {
                self.look(false);
                continue;
            }
            let sleep = LONGEST_SLEEP.min(looks / LOOKS_PER_MILLISECOND);
            thread::sleep(Duration::from_millis(sleep));
            looks += 1;
        }
    }

    /// Reads one key like `read`, which trusts what `select` found and else waits for the next event.
    ///
    /// # Returns
    /// The key.
    fn read(&mut self) -> u8 {
        loop {
            while !self.ready {
                self.learn_size();
                unsafe { WaitForSingleObject(self.input.as_raw_handle(), INFINITE) };
                self.look(true);
            }
            let key = self.ahead.pop_front();
            self.ready = !self.ahead.is_empty();
            if let Some(key) = key {
                return key;
            }
        }
    }
}

/// Repeats each line it is given, reading key by key as bash does with MSYS2 runtime 3.6.10.
pub fn lines() {
    let mut input = Input::open();
    let mut line = String::new();
    println!("ready");
    loop {
        input.select();
        match input.read() {
            b'\r' => println!("got {}", std::mem::take(&mut line)),
            key => line.push(char::from(key)),
        }
    }
}
