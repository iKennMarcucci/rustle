use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use futures::StreamExt;
use futures::channel::mpsc;
use gpui::{
    Context, FocusHandle, ScrollDelta, ScrollEvent, SharedString, Task, TextAlign, TextRun, Window,
    canvas, div, font, point, prelude::*, px, rgb,
};

use crate::hooks::{self, Drawn};

pub const BACKGROUND: u32 = 0x20_30_40;
const ROWS: usize = 60;
const ROW_HEIGHT: f32 = 16.0;
const RUSTLE_PACE: Duration = Duration::from_micros(3_333);
const COLOURS: [u32; 5] = [0x8A94A0, 0x5CC28C, 0x6FA8DC, 0xE8EAED, 0xD9A441];

pub struct Screen {
    id: u32,
    focus: FocusHandle,
    rows: VecDeque<SharedString>,
    revision: u64,
    keys: usize,
    scrolls: Scrolls,
    spinning: bool,
    effort: Duration,
    cropped: bool,
    task: Option<Task<()>>,
}

#[derive(Default)]
pub struct Scrolls {
    pub wheel: usize,
    pub touchpad: usize,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Load {
    LikeRustle,
    Unpaced,
}

struct Output {
    fresh: Mutex<(u64, VecDeque<SharedString>)>,
    waiting: AtomicBool,
    stopped: AtomicBool,
}

struct Printing(Arc<Output>);

impl Screen {
    /// Creates a screen full of text with the keyboard on it.
    ///
    /// # Arguments
    /// * `id` - Tells its frames from those of other windows.
    /// * `window` - Its window.
    /// * `cx` - Its context.
    ///
    /// # Returns
    /// The screen.
    pub fn new(id: u32, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            id,
            focus,
            rows: (0..ROWS as u64).map(line).collect(),
            revision: 0,
            keys: 0,
            scrolls: Scrolls::default(),
            spinning: false,
            effort: Duration::ZERO,
            cropped: false,
            task: None,
        }
    }

    /// Changes the content once.
    ///
    /// # Arguments
    /// * `cx` - The screen's context.
    ///
    /// # Returns
    /// The number of the new content.
    pub fn change(&mut self, cx: &mut Context<Self>) -> u64 {
        self.revision += 1;
        self.rows.pop_front();
        self.rows.push_back(line(self.revision));
        cx.notify();
        self.revision
    }

    /// Returns how many keys arrived since the last call.
    pub fn take_keys(&mut self) -> usize {
        std::mem::take(&mut self.keys)
    }

    /// Returns how many scrolls arrived since the last call.
    pub fn take_scrolls(&mut self) -> Scrolls {
        std::mem::take(&mut self.scrolls)
    }

    /// Asks for a frame after every frame, as a spinner does, or stops.
    ///
    /// # Arguments
    /// * `on` - Whether to spin.
    /// * `cx` - The screen's context.
    pub fn spin(&mut self, on: bool, cx: &mut Context<Self>) {
        self.spinning = on;
        cx.notify();
    }

    /// Makes every draw take longer, as a slower processor or a larger window would.
    ///
    /// # Arguments
    /// * `effort` - The processor time added to each one.
    pub fn slow_down(&mut self, effort: Duration) {
        self.effort = effort;
    }

    /// Fills only a corner of the window, as a build that forgets the new space would.
    ///
    /// # Arguments
    /// * `on` - Whether to leave the rest empty.
    pub fn crop(&mut self, on: bool) {
        self.cropped = on;
    }

    /// Changes the content at a fixed interval, as a blinking cursor does.
    ///
    /// # Arguments
    /// * `every` - The interval.
    /// * `cx` - The screen's context.
    pub fn blink(&mut self, every: Duration, cx: &mut Context<Self>) {
        self.task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(every).await;
                if this.update(cx, |this, cx| this.change(cx)).is_err() {
                    break;
                }
            }
        }));
    }

    /// Prints lines from another thread until stopped.
    ///
    /// # Arguments
    /// * `load` - Whether the screen takes them at the pace of Rustle or without rest.
    /// * `cx` - The screen's context.
    pub fn print(&mut self, load: Load, cx: &mut Context<Self>) {
        let output = Arc::new(Output {
            fresh: Mutex::new((self.revision, VecDeque::new())),
            waiting: AtomicBool::new(false),
            stopped: AtomicBool::new(false),
        });
        let printing = Printing(Arc::clone(&output));
        let (sender, mut receiver) = mpsc::unbounded();
        thread::spawn(move || {
            while !output.stopped.load(Ordering::Acquire) {
                output.push(20);
                if !output.waiting.swap(true, Ordering::AcqRel) {
                    sender.unbounded_send(()).ok();
                }
                if load == Load::LikeRustle {
                    thread::sleep(Duration::from_millis(1));
                }
            }
        });
        self.task = Some(cx.spawn(async move |this, cx| {
            let mut last = Instant::now();
            while receiver.next().await.is_some() {
                let elapsed = last.elapsed();
                if load == Load::LikeRustle && elapsed < RUSTLE_PACE {
                    let rest = RUSTLE_PACE - elapsed;
                    cx.background_executor().timer(rest).await;
                }
                last = Instant::now();
                printing.0.waiting.store(false, Ordering::Release);
                let updated = this.update(cx, |this, cx| {
                    printing.0.pull(&mut this.revision, &mut this.rows);
                    cx.notify();
                });
                if updated.is_err() {
                    break;
                }
            }
        }));
    }

    /// Stops blinking or printing.
    pub fn stop(&mut self) {
        self.task = None;
    }
}

