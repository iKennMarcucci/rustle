use std::sync::atomic::Ordering;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, ensure};
use gpui::{
    AppContext as _, AsyncApp, Bounds, Context, WindowBounds, WindowHandle, WindowOptions, point,
    px, size,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_A, VK_B};
use windows::Win32::UI::WindowsAndMessaging::{
    SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, SW_SHOWNOACTIVATE,
};

use crate::hooks::{self, Buffers, Frame};
use crate::screen::{BACKGROUND, Load, Screen};
use crate::system::{Background, Handle, Usage, measured_rate, refresh_rate, release};

const FIRST: u32 = 1;
const SECOND: u32 = 2;
const LATE: u32 = 3;
const KEY_REPEAT: Duration = Duration::from_millis(33);
const HOLD: Duration = Duration::from_secs(15);
const MOMENT: Duration = Duration::from_millis(500);
const STEP: Duration = Duration::from_millis(50);
const LIMIT: Duration = Duration::from_secs(3);

pub struct Options {
    pub idle: Duration,
    pub only: Vec<String>,
}

struct Bench {
    screen: WindowHandle<Screen>,
    handle: Handle,
    cx: AsyncApp,
    failures: usize,
}

struct Hidden {
    really: bool,
    revision: u64,
    record: hooks::Record,
}

#[derive(Default)]
struct Sizes {
    steps: i32,
    looks: usize,
    empty: usize,
}

/// Runs every check asked for and prints what it measures.
///
/// # Arguments
/// * `options` - What to run.
/// * `cx` - The program's context.
///
/// # Returns
/// How many situations left a window without its frame.
///
/// # Errors
/// Returns an error when a check cannot run.
pub async fn run(options: Options, cx: AsyncApp) -> Result<usize> {
    let opened = Instant::now();
    let mut opening = cx.clone();
    let screen = open(FIRST, true, &mut opening).await?;
    let handle = handle_of(screen, &mut opening)?;
    let mut bench = Bench {
        screen,
        handle,
        cx,
        failures: 0,
    };
    let first = bench.frame(LIMIT, |_| true).await;
    let first = first.context("the window never drew")?;
    let nominal = refresh_rate().unwrap_or(60.0);
    let measuring = async { measured_rate() };
    let rate = bench.cx.background_executor().spawn(measuring).await?;
    let gpu = screen
        .update(&mut bench.cx, |_, window, _| {
            window.activate_window();
            window.gpu_specs().map(|gpu| gpu.device_name)
        })?
        .unwrap_or_default();
    say("graphics", &gpu);
    say(
        "refresh",
        &format!("{nominal:.1} Hz said, {rate:.1} measured"),
    );
    say("dots per inch", &handle.dpi().to_string());
    say("first frame", &millis(first.at - opened));
    bench.rest(2 * MOMENT).await;
    handle.place(40, 40, 900, 640)?;
    ensure!(
        handle.has_keyboard(),
        "the window did not get the keyboard: click on it and run again"
    );
    let wanted = |name: &str| options.only.is_empty() || options.only.iter().any(|it| it == name);
    if wanted("idle") {
        bench.idle(options.idle).await?;
    }
    if wanted("blink") {
        bench.blink().await?;
    }
    if wanted("spinner") {
        bench.spinner(rate).await?;
    }
    if wanted("key") {
        bench.key(rate).await?;
    }
    if wanted("held") {
        let rustle = Load::LikeRustle;
        let (steady, quick) = bench.held("held key", rustle, &[VK_A], rate).await?;
        target("held key: no gap over 100 ms", steady);
        target("held key: 95 % within two refreshes", quick);
        bench
            .held("held key, no rest", Load::Unpaced, &[VK_A], rate)
            .await?;
        for (name, effort) in [("typing, slow draws", 15), ("typing, overload", 25)] {
            let effort = Duration::from_millis(effort);
            bench.with(|screen, _| screen.slow_down(effort))?;
            bench.held(name, rustle, &[VK_A, VK_B], rate).await?;
        }
        bench.with(|screen, _| screen.slow_down(Duration::ZERO))?;
    }
    if wanted("flood") {
        bench.flood().await?;
    }
    if wanted("wheel") {
        bench.wheel("mouse wheel").await?;
        bench.with(|screen, _| screen.slow_down(Duration::from_millis(25)))?;
        bench.wheel("mouse wheel, slow draws").await?;
        bench.with(|screen, _| screen.slow_down(Duration::ZERO))?;
    }
    if wanted("resize") {
        bench.resize().await?;
    }
    if wanted("situations") {
        bench.minimised().await?;
        bench.cloaked().await?;
        bench.maximised().await?;
        bench.other_scale().await?;
        bench.moving().await?;
        bench.device_lost().await?;
        bench.late_window().await?;
        bench.two_windows().await?;
    }
    if options.only.iter().any(|it| it == "touchpad") {
        bench.touchpad().await?;
    }
    Ok(bench.failures)
}

