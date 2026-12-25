use std::collections::BTreeMap;
use std::io::Result;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use alacritty_terminal::vte::{Parser, Perform};

use crate::cmdline::under_load;
use crate::host;
use crate::order::name;
use crate::pane::{Event, LIMIT, Pane, Repair, Start};
use crate::report::Report;
use crate::screen::{Family, Phase};
use crate::shells::Program;
use crate::stream::Random;

const SIZES: [(u16, u16); 9] = [
    (100, 24),
    (140, 24),
    (60, 24),
    (100, 40),
    (100, 12),
    (82, 40),
    (60, 31),
    (120, 30),
    (101, 25),
];
const DELAYS: [u64; 9] = [0, 1, 3, 10, 20, 50, 100, 150, 200];
const STEP_PAUSES: [u64; 5] = [0, 5, 16, 33, 120];
const KEY_PAUSES: [u64; 3] = [0, 1, 8];
const PATIENCE: Duration = Duration::from_secs(4);
const BUSY_PATIENCE: Duration = Duration::from_secs(12);
const POKE: Duration = Duration::from_secs(2);
const GRACE: Duration = Duration::from_secs(10);
const RECORD_WAIT: Duration = Duration::from_millis(100);
const BUSY_RECORD_WAIT: Duration = Duration::from_secs(1);
const MOST_RECORDS: u16 = 600;
const PRINTED_LINES: u64 = 40;
const REST: Duration = Duration::from_millis(5);
const TENTH: Duration = Duration::from_micros(100);
const CLOCK_TICK: usize = 160;
const NEAR_GROUP: i64 = 5;
const DEBUGGER: &str = r"C:\Program Files (x86)\Windows Kits\10\Debuggers\x64\cdb.exe";
const ANOTHER_ORDER: &str = "every key came, in another order";
const WRONG_BLOCKS: &str = "the shell went on, but the blocks are wrong";
const LATE_SIZE: &str = "the new size waited until the subshell had ended";
const BASH_PROMPT: &str = "~$ ";
const BASH_ERROR: &str = "bash: ";
const REDRAWN: &str = "$ ";
const SHOWN_FAILURES: usize = 4;
const SHOWN_BYTES: usize = 600;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layer {
    Blocks,
    Plain,
    Program,
    Alone,
    Reads,
    Selects,
    Host,
}

pub struct Options<'a> {
    pub host: Option<&'a Path>,
    pub program: Program,
    pub path: Option<&'a Path>,
    pub layer: Layer,
    pub count: usize,
    pub limit: Duration,
    pub load: usize,
    pub seed: u64,
    pub printing: Option<bool>,
    pub delay: Option<u64>,
    pub steps: Option<usize>,
    pub pause: Option<u64>,
    pub late: bool,
    pub near: Option<(i64, i64)>,
    pub still: bool,
    pub storm: bool,
    pub subshell: bool,
    pub stacks: bool,
    pub rest: Option<u64>,
    pub looks: usize,
    pub patience: Option<u64>,
    pub repair: Repair,
}

#[derive(Debug, Clone)]
struct Round {
    number: usize,
    printing: bool,
    sizes: Vec<(u16, u16)>,
    step_pause: u64,
    delay: u64,
    key_pause: u64,
    near: Option<Near>,
}

#[derive(Debug, Clone, Copy)]
struct Near {
    after_tick: u32,
    distance: i64,
}

#[derive(Default)]
struct Printed(String);

impl Perform for Printed {
    fn print(&mut self, c: char) {
        self.0.push(c);
    }
}

impl Layer {
    /// Finds a layer by the name used on the command line.
    ///
    /// # Arguments
    /// * `name` - `blocks`, `plain`, `program`, `alone`, `reads`, `selects` or `host`.
    ///
    /// # Returns
    /// The layer, or `None`.
    pub fn named(name: &str) -> Option<Self> {
        match name {
            "blocks" => Some(Self::Blocks),
            "plain" => Some(Self::Plain),
            "program" => Some(Self::Program),
            "alone" => Some(Self::Alone),
            "reads" => Some(Self::Reads),
            "selects" => Some(Self::Selects),
            "host" => Some(Self::Host),
            _ => None,
        }
    }
}

impl Options<'_> {
    /// Finds the shell's program.
    ///
    /// # Returns
    /// The path asked for, or the usual one.
    fn shell_path(&self) -> PathBuf {
        self.path
            .map_or_else(|| self.program.path(), Path::to_path_buf)
    }
}

