#![allow(unsafe_code)]

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::c_void;
use std::fmt::Write as _;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows::Wdk::System::SystemInformation::{NtQuerySystemInformation, SYSTEM_INFORMATION_CLASS};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Diagnostics::Debug::{
    ADDRESS64, AddrModeFlat, CONTEXT, CONTEXT_FLAGS, GetThreadContext, IMAGEHLP_MODULEW64,
    ReadProcessMemory, STACKFRAME64, SYMBOL_INFOW, StackWalk64, SymAddrIncludeInlineTrace,
    SymCleanup, SymFromInlineContextW, SymFunctionTableAccess64, SymGetModuleBase64,
    SymGetModuleInfoW64, SymInitializeW, SymQueryInlineTrace, SymSetOptions,
};
use windows::Win32::System::Threading::{
    GetCurrentThread, OpenProcess, OpenThread, PROCESS_QUERY_INFORMATION, PROCESS_VM_READ,
    ResumeThread, SetThreadAffinityMask, SetThreadPriority, SuspendThread, THREAD_GET_CONTEXT,
    THREAD_PRIORITY_NORMAL, THREAD_PRIORITY_TIME_CRITICAL, THREAD_QUERY_INFORMATION,
    THREAD_SUSPEND_RESUME,
};
use windows::Win32::System::WindowsProgramming::QueryThreadCycleTime;
use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
use windows::core::{BOOL, HSTRING};

use super::desktop::Shown;
use super::meter::Clock;
use crate::util::{XResult, io_context};

const AMD64: u32 = 0x8664;
const CONTEXT_CONTROL_AND_INTEGER: u32 = 0x0010_000B;
const SYMBOL_OPTIONS: u32 = 0x0000_0002 | 0x0000_0010 | 0x0000_0200 | 0x0008_0000;
const PROCESSES: SYSTEM_INFORMATION_CLASS = SYSTEM_INFORMATION_CLASS(5);
const HEADER: usize = 0x100;
const THREAD: usize = 0x50;
const NAME: usize = 256;
const STACK: usize = 96 * 1024;
const FRAMES: usize = 90;
const LOOK: Duration = Duration::from_millis(3);
const QUIET: Duration = Duration::from_millis(55);
const LONG: Duration = Duration::from_millis(1_600);
const BEAT: Duration = Duration::from_millis(5);
const SKIPPED: Duration = Duration::from_millis(25);
const EVERY_THREAD: usize = 6;

#[repr(align(16))]
struct Registers(CONTEXT);

struct Copied {
    from: u64,
    bytes: Vec<u8>,
}

thread_local! {
    static COPIED: RefCell<Copied> = const { RefCell::new(Copied { from: 0, bytes: Vec::new() }) };
}

#[derive(Clone)]
struct ThreadNote {
    id: u32,
    state: u32,
    reason: u32,
    priority: i32,
    switches: u32,
}

#[derive(Clone)]
struct ProcessNote {
    name: String,
    cycles: u64,
    faults: u32,
    hard_faults: u32,
    threads: Vec<ThreadNote>,
}

impl ProcessNote {
    fn switches(&self) -> u32 {
        let each = self.threads.iter().map(|thread| thread.switches);
        each.fold(0, u32::wrapping_add)
    }
}

struct Sample {
    at: f64,
    took: f64,
    main_cycles: u64,
    ticks: u64,
    threads: Vec<(ThreadNote, usize)>,
    ready: usize,
}

struct Watcher {
    process: HANDLE,
    id: u32,
    main: u32,
    stacks: Vec<Vec<u64>>,
}

pub struct Watch {
    ended: Arc<AtomicBool>,
    watcher: JoinHandle<String>,
    pulses: Vec<JoinHandle<()>>,
    skipped: Arc<Mutex<Vec<(f64, f64, String)>>>,
    file: PathBuf,
}