impl Bench {
    /// Waits without using the processor.
    ///
    /// # Arguments
    /// * `time` - How long.
    async fn rest(&self, time: Duration) {
        self.cx.background_executor().timer(time).await;
    }

    /// Waits for a frame.
    ///
    /// # Arguments
    /// * `limit` - How long to wait.
    /// * `wanted` - What the frame must meet.
    ///
    /// # Returns
    /// The frame, or `None` when it did not come.
    async fn frame(
        &self,
        limit: Duration,
        wanted: impl Fn(&Frame) -> bool + Send + 'static,
    ) -> Option<Frame> {
        let waiting = async move {
            let start = Instant::now();
            loop {
                if let Some(frame) = hooks::find(&wanted) {
                    return Some(frame);
                }
                if start.elapsed() > limit {
                    return None;
                }
                thread::sleep(Duration::from_millis(1));
            }
        };
        self.cx.background_executor().spawn(waiting).await
    }

    /// Changes the first window.
    ///
    /// # Arguments
    /// * `change` - What to do to its screen.
    ///
    /// # Errors
    /// Returns an error when the window is gone.
    fn with<R>(
        &mut self,
        change: impl FnOnce(&mut Screen, &mut Context<Screen>) -> R,
    ) -> Result<R> {
        self.screen
            .update(&mut self.cx, |screen, _, cx| change(screen, cx))
    }

    /// Stops everything, waits until the window rests and empties the record.
    ///
    /// # Errors
    /// Returns an error when the window is gone.
    async fn settle(&mut self) -> Result<()> {
        self.with(|screen, cx| {
            screen.stop();
            screen.spin(false, cx);
        })?;
        self.rest(MOMENT).await;
        self.with(|screen, cx| {
            screen.take_keys();
            screen.take_scrolls();
            screen.change(cx)
        })?;
        self.rest(MOMENT).await;
        hooks::take();
        Ok(())
    }

    /// Changes the first window several times.
    ///
    /// # Arguments
    /// * `times` - How many.
    ///
    /// # Returns
    /// The number of the last content.
    ///
    /// # Errors
    /// Returns an error when the window is gone.
    async fn change(&mut self, times: usize) -> Result<u64> {
        let mut revision = 0;
        for _ in 0..times {
            revision = self.with(|screen, cx| screen.change(cx))?;
            self.rest(STEP).await;
        }
        Ok(revision)
    }

    /// Prints the result of a situation and whether the refresh thread rests after it.
    ///
    /// # Arguments
    /// * `name` - The situation.
    /// * `passed` - Whether every frame came.
    /// * `detail` - The numbers.
    ///
    /// # Errors
    /// Returns an error when the window is gone.
    async fn situation(&mut self, name: &str, passed: bool, detail: String) -> Result<()> {
        self.settle().await?;
        let revision = self.with(|screen, cx| screen.change(cx))?;
        let after = self
            .frame(LIMIT, move |frame| {
                frame.drawn.window == FIRST && frame.drawn.revision == revision
            })
            .await;
        self.rest(MOMENT).await;
        hooks::take();
        self.rest(2 * MOMENT).await;
        let turns = hooks::take().turns;
        let passed = passed && after.is_some();
        if !passed {
            self.failures += 1;
        }
        let verdict = if passed { "ok" } else { "FAILED" };
        say(
            name,
            &format!("{verdict}: {detail}; at rest {turns} turns/s"),
        );
        Ok(())
    }

    /// Measures a visible window with nothing to do.
    async fn idle(&mut self, time: Duration) -> Result<()> {
        self.settle().await?;
        let usage = Usage::now()?;
        self.rest(time).await;
        let spent = usage.spent()?;
        let seen = hooks::take();
        let minute = 60.0 / time.as_secs_f64();
        let used = spent.cycles.mul_f64(minute);
        say(
            "idle",
            &format!(
                "{} of processor in 60 s ({} by clock ticks), {} frames, {} refresh turns in {} s",
                millis(used),
                millis(spent.ticks.mul_f64(minute)),
                seen.frames.len(),
                seen.turns,
                time.as_secs()
            ),
        );
        target(
            "idle: at most 60 ms in 60 s and no frames",
            Some(used <= Duration::from_millis(60) && seen.frames.is_empty()),
        );
        Ok(())
    }