impl Round {
    /// Draws the resizes and the pauses of a round.
    ///
    /// # Arguments
    /// * `random` - The numbers.
    /// * `number` - The round.
    /// * `current` - The size the pane has.
    /// * `options` - What is fixed for every round.
    ///
    /// # Returns
    /// The round; its first size differs from the current one.
    fn draw(
        random: &mut Random,
        number: usize,
        current: (u16, u16),
        options: &Options<'_>,
    ) -> Self {
        let mut pick = |values: &[u64]| values[random.below(values.len())];
        let (delay, step_pause, key_pause) = (pick(&DELAYS), pick(&STEP_PAUSES), pick(&KEY_PAUSES));
        let steps = if random.below(2) == 0 {
            1
        } else {
            2 + random.below(7)
        };
        let steps = if options.still {
            0
        } else {
            options.steps.unwrap_or(steps)
        };
        let mut sizes = Vec::new();
        let mut last = current;
        for _ in 0..steps {
            let others: Vec<_> = SIZES.into_iter().filter(|size| *size != last).collect();
            last = others[random.below(others.len())];
            sizes.push(last);
        }
        let near = options.near.map(|(first, last)| {
            let distances = usize::try_from(last - first).unwrap_or(0) + 1;
            let step = i64::try_from(random.below(distances)).unwrap_or(0);
            Near {
                after_tick: u32::try_from(random.below(CLOCK_TICK)).unwrap_or(0),
                distance: first + step,
            }
        });
        Self {
            number,
            printing: options.printing.unwrap_or_else(|| random.below(3) == 0),
            sizes,
            step_pause: options.pause.unwrap_or(step_pause),
            delay: options.delay.unwrap_or(delay),
            key_pause,
            near,
        }
    }

    /// Names the group a round is counted in.
    ///
    /// # Returns
    /// Where it resizes, in how many steps, and how soon the input follows, or how near both are.
    fn group(&self) -> String {
        if let Some(near) = self.near {
            let from = near.distance.div_euclid(NEAR_GROUP) * NEAR_GROUP;
            let sign = if from < 0 { '-' } else { '+' };
            let (whole, tenth) = (from.abs() / 10, from.abs() % 10);
            return format!("the size {sign}{whole}.{tenth} ms from the input");
        }
        format!(
            "{}, {}, input after {}",
            if self.printing {
                "after a program"
            } else {
                "at the prompt"
            },
            match self.sizes.len() {
                0 => "no new size",
                1 => "one step",
                _ => "burst",
            },
            match self.delay {
                0..=3 => "0-3 ms",
                4..=50 => "10-50 ms",
                _ => "100-200 ms",
            }
        )
    }
}

/// S7: looks for input that is lost when it follows a change of size.
///
/// # Arguments
/// * `options` - The shell, the layer, the number of rounds and the load.
///
/// # Returns
/// The process exit code.
///
/// # Errors
/// Returns the system error, or what was on screen when a shell does not start.
pub fn run(options: &Options<'_>) -> Result<i32> {
    let mut report = Report::new(&format!(
        "S7 input after a resize, {}, {:?}, {}, {} busy threads, seed {}, printing {:?}, delay {:?}, steps {:?}, pause {:?}, late {}, near {:?}, still {}, storm {}, subshell {}, rest {:?}, repair {:?}",
        options.shell_path().display(),
        options.layer,
        name(options.host),
        options.load,
        options.seed,
        options.printing,
        options.delay,
        options.steps,
        options.pause,
        options.late,
        options.near,
        options.still,
        options.storm,
        options.subshell,
        options.rest,
        options.repair
    ));
    host::take_children_along()?;
    under_load(options.load, || rounds(&mut report, options))?;
    Ok(report.finish())
}

/// Runs the rounds in one pane, opening another after each failure.
///
/// # Arguments
/// * `report` - The results.
/// * `options` - What to run.
///
/// # Errors
/// Returns the system error, or what was on screen when a shell does not start.
fn rounds(report: &mut Report, options: &Options<'_>) -> Result<()> {
    let bench = Bench::new(options)?;
    let mut random = Random(options.seed);
    let mut pane = bench.open()?;
    let mut groups: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    let mut times = Vec::new();
    let mut starts = Vec::new();
    let mut held = Vec::new();
    let mut failures = 0;
    let mut played = 0;
    let mut out_of_order = 0;
    let started = Instant::now();
    for number in 0..options.count {
        if started.elapsed() >= options.limit {
            report.note("stopped", "the time for this check is over");
            break;
        }
        played += 1;
        let round = Round::draw(&mut random, number, pane.size, options);
        pane.trace.clear();
        pane.record.clear();
        let begun = Instant::now();
        let problem = bench.play(&mut pane, &round);
        let group = groups.entry(round.group()).or_default();
        group.0 += 1;
        if let Some(problem) = problem
            .as_ref()
            .filter(|text| text.starts_with(ANOTHER_ORDER))
        {
            report.note(&format!("round {number}"), problem);
            out_of_order += 1;
            drop(pane);
            pane = bench.open()?;
            continue;
        }
        let Some(problem) = problem else {
            times.push(begun.elapsed());
            starts.extend(pane.started_after());
            while options.near.is_some() && pane.resizing() {
                pane.idle(REST);
            }
            held.append(&mut pane.held);
            continue;
        };
        group.1 += 1;
        failures += 1;
        report.note(&format!("round {number} failed"), &problem);
        report.note("  the round", &format!("{round:?}"));
        if failures <= SHOWN_FAILURES {
            for line in timeline(&pane) {
                report.note("  ", &line);
            }
        }
        let what = problem.split_once(':').map_or(&*problem, |(what, _)| what);
        let went_on = problem.starts_with(WRONG_BLOCKS) || problem == LATE_SIZE;
        let look = if went_on || failures > options.looks {
            "not looked at".to_string()
        } else {
            bench.examine(&mut pane, &round, failures)
        };
        *kinds.entry(format!("{what}, {look}")).or_default() += 1;
        drop(pane);
        pane = bench.open()?;
    }
    for (group, (rounds, failed)) in &groups {
        report.note(group, &format!("{failed} of {rounds} failed"));
    }
    for (kind, count) in &kinds {
        report.note(&format!("{count} times"), kind);
    }
    report.note("a round that worked took", &spread(times));
    report.note("the shell started a line after", &spread(starts));
    report.note("a new size waited", &spread(held));
    report.check(
        "input after a resize",
        failures == 0,
        &format!(
            "{failures} of {played} rounds failed, {out_of_order} got every key in another order"
        ),
    );
    Ok(())
}