impl Watch {
    /// Samples a copy of Rustle from outside whenever its frame trace falls silent.
    ///
    /// # Arguments
    /// * `window` - Its window.
    /// * `trace` - Its frame trace.
    /// * `clock` - Its clock.
    /// * `file` - Where the report goes.
    ///
    /// # Returns
    /// The watch, which lasts until `end`.
    ///
    /// # Errors
    /// Returns an error when the program cannot be looked at.
    pub fn on(
        window: Shown,
        program: &Path,
        trace: &Path,
        clock: Clock,
        file: PathBuf,
        pulsing: bool,
    ) -> XResult<Self> {
        let symbols = std::path::absolute(program.parent().unwrap_or(program))
            .map_err(io_context("find the program's folder"))?;
        let ended = Arc::new(AtomicBool::new(false));
        let skipped = Arc::new(Mutex::new(Vec::new()));
        let mut id = 0;
        let main = unsafe { GetWindowThreadProcessId(window.handle(), Some(&mut id)) };
        let trace = trace.to_path_buf();
        let ending = Arc::clone(&ended);
        let watcher = thread::spawn(move || {
            unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL) }.ok();
            match Watcher::open(id, main, &symbols) {
                Ok(mut watcher) => watcher.run(&trace, clock, &ending),
                Err(error) => error,
            }
        });
        let processors = thread::available_parallelism().map_or(1, usize::from);
        let pulses = (0..=processors)
            .filter(|_| pulsing)
            .map(|processor| {
                let (ending, skipped) = (Arc::clone(&ended), Arc::clone(&skipped));
                thread::spawn(move || pulse(processor, processors, clock, &ending, &skipped))
            })
            .collect();
        Ok(Self {
            ended,
            watcher,
            pulses,
            skipped,
            file,
        })
    }

    /// Ends the watch and writes its report.
    ///
    /// # Errors
    /// Returns an error when the report cannot be written.
    pub fn end(self) -> XResult<()> {
        self.ended.store(true, Ordering::Relaxed);
        let mut report = self.watcher.join().map_err(|_| "the watcher failed")?;
        for pulse in self.pulses {
            let _ = pulse.join();
        }
        let skipped = self.skipped.lock().unwrap_or_else(PoisonError::into_inner);
        for (from, length, who) in skipped.iter() {
            let _ = writeln!(report, "PULSE {from:.1} {length:.1} {who}");
        }
        fs::write(self.file, report).map_err(io_context("write the watcher's report"))
    }
}

/// Notes when a thread of its own is not served for a while.
fn pulse(
    processor: usize,
    processors: usize,
    clock: Clock,
    ending: &AtomicBool,
    skipped: &Mutex<Vec<(f64, f64, String)>>,
) {
    let who = if processor < processors {
        unsafe { SetThreadAffinityMask(GetCurrentThread(), 1 << processor) };
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL) }.ok();
        format!("processor {processor}")
    } else {
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_NORMAL) }.ok();
        "normal thread".to_string()
    };
    let mut last = Instant::now();
    while !ending.load(Ordering::Relaxed) {
        thread::sleep(BEAT);
        let now = Instant::now();
        let length = now - last;
        if length > SKIPPED {
            let length = length.as_secs_f64() * 1000.0;
            let mut skipped = skipped.lock().unwrap_or_else(PoisonError::into_inner);
            skipped.push((clock.now() - length, length, who.clone()));
        }
        last = now;
    }
}

impl Watcher {
    fn open(id: u32, main: u32, symbols: &Path) -> XResult<Self> {
        let access = PROCESS_QUERY_INFORMATION | PROCESS_VM_READ;
        let process = unsafe { OpenProcess(access, false, id) }
            .map_err(|error| format!("open the process: {error}"))?;
        unsafe {
            SymSetOptions(SYMBOL_OPTIONS);
            SymInitializeW(process, &HSTRING::from(symbols), true)
                .map_err(|error| format!("load the symbols: {error}"))?;
        }
        Ok(Self {
            process,
            id,
            main,
            stacks: Vec::new(),
        })
    }

