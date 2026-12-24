#![allow(unsafe_code)]

use std::ffi::c_void;
use std::io;
use std::path::{Path, PathBuf};
use std::ptr;

use rustle_remote::{AGENT_VARIABLE, agent_pipe};
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, LocalFree};
use windows_sys::Win32::Security::Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT};
use windows_sys::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACL, CreateWellKnownSid, DACL_SECURITY_INFORMATION, GetAce, IsWellKnownSid,
    LookupAccountSidW, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
    SECURITY_MAX_SID_SIZE, WinBuiltinAdministratorsSid, WinLocalSystemSid, WinWorldSid,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_APPEND_DATA, FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA, FILE_WRITE_EA,
};
use windows_sys::Win32::System::Pipes::WaitNamedPipeW;
use windows_sys::Win32::System::SystemServices::ACCESS_ALLOWED_ACE_TYPE;

use crate::dirs::{Folder, known_folder};
use crate::environment::fresh_environment;
use crate::identity::{own_user, sid_text};
use crate::text::wide;

const SSH: &str = r"OpenSSH\ssh.exe";
const AGENT: &str = r"\\.\pipe\openssh-ssh-agent";
const TRUSTED_INSTALLER: &str = "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";
const WRITING: u32 = FILE_WRITE_DATA | FILE_APPEND_DATA | FILE_WRITE_EA | FILE_WRITE_ATTRIBUTES;
const LONGEST_NAME: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Any,
    Writing,
}

struct Security {
    descriptor: PSECURITY_DESCRIPTOR,
    owner: PSID,
    list: *mut ACL,
}

impl Drop for Security {
    fn drop(&mut self) {
        unsafe { LocalFree(self.descriptor.cast::<c_void>()) };
    }
}

/// Finds the ssh that comes with Windows, the only one Rustle starts.
///
/// # Returns
/// Its full path, or `None` when that optional feature is not installed.
pub fn ssh_program() -> Option<PathBuf> {
    known_folder(Folder::System)
        .map(|system| system.join(SSH))
        .filter(|ssh| ssh.is_file())
}

/// Tells whether an ssh agent answers where ssh would look for it.
///
/// # Returns
/// False while the agent's service is off, as Windows leaves it.
pub fn agent_is_running() -> bool {
    let address = fresh_environment()
        .unwrap_or_default()
        .into_iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(AGENT_VARIABLE));
    agent_answers(address.as_ref().map(|(_, address)| address.as_str()))
}

/// Tells whether the agent at an address answers, or the one of Windows when it names no pipe.
///
/// # Arguments
/// * `address` - What the user set for ssh, if anything.
///
/// # Returns
/// False when nobody serves its pipe.
fn agent_answers(address: Option<&str>) -> bool {
    pipe_exists(
        &address
            .and_then(agent_pipe)
            .unwrap_or_else(|| AGENT.to_string()),
    )
}

/// Names the accounts that keep ssh from trusting a file.
///
/// # Arguments
/// * `path` - A private key, or ssh's settings.
/// * `access` - What nobody else may do: `Any` for a key, `Writing` for the settings.
///
/// # Returns
/// Whoever owns it or has that access besides the user, the administrators and Windows itself; empty when it is safe or cannot be read.
pub fn distrusted(path: &Path, access: Access) -> Vec<String> {
    let (Ok(security), Ok(user)) = (security_of(path), own_user()) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    let mut note = |sid: PSID| {
        if !unsafe { is_trusted(sid, &user) } {
            let name = unsafe { name_of(sid) };
            if !names.contains(&name) {
                names.push(name);
            }
        }
    };
    note(security.owner);
    if security.list.is_null() {
        let mut world = [0u8; SECURITY_MAX_SID_SIZE as usize];
        let mut size = SECURITY_MAX_SID_SIZE;
        let sid = world.as_mut_ptr().cast();
        unsafe { CreateWellKnownSid(WinWorldSid, ptr::null_mut(), sid, &mut size) };
        note(sid);
        return names;
    }
    for index in 0..u32::from(unsafe { (*security.list).AceCount }) {
        let mut entry = ptr::null_mut();
        if unsafe { GetAce(security.list, index, &mut entry) } == 0 {
            continue;
        }
        let entry = entry.cast::<ACCESS_ALLOWED_ACE>();
        let (kind, mask) = unsafe { ((*entry).Header.AceType, (*entry).Mask) };
        if u32::from(kind) == ACCESS_ALLOWED_ACE_TYPE
            && (access == Access::Any || mask & WRITING != 0)
        {
            note(unsafe { (&raw mut (*entry).SidStart).cast() });
        }
    }
    names
}

/// Tells whether a pipe of this PC has somebody on its other end.
///
/// # Arguments
/// * `name` - The pipe's full name.
///
/// # Returns
/// False when no program created it.
fn pipe_exists(name: &str) -> bool {
    let free = unsafe { WaitNamedPipeW(wide(name).as_ptr(), 1) };
    free != 0
        || io::Error::last_os_error()
            .raw_os_error()
            .map(i32::cast_unsigned)
            != Some(ERROR_FILE_NOT_FOUND)
}

