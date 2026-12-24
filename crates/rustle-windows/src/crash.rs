#![allow(unsafe_code)]

use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use windows_sys::Win32::System::Diagnostics::Debug::{
    EXCEPTION_CONTINUE_SEARCH, EXCEPTION_POINTERS, SetUnhandledExceptionFilter,
};
use windows_sys::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    GetModuleFileNameW, GetModuleHandleExW,
};

type Report = Box<dyn Fn(&str, &str) + Send + Sync>;

const MAX_PATH_UNITS: usize = 1024;

static REPORT: OnceLock<Report> = OnceLock::new();
static REPORTED: AtomicBool = AtomicBool::new(false);

/// Watches for crashes that are not Rust panics, such as those of a graphics driver.
///
/// # Arguments
/// * `report` - Gets the module with the offset in it and what happened, once, before Windows ends the program.
pub fn on_native_crash(report: impl Fn(&str, &str) + Send + Sync + 'static) {
    if REPORT.set(Box::new(report)).is_ok() {
        unsafe { SetUnhandledExceptionFilter(Some(filter)) };
    }
}

/// Reports the exception nobody handled and lets Windows go on with it.
///
/// # Arguments
/// * `crash` - What Windows says about it.
///
/// # Returns
/// The answer that keeps the usual ending.
unsafe extern "system" fn filter(crash: *const EXCEPTION_POINTERS) -> i32 {
    let record = unsafe {
        crash
            .as_ref()
            .and_then(|crash| crash.ExceptionRecord.as_ref())
    };
    if let (Some(record), Some(report)) = (record, REPORT.get())
        && !REPORTED.swap(true, Ordering::SeqCst)
    {
        let code = record.ExceptionCode.cast_unsigned();
        report(
            &place(record.ExceptionAddress as usize),
            &format!("Windows ended the program with the code {code:#010X}"),
        );
    }
    EXCEPTION_CONTINUE_SEARCH
}

/// Names the module an address belongs to.
///
/// # Arguments
/// * `address` - The address.
///
/// # Returns
/// Text such as `driver.dll+0x1f2a`, or the bare address outside every module.
fn place(address: usize) -> String {
    let mut module = std::ptr::null_mut();
    let flags =
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
    if unsafe { GetModuleHandleExW(flags, address as *const u16, &mut module) } == 0 {
        return format!("{address:#x}");
    }
    let mut path = [0u16; MAX_PATH_UNITS];
    let length = unsafe { GetModuleFileNameW(module, path.as_mut_ptr(), MAX_PATH_UNITS as u32) };
    let path = String::from_utf16_lossy(path.get(..length as usize).unwrap_or_default());
    let name = Path::new(&path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    format!("{name}+{:#x}", address - module as usize)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::process::Command;

    use super::*;

    const REPORT_VARIABLE: &str = "RUSTLE_TEST_NATIVE_CRASH";
    const ACCESS_VIOLATION: i32 = 0xC000_0005_u32.cast_signed();

    #[test]
    fn an_access_violation_is_reported_with_its_module() {
        if let Some(file) = std::env::var_os(REPORT_VARIABLE) {
            on_native_crash(move |place, message| {
                fs::write(&file, format!("{place}\n{message}")).unwrap();
            });
            let nowhere = std::hint::black_box(8 as *mut u32);
            unsafe { nowhere.write_volatile(1) };
        }
        let file = std::env::temp_dir().join(format!("rustle-native-{}", std::process::id()));
        let own = std::env::current_exe().unwrap();
        let output = Command::new(&own)
            .args([
                "--exact",
                "crash::tests::an_access_violation_is_reported_with_its_module",
            ])
            .env(REPORT_VARIABLE, &file)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(ACCESS_VIOLATION));
        let report = fs::read_to_string(&file).unwrap();
        fs::remove_file(&file).unwrap();
        let (place, message) = report.split_once('\n').unwrap();
        let program = own.file_name().unwrap().to_string_lossy().into_owned();
        assert!(place.starts_with(&format!("{program}+0x")), "{place}");
        assert!(message.ends_with("0xC0000005"), "{message}");
    }

    #[test]
    fn an_address_outside_every_module_stays_a_number() {
        assert_eq!(place(0x10), "0x10");
    }
}