struct Bench<'a> {
    options: &'a Options<'a>,
    exe: String,
    folder: PathBuf,
    env: Vec<(String, String)>,
    command: Option<String>,
}

impl<'a> Bench<'a> {
    /// Prepares the folders and the command line of the panes.
    ///
    /// # Arguments
    /// * `options` - What to run.
    ///
    /// # Returns
    /// The bench.
    ///
    /// # Errors
    /// Returns the file error.
    fn new(options: &'a Options<'a>) -> Result<Self> {
        let exe = std::env::current_exe()?.display().to_string();
        let folder = std::env::temp_dir()
            .join(format!("rustle-check-{}", std::process::id()))
            .join("resize");
        std::fs::create_dir_all(&folder)?;
        std::fs::write(folder.join(".bash_profile"), "")?;
        let shell = options.shell_path().display().to_string();
        let command = match (options.layer, options.program.shell()) {
            (Layer::Blocks, _) => None,
            (Layer::Host, Family::Bash) => Some(format!("\"{exe}\" emit listen vt")),
            (Layer::Host, _) => Some(format!("\"{exe}\" emit listen keys")),
            (_, Family::Bash) => Some(format!("\"{shell}\" --login -i")),
            (_, Family::Cmd) => Some(format!("\"{shell}\" /d")),
            (_, Family::PowerShell) => Some(format!(
                "\"{shell}\" -NoLogo -NoProfile -NoExit -Command \"Set-PSReadLineOption -HistorySaveStyle SaveNothing\""
            )),
        };
        Ok(Self {
            options,
            exe,
            env: vec![("HOME".to_string(), folder.display().to_string())],
            folder,
            command,
        })
    }

    /// Opens a pane and waits until it answers.
    ///
    /// # Returns
    /// The pane.
    ///
    /// # Errors
    /// Returns the system error, or what was on screen when it does not answer.
    fn open(&self) -> Result<Pane> {
        let options = self.options;
        let mut start = Start::new(options.host, options.program, &self.folder);
        start.env = &self.env;
        start.command = self.command.as_deref();
        start.path = options.path;
        let mut pane = if options.layer == Layer::Blocks {
            start.open()?
        } else {
            start.launch()?
        };
        pane.repair = options.repair;
        pane.storm = options.storm;
        if options.layer == Layer::Blocks {
            return Ok(pane);
        }
        let shell = options.program.shell();
        let mut ready = true;
        if options.layer != Layer::Host {
            pane.send(format!("{}\r", sum(shell, 0)).as_bytes());
            ready = appears(&mut pane, &total(shell, 0), LIMIT);
        }
        if !matches!(options.layer, Layer::Plain | Layer::Host) {
            pane.idle(Duration::from_millis(300));
            pane.send(format!("{}\r", self.reader()).as_bytes());
            pane.idle(Duration::from_millis(1_500));
        }
        if options.layer != Layer::Plain {
            pane.record.clear();
            pane.send(b"ready.");
            ready &= appears(&mut pane, "ready.", LIMIT);
        }
        if ready {
            Ok(pane)
        } else {
            let shown = pane.screen.picture().rows.join("\n");
            Err(std::io::Error::other(format!(
                "the pane does not answer, it shows:\n{shown}"
            )))
        }
    }

    /// Writes the line that starts a program which prints every key it reads.
    ///
    /// # Returns
    /// The line.
    fn reader(&self) -> String {
        match self.options.program.shell() {
            Family::Bash if self.options.layer == Layer::Alone => {
                "stty raw -echo; printf '\\033[?9001h'; cat -v".to_string()
            }
            Family::Bash if self.options.layer == Layer::Reads => perl_reader(""),
            Family::Bash if self.options.layer == Layer::Selects => {
                perl_reader("vec($r=\"\",0,1)=1; next if select($r,undef,undef,undef)<1;")
            }
            Family::Bash => "stty raw -echo; cat -v".to_string(),
            Family::PowerShell => {
                "while (1) { [Console]::Write([Console]::ReadKey($true).KeyChar) }".to_string()
            }
            Family::Cmd => format!("\"{}\" emit listen keys", self.exe),
        }
    }