    fn run(&mut self, trace: &Path, clock: Clock, ending: &AtomicBool) -> String {
        let mut report = String::new();
        for _ in 0..2 {
            self.sample(clock, true);
        }
        let Ok(file) = File::open(trace) else {
            return "no trace".to_string();
        };
        let known = Arc::new(AtomicU64::new(0));
        let told = Arc::clone(&known);
        thread::spawn(move || {
            while Arc::strong_count(&told) > 1 {
                let length = file.metadata().map_or(0, |facts| facts.len());
                told.store(length, Ordering::Relaxed);
                thread::sleep(LOOK);
            }
        });
        let length = || known.load(Ordering::Relaxed);
        let (mut seen, mut since) = (length(), Instant::now());
        let mut armed = false;
        while !ending.load(Ordering::Relaxed) {
            thread::sleep(LOOK);
            let now = length();
            if now != seen {
                (seen, since, armed) = (now, Instant::now(), true);
                continue;
            }
            if !armed || since.elapsed() < QUIET {
                continue;
            }
            let began = clock.now() - since.elapsed().as_secs_f64() * 1000.0;
            let before = self.list();
            let before_at = Instant::now();
            let mut samples = Vec::new();
            while length() == seen && since.elapsed() < LONG && !ending.load(Ordering::Relaxed) {
                samples.push(self.sample(clock, samples.len() % EVERY_THREAD == 1));
                thread::sleep(LOOK);
            }
            let ended = clock.now();
            let after = self.list();
            armed = false;
            self.tell(&mut report, began, ended, &samples);
            self.tell_processes(&mut report, &before, &after, before_at.elapsed());
        }
        let _ = writeln!(report, "\nSTACKS");
        for (number, stack) in self.stacks.iter().enumerate() {
            let _ = writeln!(report, "#{number}");
            for (place, address) in stack.iter().enumerate() {
                for name in self.names(*address, place > 0) {
                    let _ = writeln!(report, "    {name}");
                }
            }
        }
        report
    }

    fn sample(&mut self, clock: Clock, all: bool) -> Sample {
        let at = clock.now();
        let processes = self.list();
        let ready = processes
            .values()
            .flat_map(|process| &process.threads)
            .filter(|thread| matches!(thread.state, 1 | 3 | 7))
            .count();
        let own = processes
            .get(&self.id)
            .map(|process| process.threads.clone());
        let main = self.main;
        let threads = own
            .unwrap_or_default()
            .into_iter()
            .filter(|thread| all || thread.id == main || thread.state != 5)
            .map(|thread| {
                let stack = self.walk(thread.id);
                (thread, stack)
            })
            .collect();
        Sample {
            at,
            took: clock.now() - at,
            main_cycles: self.cycles(main),
            ticks: unsafe { std::arch::x86_64::_rdtsc() },
            threads,
            ready,
        }
    }

    fn cycles(&self, id: u32) -> u64 {
        let mut cycles = 0;
        if let Ok(thread) = unsafe { OpenThread(THREAD_QUERY_INFORMATION, false, id) } {
            unsafe {
                QueryThreadCycleTime(thread, &mut cycles).ok();
                CloseHandle(thread).ok();
            }
        }
        cycles
    }

    fn walk(&mut self, id: u32) -> usize {
        let stack = self.addresses(id);
        if let Some(known) = self.stacks.iter().position(|known| *known == stack) {
            return known;
        }
        self.stacks.push(stack);
        self.stacks.len() - 1
    }

    fn addresses(&self, id: u32) -> Vec<u64> {
        let access = THREAD_GET_CONTEXT | THREAD_SUSPEND_RESUME | THREAD_QUERY_INFORMATION;
        let Ok(thread) = (unsafe { OpenThread(access, false, id) }) else {
            return Vec::new();
        };
        let mut registers = Registers(CONTEXT::default());
        registers.0.ContextFlags = CONTEXT_FLAGS(CONTEXT_CONTROL_AND_INTEGER);
        let mut copy = vec![0_u8; STACK];
        let known = unsafe {
            if SuspendThread(thread) == u32::MAX {
                CloseHandle(thread).ok();
                return Vec::new();
            }
            let known = GetThreadContext(thread, &mut registers.0).is_ok();
            let mut length = STACK;
            while known && length >= 4096 {
                let part = length - (registers.0.Rsp as usize % 4096);
                let mut read = 0;
                let done = ReadProcessMemory(
                    self.process,
                    registers.0.Rsp as *const c_void,
                    copy.as_mut_ptr().cast(),
                    part,
                    Some(&mut read),
                );
                if done.is_ok() {
                    copy.truncate(read);
                    break;
                }
                length /= 2;
            }
            ResumeThread(thread);
            known
        };
        let mut found = Vec::new();
        if known {
            COPIED.set(Copied {
                from: registers.0.Rsp,
                bytes: copy,
            });
            found = self.unwind(thread, &mut registers);
        }
        unsafe { CloseHandle(thread) }.ok();
        found
    }

