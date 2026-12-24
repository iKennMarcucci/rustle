use std::collections::BTreeMap;
use std::fmt::Display;
use std::fs::OpenOptions;
use std::io::{self, Write};
use std::path::Path;
use std::sync::mpsc::{self, Sender};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, SystemTime};

use gpui::{App, Window, WindowId};

use crate::platform::process_started;

pub const START_VARIABLE: &str = "RUSTLE_TRACE_START";
pub const FRAMES_VARIABLE: &str = "RUSTLE_TRACE_FRAMES";
const THREAD_NAME: &str = "rustle-trace";

static START: LazyLock<Option<Trace>> = LazyLock::new(|| Trace::from_variable(START_VARIABLE));
static FRAMES: LazyLock<Option<Trace>> = LazyLock::new(|| Trace::from_variable(FRAMES_VARIABLE));
static UNSEEN: Mutex<BTreeMap<&'static str, String>> = Mutex::new(BTreeMap::new());

struct Trace {
    lines: Sender<String>,
    started: SystemTime,
}

/// Records a step of the start, such as the first window or a prompt, when `RUSTLE_TRACE_START` names a file.
///
/// # Arguments
/// * `event` - The step.
pub fn start(event: impl Display) {
    record(START.as_ref(), event);
}

/// Records what the next frame should answer to when `RUSTLE_TRACE_FRAMES` names a file.
///
/// # Arguments
/// * `event` - The event.
pub fn frame(event: impl Display) {
    record(FRAMES.as_ref(), event);
}

/// Records the frame a window is drawing once it reaches the screen, when `RUSTLE_TRACE_FRAMES` names a file.
///
/// # Arguments
/// * `name` - The window's name in the trace, written before the frame's size in pixels.
/// * `window` - The window.
/// * `cx` - Application context.
pub fn presented(name: &'static str, window: &Window, cx: &mut App) {
    if FRAMES.is_none() {
        return;
    }
    let size = window.viewport_size();
    let [width, height] =
        [size.width, size.height].map(|side| (side.as_f32() * window.scale_factor()).round());
    let event = format!("{name} {width}x{height}");
    let drawn = window.window_handle();
    unseen().remove(name);
    cx.defer(move |cx| {
        if is_presented(drawn.window_id(), cx) {
            return frame(event);
        }
        frame(format_args!("unseen {event}"));
        unseen().insert(name, event);
        drawn
            .update(cx, |_, window, _| await_present(name, window))
            .ok();
    });
}

/// Records a frame that a key drew without presenting it, once the window's next turn has presented it.
///
/// # Arguments
/// * `name` - The window's name in the trace.
/// * `window` - The window.
fn await_present(name: &'static str, window: &Window) {
    window.on_next_frame(move |_, cx| {
        cx.spawn(async move |_| {
            if let Some(event) = unseen().remove(name) {
                frame(event);
            }
        })
        .detach();
    });
}