    /// Plays one round.
    ///
    /// # Arguments
    /// * `pane` - The pane.
    /// * `round` - The round.
    ///
    /// # Returns
    /// What went wrong, or `None`.
    fn play(&self, pane: &mut Pane, round: &Round) -> Option<String> {
        let blocks = self.options.layer == Layer::Blocks;
        let shell = self.options.program.shell();
        let printing = round.printing && matches!(self.options.layer, Layer::Blocks | Layer::Plain);
        let before = pane.screen.blocks.len();
        let finish = format!("line {PRINTED_LINES:05}");
        let late = self.options.late || round.near.is_some();
        pane.idle(Duration::from_millis(self.options.rest.unwrap_or(0)));
        if printing {
            let text = self.printer(shell, round);
            if blocks {
                pane.submit(&text);
            } else {
                pane.send(format!("{text}\r").as_bytes());
            }
            for size in round.sizes.iter().filter(|_| !late) {
                pane.idle(Duration::from_millis(round.step_pause.max(5)));
                pane.resize(*size);
            }
            let ended = if blocks {
                becomes(pane, LIMIT, at_prompt)
            } else {
                appears(pane, &finish, LIMIT)
            };
            if !ended {
                return Some("the program before did not end".to_string());
            }
        }
        if printing && !late && !self.options.still {
            let size = if pane.size == SIZES[0] {
                SIZES[1]
            } else {
                SIZES[0]
            };
            pane.idle(Duration::from_millis(round.step_pause));
            pane.resize(size);
        } else if !late {
            change_sizes(pane, round);
        }
        pane.idle(Duration::from_millis(round.delay));
        if blocks {
            return self.submission(pane, round, before + usize::from(printing));
        }
        pane.record.clear();
        let keys = self.keys(shell, round);
        give(pane, round, late, |pane| {
            if round.key_pause == 0 {
                pane.send(keys.as_bytes());
                return;
            }
            for (number, key) in keys.chars().enumerate() {
                if number > 0 {
                    pane.idle(Duration::from_millis(round.key_pause));
                }
                pane.send(key.to_string().as_bytes());
            }
        });
        let wanted = self.wanted(shell, round);
        if appears(pane, &wanted, self.patience()) {
            return None;
        }
        let printed = visible(&pane.record);
        Some(
            if shell == Family::Bash && swapped(&printed, keys.trim_end()) {
                format!("{ANOTHER_ORDER}: {printed:?}")
            } else {
                format!(
                    "{}: wanted {wanted:?}, got {printed:?}",
                    lost(&keys, &printed)
                )
            },
        )
    }

    /// Submits a command from the editor and checks its block.
    ///
    /// # Arguments
    /// * `pane` - The pane.
    /// * `round` - The round.
    /// * `before` - How many blocks there must be before it.
    ///
    /// # Returns
    /// What went wrong, or `None`.
    fn submission(&self, pane: &mut Pane, round: &Round, before: usize) -> Option<String> {
        let number = round.number;
        let text = match self.options.program.shell() {
            Family::PowerShell => format!("'r{number}'"),
            Family::Bash if self.options.subshell => format!("(sleep 1; echo r{number})"),
            Family::Cmd | Family::Bash => format!("echo r{number}"),
        };
        let late = self.options.late || round.near.is_some();
        give(pane, round, late, |pane| pane.submit(&text));
        becomes(pane, self.patience(), at_prompt);
        match pane.finish(before, Duration::ZERO) {
            Err(error) => Some(error),
            Ok(blocks) => {
                let right = matches!(blocks.as_slice(), [block]
                    if block.command.as_ref() == Some(&text) && block.lines == [format!("r{number}")]);
                if !right {
                    return Some(format!("{WRONG_BLOCKS}: {blocks:?}"));
                }
                (self.options.subshell && !sized_before_the_end(pane))
                    .then(|| LATE_SIZE.to_string())
            }
        }
    }

    /// Chooses how long nothing may come before the input counts as lost.
    ///
    /// # Returns
    /// The time.
    fn patience(&self) -> Duration {
        match self.options.patience {
            Some(seconds) => Duration::from_secs(seconds),
            None if self.options.load == 0 => PATIENCE,
            None => BUSY_PATIENCE,
        }
    }

    /// Writes the line that prints for a while before the input.
    ///
    /// # Arguments
    /// * `shell` - The shell family.
    /// * `round` - The round; the program lasts as long as its sizes.
    ///
    /// # Returns
    /// The line.
    fn printer(&self, shell: Family, round: &Round) -> String {
        let sizes = u64::try_from(round.sizes.len()).unwrap_or(0) * round.step_pause;
        let pause = (sizes / PRINTED_LINES).max(2);
        let lines = format!("emit lines 1 {PRINTED_LINES} {pause}");
        let exe = &self.exe;
        match shell {
            Family::PowerShell => format!("& '{exe}' {lines}"),
            Family::Cmd => format!("\"{exe}\" {lines}"),
            Family::Bash => format!("'{}' {lines}", exe.replace('\\', "/")),
        }
    }