    /// Measures a cursor that blinks twice a second.
    async fn blink(&mut self) -> Result<()> {
        self.settle().await?;
        let time = Duration::from_secs(10);
        self.with(|screen, cx| screen.blink(MOMENT, cx))?;
        let usage = Usage::now()?;
        self.rest(time).await;
        let spent = usage.spent()?;
        let seen = hooks::take();
        say(
            "blinking cursor",
            &format!(
                "{} of processor in 60 s, {} frames in 10 s, {} refresh turns",
                millis(spent.cycles.mul_f64(6.0)),
                seen.frames.len(),
                seen.turns
            ),
        );
        Ok(())
    }

    /// Measures an animation that asks for every frame.
    async fn spinner(&mut self, rate: f64) -> Result<()> {
        self.settle().await?;
        self.with(|screen, cx| screen.spin(true, cx))?;
        let start = Instant::now();
        self.rest(Duration::from_secs(5)).await;
        let end = Instant::now();
        let frames = hooks::take().frames;
        let per_second = frames.len() as f64 / (end - start).as_secs_f64();
        say(
            "spinner",
            &format!(
                "{per_second:.1} frames/s of {rate:.1}, longest gap {}",
                millis(longest(start, end, frames.iter().map(|frame| frame.at)))
            ),
        );
        Ok(())
    }

    /// Measures single keys on a window that rests.
    async fn key(&mut self, rate: f64) -> Result<()> {
        self.settle().await?;
        let handle = self.handle;
        let typing = Background::start(move |_| -> Result<Vec<Instant>> {
            let mut sent = Vec::new();
            let mut pause = 7;
            for _ in 0..100 {
                sent.push(handle.press(VK_A)?);
                release(VK_A)?;
                pause = (pause * 73 + 41) % 97;
                thread::sleep(Duration::from_millis(90 + pause));
            }
            Ok(sent)
        });
        while !typing.is_finished() {
            self.rest(STEP).await;
        }
        let sent = typing.finish()??;
        self.rest(MOMENT).await;
        let frames = hooks::take().frames;
        let received = self.with(|screen, _| screen.take_keys())?;
        let quick = report_keys("key to present", &sent, received, &frames, rate);
        target("key to present: 95 % within two refreshes", quick);
        Ok(())
    }

    /// Measures keys that repeat for 15 s while text pours in.
    ///
    /// # Arguments
    /// * `name` - What to call it.
    /// * `load` - How the text arrives.
    /// * `keys` - The keys, pressed in turn.
    /// * `rate` - The refreshes per second.
    ///
    /// # Returns
    /// Whether no gap passed 100 ms, and whether 95 % of the keys took at most two refreshes.
    /// Each is `None` when too few keys arrived to tell.
    ///
    /// # Errors
    /// Returns an error when the window is gone or loses the keyboard.
    async fn held(
        &mut self,
        name: &str,
        load: Load,
        keys: &'static [VIRTUAL_KEY],
        rate: f64,
    ) -> Result<(Option<bool>, Option<bool>)> {
        self.settle().await?;
        self.with(|screen, cx| screen.print(load, cx))?;
        self.rest(MOMENT).await;
        hooks::take();
        let handle = self.handle;
        let start = Instant::now();
        let hold = Background::start(move |stop| -> Result<Vec<Instant>> {
            let mut sent = Vec::new();
            let mut refused = None;
            for key in keys.iter().cycle() {
                if stop.load(Ordering::Acquire) || refused.is_some() {
                    break;
                }
                match handle.press(*key) {
                    Ok(at) => sent.push(at),
                    Err(error) => refused = Some(error),
                }
                thread::sleep(KEY_REPEAT);
            }
            for key in keys.iter().take(sent.len()) {
                release(*key)?;
            }
            refused.map_or(Ok(sent), Err)
        });
        self.rest(HOLD).await;
        let end = Instant::now();
        let seen = hooks::take();
        let mut frames = seen.frames;
        let sent = hold.finish()??;
        let gap = longest_gap(start, end, &frames);
        say(
            name,
            &format!(
                "{} draws and {} frames in {}, longest gap {}",
                seen.draws,
                frames.len(),
                millis(end - start),
                millis(gap)
            ),
        );
        self.rest(MOMENT).await;
        self.with(|screen, _| screen.stop())?;
        self.rest(MOMENT).await;
        frames.extend(hooks::take().frames);
        let received = self.with(|screen, _| screen.take_keys())?;
        let quick = report_keys(
            &format!("{name}, to present"),
            &sent,
            received,
            &frames,
            rate,
        );
        Ok((judge_hold(gap, sent.len(), received), quick))
    }

