#![allow(unsafe_code)]

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX2,
};
use windows::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::System::WindowsProgramming::QueryProcessCycleTime;

use crate::util::XResult;

const HIDDEN_HOST: &str = "conhost.exe";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Process {
    pub id: u32,
    pub parent: u32,
    pub name: String,
}

struct Open(HANDLE);

pub struct Watched(Open);

impl Drop for Open {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

impl Watched {
    /// Keeps hold of a process, to know later when it ended.
    ///
    /// # Arguments
    /// * `id` - The process.
    ///
    /// # Returns
    /// The process.
    ///
    /// # Errors
    /// Returns an error when it is gone.
    pub fn of(id: u32) -> XResult<Self> {
        open(id).map(Self)
    }

    /// Reads when the process ended.
    ///
    /// # Returns
    /// The moment, or `None` while it runs.
    pub fn ended(&self) -> Option<SystemTime> {
        let mut times = [FILETIME::default(); 4];
        let [created, ended, kernel, user] = &mut times;
        unsafe { GetProcessTimes(self.0.0, created, ended, kernel, user) }.ok()?;
        let ended = ticks(*ended);
        (ended > 0).then(|| moment(ended))
    }
}

/// Lists a process and everything it started that still runs; an older process only has a parent whose id was used before.
///
/// # Arguments
/// * `root` - The process.
///
/// # Returns
/// The processes, `root` first; empty once all have ended.
///
/// # Errors
/// Returns an error when Windows does not list the processes.
pub fn family(root: u32) -> XResult<Vec<Process>> {
    let running = running()?;
    let mut found: Vec<u32> = running
        .contains_key(&root)
        .then_some(root)
        .into_iter()
        .collect();
    let mut parents = vec![root];
    while let Some(parent) = parents.pop() {
        let Ok([parent_start, ..]) = times(parent) else {
            continue;
        };
        for (id, (above, _)) in &running {
            if *above == parent
                && *id != root
                && !found.contains(id)
                && times(*id).is_ok_and(|[start, ..]| start >= parent_start)
            {
                found.push(*id);
                parents.push(*id);
            }
        }
    }
    Ok(found
        .into_iter()
        .filter_map(|id| {
            let (parent, name) = running.get(&id)?;
            Some(Process {
                id,
                parent: *parent,
                name: name.clone(),
            })
        })
        .collect())
}

/// Leaves out the programs Rustle runs hidden for itself, the only ones on Windows' own console host.
///
/// # Arguments
/// * `family` - Rustle's processes.
///
/// # Returns
/// Rustle and what its sessions run.
pub fn of_sessions(family: &[Process]) -> Vec<Process> {
    let hidden: Vec<u32> = family
        .iter()
        .filter(|process| process.name.eq_ignore_ascii_case(HIDDEN_HOST))
        .map(|process| process.parent)
        .collect();
    family
        .iter()
        .filter(|process| !hidden.contains(&process.id) && !hidden.contains(&process.parent))
        .cloned()
        .collect()
}

/// Tells which of some processes still run.
///
/// # Arguments
/// * `processes` - The processes, as `family` gave them.
///
/// # Returns
/// Those whose id still belongs to a program of the same name.
///
/// # Errors
/// Returns an error when Windows does not list the processes.
pub fn left(processes: &[Process]) -> XResult<Vec<Process>> {
    let running = running()?;
    Ok(processes
        .iter()
        .filter(|process| {
            running
                .get(&process.id)
                .is_some_and(|(_, name)| *name == process.name)
        })
        .cloned()
        .collect())
}

/// Lists every running process.
///
/// # Returns
/// By id, the parent's id and the program's file name.
///
/// # Errors
/// Returns the Windows error.
pub fn running() -> XResult<BTreeMap<u32, (u32, String)>> {
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }
        .map_err(|error| format!("could not list the processes: {error}"))?;
    let snapshot = Open(snapshot);
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut found = BTreeMap::new();
    let mut more = unsafe { Process32FirstW(snapshot.0, &mut entry) };
    while more.is_ok() {
        let length = entry
            .szExeFile
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(entry.szExeFile.len());
        let name = String::from_utf16_lossy(&entry.szExeFile[..length]);
        found.insert(entry.th32ProcessID, (entry.th32ParentProcessID, name));
        more = unsafe { Process32NextW(snapshot.0, &mut entry) };
    }
    Ok(found)
}

/// Opens a process to read its figures.
///
/// # Arguments
/// * `id` - The process.
///
/// # Returns
/// Its handle.
///
/// # Errors
/// Returns an error when it is gone.
fn open(id: u32) -> XResult<Open> {
    unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id) }
        .map(Open)
        .map_err(|error| format!("could not look at process {id}: {error}"))
}

/// Reads how much processor time a process has used since it started.
///
/// # Arguments
/// * `id` - The process.
///
/// # Returns
/// Its time in and out of the kernel.
///
/// # Errors
/// Returns an error when it is gone.
pub fn processor_time(id: u32) -> XResult<Duration> {
    let [_, kernel, user] = times(id)?;
    Ok(Duration::from_nanos((kernel + user) * 100))
}