    /// Chooses the keys of a round in a pane without blocks.
    ///
    /// # Arguments
    /// * `shell` - The shell family.
    /// * `round` - The round.
    ///
    /// # Returns
    /// The keys.
    fn keys(&self, shell: Family, round: &Round) -> String {
        if self.options.layer == Layer::Plain {
            format!("{}\r", sum(shell, round.number))
        } else {
            self.wanted(shell, round)
        }
    }

    /// Chooses the text that proves that the keys arrived.
    ///
    /// # Arguments
    /// * `shell` - The shell family.
    /// * `round` - The round.
    ///
    /// # Returns
    /// The text.
    fn wanted(&self, shell: Family, round: &Round) -> String {
        if self.options.layer == Layer::Plain {
            total(shell, round.number)
        } else {
            format!("k{}, all of it.", round.number)
        }
    }

    /// Looks at a pane that lost its input: first with nothing sent, then counting the events it takes to go on.
    ///
    /// # Arguments
    /// * `pane` - The pane.
    /// * `round` - The round that failed.
    /// * `failures` - How many there were; only the first ones show the stacks of the processes.
    ///
    /// # Returns
    /// A short description, the same for the same kind of failure.
    fn examine(&self, pane: &mut Pane, round: &Round, failures: usize) -> String {
        let input = pane.waiting_input();
        let mode = pane.host_view(false).map(|view| view.input_mode);
        note("waiting in the console", input.trim_end());
        note("input mode", &format!("{mode:x?}"));
        let programs = pane.programs();
        let used = || -> Vec<Duration> {
            programs
                .iter()
                .map(|pid| host::processor_time(*pid).unwrap_or_default())
                .collect()
        };
        let before = used();
        let seen = pane.trace.len();
        let begun = Instant::now();
        let slow = self.arrives(pane, round, GRACE);
        let spent: Vec<Duration> = used()
            .iter()
            .zip(before)
            .map(|(after, before)| after.saturating_sub(before))
            .collect();
        note(
            "with nothing sent",
            &format!(
                "came back {slow} after {:?}, processor time {programs:?} {spent:?}, printed {}",
                begun.elapsed(),
                shown(&received(pane, seen))
            ),
        );
        if slow {
            return "it was only slow".to_string();
        }
        if self.options.stacks && failures <= SHOWN_FAILURES {
            for pid in programs.iter().copied().chain(pane.pty.host_id()) {
                show_stacks(pid);
            }
        }
        let later = pane.waiting_input();
        note("waiting before more events", later.trim_end());
        if waiting(&later).is_some_and(|left| Some(left) < waiting(&input)) {
            return "it was still reading, only slower than the check waits".to_string();
        }
        pane.repair = Repair::Nothing;
        pane.storm = false;
        let (records, printed) = self.feed_events(pane);
        note(
            "events until it printed",
            &format!("{records}, then {}", shown(&printed)),
        );
        let ran = self.arrives(pane, round, POKE);
        note("the line ran after that", &ran.to_string());
        note("waiting at the end", pane.waiting_input().trim_end());
        let needed = match records {
            1 => "one event",
            _ => "several events",
        };
        match (printed.is_empty(), ran) {
            (true, _) => format!("{records} events do not bring it back"),
            (false, true) => format!("it took {needed} and then ran the line"),
            (false, false) => format!("it takes {needed} and the line is gone"),
        }
    }

    /// Gives a silent program one size event after another until it prints something.
    ///
    /// # Arguments
    /// * `pane` - The pane, without a repair.
    ///
    /// # Returns
    /// How many events it had got, and what it printed.
    fn feed_events(&self, pane: &mut Pane) -> (u16, Vec<u8>) {
        let (columns, rows) = pane.size;
        let wait = if self.options.load == 0 {
            RECORD_WAIT
        } else {
            BUSY_RECORD_WAIT
        };
        let mut events = 0;
        let mut printed = Vec::new();
        while printed.is_empty() && events < MOST_RECORDS {
            let seen = pane.trace.len();
            for _ in 0..=events / 4 {
                events += 1;
                pane.resize((columns, rows + events % 2));
            }
            pane.idle(wait);
            printed = received(pane, seen);
        }
        (events, printed)
    }

    /// Waits a little for the result that did not come.
    ///
    /// # Arguments
    /// * `pane` - The pane.
    /// * `round` - The round that failed.
    /// * `limit` - The longest wait.
    ///
    /// # Returns
    /// True when it came.
    fn arrives(&self, pane: &mut Pane, round: &Round, limit: Duration) -> bool {
        if self.options.layer == Layer::Blocks {
            return becomes(pane, limit, at_prompt);
        }
        let wanted = self.wanted(self.options.program.shell(), round);
        appears(pane, &wanted, limit)
    }
}