    /// Measures text that pours in with nobody typing.
    async fn flood(&mut self) -> Result<()> {
        self.settle().await?;
        self.with(|screen, cx| screen.print(Load::Unpaced, cx))?;
        self.rest(MOMENT).await;
        hooks::take();
        let start = Instant::now();
        self.rest(Duration::from_secs(5)).await;
        let end = Instant::now();
        let frames = hooks::take().frames;
        say(
            "text without rest",
            &format!(
                "{} frames in {}, longest gap {}",
                frames.len(),
                millis(end - start),
                millis(longest_gap(start, end, &frames))
            ),
        );
        Ok(())
    }

    /// Measures a wheel that turns 250 times a second while text pours in.
    async fn wheel(&mut self, name: &str) -> Result<()> {
        self.settle().await?;
        self.handle.point_at()?;
        self.with(|screen, cx| screen.print(Load::LikeRustle, cx))?;
        self.rest(MOMENT).await;
        hooks::take();
        let handle = self.handle;
        let start = Instant::now();
        let turning = Background::start(move |stop| -> Result<usize> {
            let mut sent = 0;
            while !stop.load(Ordering::Acquire) {
                handle.wheel()?;
                sent += 1;
                thread::sleep(Duration::from_millis(4));
            }
            Ok(sent)
        });
        self.rest(Duration::from_secs(5)).await;
        let end = Instant::now();
        let frames = hooks::take().frames;
        let received = self.with(|screen, _| screen.take_scrolls())?.wheel;
        let sent = turning.finish()??;
        say(
            name,
            &format!(
                "{} frames in {}, longest gap {}; {sent} steps sent, {received} received by then",
                frames.len(),
                millis(end - start),
                millis(longest_gap(start, end, &frames))
            ),
        );
        Ok(())
    }

    /// Checks a two-finger scroll made by a person, which nothing can imitate.
    async fn touchpad(&mut self) -> Result<()> {
        self.settle().await?;
        self.handle.point_at()?;
        println!("scroll with two fingers over the window, then let it glide (15 s)");
        self.rest(Duration::from_secs(15)).await;
        let frames = hooks::take().frames.len();
        let moves = self.with(|screen, _| screen.take_scrolls())?.touchpad;
        let detail = format!("{moves} movements, {frames} frames");
        self.situation("touchpad", moves > 0 && frames > 0, detail)
            .await
    }

    /// Measures a window that changes size for 5 s, after proving that empty space is noticed.
    async fn resize(&mut self) -> Result<()> {
        self.with(|screen, _| screen.crop(true))?;
        let (control, _) = self.change_sizes(Duration::from_secs(1)).await?;
        self.with(|screen, _| screen.crop(false))?;
        let (sizes, seen) = self.change_sizes(Duration::from_secs(5)).await?;
        let waits = waits_for_size(&seen.resizes, &seen.frames);
        let missing = waits.iter().filter(|wait| wait.is_none()).count();
        say(
            "resize",
            &format!(
                "{} sizes, {} buffer changes, {} frames, {missing} buffer changes without a frame \
                 of their size, longest wait for it {}, {} of {} looks with an empty edge",
                sizes.steps,
                waits.len(),
                seen.frames.len(),
                millis(waits.into_iter().flatten().max().unwrap_or_default()),
                sizes.empty,
                sizes.looks
            ),
        );
        say(
            "resize, edges left empty",
            &format!("noticed in {} of {} looks", control.empty, control.looks),
        );
        let trusted = control.looks > 0 && control.empty == control.looks && sizes.looks > 0;
        target(
            "resize: no empty frame",
            trusted.then_some(missing == 0 && sizes.empty == 0),
        );
        self.handle.place(40, 40, 900, 640)
    }

