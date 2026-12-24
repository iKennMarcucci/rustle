use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use rustle_core::color::Rgba;
use rustle_core::shell::{decode_hex, encode_hex};
use rustle_pty::{ConsoleHost, PtyCallbacks, PtyHandle, PtySize, Purpose, SpawnSpec};
use rustle_term::{GridSize, Palette, Row, ScreenOwner, Terminal};

use crate::console_host::bring_console_host;
use crate::screen_probe;

const LIMIT: Duration = Duration::from_secs(20);
const TICK: Duration = Duration::from_millis(1);
pub const HISTORY: usize = 10_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    pub cursor: (u16, u16),
    pub rows: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Out(Vec<u8>),
    Size(u16, u16),
    View(View, bool),
}

struct Stream {
    terminal: Terminal,
    events: Vec<Event>,
    heard: Vec<u8>,
    silent: bool,
    questions: usize,
}

pub struct Screens {
    handle: PtyHandle,
    stream: Arc<Mutex<Stream>>,
    requests: TcpStream,
    answers: BufReader<TcpStream>,
    marks: usize,
}

impl Screens {
    /// Starts a program inside a real console host, whose screen it can read, beside a terminal of Rustle.
    ///
    /// # Arguments
    /// * `size` - Columns and rows of both.
    ///
    /// # Returns
    /// Both screens.
    pub fn open(size: (u16, u16)) -> Self {
        bring_console_host();
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let (program, args, variable) =
            screen_probe::command(listener.local_addr().unwrap().port());
        let stream = Arc::new(Mutex::new(Stream {
            terminal: terminal(size),
            events: Vec::new(),
            heard: Vec::new(),
            silent: false,
            questions: 0,
        }));
        let hearing = Arc::clone(&stream);
        let callbacks = PtyCallbacks {
            output: Box::new(move |bytes, writer| {
                writer.write(hearing.lock().unwrap().hear(bytes));
            }),
            closed: Box::new(|| {}),
            exited: Box::new(|_| {}),
        };
        let spec = SpawnSpec {
            purpose: Purpose::Pane,
            program,
            argv0: None,
            args,
            cwd: std::env::temp_dir(),
            env: vec![variable],
            env_remove: Vec::new(),
            clear_env: false,
            size: pty_size(size),
        };
        let handle = PtyHandle::spawn(spec, callbacks).unwrap();
        assert_eq!(handle.console_host(), ConsoleHost::Bundled);
        let (requests, _) = listener.accept().unwrap();
        let answers = BufReader::new(requests.try_clone().unwrap());
        Self {
            handle,
            stream,
            requests,
            answers,
            marks: 0,
        }
    }