/// Reads when a process started and how much processor time it has used.
///
/// # Arguments
/// * `id` - The process.
///
/// # Returns
/// Its start, its time inside Windows and its time in its own code, in units of 100 ns.
///
/// # Errors
/// Returns an error when it is gone or belongs to the system.
fn times(id: u32) -> XResult<[u64; 3]> {
    let process = open(id)?;
    let mut times = [FILETIME::default(); 4];
    let [created, ended, kernel, user] = &mut times;
    unsafe { GetProcessTimes(process.0, created, ended, kernel, user) }
        .map_err(|error| format!("could not read the time of process {id}: {error}"))?;
    Ok([*created, *kernel, *user].map(ticks))
}

/// Joins the halves of a time of Windows.
///
/// # Arguments
/// * `time` - The time.
///
/// # Returns
/// Units of 100 ns.
fn ticks(time: FILETIME) -> u64 {
    u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime)
}

/// Converts a moment of Windows.
///
/// # Arguments
/// * `ticks` - Units of 100 ns since 1601.
///
/// # Returns
/// The moment.
fn moment(ticks: u64) -> SystemTime {
    const UNIX_EPOCH_TICKS: u64 = 116_444_736_000_000_000;
    let since_epoch = ticks.saturating_sub(UNIX_EPOCH_TICKS) * 100;
    SystemTime::UNIX_EPOCH + Duration::from_nanos(since_epoch)
}

/// Reads how much memory belongs to a process alone.
///
/// # Arguments
/// * `id` - The process.
///
/// # Returns
/// The bytes in memory, the figure Task Manager shows, and the bytes it asked for.
///
/// # Errors
/// Returns an error when it is gone.
pub fn private_memory(id: u32) -> XResult<[usize; 2]> {
    let process = open(id)?;
    let mut counters = PROCESS_MEMORY_COUNTERS_EX2::default();
    let size = size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32;
    let target = (&raw mut counters).cast::<PROCESS_MEMORY_COUNTERS>();
    unsafe { GetProcessMemoryInfo(process.0, target, size) }
        .map_err(|error| format!("could not read the memory of process {id}: {error}"))?;
    Ok([counters.PrivateWorkingSetSize, counters.PrivateUsage])
}

/// Reads when a process was created, from which Rustle counts the times of its traces.
///
/// # Arguments
/// * `id` - The process.
///
/// # Returns
/// The moment.
///
/// # Errors
/// Returns an error when it is gone.
pub fn created(id: u32) -> XResult<SystemTime> {
    let [created, ..] = times(id)?;
    Ok(moment(created))
}

/// Reads the processor cycles a process has used, which are finer than its processor time.
///
/// # Arguments
/// * `id` - The process.
///
/// # Returns
/// The cycles of all its threads.
///
/// # Errors
/// Returns an error when it is gone.
pub fn cycles(id: u32) -> XResult<u64> {
    let process = open(id)?;
    let mut cycles = 0;
    unsafe { QueryProcessCycleTime(process.0, &mut cycles) }
        .map_err(|error| format!("could not read the cycles of process {id}: {error}"))?;
    Ok(cycles)
}

#[cfg(test)]
mod tests {
    use std::process::Command;
    use std::thread;
    use std::time::Instant;

    use super::*;

    #[test]
    fn hidden_programs_and_their_host_are_not_of_the_sessions() {
        let family = [
            (1, 0, "rustle.exe"),
            (2, 1, "OpenConsole.exe"),
            (3, 1, "powershell.exe"),
            (4, 3, "PING.EXE"),
            (5, 1, "powershell.exe"),
            (6, 5, "conhost.exe"),
        ]
        .map(|(id, parent, name)| Process {
            id,
            parent,
            name: name.to_string(),
        });
        assert_eq!(of_sessions(&family), family[..4]);
    }

    #[test]
    fn a_process_shows_with_its_child_its_time_and_its_memory() {
        let own = std::process::id();
        let mut child = Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let family = family(own).unwrap();
        assert_eq!(family[0].id, own);
        let found: Vec<Process> = family
            .into_iter()
            .filter(|process| process.id == child.id())
            .collect();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name.to_lowercase(), "ping.exe");
        assert_eq!(left(&found).unwrap(), found);
        child.kill().unwrap();
        child.wait().unwrap();
        let ended = Instant::now();
        while !left(&found).unwrap().is_empty() {
            assert!(ended.elapsed() < Duration::from_secs(10));
            thread::sleep(Duration::from_millis(20));
        }
        assert!(processor_time(own).unwrap() > Duration::ZERO);
        assert!(cycles(own).unwrap() > 0);
        let age = created(own).unwrap().elapsed().unwrap();
        assert!(age < Duration::from_secs(3_600), "{age:?}");
        assert!(
            private_memory(own)
                .unwrap()
                .iter()
                .all(|bytes| *bytes > 100_000)
        );
        assert!(super::family(child.id()).unwrap().is_empty());
    }
}