    /// Changes the size of the window without rest and looks at its edges at every fifth size.
    ///
    /// # Arguments
    /// * `time` - How long.
    ///
    /// # Returns
    /// What the looks saw, and what was presented.
    ///
    /// # Errors
    /// Returns an error when the window is gone or not in front.
    async fn change_sizes(&mut self, time: Duration) -> Result<(Sizes, hooks::Record)> {
        self.settle().await?;
        let handle = self.handle;
        let sizing = Background::start(move |_| -> Result<Sizes> {
            let start = Instant::now();
            let mut sizes = Sizes::default();
            while start.elapsed() < time {
                let phase = (sizes.steps * 6) % 600;
                let grown = phase.min(600 - phase);
                handle.place(40, 40, 600 + grown, 400 + grown * 4 / 5)?;
                sizes.steps += 1;
                if sizes.steps % 5 == 0 {
                    sizes.looks += 1;
                    let growing = phase < 300;
                    let looks = [
                        (handle.edges(true)?, start.elapsed()),
                        (handle.edges(true)?, start.elapsed()),
                        (handle.edges(true)?, start.elapsed()),
                    ];
                    let ((width, height, row, column), _) = &looks[0];
                    let whole = |line: &[u32], size: i32| {
                        line.iter().take(size as usize).all(|it| *it == BACKGROUND)
                    };
                    let empty = !whole(row, *width) || !whole(column, *height);
                    sizes.empty += usize::from(empty);
                    if empty || sizes.looks <= 2 {
                        for ((width, height, row, column), at) in &looks {
                            println!(
                                "  step {} growing {growing} at {}: {width} row {} / {height} column {}",
                                sizes.steps,
                                millis(*at),
                                spans(row),
                                spans(column)
                            );
                        }
                    }
                } else {
                    thread::sleep(Duration::from_millis(12));
                }
            }
            Ok(sizes)
        });
        while !sizing.is_finished() {
            self.rest(STEP).await;
        }
        Ok((sizing.finish()??, hooks::take()))
    }

    /// Checks a window that changed while minimised.
    async fn minimised(&mut self) -> Result<()> {
        self.settle().await?;
        self.handle.show(SW_MINIMIZE);
        let hidden = self.change_hidden().await?;
        self.handle.show(SW_RESTORE);
        let detail = self.comes_back(&hidden).await;
        self.situation("minimised", detail.0, detail.1).await
    }

    /// Checks a window that changed while on another virtual desktop.
    async fn cloaked(&mut self) -> Result<()> {
        self.settle().await?;
        self.handle.cloak(true)?;
        let hidden = self.change_hidden().await?;
        self.handle.cloak(false)?;
        let detail = self.comes_back(&hidden).await;
        self.situation("another desktop", detail.0, detail.1).await
    }

    /// Changes a window that was just hidden, then leaves it alone for a second.
    async fn change_hidden(&mut self) -> Result<Hidden> {
        self.rest(MOMENT).await;
        let really = self.handle.is_hidden();
        hooks::take();
        let revision = self.change(10).await?;
        let mut record = hooks::take();
        self.rest(2 * MOMENT).await;
        let later = hooks::take();
        record.frames.extend(later.frames);
        record.turns = later.turns;
        Ok(Hidden {
            really: really && self.handle.is_hidden(),
            revision,
            record,
        })
    }

    /// Waits until a window that was hidden shows its last content.
    async fn comes_back(&self, hidden: &Hidden) -> (bool, String) {
        let start = Instant::now();
        let revision = hidden.revision;
        let ready = hidden
            .record
            .frames
            .iter()
            .any(|frame| frame.drawn.revision == revision);
        let shown = self
            .frame(LIMIT, move |frame| frame.drawn.revision == revision)
            .await;
        let wait = match shown {
            Some(frame) => format!("after {}", millis(frame.at - start)),
            None if ready => "presented before".into(),
            None => "never".into(),
        };
        let detail = format!(
            "{} while changed: {} frames, then {} turns/s with nothing new, last content {wait}",
            if hidden.really {
                "hidden"
            } else {
                "NOT HIDDEN"
            },
            hidden.record.frames.len(),
            hidden.record.turns
        );
        (hidden.really && (ready || shown.is_some()), detail)
    }

    /// Checks a window that fills the screen and goes back.
    async fn maximised(&mut self) -> Result<()> {
        self.settle().await?;
        let before = self.with(|screen, cx| screen.change(cx))?;
        let normal = self
            .frame(LIMIT, move |frame| frame.drawn.revision == before)
            .await
            .context("no frame before the change")?
            .drawn;
        let start = Instant::now();
        self.handle.show(SW_MAXIMIZE);
        let large = self
            .frame(LIMIT, move |frame| frame.drawn.width > normal.width)
            .await;
        hooks::take();
        self.handle.show(SW_RESTORE);
        let back = self
            .frame(LIMIT, move |frame| frame.drawn.width == normal.width)
            .await;
        let detail = large.map_or("never filled".into(), |frame| {
            format!("filled after {}", millis(frame.at - start))
        });
        let passed = large.is_some() && back.is_some();
        self.situation("maximised", passed, detail).await
    }