/// Writes a line about a failed round.
///
/// # Arguments
/// * `what` - What was looked at.
/// * `detail` - What was seen.
fn note(what: &str, detail: &str) {
    crate::log::line(&format!("note    {what}: {detail}"));
}

/// Joins what a pane printed since a place in its trace.
///
/// # Arguments
/// * `pane` - The pane.
/// * `from` - The first event.
///
/// # Returns
/// The bytes.
fn received(pane: &Pane, from: usize) -> Vec<u8> {
    pane.trace[from..]
        .iter()
        .filter_map(|(_, event)| match event {
            Event::Received(bytes) => Some(bytes.as_slice()),
            _ => None,
        })
        .flatten()
        .copied()
        .collect()
}

/// Shows where every thread of a process stands, when the debugger of the Windows SDK is there.
///
/// # Arguments
/// * `pid` - The process.
fn show_stacks(pid: u32) {
    let output = std::process::Command::new(DEBUGGER)
        .args(["-pv", "-p", &pid.to_string(), "-c", "~*kc 14; q"])
        .output();
    for thread in output
        .iter()
        .flat_map(|output| threads(&String::from_utf8_lossy(&output.stdout)))
    {
        note(&format!("stacks of {pid}"), &thread);
    }
}

/// Reads what the debugger printed about the threads of a process.
///
/// # Arguments
/// * `text` - The debugger's output.
///
/// # Returns
/// The name and the functions of each thread in one line, innermost first.
fn threads(text: &str) -> Vec<String> {
    let mut threads: Vec<String> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.contains("  Id: ") {
            let name = line.rsplit_once("Unfrozen").map_or("", |(_, name)| name);
            threads.push(format!("{} ", name.trim()));
        } else if let Some(thread) = threads.last_mut()
            && line.contains('!')
        {
            thread.push_str(line.split_whitespace().last().unwrap_or(line));
            thread.push(' ');
        }
    }
    threads
}

/// Gives a pane the sizes of a round.
///
/// # Arguments
/// * `pane` - The pane.
/// * `round` - The round.
fn change_sizes(pane: &mut Pane, round: &Round) {
    for (step, size) in round.sizes.iter().enumerate() {
        if step > 0 {
            pane.idle(Duration::from_millis(round.step_pause));
        }
        pane.resize(*size);
    }
}

/// Tells which part of the typed text is gone.
///
/// # Arguments
/// * `keys` - What was typed.
/// * `printed` - What came back.
///
/// # Returns
/// The part.
fn lost(keys: &str, printed: &str) -> &'static str {
    let (keys, printed) = (keys.trim_end(), printed.trim());
    if printed.is_empty() {
        "nothing arrived"
    } else if printed.contains(keys) {
        "every key but Enter arrived"
    } else if keys.starts_with(printed) {
        "the last keys are gone"
    } else if keys.ends_with(printed) || keys.get(1..).is_some_and(|keys| printed.contains(keys)) {
        "the first keys are gone"
    } else {
        "some keys are gone"
    }
}

/// Sends the input of a round, with the new sizes behind it or at the exact distance the round asks for.
///
/// # Arguments
/// * `pane` - The pane.
/// * `round` - The round.
/// * `late` - True when the sizes were not given yet.
/// * `send` - Sends the input.
fn give(pane: &mut Pane, round: &Round, late: bool, send: impl FnOnce(&mut Pane)) {
    let Some(near) = round.near else {
        send(pane);
        if late {
            change_sizes(pane, round);
        }
        return;
    };
    let between = u32::try_from(near.distance.unsigned_abs()).unwrap_or(0) * TENTH;
    pane.spin(near.after_tick * TENTH);
    if near.distance < 0 {
        change_sizes(pane, round);
        pane.spin(between);
        send(pane);
    } else {
        send(pane);
        pane.spin(between);
        change_sizes(pane, round);
    }
}

/// Writes the line that starts a perl program which prints every key it reads.
///
/// # Arguments
/// * `before` - What it does before each read.
///
/// # Returns
/// The line; it answers a change of size like bash, so that nothing but `before` tells two of them apart.
fn perl_reader(before: &str) -> String {
    format!(
        "stty raw -echo; perl -e '$|=1; $SIG{{WINCH}}=sub{{}}; while(1){{ {before} $n=sysread(STDIN,$c,1); exit if defined $n && $n==0; print $c if $n; }}'"
    )
}

/// Describes how long something took over many rounds.
///
/// # Arguments
/// * `times` - The times.
///
/// # Returns
/// How many there are, the middle one, the one that 99 of 100 stay below, and the longest.
fn spread(mut times: Vec<Duration>) -> String {
    times.sort_unstable();
    let (Some(last), count) = (times.last(), times.len()) else {
        return "never".to_string();
    };
    format!(
        "{:?} in the middle, {:?} for 99 of 100, {last:?} at most, {count} times",
        times[count / 2],
        times[count * 99 / 100]
    )
}