impl Output {
    /// Adds fresh lines, keeping only what fits on a screen.
    ///
    /// # Arguments
    /// * `count` - How many.
    fn push(&self, count: u64) {
        let mut fresh = self.fresh.lock().unwrap_or_else(PoisonError::into_inner);
        for _ in 0..count {
            fresh.0 += 1;
            let text = line(fresh.0);
            fresh.1.push_back(text);
        }
        while fresh.1.len() > ROWS {
            fresh.1.pop_front();
        }
    }

    /// Moves the fresh lines to the screen.
    ///
    /// # Arguments
    /// * `revision` - Set to the number of the last line.
    /// * `rows` - The rows of the screen.
    fn pull(&self, revision: &mut u64, rows: &mut VecDeque<SharedString>) {
        let mut fresh = self.fresh.lock().unwrap_or_else(PoisonError::into_inner);
        *revision = fresh.0;
        rows.append(&mut fresh.1);
        while rows.len() > ROWS {
            rows.pop_front();
        }
    }
}

impl Drop for Printing {
    fn drop(&mut self) {
        self.0.stopped.store(true, Ordering::Release);
    }
}

impl Render for Screen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let size = window.viewport_size();
        let scale = window.scale_factor();
        hooks::drew(Drawn {
            window: self.id,
            revision: self.revision,
            keys: self.keys,
            width: (f32::from(size.width) * scale).round() as u32,
            height: (f32::from(size.height) * scale).round() as u32,
            scale,
        });
        if self.spinning {
            window.request_animation_frame();
        }
        let start = Instant::now();
        while start.elapsed() < self.effort {
            std::hint::spin_loop();
        }
        let rows = self.rows.clone();
        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, _, _, cx| {
                this.keys += 1;
                this.change(cx);
            }))
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                match event.delta {
                    ScrollDelta::Pixels(_) => this.scrolls.touchpad += 1,
                    ScrollDelta::Lines(_) => this.scrolls.wheel += 1,
                }
                this.change(cx);
            }))
            .size_full()
            .when(self.cropped, |it| it.w(px(400.0)).h(px(250.0)))
            .bg(rgb(BACKGROUND))
            .p(px(24.0))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, cx| {
                        for (index, text) in rows.iter().rev().enumerate() {
                            let top = bounds.bottom() - px(ROW_HEIGHT * (index + 1) as f32);
                            if top < bounds.top() {
                                break;
                            }
                            let shaped = window.text_system().shape_line(
                                text.clone(),
                                px(13.0),
                                &runs(text),
                                None,
                            );
                            shaped
                                .paint(
                                    point(bounds.left(), top),
                                    px(ROW_HEIGHT),
                                    TextAlign::Left,
                                    None,
                                    window,
                                    cx,
                                )
                                .ok();
                        }
                    },
                )
                .size_full(),
            )
    }
}

/// Writes one line like those of a build log.
///
/// # Arguments
/// * `number` - Its number.
///
/// # Returns
/// The text, always in ASCII.
fn line(number: u64) -> SharedString {
    format!(
        "{number:>9} [{:>3}%] Building CXX object src/module_{:03}/CMakeFiles/core.dir/file_{:05}.cc.obj {:>5} ms {:016x}",
        number % 101,
        number % 997,
        number % 99_991,
        number % 4_999,
        number.wrapping_mul(0x9E37_79B9_7F4A_7C15)
    )
    .into()
}

/// Splits a line in runs of different colours.
///
/// # Arguments
/// * `text` - The line.
///
/// # Returns
/// Runs that cover all of it.
fn runs(text: &str) -> Vec<TextRun> {
    let step = text.len().div_ceil(COLOURS.len());
    (0..text.len())
        .step_by(step)
        .zip(COLOURS)
        .map(|(start, colour)| TextRun {
            len: step.min(text.len() - start),
            font: font("Consolas"),
            color: rgb(colour).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        })
        .collect()
}