    /// Checks a window told that its monitor has another scale.
    async fn other_scale(&mut self) -> Result<()> {
        self.settle().await?;
        let dpi = self.handle.dpi();
        let mut drawn = Vec::new();
        for dpi in [dpi * 3 / 2, dpi] {
            hooks::take();
            self.handle.change_dpi(dpi)?;
            let scale = dpi as f32 / 96.0;
            let shown = self.frame(LIMIT, move |frame| frame.drawn.scale == scale);
            drawn.extend(shown.await.map(|frame| frame.drawn.scale));
        }
        let detail = format!("frames drawn at the scales {drawn:?}");
        self.situation("another scale", drawn.len() == 2, detail)
            .await
    }

    /// Checks a window that changes while Windows runs its own loop to move it.
    async fn moving(&mut self) -> Result<()> {
        self.settle().await?;
        self.handle.start_moving()?;
        self.rest(MOMENT).await;
        let entered = self.handle.is_moving()?;
        hooks::take();
        let start = Instant::now();
        self.change(20).await?;
        let frames = hooks::take().frames;
        let gap = longest_gap(start, Instant::now(), &frames);
        let stayed = self.handle.is_moving()?;
        self.handle.stop_moving()?;
        self.rest(MOMENT).await;
        let left = !self.handle.is_moving()?;
        let detail = format!(
            "{} frames for 20 changes, gap {}; in the loop before {entered}, after {stayed}, \
             left it {left}",
            frames.len(),
            millis(gap)
        );
        let passed = entered && stayed && left && frames.len() >= 18;
        self.situation("while moved", passed, detail).await
    }

    /// Checks a window at rest whose graphics device disappears, at five moments of its rest.
    async fn device_lost(&mut self) -> Result<()> {
        const TIMES: u32 = 5;
        let mut waits = Vec::new();
        for turn in 0..TIMES {
            self.settle().await?;
            self.rest(MOMENT * turn / TIMES).await;
            hooks::lose_device();
            let start = Instant::now();
            let shown = self.frame(LIMIT, |_| true).await;
            waits.extend(shown.map(|frame| frame.at - start));
        }
        let passed = waits.len() == TIMES as usize;
        let waits: Vec<String> = waits.into_iter().map(millis).collect();
        let detail = format!("drew again by itself after {}", waits.join(", "));
        self.situation("graphics device lost", passed, detail).await
    }

    /// Checks a window opened hidden and shown later.
    async fn late_window(&mut self) -> Result<()> {
        self.settle().await?;
        let late = open(LATE, false, &mut self.cx).await?;
        let handle = handle_of(late, &mut self.cx)?;
        self.rest(2 * MOMENT).await;
        let hidden = handle.is_hidden();
        hooks::take();
        handle.show(SW_SHOWNOACTIVATE);
        let start = Instant::now();
        let shown = self.frame(LIMIT, |frame| frame.drawn.window == LATE).await;
        let wait = shown.map_or("never".into(), |frame| millis(frame.at - start));
        late.update(&mut self.cx, |_, window, _| window.remove_window())?;
        self.situation(
            "opened hidden",
            hidden && shown.is_some(),
            format!("hidden {hidden}, drew {wait} after it was shown"),
        )
        .await
    }

    /// Checks a window covered by a second one, and that each draws only its own changes.
    async fn two_windows(&mut self) -> Result<()> {
        self.settle().await?;
        let second = open(SECOND, true, &mut self.cx).await?;
        let above = handle_of(second, &mut self.cx)?;
        above.place(40, 40, 900, 640)?;
        self.rest(2 * MOMENT).await;
        let covers = above.has_keyboard();
        hooks::take();
        self.change(20).await?;
        let covered = count(&hooks::take().frames);
        for _ in 0..20 {
            second.update(&mut self.cx, |screen, _, cx| screen.change(cx))?;
            self.rest(STEP).await;
        }
        let covering = count(&hooks::take().frames);
        second.update(&mut self.cx, |_, window, _| window.remove_window())?;
        self.rest(MOMENT).await;
        let detail = format!(
            "covered {covers}, 20 changes below: {} and {} frames; 20 changes above: {} and {}",
            covered.0, covered.1, covering.0, covering.1
        );
        let passed = covers && covered.0 >= 18 && covering.1 >= 18;
        self.situation("covered by a second window", passed, detail)
            .await
    }
}