/// Counts the events that waited in the console.
///
/// # Arguments
/// * `input` - What the watcher read, which starts with the count.
///
/// # Returns
/// The count, or `None` when it could not be read.
fn waiting(input: &str) -> Option<usize> {
    input
        .split_once(" events")
        .and_then(|(count, _)| count.trim().parse().ok())
}

/// Tells whether every key arrived but in another order.
///
/// # Arguments
/// * `printed` - What bash printed since the first key.
/// * `keys` - The keys without Enter.
///
/// # Returns
/// False when a key is missing or when nothing tells where Enter went.
fn swapped(printed: &str, keys: &str) -> bool {
    let sorted = |text: &str| {
        let mut text: Vec<char> = text.chars().collect();
        text.sort_unstable();
        text
    };
    let sought = sorted(keys);
    if let Some(typed) = around_early_enter(printed)
        && sorted(&typed) == sought
    {
        return true;
    }
    let printed: Vec<char> = printed.chars().collect();
    !printed
        .windows(sought.len())
        .any(|window| window.iter().copied().eq(keys.chars()))
        && printed
            .windows(sought.len())
            .any(|window| sorted(&window.iter().collect::<String>()) == sought)
}

/// Finds the keys on both sides of an Enter that came before its line was whole.
///
/// # Arguments
/// * `printed` - What bash printed since the first key.
///
/// # Returns
/// The keys, or `None` when bash took no line before the last one.
fn around_early_enter(printed: &str) -> Option<String> {
    let (before, last) = printed.rsplit_once(BASH_PROMPT)?;
    let line = before.rsplit_once(BASH_PROMPT).map(|(_, line)| line);
    let early = match line.unwrap_or(before).split_once(BASH_ERROR) {
        Some((early, _)) => early,
        None => line.map(|_| "")?,
    };
    let drawn_last = |text: &str| text.rsplit(REDRAWN).next().map(String::from);
    Some(drawn_last(early)? + &drawn_last(last)?)
}

/// Writes a line whose result does not appear in it.
///
/// # Arguments
/// * `shell` - The shell family.
/// * `number` - The round.
///
/// # Returns
/// The line.
fn sum(shell: Family, number: usize) -> String {
    match shell {
        Family::Bash => format!("echo r$(({number}+10000))_"),
        Family::PowerShell => format!("\"r$({number}+10000)r\""),
        Family::Cmd => format!("set /a {number}+10000"),
    }
}

/// Gives the result of that line.
///
/// # Arguments
/// * `shell` - The shell family.
/// * `number` - The round.
///
/// # Returns
/// The text it prints.
fn total(shell: Family, number: usize) -> String {
    let total = number + 10_000;
    match shell {
        Family::Cmd => total.to_string(),
        Family::Bash => format!("r{total}_"),
        Family::PowerShell => format!("r{total}r"),
    }
}

/// Waits for a text in the output of the round.
///
/// # Arguments
/// * `pane` - The pane.
/// * `text` - The text.
/// * `silence` - How long nothing may come.
///
/// # Returns
/// True when it came.
fn appears(pane: &mut Pane, text: &str, silence: Duration) -> bool {
    becomes(pane, silence, |pane| visible(&pane.record).contains(text))
}

/// Tells whether a subshell line got the new size while it ran.
///
/// # Arguments
/// * `pane` - The pane, back at its prompt.
///
/// # Returns
/// False when the first size of the round came after the shell reported the end of the line.
fn sized_before_the_end(pane: &Pane) -> bool {
    let resized = pane
        .trace
        .iter()
        .find_map(|(at, event)| matches!(event, Event::Resized(..)).then_some(*at));
    let mut markers = pane.screen.markers.iter().rev();
    let ended = markers.find_map(|(kind, at)| (*kind == b'E').then_some(*at));
    matches!((resized, ended), (Some(resized), Some(ended)) if resized < ended)
}

/// Tells whether the shell waits for a command.
///
/// # Arguments
/// * `pane` - The pane.
///
/// # Returns
/// True at the prompt.
fn at_prompt(pane: &Pane) -> bool {
    pane.screen.phase == Phase::Editing
}

/// Waits until something holds, as long as the pane goes on printing.
///
/// # Arguments
/// * `pane` - The pane.
/// * `silence` - How long nothing may come.
/// * `holds` - What must hold.
///
/// # Returns
/// False when nothing came for that time or the shell closed.
fn becomes(pane: &mut Pane, silence: Duration, holds: impl Fn(&Pane) -> bool) -> bool {
    let mut read = pane.record.len();
    let mut until = Instant::now() + silence;
    while !holds(pane) {
        if pane.record.len() != read {
            read = pane.record.len();
            until = Instant::now() + silence;
        }
        if Instant::now() >= until || pane.closed {
            return false;
        }
        pane.pump(until);
    }
    true
}

/// Takes the printed characters out of an output.
///
/// # Arguments
/// * `bytes` - The output.
///
/// # Returns
/// The characters, without control sequences.
fn visible(bytes: &[u8]) -> String {
    let mut printed = Printed::default();
    Parser::new().advance(&mut printed, bytes);
    printed.0
}

