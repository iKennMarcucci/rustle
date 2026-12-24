use std::collections::HashSet;
use std::io;
use std::mem;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr;
use std::sync::LazyLock;

use windows_sys::Win32::Foundation::{ERROR_MORE_DATA, HANDLE, NTSTATUS};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectBasicAccountingInformation, JobObjectBasicProcessIdList,
    JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
    TerminateJobObject,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION, PROCESS_SUSPEND_RESUME,
};
use windows_sys::core::w;

use super::host::address;
use super::owned;

const LIST_HEADER: usize = 1;
const FIRST_LIST: usize = 64;
const PAUSE_ROUNDS: usize = 50;
const STATE_CHANGE_ACCESS: u32 = 0x001F_0001;
const SUSPEND: i32 = 0;

static PAUSER: LazyLock<Option<Pauser>> = LazyLock::new(Pauser::find);

type CreateStateChange =
    unsafe extern "system" fn(*mut HANDLE, u32, *const (), HANDLE, u32) -> NTSTATUS;
type ChangeState =
    unsafe extern "system" fn(HANDLE, HANDLE, i32, *const (), usize, u64) -> NTSTATUS;

struct Pauser {
    create: CreateStateChange,
    change: ChangeState,
}

#[derive(Debug)]
pub struct Paused {
    pid: u32,
    _change: OwnedHandle,
}

#[derive(Debug)]
pub struct Job(OwnedHandle);

impl Pauser {
    /// Finds the two functions of Windows 11 that pause a process, which Microsoft does not document.
    ///
    /// # Returns
    /// The functions, or `None` when this Windows lacks them.
    fn find() -> Option<Self> {
        let module = unsafe { GetModuleHandleW(w!("ntdll.dll")) };
        Some(unsafe {
            Self {
                create: mem::transmute::<usize, CreateStateChange>(address(
                    module,
                    c"NtCreateProcessStateChange",
                )?),
                change: mem::transmute::<usize, ChangeState>(address(
                    module,
                    c"NtChangeProcessState",
                )?),
            }
        })
    }

    /// Pauses one process for as long as the result is kept.
    ///
    /// # Arguments
    /// * `pid` - The process.
    ///
    /// # Returns
    /// The pause, which ends when it is dropped or Rustle ends.
    ///
    /// # Errors
    /// Returns the Windows error.
    fn pause(&self, pid: u32) -> io::Result<Paused> {
        let access =
            PROCESS_SUSPEND_RESUME | PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION;
        let process = owned(unsafe { OpenProcess(access, 0, pid) })?;
        let mut change: HANDLE = ptr::null_mut();
        let created = unsafe {
            (self.create)(
                &mut change,
                STATE_CHANGE_ACCESS,
                ptr::null(),
                process.as_raw_handle(),
                0,
            )
        };
        accepted(created)?;
        let change = unsafe { OwnedHandle::from_raw_handle(change) };
        accepted(unsafe {
            (self.change)(
                change.as_raw_handle(),
                process.as_raw_handle(),
                SUSPEND,
                ptr::null(),
                0,
                0,
            )
        })?;
        Ok(Paused {
            pid,
            _change: change,
        })
    }
}

impl Job {
    /// Creates a job object for one process tree.
    ///
    /// # Arguments
    /// * `ends_with_rustle` - Whether every process ends when the last handle closes.
    ///
    /// # Errors
    /// Returns the Windows error.
    pub fn create(ends_with_rustle: bool) -> io::Result<Self> {
        let job = Self(owned(unsafe {
            CreateJobObjectW(ptr::null(), ptr::null())
        })?);
        if ends_with_rustle {
            let mut limits = unsafe { mem::zeroed::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() };
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            succeeded(unsafe {
                SetInformationJobObject(
                    job.raw(),
                    JobObjectExtendedLimitInformation,
                    ptr::from_ref(&limits).cast(),
                    size_of_val(&limits) as u32,
                )
            })?;
        }
        Ok(job)
    }

    /// Gives the value the process attribute takes.
    ///
    /// # Returns
    /// The raw handle.
    pub fn raw(&self) -> HANDLE {
        self.0.as_raw_handle()
    }