/// Opens a window full of text.
///
/// # Arguments
/// * `id` - Tells its frames from those of other windows.
/// * `show` - Whether it starts visible.
/// * `cx` - The program's context.
///
/// # Errors
/// Returns an error when the window does not open.
async fn open(id: u32, show: bool, cx: &mut AsyncApp) -> Result<WindowHandle<Screen>> {
    let bounds = Bounds::new(point(px(40.0), px(40.0)), size(px(720.0), px(500.0)));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        show,
        focus: show,
        ..Default::default()
    };
    cx.open_window(options, move |window, cx| {
        cx.new(|cx| Screen::new(id, window, cx))
    })
    .await
}

/// Finds the system handle of a window.
///
/// # Arguments
/// * `window` - The window.
/// * `cx` - The program's context.
///
/// # Errors
/// Returns an error when the window is gone.
fn handle_of(window: WindowHandle<Screen>, cx: &mut AsyncApp) -> Result<Handle> {
    window.update(cx, |_, window, _| {
        match HasWindowHandle::window_handle(window).map(|handle| handle.as_raw()) {
            Ok(RawWindowHandle::Win32(handle)) => Ok(Handle::new(handle.hwnd.get())),
            _ => anyhow::bail!("not a window of Windows"),
        }
    })?
}

/// Prints how long each key took to be on a presented frame.
///
/// # Arguments
/// * `name` - What was measured.
/// * `sent` - When each key was pressed.
/// * `received` - How many arrived.
/// * `frames` - The frames presented since the first key.
/// * `rate` - The refreshes per second.
///
/// # Returns
/// Whether 95 % took at most two refreshes, or `None` when not every key arrived by itself.
fn report_keys(
    name: &str,
    sent: &[Instant],
    received: usize,
    frames: &[Frame],
    rate: f64,
) -> Option<bool> {
    if received < sent.len() {
        let reason = if received == 0 {
            "input blocked"
        } else {
            "Windows joins repeats that wait"
        };
        let keys = sent.len();
        say(
            name,
            &format!("{received} of {keys} keys arrived: {reason}"),
        );
        return None;
    }
    let mut waits: Vec<Duration> = sent
        .iter()
        .enumerate()
        .filter_map(|(index, at)| {
            let shown = frames.iter().find(|frame| frame.drawn.keys > index)?;
            Some(shown.at.saturating_duration_since(*at))
        })
        .collect();
    waits.sort();
    let at = |part: f64| {
        let last = waits.len().saturating_sub(1);
        waits
            .get((last as f64 * part).round() as usize)
            .copied()
            .unwrap_or_default()
    };
    say(
        name,
        &format!(
            "median {}, 95 % {}, worst {}; {} keys, {} shown",
            millis(at(0.5)),
            millis(at(0.95)),
            millis(at(1.0)),
            sent.len(),
            waits.len()
        ),
    );
    let limit = Duration::from_secs_f64(2.0 / rate);
    Some(waits.len() == sent.len() && at(0.95) <= limit)
}

/// Writes a line of colours as spans.
fn spans(line: &[u32]) -> String {
    let mut text = String::new();
    let mut start = 0;
    for (index, colour) in line.iter().enumerate() {
        if line.get(index + 1) != Some(colour) {
            text += &format!(" {start}-{index}:{colour:06x}");
            start = index + 1;
        }
    }
    text
}

/// Judges the frames of a held key, which prove nothing unless the key was really held.
///
/// # Arguments
/// * `gap` - The longest time without a new frame.
/// * `sent` - How many keys were sent.
/// * `received` - How many arrived.
///
/// # Returns
/// Whether no gap passed 100 ms, or `None` when too few keys were sent or arrived to tell.
fn judge_hold(gap: Duration, sent: usize, received: usize) -> Option<bool> {
    let expected = HOLD.div_duration_f64(KEY_REPEAT);
    let held = sent as f64 >= 0.9 * expected;
    let arrived = received as f64 >= 0.9 * sent as f64;
    let steady = gap <= Duration::from_millis(100);
    if held && (arrived || (received > 0 && !steady)) {
        Some(steady)
    } else {
        None
    }
}

/// Finds how long each change of buffers waited for a frame of its size.
///
/// # Arguments
/// * `resizes` - The changes in order.
/// * `frames` - The frames in order.
///
/// # Returns
/// The waits, `None` where the next change came first.
fn waits_for_size(resizes: &[Buffers], frames: &[Frame]) -> Vec<Option<Duration>> {
    resizes
        .iter()
        .enumerate()
        .map(|(index, buffers)| {
            let next = resizes.get(index + 1);
            let shown = frames.iter().find(|frame| {
                frame.at >= buffers.at
                    && next.is_none_or(|next| frame.at <= next.at)
                    && (frame.drawn.width, frame.drawn.height) == (buffers.width, buffers.height)
            })?;
            Some(shown.at - buffers.at)
        })
        .collect()
}