    fn stream(&self) -> MutexGuard<'_, Stream> {
        self.stream.lock().unwrap()
    }

    fn ask(&mut self, request: &str) -> String {
        writeln!(self.requests, "{request}").unwrap();
        let mut answer = String::new();
        self.answers.read_line(&mut answer).unwrap();
        answer.trim_end().to_string()
    }

    /// Waits until a text has come out of the console.
    ///
    /// # Arguments
    /// * `text` - The text.
    pub fn wait_for(&self, text: &str) {
        let deadline = Instant::now() + LIMIT;
        while !holds(&self.stream().heard, text.as_bytes()) {
            assert!(Instant::now() < deadline, "{text:?} did not come");
            thread::sleep(TICK);
        }
    }

    /// Waits until everything printed so far has arrived.
    pub fn catch_up(&mut self) {
        self.marks += 1;
        let mark = format!("\x1b]7778;{}\x07", self.marks);
        self.print(mark.as_bytes());
        self.wait_for(&mark);
        self.stream().heard.clear();
    }

    /// Prints from inside the console.
    ///
    /// # Arguments
    /// * `bytes` - The text and its sequences.
    pub fn print(&mut self, bytes: &[u8]) {
        self.ask(&format!("print {}", encode_hex(bytes)));
    }

    /// Prints numbered lines in the background.
    ///
    /// # Arguments
    /// * `lines` - How many.
    /// * `pause` - Milliseconds before each.
    pub fn count(&mut self, lines: u16, pause: u16) {
        self.ask(&format!("count {lines} {pause}"));
    }

    /// Lets the console host read a line, as cmd does at its prompt.
    pub fn read_line(&mut self) {
        self.ask("read");
        thread::sleep(Duration::from_millis(20));
    }

    /// Types keys.
    ///
    /// # Arguments
    /// * `keys` - The keys.
    pub fn press(&self, keys: &str) {
        self.handle.write(keys.as_bytes().to_vec());
    }

    /// Changes both sizes, as a pane does.
    ///
    /// # Arguments
    /// * `size` - Columns and rows.
    pub fn resize(&self, size: (u16, u16)) {
        let mut stream = self.stream();
        stream.terminal.resize(grid(size));
        stream.events.push(Event::Size(size.0, size.1));
        drop(stream);
        self.handle.resize(pty_size(size)).unwrap();
    }

    /// Waits until the host has a size.
    ///
    /// # Arguments
    /// * `size` - Columns and rows.
    pub fn wait_size(&mut self, size: (u16, u16)) {
        let wanted = format!("{} {}", size.0, size.1);
        assert_eq!(self.ask(&format!("sized {wanted}")), wanted);
    }

    /// Reads what the host shows, and its own cursor by leaving its question without an answer.
    ///
    /// # Returns
    /// The view.
    pub fn host(&mut self) -> View {
        self.catch_up();
        let rows = decode_hex(self.ask("rows").as_bytes()).unwrap();
        let mut stream = self.stream();
        stream.silent = true;
        stream.questions = 0;
        drop(stream);
        let place = self.ask("cursor");
        let (column, row) = place.split_once(' ').unwrap();
        let view = View {
            cursor: (column.parse().unwrap(), row.parse().unwrap()),
            rows: String::from_utf8(rows)
                .unwrap()
                .split('\n')
                .map(str::to_string)
                .collect(),
        };
        self.catch_up();
        let mut stream = self.stream();
        stream.silent = false;
        let asked = stream.questions > 0;
        stream.events.push(Event::View(view.clone(), asked));
        view
    }

    /// Reads what Rustle shows.
    ///
    /// # Returns
    /// The view, with the characters the host cannot tell replaced as it does.
    pub fn own(&self) -> View {
        shown(&mut self.stream().terminal)
    }

    /// Takes what happened since the last call.
    ///
    /// # Returns
    /// The events in order.
    pub fn take_events(&self) -> Vec<Event> {
        std::mem::take(&mut self.stream().events)
    }

    /// Goes on with a new terminal of Rustle, after both screens were emptied.
    ///
    /// # Arguments
    /// * `size` - The size the host has.
    pub fn start_over(&mut self, size: (u16, u16)) {
        self.print(b"\x1b[?1049l\x1b[m\x1b[r\x1b[H\x1b[2J\x1b[3J");
        self.catch_up();
        let mut stream = self.stream();
        stream.terminal = terminal(size);
        stream.events.clear();
    }
}

impl Stream {
    fn hear(&mut self, bytes: &[u8]) -> Vec<u8> {
        self.events.push(Event::Out(bytes.to_vec()));
        self.heard.extend_from_slice(bytes);
        self.terminal.feed(bytes);
        let replies = self.terminal.take_replies();
        if !self.silent {
            return replies;
        }
        self.questions += replies.iter().filter(|byte| **byte == b'R').count();
        Vec::new()
    }
}

/// Reads what a terminal shows, with every character the host cannot tell as the host gives it.
///
/// # Arguments
/// * `terminal` - The terminal.
///
/// # Returns
/// The view.
fn shown(terminal: &mut Terminal) -> View {
    let cursor = terminal.cursor_position();
    let snapshot = terminal.snapshot(None);
    View {
        cursor: (cursor.column, cursor.row),
        rows: snapshot.rows.iter().map(row_text).collect(),
    }
}

fn row_text(row: &Row) -> String {
    let mut text = String::new();
    let mut next = 0;
    for run in &row.text {
        text.extend(std::iter::repeat_n(' ', usize::from(run.column - next)));
        text.extend(run.text.chars().map(|letter| match u32::from(letter) {
            0x10000.. => char::REPLACEMENT_CHARACTER,
            9 => ' ',
            _ => letter,
        }));
        next = run.column + run.cells;
    }
    text.trim_end().to_string()
}

fn holds(bytes: &[u8], needle: &[u8]) -> bool {
    bytes.windows(needle.len()).any(|part| part == needle)
}

fn terminal(size: (u16, u16)) -> Terminal {
    let gray = Rgba::from_hex(0x0080_8080);
    let palette = Palette {
        ansi: [gray; 16],
        foreground: gray,
        background: gray,
        cursor: gray,
        link: gray,
    };
    Terminal::new(grid(size), palette, HISTORY).with_owner(ScreenOwner::Host)
}

fn grid(size: (u16, u16)) -> GridSize {
    GridSize {
        columns: size.0,
        rows: size.1,
        cell_width: 8,
        cell_height: 16,
    }
}

fn pty_size(size: (u16, u16)) -> PtySize {
    PtySize {
        cols: size.0,
        rows: size.1,
        cell_width: 8,
        cell_height: 16,
    }
}