    /// Puts a process that has not run yet into the job.
    ///
    /// # Arguments
    /// * `process` - The process.
    ///
    /// # Errors
    /// Returns the Windows error.
    pub fn adopt(&self, process: &OwnedHandle) -> io::Result<()> {
        succeeded(unsafe { AssignProcessToJobObject(self.raw(), process.as_raw_handle()) })
    }

    /// Ends every process of the job.
    ///
    /// # Arguments
    /// * `code` - The exit code they get.
    ///
    /// # Errors
    /// Returns the Windows error.
    pub fn end(&self, code: u32) -> io::Result<()> {
        succeeded(unsafe { TerminateJobObject(self.raw(), code) })
    }

    /// Tells whether the job has a running process.
    ///
    /// # Returns
    /// True while one is left.
    pub fn active(&self) -> bool {
        let mut counts = unsafe { mem::zeroed::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() };
        let read = unsafe {
            QueryInformationJobObject(
                self.raw(),
                JobObjectBasicAccountingInformation,
                ptr::from_mut(&mut counts).cast(),
                size_of_val(&counts) as u32,
                ptr::null_mut(),
            )
        };
        read != 0 && counts.ActiveProcesses > 0
    }

    /// Tells whether a process is in the job.
    ///
    /// # Arguments
    /// * `pid` - The process.
    ///
    /// # Returns
    /// True when it is.
    pub fn contains(&self, pid: u32) -> bool {
        let Ok(process) = owned(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) })
        else {
            return false;
        };
        let mut inside = 0;
        let read = unsafe { IsProcessInJob(process.as_raw_handle(), self.raw(), &mut inside) };
        read != 0 && inside != 0
    }

    /// Pauses every process of the job, looking again until none is new.
    ///
    /// # Arguments
    /// * `paused` - The pauses held already; the new ones are added.
    ///
    /// # Errors
    /// Returns `Unsupported` when this Windows cannot pause, or the error of a process that is still there.
    pub fn pause(&self, paused: &mut Vec<Paused>) -> io::Result<()> {
        let pauser = PAUSER.as_ref().ok_or(io::ErrorKind::Unsupported)?;
        for _ in 0..PAUSE_ROUNDS {
            let held: HashSet<u32> = paused.iter().map(|pause| pause.pid).collect();
            let mut found_new = false;
            for pid in self.processes()? {
                if held.contains(&pid) {
                    continue;
                }
                match pauser.pause(pid) {
                    Ok(pause) => {
                        paused.push(pause);
                        found_new = true;
                    }
                    Err(error) if self.contains(pid) => return Err(error),
                    Err(_) => {}
                }
            }
            if !found_new {
                break;
            }
        }
        Ok(())
    }

    /// Lists the processes of the job.
    ///
    /// # Returns
    /// Their ids.
    ///
    /// # Errors
    /// Returns the Windows error.
    fn processes(&self) -> io::Result<Vec<u32>> {
        let mut list = vec![0usize; LIST_HEADER + FIRST_LIST];
        loop {
            let read = unsafe {
                QueryInformationJobObject(
                    self.raw(),
                    JobObjectBasicProcessIdList,
                    list.as_mut_ptr().cast(),
                    size_of_val(list.as_slice()) as u32,
                    ptr::null_mut(),
                )
            };
            if read != 0 {
                break;
            }
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_MORE_DATA.cast_signed()) {
                return Err(error);
            }
            list = vec![0; list.len() * 2];
        }
        let count = list[0] >> u32::BITS;
        Ok(list
            .iter()
            .skip(LIST_HEADER)
            .take(count)
            .filter_map(|pid| u32::try_from(*pid).ok())
            .collect())
    }
}

/// Tells whether this Windows has the functions that pause a process.
///
/// # Returns
/// True when both were found.
pub fn can_pause() -> bool {
    PAUSER.is_some()
}

/// Turns a Windows truth value into an `io::Result`.
///
/// # Arguments
/// * `done` - Zero when the call failed.
///
/// # Errors
/// Returns the last Windows error for a failed call.
fn succeeded(done: i32) -> io::Result<()> {
    if done == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Turns a kernel status into an `io::Result`.
///
/// # Arguments
/// * `status` - The status.
///
/// # Errors
/// Returns the status as text when it is a failure.
fn accepted(status: NTSTATUS) -> io::Result<()> {
    if status < 0 {
        return Err(io::Error::other(format!(
            "pausing failed with {:#010x}",
            status.cast_unsigned()
        )));
    }
    Ok(())
}