    fn unwind(&self, thread: HANDLE, registers: &mut Registers) -> Vec<u64> {
        let flat = |offset| ADDRESS64 {
            Offset: offset,
            Segment: 0,
            Mode: AddrModeFlat,
        };
        let mut frame = STACKFRAME64 {
            AddrPC: flat(registers.0.Rip),
            AddrFrame: flat(registers.0.Rbp),
            AddrStack: flat(registers.0.Rsp),
            ..Default::default()
        };
        let mut found = Vec::new();
        while found.len() < FRAMES {
            let more = unsafe {
                StackWalk64(
                    AMD64,
                    self.process,
                    thread,
                    &mut frame,
                    (&raw mut registers.0).cast(),
                    Some(read_copied),
                    Some(function_table),
                    Some(module_base),
                    None,
                )
            };
            if !more.as_bool() || frame.AddrPC.Offset == 0 {
                break;
            }
            found.push(frame.AddrPC.Offset);
        }
        found
    }

    fn names(&self, address: u64, returned: bool) -> Vec<String> {
        let address = address - u64::from(returned);
        let mut module = IMAGEHLP_MODULEW64 {
            SizeOfStruct: size_of::<IMAGEHLP_MODULEW64>() as u32,
            ..Default::default()
        };
        let module = match unsafe { SymGetModuleInfoW64(self.process, address, &mut module) } {
            Ok(()) => text(&module.ModuleName),
            Err(_) => "?".to_string(),
        };
        let inlined = unsafe { SymAddrIncludeInlineTrace(self.process, address) };
        let (mut context, mut index) = (0, 0);
        if inlined > 0 {
            unsafe {
                SymQueryInlineTrace(
                    self.process,
                    address,
                    0,
                    address,
                    address,
                    &mut context,
                    &mut index,
                )
            }
            .ok();
        }
        (0..=inlined)
            .map(|deep| {
                let mut room = vec![0_u64; (size_of::<SYMBOL_INFOW>() + 2 * NAME) / 8 + 1];
                let symbol = room.as_mut_ptr().cast::<SYMBOL_INFOW>();
                let mut displacement = 0;
                let named = unsafe {
                    (*symbol).SizeOfStruct = size_of::<SYMBOL_INFOW>() as u32;
                    (*symbol).MaxNameLen = NAME as u32;
                    SymFromInlineContextW(
                        self.process,
                        address,
                        context + deep,
                        Some(&mut displacement),
                        symbol,
                    )
                };
                if named.is_err() {
                    return format!("{module}!{address:#x}");
                }
                let name = unsafe {
                    let first = (&raw const (*symbol).Name).cast::<u16>();
                    let length = ((*symbol).NameLen as usize).min(NAME - 1);
                    String::from_utf16_lossy(std::slice::from_raw_parts(first, length))
                };
                let kind = if deep < inlined { " (inline)" } else { "" };
                format!("{module}!{name}+{displacement:#x}{kind}")
            })
            .collect()
    }