/// Finds the longest time without a frame of new content.
///
/// # Arguments
/// * `start`, `end` - The time measured.
/// * `frames` - The frames presented in it.
///
/// # Returns
/// The gap, which may touch either end.
fn longest_gap(start: Instant, end: Instant, frames: &[Frame]) -> Duration {
    longest(start, end, fresh(frames).into_iter())
}

/// Finds the longest time between two moments.
///
/// # Arguments
/// * `start`, `end` - The time measured.
/// * `moments` - The moments in order.
///
/// # Returns
/// The gap, which may touch either end.
fn longest(start: Instant, end: Instant, moments: impl Iterator<Item = Instant>) -> Duration {
    let mut last = start;
    let mut longest = Duration::ZERO;
    for at in moments.chain([end]) {
        longest = longest.max(at.saturating_duration_since(last));
        last = at;
    }
    longest
}

/// Finds when each new content was presented.
///
/// # Arguments
/// * `frames` - The frames in order.
///
/// # Returns
/// The time of every frame that differs from the one before.
fn fresh(frames: &[Frame]) -> Vec<Instant> {
    let mut last = None;
    frames
        .iter()
        .filter(|frame| last.replace(frame.drawn) != Some(frame.drawn))
        .map(|frame| frame.at)
        .collect()
}

/// Counts the frames of the first and of the second window.
///
/// # Arguments
/// * `frames` - The frames.
///
/// # Returns
/// Both counts.
fn count(frames: &[Frame]) -> (usize, usize) {
    let of = |id| {
        frames
            .iter()
            .filter(|frame| frame.drawn.window == id)
            .count()
    };
    (of(FIRST), of(SECOND))
}

/// Prints one result.
///
/// # Arguments
/// * `name` - What was measured.
/// * `text` - The numbers.
fn say(name: &str, text: &str) {
    println!("{name:<30} {text}");
}

/// Prints whether a target is met.
///
/// # Arguments
/// * `name` - The target.
/// * `met` - Whether it is, or `None` when the check could not tell.
fn target(name: &str, met: Option<bool>) {
    let verdict = match met {
        Some(true) => "[met]",
        Some(false) => "[not met]",
        None => "[not measured]",
    };
    println!("    {verdict:<14} {name}");
}

/// Writes a time in milliseconds.
///
/// # Arguments
/// * `time` - The time.
///
/// # Returns
/// The text with its unit.
fn millis(time: Duration) -> String {
    format!("{:.1} ms", time.as_secs_f64() * 1_000.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::Drawn;

    /// Builds a frame of a size at a moment.
    fn frame(at: Instant, width: u32) -> Frame {
        Frame {
            at,
            drawn: Drawn {
                window: FIRST,
                revision: 0,
                keys: 0,
                width,
                height: 100,
                scale: 1.0,
            },
        }
    }

    #[test]
    fn a_held_key_is_judged_only_when_it_was_held() {
        let (short, long) = (Duration::from_millis(50), Duration::from_millis(150));
        assert_eq!(judge_hold(short, 450, 448), Some(true));
        assert_eq!(judge_hold(long, 450, 448), Some(false));
        assert_eq!(judge_hold(long, 450, 40), Some(false));
        assert_eq!(judge_hold(short, 450, 40), None);
        assert_eq!(judge_hold(short, 450, 0), None);
        assert_eq!(judge_hold(long, 450, 0), None);
        assert_eq!(judge_hold(short, 0, 0), None);
        assert_eq!(judge_hold(short, 200, 200), None);
    }

    #[test]
    fn a_size_counts_as_shown_only_by_its_own_frame_before_the_next() {
        let start = Instant::now();
        let at = |step: u32| start + STEP * step;
        let resizes = [(0, 100), (2, 110), (4, 120), (6, 130)].map(|(step, width)| Buffers {
            at: at(step),
            width,
            height: 100,
        });
        let frames = [
            frame(at(1), 100),
            frame(at(3), 100),
            frame(at(5), 120),
            frame(at(9), 130),
        ];
        assert_eq!(
            waits_for_size(&resizes, &frames),
            [Some(STEP), None, Some(STEP), Some(STEP * 3)]
        );
    }
}