/// Writes bytes so that a person can read them, cut when they are many.
///
/// # Arguments
/// * `bytes` - The bytes.
///
/// # Returns
/// The text.
fn shown(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(&bytes[..bytes.len().min(SHOWN_BYTES)]);
    let rest = bytes.len().saturating_sub(SHOWN_BYTES);
    let more = if rest > 0 {
        format!(" and {rest} bytes more")
    } else {
        String::new()
    };
    format!("\"{}\"{more}", text.escape_debug())
}

/// Lists what went both ways during a round, with the time counted from the last resize.
///
/// # Arguments
/// * `pane` - The pane.
///
/// # Returns
/// One line for each event.
fn timeline(pane: &Pane) -> Vec<String> {
    let mut events: Vec<&(Instant, Event)> = pane.trace.iter().collect();
    events.sort_by_key(|(at, _)| *at);
    let zero = events
        .iter()
        .rev()
        .find(|(_, event)| matches!(event, Event::Resized(..)))
        .or(events.first())
        .map(|(at, _)| *at);
    let Some(zero) = zero else {
        return Vec::new();
    };
    events
        .iter()
        .map(|(at, event)| {
            let ahead = at.saturating_duration_since(zero).as_secs_f64() * 1e3;
            let behind = zero.saturating_duration_since(*at).as_secs_f64() * 1e3;
            let time = ahead - behind;
            match event {
                Event::Sent(bytes, took) => {
                    format!("{time:>9.2} ms  sent {} in {took:?}", shown(bytes))
                }
                Event::Received(bytes) => format!("{time:>9.2} ms  got  {}", shown(bytes)),
                Event::Resized(size, took) => format!("{time:>9.2} ms  size {size:?} in {took:?}"),
                Event::Nudged => format!("{time:>9.2} ms  one row more and back"),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swapped_keys_are_told_from_lost_ones() {
        assert!(swapped("k264, all o fit.", "k264, all of it."));
        assert!(!swapped("264, all of it.", "k264, all of it."));
        assert!(swapped("me ~$ me ~$ echo r1", "echo r1"));
        assert!(!swapped("me ~$ echo r1", "echo r1"));
        assert!(!swapped("me ~$ cho r1", "echo r1"));
        assert!(swapped("me ~$ me ~$ echo r1$ echo r1", "echo r1"));
        assert!(!swapped("me ~$ echo r1$ echo r1", "echo r1"));
        assert!(!swapped("me ~$ cho r1$ cho r1", "echo r1"));
        assert!(!swapped("me ~$ me ~$ cho r1", "echo r1"));
        let late = "me ~$ _bash: _: command not foundme ~$ echo r1";
        assert!(swapped(late, "echo r1_"));
        let lost = "me ~$ cho r1_bash: cho: command not foundme ~$ ";
        assert!(!swapped(lost, "echo r1_"));
    }

    #[test]
    fn the_part_that_is_gone_is_named() {
        assert_eq!(lost("k1, all.", ""), "nothing arrived");
        assert_eq!(lost("k1, all.", "k1, al"), "the last keys are gone");
        assert_eq!(lost("k1, all.", "1, all."), "the first keys are gone");
        assert_eq!(lost("k1, all.", "k1 all."), "some keys are gone");
        let without_e = "cho r1 bash: cho: command not found me ~$ ";
        assert_eq!(lost("echo r1\r", without_e), "the first keys are gone");
        assert_eq!(lost("echo r1\r", "echo r1"), "every key but Enter arrived");
    }

    #[test]
    fn a_shell_that_reads_slowly_is_told_from_a_stuck_one() {
        assert!(waiting("53 events: emit lines 1 40 45\r") < waiting("63 events: rustle-check"));
        assert_eq!(waiting("332 events: <size 82x41>"), Some(332));
        assert_eq!(waiting("0 events: "), Some(0));
        assert_eq!(waiting(""), None);
    }

    #[test]
    fn a_thread_that_waits_for_a_record_is_found_in_the_stacks() {
        let text = concat!(
            "ntdll    KERNELBASE\n",
            ".  0  Id: 1930.192c Suspend: 1 Teb: 00000000`003ae000 Unfrozen \"bash\"\n",
            " # Call Site\n",
            "00 ntdll!NtWaitForSingleObject\n",
            "01 KERNELBASE!WaitForSingleObjectEx\n",
            "\n",
            "   5  Id: 1930.1cf8 Suspend: 1 Teb: 00000000`003be000 Unfrozen \"conssel\"\n",
            " # Call Site\n",
            "00 ntdll!NtDeviceIoControlFile\n",
            "01 KERNELBASE!GetConsoleInput\n",
            "02 KERNELBASE!ReadConsoleInputW\n",
            "quit:\n",
        );
        let threads = threads(text);
        assert_eq!(threads.len(), 2);
        assert!(!threads[0].contains("ReadConsoleInput"));
        assert!(threads[1].starts_with("\"conssel\" ntdll!NtDeviceIoControlFile "));
        assert!(threads[1].contains("ReadConsoleInput"));
    }
}