    fn list(&self) -> BTreeMap<u32, ProcessNote> {
        let mut room = vec![0_u64; 128 * 1024];
        let size = (room.len() * 8) as u32;
        let mut used = 0;
        let status = unsafe {
            NtQuerySystemInformation(PROCESSES, room.as_mut_ptr().cast(), size, &mut used)
        };
        if status.is_err() {
            return BTreeMap::new();
        }
        let base = room.as_ptr() as u64;
        let bytes: Vec<u8> = room.iter().flat_map(|word| word.to_le_bytes()).collect();
        let long = |at: usize| {
            bytes
                .get(at..at + 8)
                .and_then(|part| part.try_into().ok())
                .map_or(0, u64::from_le_bytes)
        };
        let short = |at: usize| long(at) as u32;
        let mut found = BTreeMap::new();
        let mut at = 0;
        loop {
            let count = short(at + 4) as usize;
            let length = usize::from(short(at + 0x38) as u16);
            let start = long(at + 0x40).saturating_sub(base) as usize;
            let units: Vec<u16> = bytes
                .get(start..start + length)
                .unwrap_or_default()
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_le_bytes(*pair))
                .collect();
            let threads = (0..count).map(|number| {
                let thread = at + HEADER + number * THREAD;
                ThreadNote {
                    id: short(thread + 0x30),
                    state: short(thread + 0x44),
                    reason: short(thread + 0x48),
                    priority: short(thread + 0x38).cast_signed(),
                    switches: short(thread + 0x40),
                }
            });
            found.insert(
                short(at + 0x50),
                ProcessNote {
                    name: String::from_utf16_lossy(&units),
                    cycles: long(at + 0x18),
                    faults: short(at + 0x80),
                    hard_faults: short(at + 0x10),
                    threads: threads.collect(),
                },
            );
            let next = short(at) as usize;
            if next == 0 {
                return found;
            }
            at += next;
        }
    }

    fn tell(&self, report: &mut String, began: f64, ended: f64, samples: &[Sample]) {
        let _ = writeln!(
            report,
            "\nSILENCE at {began:.1} for {:.1} ms, {} samples",
            ended - began,
            samples.len()
        );
        let mut last: Option<&Sample> = None;
        for sample in samples {
            let share = last.map_or(0.0, |last| {
                let used = sample.main_cycles.saturating_sub(last.main_cycles) as f64;
                100.0 * used / (sample.ticks - last.ticks) as f64
            });
            last = Some(sample);
            let _ = write!(
                report,
                "  +{:.1} ({:.1}) ready {} main {share:.0}%",
                sample.at - began,
                sample.took,
                sample.ready
            );
            for (thread, stack) in &sample.threads {
                let main = if thread.id == self.main { "MAIN" } else { "" };
                let _ = write!(
                    report,
                    " | {main}{} {}/{} p{} s{} #{stack}",
                    thread.id, thread.state, thread.reason, thread.priority, thread.switches
                );
            }
            report.push('\n');
        }
    }

    fn tell_processes(
        &self,
        report: &mut String,
        before: &BTreeMap<u32, ProcessNote>,
        after: &BTreeMap<u32, ProcessNote>,
        time: Duration,
    ) {
        let mut used: Vec<(u64, String)> = after
            .iter()
            .filter_map(|(id, now)| {
                let then = before.get(id)?;
                let cycles = now.cycles.saturating_sub(then.cycles);
                let facts = format!(
                    "{}({id}) switches {} running {} faults {} hard {}",
                    now.name,
                    now.switches().wrapping_sub(then.switches()),
                    now.threads.iter().filter(|it| it.state != 5).count(),
                    now.faults.wrapping_sub(then.faults),
                    now.hard_faults.wrapping_sub(then.hard_faults)
                );
                Some((cycles, facts))
            })
            .collect();
        used.sort_by(|one, other| other.cmp(one));
        let _ = writeln!(
            report,
            "  processors over {:.0} ms, in millions of cycles:",
            time.as_secs_f64() * 1000.0
        );
        for (cycles, facts) in used.iter().filter(|(cycles, _)| *cycles > 1_000_000) {
            let _ = writeln!(report, "    {} {facts}", cycles / 1_000_000);
        }
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        unsafe {
            SymCleanup(self.process).ok();
            CloseHandle(self.process).ok();
        }
    }
}

unsafe extern "system" fn function_table(process: HANDLE, address: u64) -> *mut c_void {
    unsafe { SymFunctionTableAccess64(process, address) }
}

unsafe extern "system" fn module_base(process: HANDLE, address: u64) -> u64 {
    unsafe { SymGetModuleBase64(process, address) }
}

unsafe extern "system" fn read_copied(
    process: HANDLE,
    from: u64,
    to: *mut c_void,
    length: u32,
    read: *mut u32,
) -> BOOL {
    let copied = COPIED.with_borrow(|copied| {
        let start = from.checked_sub(copied.from)? as usize;
        let part = copied.bytes.get(start..start + length as usize)?;
        unsafe { std::ptr::copy_nonoverlapping(part.as_ptr(), to.cast(), part.len()) };
        Some(length)
    });
    let mut count = 0_usize;
    let done = copied.is_some()
        || unsafe {
            ReadProcessMemory(
                process,
                from as *const c_void,
                to,
                length as usize,
                Some(&mut count),
            )
        }
        .is_ok();
    if !read.is_null() {
        unsafe { *read = copied.unwrap_or(count as u32) };
    }
    BOOL::from(done)
}

fn text(units: &[u16]) -> String {
    let length = units.iter().position(|unit| *unit == 0);
    String::from_utf16_lossy(&units[..length.unwrap_or(units.len())])
}