/// Locks the frames that were drawn and not presented yet, one for each window's name.
///
/// # Returns
/// The frames.
fn unseen() -> MutexGuard<'static, BTreeMap<&'static str, String>> {
    UNSEEN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Asks GPUI whether a window has presented the last frame it drew.
///
/// # Arguments
/// * `window` - The window.
/// * `cx` - Application context.
///
/// # Returns
/// False also when GPUI does not say, so that a changed answer never counts as a frame.
fn is_presented(window: WindowId, cx: &App) -> bool {
    let state = cx.debug_state();
    let mut windows = state["windows"].as_array().into_iter().flatten();
    windows.any(|it| it["id"] == window.as_u64() && it["frame"]["needs_present"] == false)
}

/// Records every key when it reaches a window, when `RUSTLE_TRACE_FRAMES` names a file.
///
/// # Arguments
/// * `cx` - Application context.
pub fn keys(cx: &mut App) {
    if FRAMES.is_some() {
        cx.intercept_keystrokes(|_, _, _| frame("key")).detach();
    }
}

/// Adds an event to a trace that is on.
///
/// # Arguments
/// * `trace` - The trace.
/// * `event` - The event.
fn record(trace: Option<&Trace>, event: impl Display) {
    if let Some(trace) = trace {
        trace.write(event);
    }
}

impl Trace {
    /// Opens the trace a variable asks for.
    ///
    /// # Arguments
    /// * `variable` - The variable that names the file.
    ///
    /// # Returns
    /// The trace, or `None` when the variable is not set or the file cannot be created.
    fn from_variable(variable: &str) -> Option<Self> {
        let path = std::env::var_os(variable).filter(|path| !path.is_empty())?;
        let age = process_started()
            .and_then(|started| SystemTime::now().duration_since(started).ok())
            .unwrap_or_default();
        Self::open(Path::new(&path), age).ok()
    }

    /// Opens a trace.
    ///
    /// # Arguments
    /// * `path` - The file, which later runs add to.
    /// * `age` - How long ago the process was created.
    ///
    /// # Returns
    /// The trace.
    ///
    /// # Errors
    /// Returns the I/O error.
    fn open(path: &Path, age: Duration) -> io::Result<Self> {
        let started = SystemTime::now() - age;
        let file = OpenOptions::new().append(true).create(true).open(path)?;
        Self::to(file, started)
    }

    /// Writes events from a thread of its own, because a busy disk may hold a write back for a second.
    ///
    /// # Arguments
    /// * `file` - Where the events go.
    /// * `started` - When the process was created.
    ///
    /// # Returns
    /// The trace.
    ///
    /// # Errors
    /// Returns the OS error when the thread cannot be created.
    fn to(mut file: impl Write + Send + 'static, started: SystemTime) -> io::Result<Self> {
        let (lines, inbox) = mpsc::channel::<String>();
        thread::Builder::new()
            .name(THREAD_NAME.to_string())
            .spawn(move || {
                for line in inbox {
                    file.write_all(line.as_bytes()).ok();
                }
            })?;
        Ok(Self { lines, started })
    }

    /// Notes an event with the milliseconds since the process was created, without waiting for the file.
    ///
    /// # Arguments
    /// * `event` - The event.
    fn write(&self, event: impl Display) {
        let elapsed = self.started.elapsed().unwrap_or_default().as_secs_f64() * 1000.0;
        self.lines.send(format!("{elapsed:.3} {event}\n")).ok();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::time::Instant;

    use super::*;

    const LIMIT: Duration = Duration::from_secs(10);

    struct StuckDisk {
        freed: mpsc::Receiver<()>,
        written: Sender<Vec<u8>>,
    }

    impl Write for StuckDisk {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.freed.recv_timeout(LIMIT).ok();
            self.written.send(bytes.to_vec()).ok();
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// Waits until a trace has written its events to the file.
    ///
    /// # Arguments
    /// * `path` - The file.
    /// * `count` - How many events there are.
    ///
    /// # Returns
    /// Each event with its milliseconds.
    pub(crate) fn written(path: &Path, count: usize) -> Vec<(f64, String)> {
        let asked = Instant::now();
        loop {
            let text = std::fs::read_to_string(path).unwrap();
            if text.lines().count() >= count && text.ends_with('\n') {
                return text
                    .lines()
                    .map(|line| {
                        let (time, event) = line.split_once(' ').unwrap();
                        (time.parse().unwrap(), event.to_string())
                    })
                    .collect();
            }
            assert!(asked.elapsed() < LIMIT, "{text}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn events_count_from_the_start_of_the_process() {
        let path = std::env::temp_dir().join(format!("rustle-trace-{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let trace = Trace::open(&path, Duration::from_millis(250)).unwrap();
        record(Some(&trace), "window");
        record(Some(&trace), format_args!("resize {}x{}", 80, 24));
        record(None, "nothing");
        let events = written(&path, 2);
        assert_eq!(events.len(), 2);
        assert_eq!(
            (events[0].1.as_str(), events[1].1.as_str()),
            ("window", "resize 80x24")
        );
        assert!(events[0].0 >= 250.0 && events[0].0 <= events[1].0);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_disk_that_stands_still_keeps_no_one_waiting() {
        let (free, freed) = mpsc::channel();
        let (written, lines) = mpsc::channel();
        let trace = Trace::to(StuckDisk { freed, written }, SystemTime::now()).unwrap();
        trace.write("title");
        trace.write("frame");
        assert!(lines.try_recv().is_err());
        for event in ["title\n", "frame\n"] {
            free.send(()).unwrap();
            let line = String::from_utf8(lines.recv_timeout(LIMIT).unwrap()).unwrap();
            assert!(line.ends_with(event), "{line}");
        }
    }
}