/// Reads who owns a file and who may use it.
///
/// # Arguments
/// * `path` - The file.
///
/// # Returns
/// Its owner and access list, which is null when everybody may do everything.
///
/// # Errors
/// Returns the Windows error.
fn security_of(path: &Path) -> io::Result<Security> {
    let mut security = Security {
        descriptor: ptr::null_mut(),
        owner: ptr::null_mut(),
        list: ptr::null_mut(),
    };
    let status = unsafe {
        GetNamedSecurityInfoW(
            wide(path).as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut security.owner,
            ptr::null_mut(),
            &mut security.list,
            ptr::null_mut(),
            &mut security.descriptor,
        )
    };
    if status == ERROR_SUCCESS {
        Ok(security)
    } else {
        Err(io::Error::from_raw_os_error(status.cast_signed()))
    }
}

/// Tells whether ssh accepts an account on a private file.
///
/// # Arguments
/// * `sid` - The account, valid during the call.
/// * `user` - The user ssh runs as.
///
/// # Returns
/// True for that user, the administrators and Windows itself.
unsafe fn is_trusted(sid: PSID, user: &str) -> bool {
    let of_the_system = unsafe {
        IsWellKnownSid(sid, WinBuiltinAdministratorsSid) != 0
            || IsWellKnownSid(sid, WinLocalSystemSid) != 0
    };
    of_the_system
        || unsafe { sid_text(sid) }.is_ok_and(|text| text == user || text == TRUSTED_INSTALLER)
}

/// Names an account the way Windows shows it.
///
/// # Arguments
/// * `sid` - The account, valid during the call.
///
/// # Returns
/// Its name in the language of Windows, or its identifier when it has none.
unsafe fn name_of(sid: PSID) -> String {
    let mut name = [0u16; LONGEST_NAME];
    let mut domain = [0u16; LONGEST_NAME];
    let (mut name_length, mut domain_length) = (LONGEST_NAME as u32, LONGEST_NAME as u32);
    let mut kind = 0;
    let found = unsafe {
        LookupAccountSidW(
            ptr::null(),
            sid,
            name.as_mut_ptr(),
            &mut name_length,
            domain.as_mut_ptr(),
            &mut domain_length,
            &mut kind,
        )
    };
    match name.get(..name_length as usize) {
        Some(name) if found != 0 && !name.is_empty() => String::from_utf16_lossy(name),
        _ => unsafe { sid_text(sid) }.unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::process::Command;

    use crate::instance::owned;
    use windows_sys::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
    use windows_sys::Win32::System::Pipes::CreateNamedPipeW;

    fn grant(path: &Path, rights: &[&str]) {
        let tool = known_folder(Folder::System).unwrap().join("icacls.exe");
        let own = format!("*{}:F", own_user().unwrap());
        let done = Command::new(tool)
            .arg(path)
            .args(["/inheritance:r", "/grant:r", &own])
            .args(rights.iter().flat_map(|right| ["/grant", right]))
            .output()
            .unwrap();
        assert!(done.status.success(), "{done:?}");
    }

    #[test]
    fn the_inbox_ssh_is_found_by_its_full_path() {
        let ssh = ssh_program().unwrap();
        let place = ssh.to_string_lossy().to_lowercase();
        assert!(
            place.ends_with(r":\windows\system32\openssh\ssh.exe"),
            "{place}"
        );
        let shown = Command::new(ssh).arg("-V").output().unwrap();
        let version = String::from_utf8_lossy(&shown.stderr).into_owned();
        assert!(version.starts_with("OpenSSH_for_Windows"), "{version}");
    }

    #[test]
    fn an_agent_answers_only_while_a_program_serves_its_pipe() {
        let name = format!(r"\\.\pipe\rustle-agent-{}", std::process::id());
        let slashed = name.replace('\\', "/");
        assert!(!agent_answers(Some(&name)) && !agent_answers(Some(&slashed)));
        let kind = PIPE_ACCESS_DUPLEX;
        let pipe = owned(unsafe {
            CreateNamedPipeW(wide(&name).as_ptr(), kind, 0, 1, 0, 0, 0, ptr::null())
        })
        .unwrap();
        assert!(agent_answers(Some(&name)) && agent_answers(Some(&slashed)));
        drop(pipe);
        assert!(!agent_answers(Some(&name)) && !agent_answers(Some(&slashed)));
        for other in [None, Some("/tmp/ssh-x/agent.1")] {
            assert_eq!(agent_answers(other), pipe_exists(AGENT));
        }
    }

    #[test]
    fn accounts_that_make_ssh_refuse_a_key_are_named() {
        let key = std::env::temp_dir().join(format!("rustle-key-{}", std::process::id()));
        fs::write(&key, "key").unwrap();
        grant(&key, &["*S-1-5-18:F", "*S-1-5-32-544:F"]);
        assert_eq!(distrusted(&key, Access::Any), Vec::<String>::new());
        grant(&key, &["*S-1-5-32-545:R", "*S-1-1-0:R"]);
        let readers = distrusted(&key, Access::Any);
        assert_eq!(readers.len(), 2, "{readers:?}");
        assert!(readers.iter().all(|name| !name.starts_with("S-1-")));
        assert_eq!(distrusted(&key, Access::Writing), Vec::<String>::new());
        grant(&key, &["*S-1-5-32-545:M"]);
        assert_eq!(distrusted(&key, Access::Writing).len(), 1);
        fs::remove_file(&key).unwrap();
        assert_eq!(distrusted(&key, Access::Any), Vec::<String>::new());
    }
}
