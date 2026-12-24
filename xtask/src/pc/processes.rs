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

const TICK_NANOSECONDS: u64 = 100;
const UNIX_EPOCH_TICKS: u64 = 116_444_736_000_000_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Process {
    pub id: u32,
    pub name: String,
}

struct Open(HANDLE);

impl Drop for Open {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Lists a process and everything it started that still runs.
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
        for (id, (above, _)) in &running {
            let is_new = *id != root && !found.contains(id);
            if *above == parent && is_new && was_started_by(*id, parent) {
                found.push(*id);
                parents.push(*id);
            }
        }
    }
    Ok(found
        .into_iter()
        .filter_map(|id| {
            let (_, name) = running.get(&id)?;
            Some(Process {
                id,
                name: name.clone(),
            })
        })
        .collect())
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

/// Tells whether a process is a parent's own child and not one of an earlier process with the same id.
///
/// # Arguments
/// * `child` - The process.
/// * `parent` - The parent Windows names, which may have ended.
///
/// # Returns
/// False when the child is older than the parent or may not be looked at.
fn was_started_by(child: u32, parent: u32) -> bool {
    match (times(child), times(parent)) {
        (Ok([child, ..]), Ok([parent, ..])) => child >= parent,
        (child, _) => child.is_ok(),
    }
}

/// Lists every running process.
///
/// # Returns
/// By id, the parent's id and the program's file name.
///
/// # Errors
/// Returns the Windows error.
fn running() -> XResult<BTreeMap<u32, (u32, String)>> {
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
    let [_, _, kernel, user] = times(id)?;
    Ok(Duration::from_nanos((kernel + user) * TICK_NANOSECONDS))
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
    let since_epoch = created.saturating_sub(UNIX_EPOCH_TICKS) * TICK_NANOSECONDS;
    Ok(SystemTime::UNIX_EPOCH + Duration::from_nanos(since_epoch))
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

/// Reads the four times Windows keeps of a process.
///
/// # Arguments
/// * `id` - The process.
///
/// # Returns
/// When it was created, when it ended and its time in and out of the kernel, in ticks.
///
/// # Errors
/// Returns an error when it is gone.
fn times(id: u32) -> XResult<[u64; 4]> {
    let process = open(id)?;
    let mut times = [FILETIME::default(); 4];
    let [created, ended, kernel, user] = &mut times;
    unsafe { GetProcessTimes(process.0, created, ended, kernel, user) }
        .map_err(|error| format!("could not read the time of process {id}: {error}"))?;
    Ok(times.map(|time| u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime)))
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

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;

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
        assert!(was_started_by(child.id(), own));
        assert!(!was_started_by(own, child.id()));
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(left(&found).unwrap().is_empty());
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
